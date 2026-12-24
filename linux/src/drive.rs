//! What the drive in the tray tells, of one account or of all.

use crate::account::Status;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::watch;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Drive {
    /// Not in touch with the server, or not yet.
    #[default]
    Offline,
    /// Nothing is left to do, as far as anyone knows.
    Synced,
    /// It takes someone to look at it.
    Problem,
    /// There is something to do. Only what really moves has a direction.
    Syncing { up: bool, down: bool },
}

pub const BUSY: Drive = Drive::Syncing { up: false, down: false };

impl Drive {
    /// Several as one. What someone has to do comes first, then what is going
    /// on. Only if all are synced is everything synced. None without any.
    pub fn of(all: impl IntoIterator<Item = Self>) -> Option<Self> {
        all.into_iter().reduce(|a, b| match (a, b) {
            (Self::Problem, _) | (_, Self::Problem) => Self::Problem,
            (Self::Syncing { up, down }, Self::Syncing { up: u, down: d }) => Self::Syncing { up: up || u, down: down || d },
            (busy @ Self::Syncing { .. }, _) | (_, busy @ Self::Syncing { .. }) => busy,
            (Self::Offline, _) | (_, Self::Offline) => Self::Offline,
            _ => Self::Synced,
        })
    }
}

/// One account, as the tray shows it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Shown {
    folder: PathBuf,
    drive: Drive,
    words: String,
    /// How many contents are on their way right now.
    up: usize,
    down: usize,
}

impl Shown {
    pub fn drive(&self) -> Drive {
        match self.drive {
            Drive::Problem => Drive::Problem,
            _ if self.up + self.down > 0 => Drive::Syncing { up: self.up > 0, down: self.down > 0 },
            drive => drive,
        }
    }

    pub fn words(&self) -> &str {
        match (self.drive, self.drive()) {
            // Too little to be counted.
            (Drive::Synced | Drive::Offline, Drive::Syncing { up: true, down: false }) => "Uploading",
            (Drive::Synced | Drive::Offline, Drive::Syncing { up: false, down: true }) => "Downloading",
            (Drive::Synced | Drive::Offline, Drive::Syncing { .. }) => "Syncing",
            _ => &self.words,
        }
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }
}

/// Where the accounts put what the tray shows. It works the same if nobody
/// looks at it.
#[derive(Clone)]
pub struct Board(Arc<watch::Sender<BTreeMap<PathBuf, Shown>>>);

impl Default for Board {
    fn default() -> Self {
        Self(Arc::new(watch::Sender::new(BTreeMap::new())))
    }
}

impl Board {
    pub fn look(&self) -> watch::Receiver<BTreeMap<PathBuf, Shown>> {
        self.0.subscribe()
    }

    pub fn place(&self, account: &Path, folder: &Path) -> Place {
        Place { board: self.clone(), account: account.to_owned(), folder: folder.to_owned() }
    }

    /// Forgets the accounts that are gone.
    pub fn keep(&self, is_there: impl Fn(&Path) -> bool) {
        self.0.send_if_modified(|all| {
            let before = all.len();
            all.retain(|account, _| is_there(account));
            all.len() != before
        });
    }
}

/// The place of one account on the board.
#[derive(Clone)]
pub struct Place {
    board: Board,
    account: PathBuf,
    folder: PathBuf,
}

impl Default for Place {
    fn default() -> Self {
        Board::default().place(Path::new(""), Path::new(""))
    }
}

impl Place {
    /// Wakes whoever looks only if there is something else to see.
    fn change(&self, change: impl FnOnce(&mut Shown)) {
        self.board.0.send_if_modified(|all| {
            let shown = all.entry(self.account.clone()).or_insert_with(|| Shown { folder: self.folder.clone(), ..Shown::default() });
            let before = (shown.drive(), shown.words().to_owned());
            change(shown);
            before.0 != shown.drive() || before.1 != shown.words()
        });
    }

    pub fn show(&self, status: &Status) {
        self.change(|shown| (shown.drive, shown.words) = (status.drive, status.words()));
    }

    pub fn leave(&self) {
        self.board.keep(|account| account != self.account);
    }

    /// For as long as the answer is kept, contents are on their way there.
    #[must_use]
    pub fn sending(&self) -> Moving {
        self.moving(|shown| &mut shown.up)
    }

    /// The same, on their way here.
    #[must_use]
    pub fn fetching(&self) -> Moving {
        self.moving(|shown| &mut shown.down)
    }

    fn moving(&self, which: fn(&mut Shown) -> &mut usize) -> Moving {
        self.change(|shown| *which(shown) += 1);
        Moving(self.clone(), which)
    }
}

pub struct Moving(Place, fn(&mut Shown) -> &mut usize);

impl Drop for Moving {
    fn drop(&mut self) {
        self.0.change(|shown| {
            let count = (self.1)(shown);
            *count = count.saturating_sub(1);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_all_synced_is_synced() {
        let (up, down) = (Drive::Syncing { up: true, down: false }, Drive::Syncing { up: false, down: true });
        assert_eq!(Drive::of([]), None);
        assert_eq!(Drive::of([Drive::Synced, Drive::Synced]), Some(Drive::Synced));
        assert_eq!(Drive::of([Drive::Synced, Drive::Offline]), Some(Drive::Offline));
        assert_eq!(Drive::of([up, Drive::Offline, down]), Some(Drive::Syncing { up: true, down: true }));
        assert_eq!(Drive::of([up, Drive::Problem, Drive::Synced]), Some(Drive::Problem));
    }

    #[test]
    fn a_direction_is_shown_while_something_moves() {
        let board = Board::default();
        let place = board.place(Path::new("a"), Path::new("/home/ann/Filer"));
        let mut eyes = board.look();
        let mut now = || {
            let all = eyes.borrow_and_update();
            (all[Path::new("a")].drive(), all[Path::new("a")].words().to_owned())
        };
        place.show(&Status { state: "Up to date".into(), drive: Drive::Synced, ..Status::default() });
        assert_eq!(now(), (Drive::Synced, "Up to date".into()));
        let (first, second) = (place.sending(), place.sending());
        assert_eq!(now(), (Drive::Syncing { up: true, down: false }, "Uploading".into()));
        drop(first);
        let third = place.fetching();
        assert_eq!(now(), (Drive::Syncing { up: true, down: true }, "Syncing".into()));
        drop((second, third));
        assert_eq!(now().0, Drive::Synced);

        // What needs someone isn't covered up by what goes on.
        place.show(&Status { state: "Something needs you".into(), drive: Drive::Problem, ..Status::default() });
        let _fourth = place.fetching();
        assert_eq!(now(), (Drive::Problem, "Something needs you".into()));
        board.keep(|_| false);
        assert!(board.look().borrow().is_empty());
    }
}
