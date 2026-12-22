//! The metadata: who, where, called what. SQLite on the server's own disk,
//! never on the NAS, whose file locking SQLite cannot rely on. An encrypted
//! copy goes to the NAS every hour.

use crate::{
    crypto::{Key, WRAPPED, new_id, unhex},
    error::{Error, Result},
    keys::MasterKeys,
};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

const SCHEMA: &str = "
CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    subject TEXT NOT NULL UNIQUE,      -- the identity provider's `sub`
    name TEXT NOT NULL,
    email TEXT NOT NULL,
    groups TEXT NOT NULL,              -- JSON array of names
    is_admin INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    seen_at INTEGER NOT NULL
);

CREATE TABLE spaces (
    id TEXT PRIMARY KEY,               -- also the id of its root node
    owner TEXT REFERENCES users(id),   -- null for a shared space
    quota INTEGER,
    created_at INTEGER NOT NULL
);
CREATE UNIQUE INDEX one_personal_space ON spaces(owner) WHERE owner IS NOT NULL;

CREATE TABLE members (
    space TEXT NOT NULL REFERENCES spaces(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('user', 'group')),
    principal TEXT NOT NULL,           -- a user's id or a group's name
    role TEXT NOT NULL CHECK (role IN ('viewer', 'editor')),
    PRIMARY KEY (space, kind, principal)
) WITHOUT ROWID;

CREATE TABLE nodes (
    id TEXT PRIMARY KEY,
    space TEXT NOT NULL REFERENCES spaces(id),
    parent TEXT REFERENCES nodes(id),  -- null for a space's root
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,            -- what makes two names the same
    is_folder INTEGER NOT NULL,
    executable INTEGER NOT NULL DEFAULT 0,
    version TEXT,                      -- the current one, of a file
    content_rev INTEGER NOT NULL DEFAULT 1,
    meta_rev INTEGER NOT NULL DEFAULT 1,
    seq INTEGER NOT NULL,              -- when it last changed
    created_at INTEGER NOT NULL,
    modified_at INTEGER NOT NULL,
    trashed_at INTEGER,
    trashed_by TEXT,
    attributes TEXT                    -- Finder tags and the like; only Macs read it
);
CREATE UNIQUE INDEX one_name_per_folder ON nodes(parent, name_key) WHERE trashed_at IS NULL;
CREATE INDEX nodes_by_parent ON nodes(parent);
CREATE INDEX nodes_by_change ON nodes(space, seq);
CREATE INDEX nodes_in_trash ON nodes(trashed_at) WHERE trashed_at IS NOT NULL;

CREATE TABLE versions (
    id TEXT PRIMARY KEY,
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    object TEXT NOT NULL REFERENCES objects(id),
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL
);
CREATE INDEX versions_by_node ON versions(node);
CREATE INDEX versions_by_object ON versions(object);

CREATE TABLE objects (
    id TEXT PRIMARY KEY,               -- its file's name on the NAS
    size INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    dropped_at INTEGER                 -- since when nothing refers to it
);

CREATE TABLE tombstones (
    seq INTEGER NOT NULL,
    space TEXT NOT NULL,
    node TEXT NOT NULL
);
CREATE INDEX tombstones_by_change ON tombstones(space, seq);

-- What a cursor's holder could see, by the cursor's stamp.
CREATE TABLE views (
    stamp TEXT PRIMARY KEY,
    spaces TEXT NOT NULL               -- JSON: id -> [role, shared]
) WITHOUT ROWID;

CREATE TABLE uploads (
    id TEXT PRIMARY KEY,               -- also the object's
    user TEXT NOT NULL REFERENCES users(id),
    size INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE upload_parts (
    upload TEXT NOT NULL REFERENCES uploads(id) ON DELETE CASCADE,
    part INTEGER NOT NULL,
    PRIMARY KEY (upload, part)
) WITHOUT ROWID;

CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    token BLOB NOT NULL UNIQUE,        -- SHA-256 of what the client holds
    user TEXT NOT NULL REFERENCES users(id),
    kind TEXT NOT NULL CHECK (kind IN ('web', 'device')),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    used_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    provider_session TEXT,             -- the identity provider's `sid`
    refresh_token BLOB,                -- sealed
    checked_at INTEGER NOT NULL        -- when the provider last vouched for it
);

CREATE TABLE audit (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    user TEXT,
    action TEXT NOT NULL,
    detail TEXT NOT NULL,
    address TEXT NOT NULL
);
CREATE INDEX audit_by_time ON audit(at);
";

/// What version 2 added: the past of each folder. Kept by triggers, so that
/// nothing that moves, renames or deletes can forget to.
const HISTORY: &str = "
CREATE TABLE places (
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    parent TEXT NOT NULL,              -- perhaps deleted since
    name TEXT NOT NULL,
    since INTEGER NOT NULL,
    until INTEGER                      -- null while it still is there
);
CREATE INDEX places_by_parent ON places(parent);
CREATE INDEX places_by_node ON places(node);
ALTER TABLE versions ADD COLUMN replaced_at INTEGER;  -- null for the current one

-- What an older database still knows. When a folder was made on the server it
-- doesn't: nodes.created_at is what the Mac said.
INSERT INTO places SELECT n.id, n.parent, n.name,
    coalesce((SELECT min(v.created_at) FROM versions v WHERE v.node = n.id), s.created_at), n.trashed_at
    FROM nodes n JOIN spaces s ON s.id = n.space WHERE n.parent IS NOT NULL;
UPDATE versions SET replaced_at =
    (SELECT min(v.created_at) FROM versions v WHERE v.node = versions.node AND v.rowid > versions.rowid);

CREATE TRIGGER placed AFTER INSERT ON nodes WHEN new.parent IS NOT NULL AND new.trashed_at IS NULL BEGIN
    INSERT INTO places VALUES (new.id, new.parent, new.name, round(unixepoch('subsec') * 1000), NULL);
END;
CREATE TRIGGER placed_elsewhere AFTER UPDATE OF parent, name, trashed_at ON nodes
WHEN new.parent IS NOT NULL AND (new.parent != old.parent OR new.name != old.name
    OR (new.trashed_at IS NULL) != (old.trashed_at IS NULL))
BEGIN
    UPDATE places SET until = round(unixepoch('subsec') * 1000) WHERE node = new.id AND until IS NULL;
    INSERT INTO places SELECT new.id, new.parent, new.name, round(unixepoch('subsec') * 1000), NULL
        WHERE new.trashed_at IS NULL;
END;
CREATE TRIGGER replaced AFTER UPDATE OF version ON nodes WHEN new.version IS NOT old.version BEGIN
    UPDATE versions SET replaced_at = (SELECT created_at FROM versions WHERE id = new.version) WHERE id = old.version;
END;
";

const VERSION: i64 = 2;

#[derive(Clone)]
pub struct Db {
    connection: Arc<Mutex<Connection>>,
    changed: tokio::sync::watch::Sender<i64>,
}

pub fn now() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

impl Db {
    /// Opens the database, making an empty one for `store` if there is none.
    pub fn open(path: &Path, store: Option<&str>) -> std::result::Result<Self, String> {
        if store.is_none() && !path.exists() {
            return Err(format!("there is no database at {}. Run “filgruvan init” first", path.display()));
        }
        let open = || {
            let mut connection = Connection::open(path)?;
            connection.busy_timeout(Duration::from_secs(10))?;
            connection.execute_batch(
                "PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON;
                 PRAGMA secure_delete = ON;",
            )?;
            if let Some(store) = store {
                let tx = connection.transaction()?;
                tx.execute_batch(SCHEMA)?;
                tx.execute_batch(HISTORY)?;
                tx.pragma_update(None, "user_version", VERSION)?;
                for (key, value) in [("store", store), ("epoch", &new_id())] {
                    tx.execute("INSERT INTO meta VALUES (?1, ?2)", (key, value))?;
                }
                tx.execute("INSERT INTO meta VALUES ('seq', 0)", ())?;
                tx.commit()?;
            }
            let mut version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if version == 1 {
                let tx = connection.transaction()?;
                tx.execute_batch(HISTORY)?;
                tx.pragma_update(None, "user_version", 2)?;
                tx.commit()?;
                version = 2;
            }
            let seq = if version == VERSION { seq(&connection)? } else { -1 };
            Ok::<_, rusqlite::Error>((connection, seq))
        };
        let (connection, seq) = open().map_err(|e| format!("the database {}: {e}", path.display()))?;
        if seq < 0 {
            return Err(format!("the database {} is from another version of filgruvan", path.display()));
        }
        Ok(Self { connection: Arc::new(Mutex::new(connection)), changed: tokio::sync::watch::Sender::new(seq) })
    }

    /// Does `work` in one transaction, off the async threads. An error undoes
    /// all of it.
    pub async fn run<T: Send + 'static>(
        &self, work: impl FnOnce(&Transaction) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let db = self.clone();
        tokio::task::spawn_blocking(move || db.run_blocking(work))
            .await
            .map_err(|e| Error::Internal(format!("a database task failed: {e}")))?
    }

    pub fn run_blocking<T>(&self, work: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        // A panic mid-transaction rolled it back; the connection is still good.
        let mut connection = self.connection.lock().unwrap_or_else(|e| e.into_inner());
        let tx = connection.transaction()?;
        let result = work(&tx)?;
        let seq = seq(&tx)?;
        tx.commit()?;
        self.changed.send_if_modified(|last| std::mem::replace(last, seq) != seq);
        Ok(result)
    }

    /// Wakes whenever anything in any space changes.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<i64> {
        self.changed.subscribe()
    }

    /// A consistent copy in a new file, while the server goes on working.
    pub fn copy_to(&self, path: &Path) -> Result<()> {
        let connection = self.connection.lock().unwrap_or_else(|e| e.into_inner());
        connection.execute("VACUUM INTO ?1", [path.to_str().expect("a UTF-8 path")])?;
        Ok(())
    }
}

fn seq(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("SELECT value FROM meta WHERE key = 'seq'", (), |r| r.get(0))
}

pub fn next_seq(db: &Connection) -> rusqlite::Result<i64> {
    db.query_row("UPDATE meta SET value = value + 1 WHERE key = 'seq' RETURNING value", (), |r| r.get(0))
}

pub fn meta(db: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    db.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()
}

pub fn set_meta(db: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    db.execute("INSERT OR REPLACE INTO meta VALUES (?1, ?2)", (key, value)).map(drop)
}

/// The key that seals the identity provider's refresh tokens in the database,
/// itself wrapped by the master key.
pub fn token_key(db: &Connection, keys: &MasterKeys) -> Result<Key> {
    let stored: Option<(Vec<u8>, Vec<u8>)> = db
        .query_row(
            "SELECT (SELECT value FROM meta WHERE key = 'token_key_master'), value FROM meta WHERE key = 'token_key'",
            (),
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((master, wrapped)) = stored
        && let (Ok(master), Ok(wrapped)) = (<[u8; 16]>::try_from(master), <[u8; WRAPPED]>::try_from(wrapped))
    {
        return keys
            .unwrap_key(&master, &wrapped)
            .ok_or_else(|| Error::Internal("no master key here opens the token key".into()));
    }
    let key = Key::generate();
    save_token_key(db, keys, &key)?;
    Ok(key)
}

pub fn save_token_key(db: &Connection, keys: &MasterKeys, key: &Key) -> Result<()> {
    let (master, wrapped) = keys.wrap(key);
    db.execute("INSERT OR REPLACE INTO meta VALUES ('token_key_master', ?1)", params![master])?;
    db.execute("INSERT OR REPLACE INTO meta VALUES ('token_key', ?1)", params![wrapped])?;
    Ok(())
}

pub fn audit(db: &Connection, user: Option<&str>, action: &str, detail: &str, address: &str) -> Result<()> {
    db.execute(
        "INSERT INTO audit (at, user, action, detail, address) VALUES (?1, ?2, ?3, ?4, ?5)",
        (now(), user, action, detail, address),
    )?;
    Ok(())
}

#[cfg(test)]
/// A database as version 1 made it.
pub fn make_old(path: &Path, rows: &str) {
    let connection = Connection::open(path).unwrap();
    connection.execute_batch(SCHEMA).unwrap();
    connection.execute_batch("INSERT INTO meta VALUES ('seq', 0); PRAGMA user_version = 1;").unwrap();
    connection.execute_batch(rows).unwrap();
}

/// Whether text is an identifier this server could have made.
pub fn is_id(text: &str) -> bool {
    unhex::<16>(text).is_some()
}
