//! What can go wrong, by what is to be done about it.

use crate::item::Item;
use serde::Deserialize;
use std::fmt;

/// The server's explanation of why something wasn't done.
#[derive(Debug, Clone, Deserialize)]
pub struct Refusal {
    #[serde(skip)]
    pub status: u16,
    pub code: String,
    pub message: String,
    /// The one in the way, if a name is taken.
    pub item: Option<Box<Item>>,
}

#[derive(Debug)]
pub enum Error {
    Refused(Refusal),
    /// The server can't be reached, or not now.
    Offline(String),
    /// Something isn't as it was when this was decided. The next round sees.
    Moved,
    /// A program is at it. It is tried again in a while.
    Busy,
    /// This one file or folder can't be synced, and why.
    Unfit(String),
    /// Nothing can be synced, and why.
    Stop(String),
    /// The disk said no.
    Disk(std::io::Error),
}

/// The server was restored from a backup, and knows nobody's session any more.
/// Nobody ended it: all files stay, and wait.
pub const SIGN_IN_AGAIN: &str = "sign_in_again";

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn is(&self, code: &str) -> bool {
        matches!(self, Self::Refused(r) if r.code == code)
    }

    /// Whether it concerns everything, and not only what it happened to.
    pub fn is_general(&self) -> bool {
        matches!(self, Self::Offline(_) | Self::Stop(_)) || self.is("signed_out") || self.is(SIGN_IN_AGAIN)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(r) => f.write_str(&r.message),
            Self::Offline(why) => write!(f, "The server can’t be reached: {why}"),
            Self::Moved => f.write_str("It has just changed."),
            Self::Busy => f.write_str("A program is still using it."),
            Self::Unfit(why) | Self::Stop(why) => f.write_str(why),
            Self::Disk(e) => write!(f, "The disk says: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::Moved,
            _ => Self::Disk(e),
        }
    }
}

impl From<rustix::io::Errno> for Error {
    fn from(e: rustix::io::Errno) -> Self {
        std::io::Error::from(e).into()
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Stop(format!("The records on this computer can’t be used: {e}"))
    }
}
