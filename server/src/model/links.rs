//! Public links: a file or folder for anyone who has its address.
//!
//! A link opens what its maker could show at that moment, and nothing else. So
//! each request asks anew what they may do, and a link rests while they may not
//! share the item. The address is known to those it was given to: only its
//! SHA-256 is here. See docs/public-links.md.

use super::*;
use crate::{
    auth::vouched,
    crypto::{Key, new_secret, random, same, stretch},
};
use serde_json::json;
use zeroize::Zeroizing;

/// Where the rules are among the server's own notes.
pub const RULES: &str = "public_links";
const DAY: i64 = 86_400_000;
/// Links to one item. Nobody could tell more of them apart.
const MOST: i64 = 50;
/// SP 800-132 leaves it open. This is what OWASP asks of PBKDF2 with SHA-256.
const ROUNDS: u32 = 600_000;
/// OpenSSL's FIPS providers are going to refuse shorter ones.
const SHORTEST: usize = 8;
const LONGEST: usize = 200;
/// How long a password doesn't have to be typed again.
pub const TICKET: i64 = DAY / 2;

const NOT_YOURS: &str = "Only those who decide with whom this is shared can make a public link to it.";
const LABELLED: &str = "This has a label, so no public link can show it.";
const SWITCHED_OFF: &str = "Public links are switched off on this server.";

/// What administrators allow. All of it is off until one says otherwise.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rules {
    /// Whether there are public links at all.
    pub on: bool,
    /// Whether each needs a password…
    #[serde(default)]
    pub password: bool,
    /// …and an end, at most so many days away.
    #[serde(default)]
    pub days: Option<u32>,
}

pub fn rules(db: &Connection) -> Result<Rules> {
    Ok(meta(db, RULES)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
}

pub fn set_rules(db: &Connection, by: &By, new: &Rules) -> Result<()> {
    if new.days.is_some_and(|days| !(1..=3650).contains(&days)) {
        return Err(Error::Invalid("Choose between one day and ten years.".into()));
    }
    let was = rules(db)?;
    if was != *new {
        let words = if new.on { "on" } else { "off" };
        Entry::new(Event::SetPublicLinks, by).with("was", &was).with("now", new).saying(words).save(db)?;
        db::set_meta(db, RULES, &serde_json::to_string(new).unwrap())?;
    }
    Ok(())
}

impl Rules {
    /// Whether they allow what these others didn't.
    pub fn loosen(&self, was: &Self) -> bool {
        let days = |rules: &Self| rules.days.unwrap_or(u32::MAX);
        self.on && (!was.on || (was.password && !self.password) || days(self) > days(was))
    }

    /// Whether a link may be so.
    fn allow(&self, password: bool, expires: Option<i64>) -> Result<()> {
        let refuse = |why: String| Err(Error::Invalid(why));
        if !self.on {
            return Err(Error::Forbidden(SWITCHED_OFF));
        }
        if self.password && !password {
            return refuse("On this server, a public link needs a password.".into());
        }
        if expires.is_some_and(|at| at <= now()) {
            return refuse("Choose an end that is still to come.".into());
        }
        // Someone who picks a day means all of it, wherever they are.
        if let Some(days) = self.days
            && expires.is_none_or(|at| at > now() + (i64::from(days) + 1) * DAY)
        {
            return refuse(format!("On this server, a public link can work for {days} days at most."));
        }
        Ok(())
    }
}

/// What is kept of a password.
#[derive(Debug, Clone)]
pub struct Password {
    salt: [u8; 16],
    hash: [u8; 32],
    rounds: u32,
}

/// The same for the same letters, however a keyboard makes them.
fn letters(password: &str) -> Zeroizing<String> {
    Zeroizing::new(password.nfc().collect())
}

impl Password {
    /// Takes a good part of a second: not for a transaction or an async thread.
    pub fn new(password: &str) -> Result<Self> {
        let length = password.chars().count();
        if !(SHORTEST..=LONGEST).contains(&length) {
            return Err(Error::Invalid(format!("A password needs at least {SHORTEST} characters, and at most {LONGEST}.")));
        }
        let salt = random();
        Ok(Self { salt, hash: stretch(letters(password).as_bytes(), &salt, ROUNDS), rounds: ROUNDS })
    }

    /// The same goes for this.
    pub fn is(&self, password: &str) -> bool {
        // The module may refuse those that can't be right anyway.
        (SHORTEST..=LONGEST).contains(&password.chars().count())
            && same(&stretch(letters(password).as_bytes(), &self.salt, self.rounds), &self.hash)
    }

    /// What a ticket is for: this link, and this password for it.
    fn context(&self, link: &str) -> Vec<u8> {
        format!("public link {link} {}", hex(&self.salt)).into_bytes()
    }

    /// Something to show instead of the password, for a while.
    pub fn ticket(&self, link: &str, key: &Key) -> Vec<u8> {
        key.seal(&self.context(link), &(now() + TICKET).to_be_bytes())
    }

    fn admits(&self, link: &str, key: &Key, ticket: &[u8]) -> bool {
        let until = key.open(&self.context(link), ticket).ok().and_then(|text| text.try_into().ok());
        until.is_some_and(|until| i64::from_be_bytes(until) > now())
    }
}

/// How a link is doing, for those who look after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Works,
    Expired,
    /// The item is in the trash.
    InTrash,
    /// The item has a label, such as CUI.
    Labelled,
    /// Its maker may not share the item now, or hasn't been heard of for long.
    Resting,
    /// Public links are switched off here.
    SwitchedOff,
}

/// A link, for those who look after it.
#[derive(Debug, Serialize)]
pub struct Link {
    pub id: String,
    pub item: String,
    pub item_name: String,
    pub kind: Kind,
    pub label: String,
    /// The maker's id and name.
    pub by: String,
    pub by_name: String,
    pub created: i64,
    pub expires: Option<i64>,
    pub password: bool,
    pub opened: Option<i64>,
    pub opens: i64,
    pub downloads: i64,
    pub state: State,
    /// The folder with this link, if it is one above the item in question.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub through: Option<String>,
    #[serde(skip)]
    secret: Option<Password>,
}

const LINK: &str = "SELECT l.*, n.name AS item_name, n.kind, u.name AS by_name FROM links l
                    JOIN nodes n ON n.id = l.node JOIN users u ON u.id = l.created_by ";

fn link(row: &Row) -> rusqlite::Result<Link> {
    let secret = match row.get::<_, Option<[u8; 16]>>("salt")? {
        Some(salt) => Some(Password { salt, hash: row.get("password")?, rounds: row.get("rounds")? }),
        None => None,
    };
    Ok(Link {
        id: row.get("id")?,
        item: row.get("node")?,
        item_name: row.get("item_name")?,
        kind: match row.get_ref("kind")?.as_str()? {
            "folder" => Kind::Folder,
            "package" => Kind::Package,
            _ => Kind::File,
        },
        label: row.get("label")?,
        by: row.get("created_by")?,
        by_name: row.get("by_name")?,
        created: row.get("created_at")?,
        expires: row.get("expires_at")?,
        password: secret.is_some(),
        opened: row.get("opened_at")?,
        opens: row.get("opens")?,
        downloads: row.get("downloads")?,
        state: State::Works,
        through: None,
        secret,
    })
}

/// What a link's maker may do now, if they are still spoken for.
fn maker(db: &Connection, id: &str) -> Result<Option<Access>> {
    if !vouched(db, id)? {
        return Ok(None);
    }
    let mut query = db.prepare_cached("SELECT id, name, email, groups, is_admin FROM users WHERE id = ?1")?;
    let user = query.query_row([id], |r| {
        Ok(User {
            id: r.get(0)?,
            name: r.get(1)?,
            email: r.get(2)?,
            groups: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
            is_admin: r.get(4)?,
        })
    });
    user.optional()?.map(|user| Access::of(db, &user)).transpose()
}

/// Whether it works, and with what it shows if it does. `maker` is what its
/// maker may do.
fn look(db: &Connection, rules: &Rules, link: &Link, maker: Option<&Access>) -> Result<std::result::Result<Item, State>> {
    if !rules.on {
        return Ok(Err(State::SwitchedOff));
    }
    if link.expires.is_some_and(|at| at <= now()) {
        return Ok(Err(State::Expired));
    }
    // Whoever may see that: what is in the trash is no longer to be seen.
    if is_gone(db, &link.item)? {
        return Ok(Err(State::InTrash));
    }
    if labels::of(db, &link.item)?.is_some() {
        return Ok(Err(State::Labelled));
    }
    let item = match maker.map(|access| item(db, access, &link.item)) {
        Some(Err(Error::NotFound)) | None => None,
        Some(item) => Some(item?),
    };
    Ok(item.filter(|item| item.can_link).ok_or(State::Resting))
}

/// The links that `which` names, with how each is doing.
fn list(db: &Connection, which: &str, values: impl rusqlite::Params) -> Result<Vec<Link>> {
    let rules = rules(db)?;
    let mut query = db.prepare(&format!("{LINK} WHERE {which} ORDER BY l.created_at DESC, l.id"))?;
    let mut links = query.query_map(values, link)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut makers: BTreeMap<String, Option<Access>> = BTreeMap::new();
    for link in &mut links {
        if !makers.contains_key(&link.by) {
            makers.insert(link.by.clone(), maker(db, &link.by)?);
        }
        link.state = look(db, &rules, link, makers[&link.by].as_ref())?.err().unwrap_or(State::Works);
    }
    Ok(links)
}

/// Every link, for administrators.
pub fn all(db: &Connection) -> Result<Vec<Link>> {
    list(db, "true", ())
}

/// Those that someone made.
pub fn made_by(db: &Connection, access: &Access) -> Result<Vec<Link>> {
    list(db, "l.created_by = ?1", [&access.user.id])
}

/// An item whose links this person decides about. It may have a label, and
/// then they can only end them.
fn publishable(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = item(db, access, id)?;
    if matches!(item.kind, Kind::Link) || item.within.is_none() {
        return Err(Error::Invalid("Only a file or a folder can have a public link.".into()));
    }
    if is_gone(db, id)? {
        return Err(Error::NotFound);
    }
    if !access.may_share(&item.zone) {
        access.kept_from.replace(Some(item.id));
        return Err(Error::Forbidden(NOT_YOURS));
    }
    Ok(item)
}

/// The same for one that may be shown to anyone.
fn unlabelled(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = publishable(db, access, id)?;
    if item.label.is_some() {
        access.kept_from.replace(Some(item.id));
        return Err(Error::Forbidden(LABELLED));
    }
    Ok(item)
}

/// The links to an item, and to the folders around it, which show it too.
pub fn of_item(db: &Connection, access: &Access, id: &str) -> Result<Vec<Link>> {
    publishable(db, access, id)?;
    let mut links = list(db, "l.node = ?1", [id])?;
    for step in line_of(db, id)?.iter().rev().skip(1).filter(|step| access.may_share(&step.zone)) {
        let around = list(db, "l.node = ?1", [&step.id])?.into_iter();
        links.extend(around.map(|link| Link { through: Some(step.name.clone()), ..link }));
    }
    Ok(links)
}

/// How a link is to be. The password has been worked on already.
pub struct New {
    pub label: String,
    pub password: Option<Password>,
    pub expires: Option<i64>,
}

fn clean_label(label: &str) -> Result<String> {
    let label: String = label.trim().nfc().collect();
    if length(&label) > 100 || label.chars().any(char::is_control) {
        return Err(Error::Invalid("That label can’t be used.".into()));
    }
    Ok(label)
}

fn find(db: &Connection, id: &str) -> Result<Link> {
    Ok(db.prepare_cached(&format!("{LINK} WHERE l.id = ?1"))?.query_row([id], link)?)
}

fn log(db: &Connection, by: &By, event: Event, link: &Link) -> Result<Entry> {
    let entry = Entry::new(event, by).item(db, &link.item)?.with("link", &link.id);
    Ok(if link.label.is_empty() { entry } else { entry.with("label", &link.label) })
}

/// Makes a link. The other half of the answer goes into its address, and is
/// known here only this once.
pub fn create(db: &Connection, access: &Access, id: &str, new: New) -> Result<(Link, String)> {
    let item = unlabelled(db, access, id)?;
    rules(db)?.allow(new.password.is_some(), new.expires)?;
    if db.query_row("SELECT count(*) FROM links WHERE node = ?1", [id], |r| r.get::<_, i64>(0))? >= MOST {
        return Err(Error::Invalid("This has too many public links already. Turn some off first.".into()));
    }
    let (link, token) = (new_id(), new_secret());
    let Password { salt, hash, rounds } = new.password.clone().unwrap_or(Password { salt: [0; 16], hash: [0; 32], rounds: 0 });
    let has = new.password.is_some();
    db.execute(
        "INSERT INTO links (id, token, node, label, salt, password, rounds, expires_at, created_at, created_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            link, sha256(token.as_bytes()), item.id, clean_label(&new.label)?, has.then_some(salt), has.then_some(hash),
            has.then_some(rounds), new.expires, now(), access.user.id
        ],
    )?;
    let link = find(db, &link)?;
    log(db, &access.by, Event::CreatePublicLink, &link)?.with("password", has).with("expires", new.expires).save(db)?;
    Ok((link, token))
}

/// What is to be different. An inner None takes it away.
#[derive(Default)]
pub struct Change {
    pub label: Option<String>,
    pub password: Option<Option<Password>>,
    pub expires: Option<Option<i64>>,
    /// Gives it another address. The old one stops working.
    pub renew: bool,
}

/// Changes a link, which only its maker can. Returns what goes into its
/// address if that is another one now.
pub fn change(db: &Connection, access: &Access, id: &str, change: Change) -> Result<Option<String>> {
    let link = find(db, id)?;
    if link.by != access.user.id {
        // Whoever may see it can end it, and make one of their own.
        publishable(db, access, &link.item)?;
        return Err(Error::Forbidden("Only the person who made this link can change it."));
    }
    unlabelled(db, access, &link.item)?;
    let expires = change.expires.unwrap_or(link.expires);
    let password = match &change.password {
        Some(password) => password.is_some(),
        None => link.password,
    };
    rules(db)?.allow(password, expires)?;
    let mut entry = log(db, &access.by, Event::ChangePublicLink, &link)?;
    if let Some(label) = &change.label {
        let label = clean_label(label)?;
        if label != link.label {
            db.execute("UPDATE links SET label = ?2 WHERE id = ?1", (id, &label))?;
            entry = entry.with("label", json!({ "was": link.label, "now": label }));
        }
    }
    if expires != link.expires {
        db.execute("UPDATE links SET expires_at = ?2 WHERE id = ?1", (id, expires))?;
        entry = entry.with("expires", json!({ "was": link.expires, "now": expires }));
    }
    if let Some(new) = &change.password {
        let row = new.as_ref().map(|p| (p.salt, p.hash, p.rounds));
        let (salt, hash, rounds) = (row.map(|r| r.0), row.map(|r| r.1), row.map(|r| r.2));
        db.execute("UPDATE links SET salt = ?2, password = ?3, rounds = ?4 WHERE id = ?1", (id, salt, hash, rounds))?;
        entry = entry.with("password", if new.is_some() { "new" } else { "none" });
    }
    let token = change.renew.then(new_secret);
    if let Some(token) = &token {
        db.execute("UPDATE links SET token = ?2 WHERE id = ?1", (id, sha256(token.as_bytes())))?;
        entry = entry.with("address", "new");
    }
    entry.save(db)?;
    Ok(token)
}

/// Turns a link off for good: its maker can, and whoever may share the item.
pub fn end(db: &Connection, access: &Access, id: &str) -> Result<()> {
    let link = find(db, id)?;
    if link.by != access.user.id {
        publishable(db, access, &link.item)?;
    }
    remove(db, &access.by, &link, None)
}

/// The same for an administrator, who has been let in already.
pub fn end_any(db: &Connection, by: &By, id: &str) -> Result<()> {
    remove(db, by, &find(db, id)?, None)
}

fn remove(db: &Connection, by: &By, link: &Link, why: Option<&str>) -> Result<()> {
    let entry = log(db, by, Event::EndPublicLink, link)?.about("user", &link.by, &link.by_name);
    let entry = entry.with("opens", link.opens).with("downloads", link.downloads);
    if let Some(why) = why { entry.because(why).save(db)? } else { entry.save(db)? }
    db.execute("DELETE FROM links WHERE id = ?1", [&link.id])?;
    Ok(())
}

fn end_those(db: &Connection, by: &By, why: &str, which: &str, values: impl rusqlite::Params) -> Result<()> {
    let mut query = db.prepare_cached(&format!("{LINK} WHERE {which}"))?;
    let links = query.query_map(values, link)?.collect::<rusqlite::Result<Vec<_>>>()?;
    links.iter().try_for_each(|link| remove(db, by, link, Some(why)))
}

/// Ends all that someone made who may not use this server any more.
pub fn end_of(db: &Connection, by: &By, user: &str, why: &str) -> Result<()> {
    end_those(db, by, why, "l.created_by = ?1", [user])
}

/// Ends those to an item that is about to be deleted, and to all in it.
pub fn end_in(db: &Connection, by: &By, id: &str) -> Result<()> {
    // There are few links, and there can be very much in a folder.
    let which = "EXISTS (WITH RECURSIVE up(id) AS (
        SELECT l.node UNION ALL SELECT n.parent FROM nodes n JOIN up ON n.id = up.id WHERE n.parent IS NOT NULL)
        SELECT 1 FROM up WHERE id = ?1)";
    end_those(db, by, "item_deleted", which, [id])
}

/// Those that expired before then can't be meant to go on.
pub fn forget_old(db: &Connection, before: i64) -> Result<()> {
    end_those(db, &By::server(), "expired", "l.expires_at < ?1", [before])
}

// MARK: - Opening one

/// A link that works, and what can be seen through it.
pub struct Opened {
    pub link: Link,
    pub top: Item,
    access: Access,
}

/// Why one doesn't, for the audit log. The visitor isn't told.
pub struct Shut {
    pub why: &'static str,
    /// The link and its item, if there is one.
    pub link: Option<(String, String)>,
}

/// Finds a link by what its address holds.
pub fn open(db: &Connection, token: &str) -> Result<std::result::Result<Opened, Shut>> {
    let mut query = db.prepare_cached(&format!("{LINK} WHERE l.token = ?1"))?;
    let Some(link) = query.query_row([sha256(token.as_bytes())], link).optional()? else {
        return Ok(Err(Shut { why: "unknown_link", link: None }));
    };
    let access = maker(db, &link.by)?;
    let state = match (look(db, &rules(db)?, &link, access.as_ref())?, access) {
        (Ok(top), Some(access)) => return Ok(Ok(Opened { link, top, access })),
        (Err(state), _) => state,
        (Ok(_), None) => State::Resting,
    };
    let why = match state {
        State::Expired => "expired",
        State::InTrash => "in_trash",
        State::Labelled => "labelled",
        State::SwitchedOff => "switched_off",
        State::Resting | State::Works => "maker_may_not_share",
    };
    Ok(Err(Shut { why, link: Some((link.id, link.item)) }))
}

/// One item as a visitor sees it. No more than this is said of it.
#[derive(Debug, PartialEq, Serialize)]
pub struct Shown {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub modified: i64,
}

impl From<&Item> for Shown {
    fn from(item: &Item) -> Self {
        Self { id: item.id.clone(), name: item.name.clone(), kind: item.kind, size: item.size, modified: item.modified }
    }
}

#[derive(Debug, Serialize)]
pub struct Crumb {
    pub id: String,
    pub name: String,
}

impl Opened {
    /// Whether the password has yet to be given.
    pub fn is_locked(&self, key: &Key, ticket: Option<&[u8]>) -> bool {
        let Some(password) = &self.link.secret else { return false };
        !ticket.is_some_and(|ticket| password.admits(&self.link.id, key, ticket))
    }

    pub fn password(&self) -> Option<Password> {
        self.link.secret.clone()
    }

    /// The way from what is shared to an item in it. Nothing above that, in the
    /// trash, with a label or elsewhere is there, and it all sounds the same.
    fn way(&self, db: &Connection, id: &str) -> Result<Vec<Crumb>> {
        let line = line_of(db, id)?;
        // What is in a labelled folder has a label too.
        if line.iter().any(|step| step.trashed) || labels::of(db, id)?.is_some() {
            return Err(Error::NotFound);
        }
        let way = line.into_iter().skip_while(|step| step.id != self.top.id);
        let way: Vec<_> = way.map(|step| Crumb { id: step.id, name: step.name }).collect();
        if way.is_empty() { Err(Error::NotFound) } else { Ok(way) }
    }

    pub fn item(&self, db: &Connection, id: &str) -> Result<(Item, Vec<Crumb>)> {
        let way = self.way(db, id)?;
        let item = item(db, &self.access, id)?;
        // Where a link points says something of its maker's computer.
        if item.kind == Kind::Link { Err(Error::NotFound) } else { Ok((item, way)) }
    }

    pub fn children(&self, db: &Connection, id: &str, after: Option<&str>, limit: usize) -> Result<(Vec<Shown>, Option<String>)> {
        self.way(db, id)?;
        let page = children(db, &self.access, id, after, limit)?;
        Ok((page.items.iter().filter(|item| item.kind != Kind::Link && item.label.is_none()).map(Shown::from).collect(), page.next))
    }

    /// The contents of a file or package as they are now.
    pub fn contents(&self, db: &Connection, id: &str) -> Result<(Item, String, u64)> {
        self.way(db, id)?;
        contents(db, &self.access, id, None)
    }

    /// All that is in a folder, each folder before what is in it. None if there
    /// are more than `most`.
    pub fn everything(&self, db: &Connection, id: &str, most: usize) -> Result<Option<Vec<package::Entry>>> {
        self.way(db, id)?;
        let mut query = db.prepare_cached(
            "WITH RECURSIVE down(id, path) AS (
                 SELECT id, name FROM nodes WHERE parent = ?1 AND trashed_at IS NULL AND kind != 'link' AND label IS NULL
                 UNION ALL SELECT n.id, down.path || '/' || n.name FROM nodes n JOIN down ON n.parent = down.id
                 WHERE n.trashed_at IS NULL AND n.kind != 'link' AND n.label IS NULL LIMIT ?2)
             SELECT down.path, n.kind, n.executable, n.modified_at, o.id, o.size FROM down JOIN nodes n ON n.id = down.id
             LEFT JOIN versions v ON v.id = n.version LEFT JOIN objects o ON o.id = v.object",
        )?;
        let rows = query.query_map((id, most as i64 + 1), |r| {
            let kind = match r.get_ref(1)?.as_str()? {
                "folder" => Kind::Folder,
                "package" => Kind::Package,
                _ => Kind::File,
            };
            Ok(package::Entry {
                path: r.get(0)?,
                kind,
                object: r.get(4)?,
                size: r.get::<_, Option<u64>>(5)?.unwrap_or(0),
                hash: None,
                fork: None,
                fork_hash: None,
                executable: r.get(2)?,
                target: None,
                details: Details { modified: r.get(3)?, ..Details::default() },
            })
        })?;
        let entries = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((entries.len() <= most).then_some(entries))
    }

    /// Counts for its maker that someone came, or took something.
    pub fn count(&self, db: &Connection, took: bool) -> Result<()> {
        let sql = "UPDATE links SET opened_at = ?2, opens = opens + ?3, downloads = downloads + ?4 WHERE id = ?1";
        db.prepare_cached(sql)?.execute((&self.link.id, now(), !took, took))?;
        Ok(())
    }
}

/// Whether a link that worked still does, for something that takes long.
pub fn still_works(db: &Connection, token: &str) -> Result<bool> {
    Ok(open(db, token)?.is_ok())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, at};
    use super::*;
    use crate::model::sharing::{Principal, share};

    impl World {
        fn publish(&self, user: &User, item: &str) -> Result<(Link, String)> {
            let new = New { label: String::new(), password: None, expires: None };
            self.as_user(user, |db, a| create(db, a, item, new))
        }

        fn allow(&self, rules: Rules) {
            // The world's people were made in 1970.
            self.db
                .run_blocking(|tx| {
                    tx.execute("UPDATE users SET seen_at = ?1", [now()])?;
                    set_rules(tx, &By::server(), &rules)
                })
                .unwrap();
        }

        /// The names someone with the link sees, or why they see none.
        fn visit(&self, token: &str) -> std::result::Result<Vec<String>, &'static str> {
            self.db
                .run_blocking(|db| match open(db, token)? {
                    Ok(opened) if opened.top.kind != Kind::Folder => Ok(Ok(vec![opened.top.name])),
                    Ok(opened) => Ok(Ok(opened.children(db, &opened.top.id, None, 100)?.0.into_iter().map(|i| i.name).collect())),
                    Err(shut) => Ok(Err(shut.why)),
                })
                .unwrap()
        }

        /// Whether the link shows that item.
        fn shows(&self, token: &str, id: &str) -> bool {
            let found = self.db.run_blocking(|db| {
                let opened = open(db, token)?.ok().expect("a link that works");
                let (item, children) = (opened.item(db, id).is_ok(), opened.children(db, id, None, 9).is_ok());
                assert_eq!(item, children, "one of them says more than the other");
                assert!(item || opened.contents(db, id).is_err() && opened.everything(db, id, 9).is_err());
                Ok(item)
            });
            found.unwrap()
        }

        fn patch(&self, id: &str, patch: Patch) -> Item {
            self.ann(|db, a| update(db, a, id, &patch)).unwrap()
        }

        fn trash(&self, item: &Item) {
            self.patch(&item.id, Patch { trashed: Some(true), ..Patch::default() });
        }

        fn why_ended(&self) -> Vec<String> {
            let sql = "SELECT coalesce(more ->> 'reason', '') FROM audit WHERE action = 'end_public_link' ORDER BY id";
            self.db.run_blocking(|db| Ok(db.prepare(sql)?.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)).unwrap()
        }
    }

    const ON: Rules = Rules { on: true, password: false, days: None };

    fn on() -> World {
        let w = World::new();
        w.allow(ON);
        w
    }

    #[test]
    fn nothing_is_public_until_an_administrator_says_so() {
        let w = World::new();
        let file = w.file(&w.own, "a.txt");
        assert!(matches!(w.publish(&w.ann, &file.id), Err(Error::Forbidden(SWITCHED_OFF))));
        w.allow(ON);
        let (_, token) = w.publish(&w.ann, &file.id).unwrap();
        assert_eq!(w.visit(&token).unwrap(), ["a.txt"]);
        w.allow(Rules::default());
        assert_eq!(w.visit(&token), Err("switched_off"));
        // What a backup brings back may have been ended since.
        w.allow(ON);
        w.db.run_blocking(|db| Ok(db::restored(db)?)).unwrap();
        assert_eq!(w.visit(&token), Err("switched_off"));
    }

    #[test]
    fn only_who_may_share_makes_one() {
        let w = on();
        let folder = w.folder(&w.own, "Plans");
        let file = w.file(&folder.id, "a.txt");
        for role in [Role::Viewer, Role::Editor] {
            w.ann(|db, a| share(db, a, &folder.id, &Principal { kind: "user".into(), principal: "bob".into() }, Some(role))).unwrap();
            for id in [&folder.id, &file.id] {
                assert!(matches!(w.publish(&w.bob, id), Err(Error::Forbidden(_))), "{role:?}");
                assert!(!w.bob(|db, a| item(db, a, id)).unwrap().can_link);
            }
        }
        let (link, _) = w.publish(&w.ann, &file.id).unwrap();
        assert!(w.ann(|db, a| item(db, a, &file.id)).unwrap().linked);
        // Bob, who may change the file, doesn't even hear of it.
        assert!(!w.bob(|db, a| item(db, a, &file.id)).unwrap().linked);
        assert!(w.bob(|db, a| of_item(db, a, &file.id)).is_err() && w.bob(|db, a| end(db, a, &link.id)).is_err());
        // In a shared space, whoever can change it can share it, and end what others made.
        let team = w.file(&w.team, "team.txt");
        let (link, token) = w.publish(&w.bob, &team.id).unwrap();
        assert!(w.ann(|db, a| change(db, a, &link.id, Change { renew: true, ..Change::default() })).is_err());
        w.ann(|db, a| end(db, a, &link.id)).unwrap();
        assert_eq!(w.visit(&token), Err("unknown_link"));
        // A whole space can't be made public, and what isn't there neither.
        for id in [&w.own, &w.team, "none"] {
            assert!(w.publish(&w.ann, id).is_err());
        }
    }

    #[test]
    fn a_link_shows_what_is_in_it_now_and_nothing_else() {
        let w = on();
        let above = w.folder(&w.own, "Private");
        let folder = w.folder(&above.id, "Plans");
        let (inside, beside) = (w.folder(&folder.id, "Inside"), w.file(&above.id, "beside.txt"));
        let deep = w.file(&inside.id, "deep.txt");
        let (_, token) = w.publish(&w.ann, &folder.id).unwrap();
        w.ann(|db, a| create_link(db, a, &folder.id, "alias", "/Users/ann/secret", &Details::default())).unwrap();
        assert_eq!(w.visit(&token).unwrap(), ["Inside"], "links say something of their maker's computer");
        assert!(w.shows(&token, &folder.id) && w.shows(&token, &inside.id));
        for id in [&above.id, &w.own, &beside.id, &w.team, "", "none"] {
            assert!(!w.shows(&token, id), "{id}");
        }
        let way = w.db.run_blocking(|db| Ok(open(db, &token)?.ok().unwrap().item(db, &deep.id)?.1)).unwrap();
        assert_eq!(way.iter().map(|step| step.name.as_str()).collect::<Vec<_>>(), ["Plans", "Inside", "deep.txt"]);
        // In the trash, by itself or with the folder around it, it is gone.
        w.trash(&inside);
        assert_eq!(w.visit(&token).unwrap(), Vec::<String>::new());
        assert!(!w.shows(&token, &inside.id) && !w.shows(&token, &deep.id));
        // Moved away it is no longer shown, moved in it is.
        w.patch(&beside.id, Patch { parent: Some(folder.id.clone()), ..Patch::default() });
        assert_eq!(w.visit(&token).unwrap(), ["beside.txt"]);
        w.patch(&beside.id, Patch { parent: Some(above.id.clone()), ..Patch::default() });
        assert!(!w.shows(&token, &beside.id));
    }

    #[test]
    fn nothing_with_a_label_is_public() {
        let w = on();
        let folder = w.folder(&w.own, "Plans");
        let (inside, open_file) = (w.folder(&folder.id, "Inside"), w.file(&folder.id, "open.txt"));
        let deep = w.file(&inside.id, "deep.txt");
        let (link, token) = w.publish(&w.ann, &folder.id).unwrap();
        let (_, direct) = w.publish(&w.ann, &deep.id).unwrap();
        let label = |item: &Item, label| w.ann(|db, a| labels::set(db, a, &item.id, label)).unwrap();
        label(&inside, Some("CUI"));
        assert_eq!(w.visit(&token).unwrap(), ["open.txt"]);
        assert!(!w.shows(&token, &inside.id));
        w.db.run_blocking(|db| {
            let opened = open(db, &token)?.ok().unwrap();
            assert!(opened.contents(db, &deep.id).is_err() && opened.contents(db, &open_file.id).is_ok());
            let all = opened.everything(db, &folder.id, 9)?.unwrap();
            assert_eq!(all.iter().map(|entry| entry.path.as_str()).collect::<Vec<_>>(), ["open.txt"]);
            Ok(())
        })
        .unwrap();
        assert_eq!(w.visit(&direct), Err("labelled"));
        // No new one, nor another address for the old one. It can be ended.
        let now = label(&folder, Some("CUI"));
        assert!(!now.can_link && !now.linked);
        assert_eq!(w.visit(&token), Err("labelled"));
        assert!(matches!(w.publish(&w.ann, &folder.id), Err(Error::Forbidden(LABELLED))));
        assert!(w.ann(|db, a| change(db, a, &link.id, Change { renew: true, ..Change::default() })).is_err());
        assert_eq!(w.ann(|db, a| of_item(db, a, &folder.id)).unwrap()[0].state, State::Labelled);
        label(&folder, None);
        assert_eq!(w.visit(&token).unwrap(), ["Inside", "open.txt"], "without it, all works again");
        label(&folder, Some("CUI"));
        w.ann(|db, a| end(db, a, &link.id)).unwrap();
    }

    #[test]
    fn a_file_shows_only_its_present_contents() {
        let w = on();
        let file = w.file(&w.own, "a.txt");
        let (_, token) = w.publish(&w.ann, &file.id).unwrap();
        let size = |token: &str| w.db.run_blocking(|db| Ok(open(db, token)?.ok().unwrap().contents(db, &file.id)?.2)).unwrap();
        assert_eq!(size(&token), 10);
        w.put(&w.ann, 20, Commit { item: Some(file.id.clone()), ..Commit::default() }).unwrap();
        assert_eq!(size(&token), 20);
    }

    #[test]
    fn a_link_rests_while_its_maker_may_not_share() {
        let w = on();
        let file = w.file(&w.team, "team.txt");
        let (link, token) = w.publish(&w.bob, &file.id).unwrap();
        let role = |role: &str| w.db.run_blocking(|db| Ok(db.execute("UPDATE grants SET role = ?1", [role])?)).unwrap();
        role("viewer");
        assert_eq!(w.visit(&token), Err("maker_may_not_share"));
        assert_eq!(w.db.run_blocking(|db| all(db)).unwrap()[0].state, State::Resting);
        role("editor");
        assert!(w.visit(&token).is_ok());
        // Out of the group, as Pocket ID said last.
        w.db.run_blocking(|db| Ok(db.execute("UPDATE users SET groups = '[]' WHERE id = 'bob'", ())?)).unwrap();
        assert_eq!(w.visit(&token), Err("maker_may_not_share"));
        w.db.run_blocking(|db| Ok(db.execute("UPDATE users SET groups = '[\"team\"]', seen_at = ?1", [now() - crate::auth::SPOKEN_FOR])?)).unwrap();
        assert_eq!(w.visit(&token), Err("maker_may_not_share"), "nobody has spoken for them in long");
        w.allow(ON);
        assert!(w.visit(&token).is_ok());
        // Ann takes it where Bob can't follow.
        w.patch(&file.id, Patch { parent: Some(w.own.clone()), ..Patch::default() });
        assert_eq!(w.visit(&token), Err("maker_may_not_share"));
        // It is still Bob's to end.
        w.bob(|db, a| end(db, a, &link.id)).unwrap();
        assert_eq!(w.why_ended(), [""]);
    }

    #[test]
    fn links_go_with_their_item_and_their_maker() {
        let w = on();
        let folder = w.folder(&w.own, "Plans");
        let file = w.file(&folder.id, "a.txt");
        let (_, token) = w.publish(&w.ann, &file.id).unwrap();
        w.trash(&folder);
        assert_eq!(w.visit(&token), Err("in_trash"));
        w.patch(&folder.id, Patch { trashed: Some(false), ..Patch::default() });
        assert!(w.visit(&token).is_ok(), "put back, it works again");
        w.trash(&folder);
        w.db.run_blocking(|db| empty_old_trash(db, now() + 1)).unwrap();
        assert_eq!(w.visit(&token), Err("unknown_link"));
        let other = w.file(&w.team, "b.txt");
        let (_, token) = w.publish(&w.bob, &other.id).unwrap();
        w.db.run_blocking(|db| end_of(db, &By::server(), "bob", "not_in_group")).unwrap();
        assert_eq!(w.visit(&token), Err("unknown_link"));
        assert_eq!(w.why_ended(), ["item_deleted", "not_in_group"]);
    }

    #[test]
    fn an_end_and_the_rules_hold() {
        let w = on();
        let file = w.file(&w.own, "a.txt");
        let (link, token) = w.publish(&w.ann, &file.id).unwrap();
        let until = |at| w.ann(|db, a| change(db, a, &link.id, Change { expires: Some(at), ..Change::default() }));
        assert!(until(Some(now() - 1)).is_err());
        until(Some(now() + 60_000)).unwrap();
        assert!(w.visit(&token).is_ok());
        w.db.run_blocking(|db| Ok(db.execute("UPDATE links SET expires_at = ?1", [now()])?)).unwrap();
        assert_eq!(w.visit(&token), Err("expired"));
        until(None).unwrap();
        assert!(w.visit(&token).is_ok(), "with another end it works again");
        w.allow(Rules { days: Some(7), ..ON });
        assert!(w.visit(&token).is_ok(), "rules are for what comes");
        assert!(until(None).is_err() && until(Some(now() + 9 * DAY)).is_err());
        until(Some(now() + 7 * DAY)).unwrap();
        w.allow(Rules { password: true, ..ON });
        assert!(w.publish(&w.ann, &file.id).is_err());
        // Long after its end, it is forgotten.
        w.db.run_blocking(|db| Ok(db.execute("UPDATE links SET expires_at = 5", ())?)).unwrap();
        w.db.run_blocking(|db| forget_old(db, 6)).unwrap();
        assert_eq!(w.why_ended(), ["expired"]);
    }

    #[test]
    fn a_ticket_is_for_one_link_and_one_password() {
        assert!(Password::new("short").is_err() && Password::new(&"x".repeat(201)).is_err());
        let key = Key::generate();
        let password = Password { rounds: 1000, ..Password { salt: random(), hash: [0; 32], rounds: 0 } };
        let password = Password { hash: stretch("smörgås1".as_bytes(), &password.salt, 1000), ..password };
        assert!(password.is("smörgås1") && password.is("smo\u{308}rga\u{30a}s1"), "however it is typed");
        assert!(!password.is("smörgås2") && !password.is("") && !password.is("smorgas1"));
        let ticket = password.ticket("a", &key);
        assert!(password.admits("a", &key, &ticket));
        assert!(!password.admits("b", &key, &ticket) && !password.admits("a", &Key::generate(), &ticket));
        assert!(!password.admits("a", &key, b"") && !password.admits("a", &key, &ticket[1..]));
        let other = Password { salt: random(), ..password.clone() };
        assert!(!other.admits("a", &key, &ticket), "after a new password, the old tickets are void");
        let old = key.seal(&password.context("a"), &(now() - 1).to_be_bytes());
        assert!(!password.admits("a", &key, &old));
    }

    #[test]
    fn a_folder_goes_whole_unless_it_is_too_large() {
        let w = on();
        let folder = w.folder(&w.own, "Plans");
        let inside = w.folder(&folder.id, "Inside");
        w.file(&inside.id, "a.txt");
        let gone = w.file(&folder.id, "gone.txt");
        w.trash(&gone);
        let (_, token) = w.publish(&w.ann, &folder.id).unwrap();
        let all = |most| w.db.run_blocking(|db| open(db, &token)?.ok().unwrap().everything(db, &folder.id, most)).unwrap();
        assert_eq!(all(2).unwrap().iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["Inside", "Inside/a.txt"]);
        assert!(all(1).is_none());
        w.put(&w.ann, 5, at(&folder.id, "b.txt")).unwrap();
        assert!(all(2).is_none());
    }
}
