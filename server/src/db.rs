//! SQLite stores file names, folder structure and access metadata on local
//! disk because NAS file locking can be unreliable. The server backs up an
//! encrypted copy to the NAS every hour.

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

CREATE TABLE nodes (
    id TEXT PRIMARY KEY,
    space TEXT NOT NULL REFERENCES spaces(id),
    parent TEXT REFERENCES nodes(id),  -- null for a space's root
    name TEXT NOT NULL,
    name_key TEXT NOT NULL,            -- what makes two names the same
    executable INTEGER NOT NULL DEFAULT 0,
    version TEXT,                      -- the current one, of a file
    content_rev INTEGER NOT NULL DEFAULT 1,  -- the seq at which its contents last changed
    meta_rev INTEGER NOT NULL DEFAULT 1,     -- the same for the rest
    seq INTEGER NOT NULL,              -- when it last changed
    created_at INTEGER NOT NULL,
    modified_at INTEGER NOT NULL,
    trashed_at INTEGER,
    trashed_by TEXT,
    attributes TEXT,                   -- Finder tags and the like; only Macs read it
    kind TEXT NOT NULL DEFAULT 'file', -- folder, file, link or package
    target TEXT,                       -- where a link points
    -- Deleted without a stop in the trash: only the web's trash still shows it.
    trashed_quietly INTEGER NOT NULL DEFAULT 0,
    -- The nearest shared folder at or above it, else its space. It decides who
    -- sees the node; the space is where it lives, and whose quota it counts for.
    zone TEXT NOT NULL DEFAULT ''
);
CREATE UNIQUE INDEX one_name_per_folder ON nodes(parent, name_key) WHERE trashed_at IS NULL;
CREATE INDEX nodes_by_parent ON nodes(parent);
CREATE INDEX nodes_by_zone ON nodes(zone, seq);
CREATE INDEX nodes_by_space ON nodes(space);
CREATE INDEX nodes_in_trash ON nodes(trashed_at) WHERE trashed_at IS NOT NULL;

CREATE TABLE versions (
    id TEXT PRIMARY KEY,
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    object TEXT NOT NULL REFERENCES objects(id),  -- a file's contents, or a package's manifest
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    replaced_at INTEGER,               -- null for the current one
    rev INTEGER NOT NULL DEFAULT 0,    -- its node's content_rev
    size INTEGER NOT NULL DEFAULT 0,   -- of all that is in it
    fork TEXT REFERENCES objects(id),  -- a file's resource fork
    -- What the node was like when it last had this version.
    executable INTEGER,
    attributes TEXT,
    line INTEGER                       -- of the timeline
);
CREATE INDEX versions_by_node ON versions(node);
CREATE INDEX versions_by_object ON versions(object);

CREATE TABLE objects (
    id TEXT PRIMARY KEY,               -- its file's name on the NAS
    size INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    dropped_at INTEGER,                -- since when nothing refers to it
    hash TEXT                          -- null until it has been worked out
);

-- Objects a node needs besides its versions' own: the files in a package and
-- resource forks. Each is in the versions from `since` up to, but not with, `until`.
CREATE TABLE uses (
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    object TEXT NOT NULL REFERENCES objects(id),
    since INTEGER NOT NULL,
    until INTEGER,
    PRIMARY KEY (node, object, since)
) WITHOUT ROWID;
CREATE INDEX uses_by_object ON uses(object);

CREATE TABLE tombstones (
    seq INTEGER NOT NULL,
    zone TEXT NOT NULL,
    node TEXT NOT NULL
);
CREATE INDEX tombstones_by_change ON tombstones(zone, seq);

-- What a cursor's holder could see, by the cursor's stamp.
CREATE TABLE views (
    stamp TEXT PRIMARY KEY,
    zones TEXT NOT NULL                -- JSON: id -> what may be done in it
) WITHOUT ROWID;

CREATE TABLE uploads (
    id TEXT PRIMARY KEY,               -- also the object's
    user TEXT NOT NULL REFERENCES users(id),
    size INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    hash TEXT,
    -- 1: complete and in its place on the NAS. 2: about to be removed.
    state INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE upload_parts (
    upload TEXT NOT NULL REFERENCES uploads(id) ON DELETE CASCADE,
    part INTEGER NOT NULL,
    hash BLOB,
    PRIMARY KEY (upload, part)
) WITHOUT ROWID;

-- What was answered to a commit, for a client that didn't hear it.
CREATE TABLE answers (
    key TEXT PRIMARY KEY,
    user TEXT NOT NULL,
    item TEXT NOT NULL,
    copy TEXT,
    at INTEGER NOT NULL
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

-- Who a folder or space is shared with. See docs/sharing.md.
CREATE TABLE grants (
    folder TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,  -- or a space
    kind TEXT NOT NULL CHECK (kind IN ('user', 'group', 'local')),
    principal TEXT NOT NULL,           -- a user's id, a name of a group in Pocket ID, or a team's id
    role TEXT NOT NULL CHECK (role IN ('viewer', 'editor')),
    created_at INTEGER NOT NULL,
    created_by TEXT,
    PRIMARY KEY (folder, kind, principal)
) WITHOUT ROWID;
CREATE INDEX grants_by_principal ON grants(kind, principal);

-- Groups that administrators make here, besides those from Pocket ID.
CREATE TABLE teams (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL
);
CREATE TABLE team_members (
    team TEXT NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    user TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    PRIMARY KEY (team, user)
) WITHOUT ROWID;
CREATE INDEX team_members_by_user ON team_members(user);

-- The past of each folder. Kept by triggers, so that nothing that moves,
-- renames or deletes can forget to.
CREATE TABLE places (
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    parent TEXT NOT NULL,              -- perhaps deleted since
    name TEXT NOT NULL,
    since INTEGER NOT NULL,
    until INTEGER                      -- null while it still is there
);
CREATE INDEX places_by_parent ON places(parent);
CREATE INDEX places_by_node ON places(node);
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

-- The timeline of each file, see `model::timeline`.
CREATE TABLE timeline (
    id INTEGER PRIMARY KEY,
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    what TEXT NOT NULL,
    user TEXT NOT NULL,                -- perhaps removed since
    since INTEGER NOT NULL,            -- the first of several saves
    at INTEGER NOT NULL,               -- the last one
    saves INTEGER NOT NULL DEFAULT 1,
    size INTEGER,
    dated INTEGER,                     -- what the file says, or from when it was brought back
    other TEXT,                        -- the name it had, the folder it was in, or what it is a copy of
    -- For what isn't about contents: its name after that, and where it was.
    name TEXT,
    folder TEXT,
    zone TEXT
);
CREATE INDEX timeline_by_node ON timeline(node, at);

-- The names of people who were removed.
CREATE TABLE former (id TEXT PRIMARY KEY, name TEXT NOT NULL) WITHOUT ROWID;
CREATE TRIGGER removed AFTER DELETE ON users BEGIN
    INSERT OR REPLACE INTO former VALUES (old.id, old.name);
END;

-- Which folders someone wants downloaded on their Macs. See docs/keep-downloaded.md.
CREATE TABLE keeps (
    user TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    keep INTEGER,                      -- null once taken back, until all Macs have heard
    seq INTEGER NOT NULL,              -- when it last changed
    PRIMARY KEY (user, node)
) WITHOUT ROWID;
CREATE INDEX keeps_by_node ON keeps(node);
";

/// Small pictures of what is in files, made by the Macs that send them. This
/// only adds to a database, and a server that doesn't know of it keeps it
/// right all the same. So it needs no version of its own.
const PICTURES: &str = "
CREATE TABLE IF NOT EXISTS pictures (
    contents TEXT PRIMARY KEY REFERENCES objects(id) ON DELETE CASCADE,  -- a version's object
    object TEXT NOT NULL REFERENCES objects(id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS pictures_by_object ON pictures(object);
-- Its contents are gone from the store by then, so nothing is left to wait for.
CREATE TRIGGER IF NOT EXISTS picture_dropped AFTER DELETE ON pictures BEGIN
    UPDATE objects SET dropped_at = 0 WHERE id = old.object;
END;
";

/// A receipt outlives changes to the item, even if its version has already
/// been pruned. Add this to existing databases when they first open.
const RECEIPTS: &str = "
CREATE TABLE IF NOT EXISTS answer_contents (
    key TEXT PRIMARY KEY REFERENCES answers(key) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    size INTEGER NOT NULL,
    hash TEXT,
    fork TEXT,
    modified INTEGER NOT NULL
) WITHOUT ROWID;
";

/// Where the database went on from a backup: after `seq`, and as which branch.
/// See `restored`.
const RESTORES: &str = "
CREATE TABLE IF NOT EXISTS restores (
    seq INTEGER PRIMARY KEY,
    epoch TEXT NOT NULL
);
";

/// What documents say, taken out by `reader`, to search in. An empty one is of
/// a file that says nothing. Like the pictures, it needs no version of its own.
const TEXTS: &str = "
CREATE TABLE IF NOT EXISTS texts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,  -- in the order they came
    contents TEXT NOT NULL UNIQUE REFERENCES objects(id) ON DELETE CASCADE,  -- a version's object
    object TEXT NOT NULL REFERENCES objects(id)
);
CREATE INDEX IF NOT EXISTS texts_by_object ON texts(object);
CREATE TRIGGER IF NOT EXISTS text_dropped AFTER DELETE ON texts BEGIN
    UPDATE objects SET dropped_at = 0 WHERE id = old.object;
END;
";

/// Lists of the blocks that contents are made of, see `blocks`. Like the
/// pictures, they need no version of their own.
const BLOCKS: &str = "
CREATE TABLE IF NOT EXISTS blocks (
    contents TEXT PRIMARY KEY REFERENCES objects(id) ON DELETE CASCADE,  -- a file, or one in a package
    object TEXT NOT NULL REFERENCES objects(id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS blocks_by_object ON blocks(object);
CREATE TRIGGER IF NOT EXISTS blocks_dropped AFTER DELETE ON blocks BEGIN
    UPDATE objects SET dropped_at = 0 WHERE id = old.object;
END;
";

/// Caches in offices, see `api::caches`. Like the pictures, they need no version
/// of their own.
const CACHES: &str = "
CREATE TABLE IF NOT EXISTS caches (
    id TEXT PRIMARY KEY,
    key BLOB NOT NULL UNIQUE,          -- SHA-256 of what the cache holds
    name TEXT NOT NULL,
    address TEXT NOT NULL,             -- for devices in its office
    certificate TEXT NOT NULL,         -- its SHA-256
    networks TEXT NOT NULL,            -- JSON: the office's public addresses -> when it was seen there
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,          -- a name
    seen_at INTEGER,                   -- null until it has started
    version TEXT NOT NULL,
    held INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL,
    sent INTEGER NOT NULL DEFAULT 0,   -- since it started
    fetched INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
";

/// Public links, see `model::links`. Like the pictures, they need no version of
/// their own.
const LINKS: &str = "
CREATE TABLE IF NOT EXISTS links (
    id TEXT PRIMARY KEY,
    token BLOB NOT NULL UNIQUE,        -- SHA-256 of what is in the address
    node TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    label TEXT NOT NULL,               -- for its maker, to tell it from others
    salt BLOB,                         -- null without a password
    password BLOB,                     -- PBKDF2 of it, with that salt
    rounds INTEGER,
    expires_at INTEGER,                -- null for never
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    opened_at INTEGER,
    opens INTEGER NOT NULL DEFAULT 0,      -- each address counts once an hour
    downloads INTEGER NOT NULL DEFAULT 0   -- the same, for each item
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS links_by_node ON links(node);
CREATE INDEX IF NOT EXISTS links_by_maker ON links(created_by);
";

/// What Pocket ID says over SCIM, see `api::scim`. Like the pictures, these need
/// no version of their own.
const SCIM: &str = "
CREATE TABLE IF NOT EXISTS scim (          -- one row, or none if it isn't set up
    token BLOB NOT NULL,               -- SHA-256 of what Pocket ID holds
    created_at INTEGER NOT NULL,
    created_by TEXT REFERENCES users(id) ON DELETE SET NULL,
    used_at INTEGER
);
CREATE TABLE IF NOT EXISTS scim_people (
    id TEXT PRIMARY KEY,
    subject TEXT NOT NULL UNIQUE,      -- as in `users`, if they ever sign in
    said TEXT NOT NULL,                -- JSON of their names and addresses, to be said again
    active INTEGER NOT NULL,           -- not disabled there
    listed INTEGER NOT NULL DEFAULT 1, -- 0 once Pocket ID removed them
    away INTEGER NOT NULL DEFAULT 0,   -- turned away until they sign in again
    created_at INTEGER NOT NULL,
    changed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS scim_groups (
    id TEXT PRIMARY KEY,
    external TEXT NOT NULL UNIQUE,     -- its id there
    display TEXT NOT NULL,             -- for people to read
    name TEXT UNIQUE,                  -- as in `users.groups` and `grants`, once known
    created_at INTEGER NOT NULL,
    changed_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS scim_members (
    team TEXT NOT NULL REFERENCES scim_groups(id) ON DELETE CASCADE,
    person TEXT NOT NULL REFERENCES scim_people(id) ON DELETE CASCADE,
    PRIMARY KEY (team, person)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS scim_members_by_person ON scim_members(person);
";

/// Who administers when, and whom the provider refuses, see
/// `auth::administration`. Like the pictures, they need no version of their own.
const OPENED: &str = "
CREATE TABLE IF NOT EXISTS opened (        -- administration, for a browser
    session TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    until INTEGER NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS confirmed (     -- one action, with a passkey
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    action TEXT NOT NULL,
    until INTEGER NOT NULL,
    PRIMARY KEY (session, action)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS refused (       -- until the provider vouches for them again
    user TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    why TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS before_restore ( -- devices that have to sign in again
    token BLOB PRIMARY KEY,            -- as in `sessions`
    at INTEGER NOT NULL
) WITHOUT ROWID;
";

/// What someone connected to read for them, see `auth::agents`. The first
/// columns are those of `sessions` and mean the same. Yet it is a table of its
/// own, so that nothing that looks for a session can ever find an agent. Like
/// the pictures, it needs no version of its own.
const AGENTS: &str = "
CREATE TABLE IF NOT EXISTS agents (
    id TEXT PRIMARY KEY,
    user TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL DEFAULT 'agent' CHECK (kind = 'agent'),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    used_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    provider_session TEXT,
    refresh_token BLOB,                -- the identity provider's, sealed
    checked_at INTEGER NOT NULL,
    client TEXT NOT NULL,              -- one of `model::agents::Rules::clients`
    folders TEXT,                      -- a JSON array of ids, or null for no limit
    access BLOB NOT NULL UNIQUE,       -- SHA-256 of the token it reads with
    access_until INTEGER NOT NULL,
    renew BLOB NOT NULL UNIQUE,        -- and of the one it gets the next two with
    spent BLOB,                        -- the one before that
    spent_at INTEGER,
    unused INTEGER NOT NULL            -- whether neither was used yet
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS agents_by_spent ON agents(spent) WHERE spent IS NOT NULL;
CREATE INDEX IF NOT EXISTS agents_by_user ON agents(user);
";

/// All that a search by name reads, see `model::search`. Like the pictures, it
/// needs no version of its own.
const NAMES: &str = "
CREATE INDEX IF NOT EXISTS nodes_by_name ON nodes(zone, modified_at, name_key, id)
    WHERE parent IS NOT NULL AND trashed_at IS NULL;
";

/// The audit log began with a user, an action and a text for each entry. An
/// older server goes on writing those. Like the pictures, all this needs no
/// version of its own.
const AUDIT: &str = "
CREATE INDEX IF NOT EXISTS audit_by_item ON audit(item, id) WHERE item IS NOT NULL;
CREATE TRIGGER IF NOT EXISTS audit_stays BEFORE UPDATE ON audit BEGIN
    SELECT RAISE(ABORT, 'the audit log is only ever added to');
END;
-- Which entries are of which branch of the database, see `restored`.
CREATE TABLE IF NOT EXISTS audit_branches (
    after INTEGER PRIMARY KEY,         -- the last entry from before it
    epoch TEXT NOT NULL
);
INSERT INTO audit_branches SELECT 0, value FROM meta
    WHERE key = 'epoch' AND NOT EXISTS (SELECT 1 FROM audit_branches);
-- What programs read the log with, and nothing else.
CREATE TABLE IF NOT EXISTS audit_keys (
    id TEXT PRIMARY KEY,
    token BLOB NOT NULL UNIQUE,        -- SHA-256 of what the program holds
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    used_at INTEGER
) WITHOUT ROWID;
";
/// Columns that came later, by table.
const COLUMNS: &[(&str, &str)] = &[
    ("audit", "item TEXT"),            // its id
    ("audit", "result TEXT"),          // done, refused or failed
    ("audit", "more TEXT"),            // JSON, see `audit::Entry`
    ("nodes", "label TEXT"),           // such as CUI, see `model::labels`
];
const LABELS: &str = "CREATE INDEX IF NOT EXISTS nodes_labelled ON nodes(label) WHERE label IS NOT NULL;";

/// Goes up with each change of the tables that needs one. The server only
/// opens its own.
const VERSION: i64 = 1;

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
                tx.pragma_update(None, "user_version", VERSION)?;
                for (key, value) in [("store", store), ("epoch", &new_id())] {
                    tx.execute("INSERT INTO meta VALUES (?1, ?2)", (key, value))?;
                }
                tx.execute("INSERT INTO meta VALUES ('seq', 0)", ())?;
                tx.commit()?;
            }
            let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
            let seq = if version == VERSION { seq(&connection)? } else { -1 };
            if seq >= 0 {
                connection.execute_batch(PICTURES)?;
                connection.execute_batch(RECEIPTS)?;
                connection.execute_batch(RESTORES)?;
                connection.execute_batch(TEXTS)?;
                connection.execute_batch(BLOCKS)?;
                connection.execute_batch(CACHES)?;
                connection.execute_batch(LINKS)?;
                connection.execute_batch(SCIM)?;
                connection.execute_batch(OPENED)?;
                connection.execute_batch(AGENTS)?;
                connection.execute_batch(NAMES)?;
                let tx = connection.transaction()?;
                for (table, column) in COLUMNS {
                    let name = column.split(' ').next();
                    let there = "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)";
                    if !tx.query_row(there, (table, name), |r| r.get::<_, bool>(0))? {
                        tx.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column}"))?;
                    }
                }
                tx.execute_batch(AUDIT)?;
                tx.execute_batch(LABELS)?;
                tx.commit()?;
            }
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

/// Starts a new branch, in a database that comes from a backup. What clients
/// saw since then never happened: each must list everything again, and no
/// number from that time may pass for one that is given out from here on.
/// Those up to here mean the same as ever.
///
/// Whatever was taken away since the backup is there again: a lost Mac's
/// session, a deleted key, a link that was ended. Nobody can tell which, so
/// nothing that lets anyone in outlives a restore. Everyone signs in again,
/// and links rest until their makers did and an administrator has looked.
/// Devices are told so in other words than when someone signs them out, as
/// they may hold what the backup doesn't have, and mustn't delete it.
pub fn restored(db: &Connection) -> rusqlite::Result<()> {
    let epoch = new_id();
    set_meta(db, "epoch", &epoch)?;
    db.execute("INSERT OR REPLACE INTO restores VALUES (?1, ?2)", (seq(db)?, &epoch))?;
    let entries = "INSERT OR REPLACE INTO audit_branches SELECT coalesce(max(id), 0), ?1 FROM audit";
    db.execute(entries, [epoch])?;
    for rules in [crate::model::links::RULES, crate::model::agents::RULES] {
        db.execute("DELETE FROM meta WHERE key = ?1", [rules])?;
    }
    db.execute("INSERT OR REPLACE INTO before_restore SELECT token, ?1 FROM sessions WHERE kind = 'device'", [now()])?;
    db.execute("INSERT OR REPLACE INTO refused SELECT id, ?1, 'restored' FROM users", [now()])?;
    db.execute_batch("DELETE FROM sessions; DELETE FROM agents; DELETE FROM audit_keys; DELETE FROM caches; DELETE FROM scim;")?;
    db.execute("DELETE FROM views", ()).map(drop)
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

/// Whether text is an identifier this server could have made.
pub fn is_id(text: &str) -> bool {
    unhex::<16>(text).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_one_gets_what_was_added_since() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("filgruvan.db");
        let count = |db: &Db| db.run_blocking(|tx| Ok(tx.query_row("SELECT count(*) FROM pictures", (), |r| r.get::<_, i64>(0))?));
        let db = Db::open(&path, Some("store")).unwrap();
        db.run_blocking(|tx| {
            set_meta(tx, "kept", "as it was")?;
            Ok(tx.execute_batch("DROP TABLE pictures; DROP TABLE texts; DROP TABLE blocks; DROP TABLE caches; DROP TABLE links; DROP INDEX nodes_by_name")?)
        })
        .unwrap();
        let indexed = |db: &Db| db.run_blocking(|tx| Ok(tx.prepare("SELECT id FROM nodes INDEXED BY nodes_by_name WHERE parent IS NOT NULL AND trashed_at IS NULL").is_ok())).unwrap();
        assert!(count(&db).is_err() && !indexed(&db));
        let links = |db: &Db| db.run_blocking(|tx| Ok(tx.query_row("SELECT count(*) FROM links", (), |r| r.get::<_, i64>(0))?));
        assert!(links(&db).is_err());
        drop(db);
        for _ in 0..2 {
            let db = Db::open(&path, None).unwrap();
            assert!(count(&db).unwrap() == 0 && links(&db).unwrap() == 0 && indexed(&db));
            assert_eq!(db.run_blocking(|tx| Ok(meta(tx, "kept")?)).unwrap().as_deref(), Some("as it was"));
        }
    }
}
