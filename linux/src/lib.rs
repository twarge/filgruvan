//! Keeps a folder on a Linux computer in sync with a Filgruvan server.
//!
//! Three records are compared: what the server has, what is on the disk, and
//! what was the same on both sides last. See docs/linux-client.md.

pub mod account;
pub mod crypto;
pub mod disk;
pub mod drive;
pub mod error;
pub mod icon;
pub mod item;
pub mod leave;
pub mod names;
pub mod package;
pub mod records;
pub mod run;
pub mod seen;
pub mod server;
pub mod sign_in;
pub mod sync;
pub mod transfer;
#[cfg(target_os = "linux")]
pub mod tray;
pub mod watch;
