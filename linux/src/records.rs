//! What this computer remembers of one account: what the server has, what was
//! the same on both sides last, and steps that aren't finished.
//!
//! All of it can be found out again. Without it nothing is lost, but
//! everything has to be compared.

use crate::{
    disk::{Look, What, now},
    error::{Error, Result},
    item::{Item, Kind},
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

/// Something as it was when both sides had the same.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    pub id: String,
    pub parent: Option<String>,
    /// Its name here. It can be spelled in another way than on the server, or
    /// shortened.
    pub name: String,
    /// Its name on the server.
    pub served: String,
    pub kind: Kind,
    /// The revision of the contents on the server.
    pub rev: i64,
    pub hash: Option<String>,
    pub target: Option<String>,
    pub executable: bool,
    /// Whether it was made read-only here, as it may only be viewed. For a
    /// package that is about the files in it.
    pub viewed: bool,
    pub size: u64,
    pub modified: i64,
    pub changed: i64,
    pub inode: u64,
    pub born: i64,
    /// When this was noted.
    pub at: i64,
    /// For packages: how all that is in it looked, and the server's list of it.
    pub tree: Option<String>,
    pub manifest: Option<String>,
    /// The revision that is about to take its place, and its hash. If this
    /// client is stopped in that instant, it knows what it finds.
    pub coming: Option<(i64, String)>,
}

/// What was changed here and couldn't be sent, and where it is now.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Recovered {
    pub path: String,
    pub why: String,
    /// In nanoseconds since 1970.
    pub at: i64,
}

impl Synced {
    /// `item` is here now, and looks like this.
    pub fn new(item: &Item, name: &str, look: &Look) -> Self {
        let mut synced = Self {
            id: item.id.clone(),
            parent: item.parent.clone(),
            name: name.to_owned(),
            served: item.name.clone(),
            kind: item.kind,
            rev: item.content_rev,
            hash: item.hash.clone(),
            target: item.target.clone(),
            executable: item.executable,
            viewed: false,
            size: 0,
            modified: 0,
            changed: 0,
            inode: 0,
            born: 0,
            at: 0,
            tree: None,
            manifest: None,
            coming: None,
        };
        synced.looks(look);
        synced
    }

    pub fn looks(&mut self, look: &Look) {
        (self.size, self.modified, self.changed, self.inode, self.born) = (look.size, look.modified, look.changed, look.inode, look.born);
        self.at = now();
    }

    /// Whether a file or link looks as it did then. A disk's clock ticks
    /// slowly: something written in the very instant that this was noted could
    /// look the same, and is read once more.
    pub fn is_as(&self, look: &Look) -> bool {
        const TICK: i64 = 100_000_000;
        (self.size, self.modified, self.changed, self.inode) == (look.size, look.modified, look.changed, look.inode)
            && (self.modified < self.at - TICK || self.modified > self.at)
    }

    pub fn is_same_one(&self, look: &Look) -> bool {
        self.inode == look.inode && self.born == look.born && self.what() == look.what
    }

    /// It is gone here, and the server is about to be told. After a crash
    /// nothing on the disk is to be taken for it: that would be removed.
    pub fn is_let_go(&self) -> bool {
        self.born == -1
    }

    pub fn let_go(&mut self) {
        (self.inode, self.born) = (0, -1);
    }

    pub fn what(&self) -> What {
        match self.kind {
            Kind::File => What::File,
            Kind::Link => What::Link,
            Kind::Space | Kind::Folder | Kind::Package => What::Folder,
        }
    }
}

/// An upload that has begun. If its last answer gets lost, the server gives
/// the same one again, but only to the same question.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Upload {
    pub upload: String,
    /// What it was read from.
    pub size: u64,
    pub modified: i64,
    pub changed: i64,
    pub inode: u64,
    pub hash: Option<String>,
    /// The revision that it is based on, for an item that the server has.
    pub base: Option<i64>,
}

impl Upload {
    pub fn is_of(&self, look: &Look) -> bool {
        (self.size, self.modified, self.changed, self.inode) == (look.size, look.modified, look.changed, look.inode)
    }
}

/// What was replaced or removed, and lies aside for a while: a program could
/// still be writing to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    /// Its name aside.
    pub aside: String,
    pub parent: Option<String>,
    pub name: String,
    pub size: u64,
    pub modified: i64,
    pub inode: u64,
    pub tree: Option<String>,
    pub at: i64,
}

pub struct Records {
    db: Connection,
    pub items: HashMap<String, Arc<Item>>,
    pub synced: HashMap<String, Arc<Synced>>,
}

const SCHEMA: &str = "
    CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS items (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS unlisted (id TEXT PRIMARY KEY) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS synced (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS uploads (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS kept (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS recovered (id TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS requests (what TEXT PRIMARY KEY, count INTEGER NOT NULL) WITHOUT ROWID;
";

fn text(value: &impl Serialize) -> String {
    serde_json::to_string(value).expect("records can be written as JSON")
}

fn all<T: DeserializeOwned>(db: &Connection, table: &str) -> Result<HashMap<String, Arc<T>>> {
    let mut query = db.prepare(&format!("SELECT id, data FROM {table}"))?;
    let rows = query.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut found = HashMap::new();
    for row in rows {
        let (id, data) = row?;
        let value = serde_json::from_str(&data).map_err(|e| Error::Stop(format!("The records on this computer are damaged: {e}")))?;
        found.insert(id, Arc::new(value));
    }
    Ok(found)
}

/// Whether what is synced here is of the person with this space of their own.
pub fn are_of(path: &Path, own: &str) -> Result<bool> {
    if !path.exists() {
        return Ok(true);
    }
    let query = "SELECT NOT EXISTS (SELECT 1 FROM items) OR EXISTS (SELECT 1 FROM items WHERE id = ?1)";
    Ok(connect(path)?.query_row(query, [own], |r| r.get(0))?)
}

pub fn connect(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(10))?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    // What is noted is on the disk, also after the power fails.
    db.pragma_update(None, "synchronous", "FULL")?;
    db.execute_batch(SCHEMA)?;
    Ok(db)
}

impl Records {
    pub fn open(path: &Path) -> Result<Self> {
        let db = connect(path)?;
        let (items, synced) = (all(&db, "items")?, all(&db, "synced")?);
        Ok(Self { db, items, synced })
    }

    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.db.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute("INSERT OR REPLACE INTO meta VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    /// From now on, the latest notes may be gone after a power cut. They stay
    /// in order, and nothing is lost if only this program stops.
    pub fn hurry(&self) -> Result<()> {
        Ok(self.db.pragma_update(None, "synchronous", "NORMAL")?)
    }

    // MARK: Server

    /// One step of what the server told. `unlisted` are folders whose contents
    /// it didn't tell of.
    pub fn learn(&mut self, changed: Vec<Item>, deleted: &[String], unlisted: &[String], cursor: Option<&str>) -> Result<()> {
        let tx = self.db.transaction()?;
        for item in &changed {
            tx.prepare_cached("INSERT OR REPLACE INTO items VALUES (?1, ?2)")?.execute([&item.id, &text(item)])?;
        }
        for id in deleted {
            tx.prepare_cached("DELETE FROM items WHERE id = ?1")?.execute([id])?;
            tx.prepare_cached("DELETE FROM unlisted WHERE id = ?1")?.execute([id])?;
        }
        for id in unlisted {
            tx.prepare_cached("INSERT OR REPLACE INTO unlisted VALUES (?1)")?.execute([id])?;
        }
        if let Some(cursor) = cursor {
            tx.execute("INSERT OR REPLACE INTO meta VALUES ('cursor', ?1)", [cursor])?;
        }
        tx.commit()?;
        for item in changed {
            self.items.insert(item.id.clone(), Arc::new(item));
        }
        for id in deleted {
            self.items.remove(id);
        }
        Ok(())
    }

    /// All that is on the server, from the beginning.
    pub fn learn_all(&mut self, items: HashMap<String, Arc<Item>>, cursor: &str) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute_batch("DELETE FROM items; DELETE FROM unlisted;")?;
        for item in items.values() {
            tx.prepare_cached("INSERT INTO items VALUES (?1, ?2)")?.execute([&item.id, &text(&**item)])?;
        }
        tx.execute("INSERT OR REPLACE INTO meta VALUES ('cursor', ?1)", [cursor])?;
        tx.commit()?;
        self.items = items;
        Ok(())
    }

    pub fn unlisted(&self) -> Result<Vec<String>> {
        let mut query = self.db.prepare_cached("SELECT id FROM unlisted")?;
        Ok(query.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    }

    pub fn is_listed(&self, id: &str) -> Result<()> {
        self.db.execute("DELETE FROM unlisted WHERE id = ?1", [id])?;
        Ok(())
    }

    // MARK: Synced

    pub fn note(&mut self, synced: Synced) -> Result<()> {
        tracing::trace!("note {} in {:?}: {:?} as {:?}, revision {}, inode {}", synced.id, synced.parent, synced.name, synced.served, synced.rev, synced.inode);
        self.db.prepare_cached("INSERT OR REPLACE INTO synced VALUES (?1, ?2)")?.execute([&synced.id, &text(&synced)])?;
        self.synced.insert(synced.id.clone(), Arc::new(synced));
        Ok(())
    }

    /// Changes a part of what was noted.
    pub fn amend(&mut self, id: &str, change: impl FnOnce(&mut Synced)) -> Result<()> {
        let Some(synced) = self.synced.get(id) else { return Ok(()) };
        let mut synced = Synced::clone(synced);
        change(&mut synced);
        self.note(synced)
    }

    pub fn forget(&mut self, id: &str) -> Result<()> {
        tracing::trace!("forget {id}");
        self.db.prepare_cached("DELETE FROM synced WHERE id = ?1")?.execute([id])?;
        self.synced.remove(id);
        self.end_upload(&format!("contents:{id}"))
    }

    /// What was `id` is another item from now on, and holds what `id` did.
    pub fn replace(&mut self, id: &str, new: &Item) -> Result<()> {
        let Some(old) = self.synced.get(id).cloned() else { return Ok(()) };
        let children: Vec<_> = self.synced.values().filter(|s| s.parent.as_deref() == Some(id)).cloned().collect();
        let mut all = vec![Synced {
            id: new.id.clone(),
            parent: new.parent.clone(),
            served: new.name.clone(),
            rev: new.content_rev,
            ..Synced::clone(&old)
        }];
        all.extend(children.iter().map(|child| Synced { parent: Some(new.id.clone()), ..Synced::clone(child) }));
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM synced WHERE id = ?1", [id])?;
        for synced in &all {
            tx.execute("INSERT OR REPLACE INTO synced VALUES (?1, ?2)", [&synced.id, &text(synced)])?;
        }
        tx.commit()?;
        self.synced.remove(id);
        self.synced.extend(all.into_iter().map(|synced| (synced.id.clone(), Arc::new(synced))));
        Ok(())
    }

    // MARK: Unfinished steps

    pub fn upload(&self, key: &str) -> Result<Option<Upload>> {
        let found = self.db.prepare_cached("SELECT data FROM uploads WHERE id = ?1")?.query_row([key], |r| r.get::<_, String>(0));
        Ok(found.optional()?.and_then(|data| serde_json::from_str(&data).ok()))
    }

    /// One that was begun and not finished, if it follows what is in sync now.
    /// Otherwise it is from before something else came, and out of date:
    /// finishing it would bring old contents back.
    pub fn upload_since(&self, key: &str, base: Option<i64>) -> Result<Option<Upload>> {
        Ok(self.upload(key)?.filter(|begun| begun.base == base))
    }

    pub fn note_upload(&self, key: &str, upload: &Upload) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO uploads VALUES (?1, ?2)")?.execute([key, &text(upload)])?;
        Ok(())
    }

    pub fn end_upload(&self, key: &str) -> Result<()> {
        self.db.prepare_cached("DELETE FROM uploads WHERE id = ?1")?.execute([key])?;
        Ok(())
    }

    pub fn keep(&self, kept: &Kept) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO kept VALUES (?1, ?2)")?.execute([&kept.aside, &text(kept)])?;
        Ok(())
    }

    pub fn kept(&self) -> Result<Vec<Arc<Kept>>> {
        Ok(all(&self.db, "kept")?.into_values().collect())
    }

    pub fn end_kept(&self, aside: &str) -> Result<()> {
        self.db.prepare_cached("DELETE FROM kept WHERE id = ?1")?.execute([aside])?;
        Ok(())
    }

    /// Something that went to Recovered, for `filer status` to say.
    pub fn note_recovered(&self, recovered: &Recovered) -> Result<()> {
        self.db.prepare_cached("INSERT OR REPLACE INTO recovered VALUES (?1, ?2)")?.execute([&recovered.path, &text(recovered)])?;
        Ok(())
    }

    pub fn recovered(&self) -> Result<Vec<Arc<Recovered>>> {
        Ok(all(&self.db, "recovered")?.into_values().collect())
    }

    pub fn end_recovered(&self, path: &str) -> Result<()> {
        self.db.prepare_cached("DELETE FROM recovered WHERE id = ?1")?.execute([path])?;
        Ok(())
    }

    /// What someone asked for with a command. Told only once.
    /// For what is only done when all of it is.
    pub fn is_requested(&self, what: &str) -> Result<bool> {
        Ok(self.db.query_row("SELECT EXISTS (SELECT 1 FROM requests WHERE what = ?1)", [what], |row| row.get(0))?)
    }

    /// For how many files it was, if it was asked for.
    pub fn take_request(&self, what: &str) -> Result<Option<usize>> {
        Ok(self.db.query_row("DELETE FROM requests WHERE what = ?1 RETURNING count", [what], |row| row.get(0)).optional()?)
    }
}

pub fn request(path: &Path, what: &str, count: usize) -> Result<()> {
    connect(path)?.execute("INSERT OR REPLACE INTO requests VALUES (?1, ?2)", (what, count))?;
    Ok(())
}
