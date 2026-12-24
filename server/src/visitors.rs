//! How much people who aren't signed in may ask for, through public links.
//!
//! There can be any number of them, and none is known. So all of them together
//! get a part of the server: whatever they do, the rest is left for those who
//! are signed in. Within that part, each address gets a share.

use crate::{
    audit::Repeats,
    db::now,
    error::{Error, Result},
};
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const MINUTE: i64 = 60_000;
/// Requests from one address in a minute. A folder is one, and so is a file.
const ASKED: u32 = 600;
/// What a whole folder counts for, as the server has to look through all of it.
pub const WHOLE_FOLDER: u32 = 30;
/// Wrong passwords for one link from one address, and for how long they count.
const TRIES: u32 = 10;
const TRIED: i64 = 15 * MINUTE;
/// Addresses that are remembered.
const KNOWN: usize = 10_000;
/// How long someone waits for a place before they hear that there is none.
const PATIENCE: Duration = if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(10) };

/// Files on their way at once. Each takes up to 24 MB of memory, and one of the
/// 32 places at the storage while it reads.
const TRANSFERS: usize = 12;
const TRANSFERS_EACH: usize = 4;

const BUSY: &str = "Many people are using links on this server right now. Try again in a moment.";

pub struct Visitors {
    asked: Mutex<HashMap<String, (i64, u32)>>,
    tried: Mutex<HashMap<String, (i64, u32)>>,
    /// Turns at the database, which does one thing at a time for everyone.
    desk: Semaphore,
    /// Turns at working on a password. Each takes a processor for a while.
    checks: Semaphore,
    transfers: Arc<Semaphore>,
    under_way: Arc<Mutex<HashMap<String, usize>>>,
    /// What each did lately, for the audit log, and what they were refused.
    /// Apart from what others were, so that neither crowds out the other.
    pub seen: Repeats,
    pub refused: Repeats,
}

impl Default for Visitors {
    fn default() -> Self {
        Self {
            asked: Mutex::default(),
            tried: Mutex::default(),
            desk: Semaphore::new(4),
            checks: Semaphore::new(2),
            transfers: Arc::new(Semaphore::new(TRANSFERS)),
            under_way: Arc::default(),
            seen: Repeats::default(),
            refused: Repeats::default(),
        }
    }
}

/// Adds to what is counted under a key, and tells what that makes. When there
/// are too many keys, the oldest is forgotten.
fn count(map: &Mutex<HashMap<String, (i64, u32)>>, key: &str, more: u32, lasts: i64) -> u32 {
    let mut map = map.lock().unwrap();
    if !map.contains_key(key) && map.len() >= KNOWN {
        map.retain(|_, (since, _)| now() - *since < lasts);
        if map.len() >= KNOWN
            && let Some(oldest) = map.iter().min_by_key(|(_, (since, _))| *since).map(|(key, _)| key.clone())
        {
            map.remove(&oldest);
        }
    }
    let entry = map.entry(key.to_owned()).or_insert((now(), 0));
    if now() - entry.0 >= lasts {
        *entry = (now(), 0);
    }
    entry.1 = entry.1.saturating_add(more);
    entry.1
}

/// Whoever has one address of IPv6 has all that begin with the same half.
fn neighbourhood(address: &str) -> String {
    match address.parse() {
        Ok(IpAddr::V6(ip)) => {
            let [a, b, c, d, ..] = ip.segments();
            format!("{a:x}:{b:x}:{c:x}:{d:x}::/64")
        }
        _ => address.to_owned(),
    }
}

/// A place for one file on its way, for as long as it is kept.
pub struct Place {
    under_way: Arc<Mutex<HashMap<String, usize>>>,
    from: String,
    _permit: Option<OwnedSemaphorePermit>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut under_way = self.under_way.lock().unwrap();
        if let Some(count) = under_way.get_mut(&self.from) {
            *count -= 1;
            if *count == 0 {
                under_way.remove(&self.from);
            }
        }
    }
}

impl Visitors {
    /// Refuses whoever asks for very much.
    pub fn ask(&self, address: &str, cost: u32) -> Result<()> {
        if count(&self.asked, &neighbourhood(address), cost, MINUTE) > ASKED {
            return Err(Error::TooMany("That is more than one address may ask for. Try again in a minute."));
        }
        Ok(())
    }

    /// Someone's turn at the database.
    pub async fn desk(&self) -> Result<tokio::sync::SemaphorePermit<'_>> {
        match tokio::time::timeout(PATIENCE, self.desk.acquire()).await {
            Ok(permit) => Ok(permit.unwrap()),
            Err(_) => Err(Error::TooMany(BUSY)),
        }
    }

    /// Someone's turn to have a password checked. The try counts from the
    /// start, so that many at once are no way around it. It is per link and
    /// address: nobody can use up the tries of others.
    pub async fn check(&self, link: &str, address: &str) -> Result<tokio::sync::SemaphorePermit<'_>> {
        if count(&self.tried, &Self::key(link, address), 1, TRIED) > TRIES {
            return Err(Error::TooMany("Too many wrong passwords. Try again in a quarter of an hour."));
        }
        match tokio::time::timeout(PATIENCE, self.checks.acquire()).await {
            Ok(permit) => Ok(permit.unwrap()),
            Err(_) => Err(Error::TooMany(BUSY)),
        }
    }

    /// It was the right one.
    pub fn knew(&self, link: &str, address: &str) {
        self.tried.lock().unwrap().remove(&Self::key(link, address));
    }

    fn key(link: &str, address: &str) -> String {
        format!("{link} {}", neighbourhood(address))
    }

    /// A place for something large on its way to someone.
    pub async fn place(&self, address: &str) -> Result<Place> {
        let from = neighbourhood(address);
        {
            let mut under_way = self.under_way.lock().unwrap();
            let count = under_way.entry(from.clone()).or_default();
            if *count >= TRANSFERS_EACH {
                return Err(Error::TooMany("Too many downloads at once. Wait until one is done."));
            }
            *count += 1;
        }
        // From here on it counts itself out, also if nobody waits for it any more.
        let mut place = Place { under_way: self.under_way.clone(), from, _permit: None };
        match tokio::time::timeout(PATIENCE, self.transfers.clone().acquire_owned()).await {
            Ok(permit) => place._permit = Some(permit.unwrap()),
            Err(_) => return Err(Error::TooMany(BUSY)),
        }
        Ok(place)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_address_uses_up_only_its_own() {
        let visitors = Visitors::default();
        for _ in 0..ASKED {
            visitors.ask("192.0.2.1", 1).unwrap();
        }
        assert!(matches!(visitors.ask("192.0.2.1", 1), Err(Error::TooMany(_))));
        visitors.ask("192.0.2.2", 1).unwrap();
        // All of someone's IPv6 addresses are one.
        visitors.ask("2001:db8:1:2::1", ASKED).unwrap();
        assert!(visitors.ask("2001:db8:1:2:ffff::9", 1).is_err());
        visitors.ask("2001:db8:1:3::1", 1).unwrap();
    }

    #[tokio::test]
    async fn wrong_passwords_lock_out_nobody_else() {
        let visitors = Visitors::default();
        for _ in 0..TRIES {
            drop(visitors.check("a", "192.0.2.1").await.unwrap());
        }
        assert!(visitors.check("a", "192.0.2.1").await.is_err());
        for (link, address) in [("a", "192.0.2.2"), ("b", "192.0.2.1")] {
            assert!(visitors.check(link, address).await.is_ok());
        }
        // Whoever knew it in the end starts anew.
        visitors.knew("a", "192.0.2.1");
        assert!(visitors.check("a", "192.0.2.1").await.is_ok());
        // Remembering has its limit, and the tries of others outlast it.
        for n in 0..KNOWN + 10 {
            count(&visitors.asked, &n.to_string(), 1, MINUTE);
        }
        assert_eq!(visitors.asked.lock().unwrap().len(), KNOWN);
    }

    #[tokio::test]
    async fn places_are_given_back() {
        let visitors = Visitors::default();
        let mut held = vec![];
        for _ in 0..TRANSFERS_EACH {
            held.push(visitors.place("192.0.2.1").await.unwrap());
        }
        assert!(visitors.place("192.0.2.1").await.is_err());
        held.pop();
        held.push(visitors.place("192.0.2.1").await.unwrap());
        for n in held.len()..TRANSFERS {
            held.push(visitors.place(&format!("198.51.100.{n}")).await.unwrap());
        }
        // All are taken: the next waits, and leaves no trace.
        assert!(visitors.place("203.0.113.1").await.is_err());
        assert!(!visitors.under_way.lock().unwrap().contains_key("203.0.113.1"));
        held.clear();
        assert!(visitors.under_way.lock().unwrap().is_empty());
        assert_eq!(visitors.transfers.available_permits(), TRANSFERS);
    }
}
