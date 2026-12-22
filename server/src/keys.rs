//! The master keys, which open every file in the store.
//!
//! They live in one small file on the server, never on the NAS: whoever holds
//! the NAS holds only ciphertext. Losing this file loses every file, so
//! `filgruvan init` insists that it be copied somewhere safe.

use crate::crypto::{Key, WRAPPED, hex, new_id, unhex};
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

#[derive(Serialize, Deserialize)]
struct Stored {
    /// Newest last. The last one wraps new files.
    keys: Vec<StoredKey>,
}
#[derive(Serialize, Deserialize)]
struct StoredKey {
    id: String,
    created: jiff::Timestamp,
    key: String,
}

pub struct MasterKeys {
    keys: Vec<([u8; 16], jiff::Timestamp, Key)>,
}

impl MasterKeys {
    pub fn generate() -> Self {
        let mut keys = Self { keys: vec![] };
        keys.rotate();
        keys
    }

    /// Adds a key that wraps everything from now on.
    pub fn rotate(&mut self) {
        self.keys.push((unhex(&new_id()).unwrap(), jiff::Timestamp::now(), Key::generate()));
    }

    /// Forgets all but the newest key, once nothing is wrapped by the others.
    pub fn retire_old(&mut self) {
        self.keys.drain(..self.keys.len() - 1);
    }

    pub fn current(&self) -> (&[u8; 16], &Key) {
        let (id, _, key) = self.keys.last().unwrap();
        (id, key)
    }

    pub fn created(&self) -> jiff::Timestamp {
        self.keys.last().unwrap().1
    }

    pub fn wrap(&self, key: &Key) -> ([u8; 16], [u8; WRAPPED]) {
        let (id, master) = self.current();
        (*id, master.wrap(key))
    }

    pub fn unwrap_key(&self, id: &[u8; 16], wrapped: &[u8; WRAPPED]) -> Option<Key> {
        self.keys.iter().find(|(i, ..)| i == id).and_then(|(.., master)| master.unwrap_key(wrapped).ok())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("the master key file {}: {e}", path.display());
        let meta = fs::metadata(path).map_err(|e| at(&e))?;
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(at(&"other users can read it. Run “chmod 600” on it"));
        }
        let text = zeroize::Zeroizing::new(fs::read_to_string(path).map_err(|e| at(&e))?);
        let stored: Stored = toml::from_str(&text).map_err(|_| at(&"it is not a key file"))?;
        let keys = stored
            .keys
            .into_iter()
            .map(|k| Some((unhex(&k.id)?, k.created, Key::from_bytes(unhex(&k.key)?))))
            .collect::<Option<Vec<_>>>()
            .filter(|keys| !keys.is_empty())
            .ok_or_else(|| at(&"it holds no usable key"))?;
        Ok(Self { keys })
    }

    /// Writes the file so that a crash leaves the old one or the new one.
    pub fn save(&self, path: &Path, replace: bool) -> Result<(), String> {
        let at = |e: std::io::Error| format!("the master key file {}: {e}", path.display());
        if !replace && path.exists() {
            return Err(at(std::io::ErrorKind::AlreadyExists.into()));
        }
        let stored = Stored {
            keys: (self.keys.iter())
                .map(|(id, created, key)| StoredKey { id: hex(id), created: *created, key: hex(key.as_bytes()) })
                .collect(),
        };
        let text = zeroize::Zeroizing::new(format!(
            "# Filgruvan's master keys. Without this file nothing in the store can be\n\
             # opened, by anyone. Keep a copy offline, and never on the NAS.\n\n{}",
            toml::to_string(&stored).unwrap()
        ));
        use std::os::unix::fs::OpenOptionsExt;
        let temporary = path.with_extension("new");
        _ = fs::remove_file(&temporary);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary).map_err(at)?;
        file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).map_err(at)?;
        fs::rename(&temporary, path).map_err(at)?;
        fs::File::open(path.parent().unwrap_or(Path::new("."))).and_then(|d| d.sync_all()).map_err(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn keys_survive_saving_rotating_and_retiring() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("master.key");
        let mut keys = MasterKeys::generate();
        let inner = Key::generate();
        let (old, wrapped) = keys.wrap(&inner);
        keys.rotate();
        keys.save(&path, false).unwrap();
        assert!(keys.save(&path, false).is_err(), "never overwrites a key by accident");

        let mut keys = MasterKeys::load(&path).unwrap();
        assert_ne!(keys.current().0, &old);
        assert_eq!(keys.unwrap_key(&old, &wrapped), Some(inner));
        keys.retire_old();
        assert_eq!(keys.unwrap_key(&old, &wrapped), None);

        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(MasterKeys::load(&path).err().unwrap().contains("chmod 600"));
    }
}
