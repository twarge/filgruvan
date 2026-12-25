//! Whom this computer syncs with, and where that is kept.

use crate::{
    drive::Drive,
    error::{Error, Result},
    server::Server,
    sync::Problem,
};
use rustix::fs::{FlockOperation, flock};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use url::Url;

pub fn home() -> Result<PathBuf> {
    std::env::home_dir().filter(|home| home.is_absolute()).ok_or_else(|| Error::Stop("It isn’t known where your home folder is.".into()))
}

fn base(variable: &str, otherwise: &str) -> Result<PathBuf> {
    let set = std::env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute());
    Ok(set.unwrap_or(home()?.join(otherwise)))
}

/// Where everything about the accounts is kept, for nobody else to read.
pub fn state() -> Result<PathBuf> {
    let state = base("XDG_STATE_HOME", ".local/state")?.join("filer");
    fs::DirBuilder::new().recursive(true).mode(0o700).create(&state)?;
    Ok(state)
}

/// Where a running program can be reached. Gone when the person signs out.
pub fn socket(name: &str) -> Result<PathBuf> {
    let set = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|path| path.is_absolute());
    Ok(set.map_or_else(state, Ok)?.join(name))
}

pub fn applications() -> Result<PathBuf> {
    Ok(base("XDG_DATA_HOME", ".local/share")?.join("applications"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub address: Url,
    /// Whose it is.
    pub person: String,
    pub folder: PathBuf,
    /// What the folder is known by.
    pub folder_id: String,
    /// Why it ended, if the server ended it. What was here is gone then.
    pub ended: Option<String>,
    #[serde(skip)]
    pub kept: PathBuf,
}

/// What is going on, for `filer status`.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub state: String,
    /// Files still to be sent, fetched or compared.
    pub left: usize,
    pub held: usize,
    pub problems: Vec<Problem>,
    /// What went to Recovered lately. Nobody has to do anything about it.
    #[serde(default)]
    pub recovered: Vec<Problem>,
    /// When both sides were the same last, in seconds since 1970.
    pub synced: Option<i64>,
    pub is_unwatched: bool,
    /// The same for the tray.
    #[serde(skip)]
    pub drive: Drive,
}

impl Status {
    pub fn words(&self) -> String {
        match self.left {
            0 => self.state.clone(),
            left => format!("{}: {left} left", self.state),
        }
    }
}

/// As long as it is kept, nobody else works on this account.
pub struct Lock(#[allow(dead_code)] File);

/// Replaces a file in one step, with one that only its owner can read.
fn save(path: &Path, text: &str) -> Result<()> {
    let new = path.with_extension("new");
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(fs::rename(new, path)?)
}

impl Account {
    /// The folder of an account is named after its server.
    pub fn place(address: &Url) -> Result<PathBuf> {
        let port = address.port().map(|port| format!("_{port}")).unwrap_or_default();
        let host = address.host_str().unwrap_or_default().trim_matches(['[', ']']).replace(':', "-");
        Ok(state()?.join(format!("{host}{port}")))
    }

    pub fn all() -> Result<Vec<Self>> {
        let mut all = vec![];
        for entry in fs::read_dir(state()?)? {
            let kept = entry?.path();
            let Ok(text) = fs::read_to_string(kept.join("account.json")) else { continue };
            match serde_json::from_str::<Self>(&text) {
                Ok(account) => all.push(Self { kept, ..account }),
                Err(e) => return Err(Error::Stop(format!("{} is damaged: {e}", kept.join("account.json").display()))),
            }
        }
        all.sort_by(|a, b| a.kept.cmp(&b.kept));
        Ok(all)
    }

    pub fn save(&self) -> Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.kept)?;
        save(&self.kept.join("account.json"), &serde_json::to_string_pretty(self).expect("an account can be written as JSON"))
    }

    pub fn save_token(&self, token: &str) -> Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.kept)?;
        save(&self.kept.join("token"), token)
    }

    pub fn server(&self) -> Result<Server> {
        let token = fs::read_to_string(self.kept.join("token")).map_err(|_| Error::Stop("It isn’t signed in any more.".into()))?;
        Server::new(self.address.clone(), Some(token.trim().to_owned()))
    }

    pub fn records(&self) -> PathBuf {
        self.kept.join("records.db")
    }

    pub fn lock(&self) -> Result<Option<Lock>> {
        let file = fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(self.kept.join("lock"))?;
        Ok(flock(&file, FlockOperation::NonBlockingLockExclusive).is_ok().then_some(Lock(file)))
    }

    pub fn status(&self) -> Status {
        let text = fs::read_to_string(self.kept.join("status.json")).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    pub fn show(&self, status: &Status) {
        let text = serde_json::to_string(status).expect("a status can be written as JSON");
        if let Err(e) = save(&self.kept.join("status.json"), &text) {
            tracing::debug!("the status can’t be written: {e}");
        }
    }

    /// Forgets the session and all that was noted.
    pub fn clear(&self) -> Result<()> {
        for name in ["token", "records.db", "records.db-wal", "records.db-shm", "status.json"] {
            if let Err(e) = fs::remove_file(self.kept.join(name))
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(e.into());
            }
        }
        Ok(())
    }

    pub fn remove(&self) -> Result<()> {
        self.clear()?;
        Ok(fs::remove_dir_all(&self.kept)?)
    }
}

/// Where the files of a new account go: `~/Filer`, or for a second one
/// `~/Filer - Example`, with the name that the server has for its drive.
pub fn free_folder(address: &Url, name: Option<&str>, others: &[Account]) -> Result<PathBuf> {
    let home = home()?;
    let is_free = |path: &Path| !others.iter().any(|other| other.folder == path && other.ended.is_none());
    let first = home.join("Filer");
    if is_free(&first) {
        return Ok(first);
    }
    let host = address.host_str().unwrap_or_default();
    let usual = title(host);
    let name = name.filter(|name| !name.is_empty() && !name.contains(['/', '\0'])).unwrap_or(&usual);
    let named = home.join(format!("Filer - {name}"));
    Ok(if is_free(&named) { named } else { home.join(format!("Filer - {host}")) })
}

/// `files.example.com` is “Example”.
fn title(host: &str) -> String {
    let parts: Vec<_> = host.split('.').collect();
    let is_number = parts.iter().all(|part| part.parse::<u8>().is_ok());
    let name = if parts.len() < 2 || is_number { host } else { parts[parts.len() - 2] };
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_account_gets_its_own_folder() {
        let address = |host: &str| Url::parse(&format!("https://{host}")).unwrap();
        let first = free_folder(&address("files.example.com"), Some("Work"), &[]).unwrap();
        assert!(first.ends_with("Filer"));
        let account = |folder: PathBuf| Account {
            address: address("files.example.com"),
            person: "Ann".into(),
            folder,
            folder_id: String::new(),
            ended: None,
            kept: PathBuf::new(),
        };
        let second = free_folder(&address("files.example.org"), None, &[account(first.clone())]).unwrap();
        assert!(second.ends_with("Filer - Example"));
        for (name, folder) in [("Work", "Filer - Work"), ("../x", "Filer - Example"), ("", "Filer - Example")] {
            assert!(free_folder(&address("files.example.org"), Some(name), &[account(first.clone())]).unwrap().ends_with(folder));
        }
        assert!(free_folder(&address("files.example.net"), Some("Example"), &[account(first), account(second)]).unwrap().ends_with("Filer - files.example.net"));
        assert_eq!((title("localhost"), title("10.0.0.1")), ("Localhost".into(), "10.0.0.1".into()));
    }
}
