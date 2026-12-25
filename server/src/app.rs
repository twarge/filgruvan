//! What every request shares, and the work done between requests.

use crate::{
    audit::{self, By, Entry, Event, Recent, Repeats},
    auth::{Provider, end_sessions},
    config::Config,
    crypto::Key,
    db::{self, Db, now},
    error::{Error, Result},
    keys::MasterKeys,
    model,
    store::{Store, StoreError},
    visitors::Visitors,
    words::Words,
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{RwLock, Semaphore};

pub type App = Arc<Inner>;

pub struct Inner {
    pub config: Config,
    pub db: Db,
    pub store: Store,
    pub words: Words,
    pub provider: Provider,
    pub token_key: Key,
    pub crypto: crate::crypto::Status,
    pub started: i64,
    pub repeats: Repeats,
    pub recent: Recent,
    pub tickets: crate::api::nearby::Tickets,
    pub codes: crate::api::caches::Codes,
    pub downloads: crate::api::mcp::Downloads,
    pub visitors: Visitors,
    /// Held for reading while a part is written, for writing by a commit.
    uploads: Mutex<HashMap<String, Arc<RwLock<()>>>>,
    /// The parts of unfinished uploads that were read back since the server
    /// started, and were as sent.
    checked: Mutex<HashMap<String, HashSet<u64>>>,
    /// Keeps a NAS that has stopped answering from using up every thread.
    io: Arc<Semaphore>,
    _lock: Lock,
}

/// Held while the server runs, so that nothing that must have the store to
/// itself, such as changing the master key, can start.
pub struct Lock(#[allow(dead_code)] File);

impl Lock {
    pub fn take(config: &Config) -> std::result::Result<Self, String> {
        use std::os::{fd::AsRawFd, unix::fs::DirBuilderExt};
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&config.data)
            .map_err(|e| format!("{}: {e}", config.data.display()))?;
        let path = config.data.join("lock");
        let file = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // A server that is just stopping gets a moment to let go.
        for _ in 0..20 {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Self(file));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("filgruvan is already running here. Stop it first".into())
    }
}

/// Opens the store and database that belong together.
pub fn open(config: &Config) -> std::result::Result<(Db, Store), String> {
    crate::crypto::self_test()?;
    let keys = MasterKeys::load(&config.master_key)?;
    let db = Db::open(&config.database(), None)?;
    let id = db
        .run_blocking(|tx| Ok(db::meta(tx, "store")?))
        .map_err(|e| format!("{e:?}"))?
        .ok_or("the database names no store")?;
    Ok((db, Store::new(&config.storage, &id, keys)))
}

pub fn start(config: Config, lock: Lock) -> std::result::Result<App, String> {
    let crypto = crate::crypto::status();
    if !crypto.fips_mode {
        if config.require_fips {
            return Err(format!("{} To run without FIPS anyway, set require_fips = false", crypto.detail));
        }
        tracing::warn!("NOT IN FIPS MODE. {}", crypto.detail);
    }
    let (db, store) = open(&config)?;
    let token_key = db.run_blocking(|tx| db::token_key(tx, store.keys())).map_err(|e| format!("{e:?}"))?;
    let past = config.viewers_see_past;
    db.run_blocking(|tx| model::let_viewers_see_past(tx, past)).map_err(|e| format!("{e:?}"))?;
    if let Err(e) = store.check() {
        // It may only be late. Requests fail with 503 until it is there.
        tracing::error!("{e}");
    }
    Ok(Arc::new(Inner {
        provider: Provider::new(&config)?,
        words: Words::open(&config.database())?,
        db,
        store,
        token_key,
        crypto,
        started: now(),
        repeats: Repeats::default(),
        recent: Recent::default(),
        tickets: Default::default(),
        codes: Default::default(),
        downloads: Default::default(),
        visitors: Visitors::default(),
        uploads: Mutex::default(),
        checked: Mutex::default(),
        io: Arc::new(Semaphore::new(32)),
        config,
        _lock: lock,
    }))
}

impl Inner {
    /// Does something with the NAS, off the async threads. A NAS that hangs
    /// becomes an error after a minute, not a request that never ends.
    pub async fn io<T: Send + 'static>(
        &self, work: impl FnOnce(&Store) -> std::result::Result<T, StoreError> + Send + 'static,
    ) -> Result<T> {
        let store = self.store.clone();
        let io = self.io.clone();
        let task = async move {
            let permit = io.acquire_owned().await.unwrap();
            tokio::task::spawn_blocking(move || {
                // Released when the work ends, however long that takes.
                let _permit = permit;
                work(&store)
            })
            .await
        };
        match tokio::time::timeout(Duration::from_secs(60), task).await {
            Err(_) => Err(Error::Unavailable("the NAS did not answer within a minute".into())),
            Ok(Err(e)) => Err(Error::Internal(format!("a storage task failed: {e}"))),
            Ok(Ok(result)) => Ok(result?),
        }
    }

    pub fn upload_lock(&self, id: &str) -> Arc<RwLock<()>> {
        self.uploads.lock().unwrap().entry(id.to_owned()).or_default().clone()
    }

    pub fn forget_upload_lock(&self, id: &str) {
        self.uploads.lock().unwrap().remove(id);
        self.forget_checks(id);
    }

    pub fn note_checked(&self, id: &str, part: u64) {
        self.checked.lock().unwrap().entry(id.to_owned()).or_default().insert(part);
    }

    pub fn is_checked(&self, id: &str, part: u64) -> bool {
        self.checked.lock().unwrap().get(id).is_some_and(|parts| parts.contains(&part))
    }

    /// As a restart does.
    pub fn forget_checks(&self, id: &str) {
        self.checked.lock().unwrap().remove(id);
    }

    /// Copies the database to the NAS, encrypted.
    pub async fn back_up(&self) -> Result<String> {
        let name = format!("{}.backup", jiff::Timestamp::now().strftime("%Y%m%dT%H%M%SZ"));
        let (db, copy) = (self.db.clone(), self.config.data.join("backup.tmp"));
        let (target, keep) = (name.clone(), self.config.retention.backups);
        self.io(move |store| {
            _ = fs::remove_file(&copy);
            db.copy_to(&copy).map_err(|e| StoreError::Unavailable(format!("{e:?}")))?;
            let result = store.write_backup(&target, &copy);
            _ = fs::remove_file(&copy);
            result?;
            let backups = store.backups()?;
            backups.iter().rev().skip(keep).try_for_each(|old| store.remove_backup(old))
        })
        .await?;
        let at = now().to_string();
        self.db.run(move |tx| Ok(db::set_meta(tx, "backed_up_at", &at)?)).await?;
        Ok(name)
    }

    pub async fn tidy(&self) -> Result<()> {
        const DAY: i64 = 86_400_000;
        let keep = self.config.retention.clone();
        let before = move |days: u32| now() - days as i64 * DAY;
        let (dropped, abandoned) = self
            .db
            .run(move |tx| {
                end_sessions(tx, &By::server(), Event::SessionEnded, Some("expired"), "expires_at < ?1", [now()])?;
                // The last one stays, or its number would be given out again.
                let old = "DELETE FROM audit WHERE at < ?1 AND id < (SELECT max(id) FROM audit)";
                tx.execute(old, [before(keep.audit_days)])?;
                crate::api::audit::forget_old_keys(tx)?;
                crate::auth::forget_old(tx)?;
                tx.execute("DELETE FROM answers WHERE at < ?1", [before(2)])?;
                model::links::forget_old(tx, before(30))?;
                model::empty_old_trash(tx, before(keep.trash_days))?;
                model::forget_tombstones(tx, 100_000)?;
                // From here on, no commit may take them.
                tx.execute("UPDATE uploads SET state = 2 WHERE created_at < ?1", [before(2)])?;
                let mut old = tx.prepare("SELECT id FROM uploads WHERE state = 2")?;
                let old: Vec<String> = old.query_map((), |r| r.get(0))?.collect::<std::result::Result<_, _>>()?;
                let dropped = model::dropped_objects(tx, before(keep.purge_days))?;
                if !dropped.is_empty() {
                    let entry = Entry::new(Event::Erase, &By::server()).with("objects", dropped.len());
                    entry.saying(format!("{} encrypted files", dropped.len())).save(tx)?;
                }
                Ok((dropped, old))
            })
            .await?;
        // Off the NAS first: a failure in between leaves a record to retry.
        for id in dropped {
            let object = id.clone();
            self.io(move |store| store.remove(&object)).await?;
            self.db.run(move |tx| Ok(tx.execute("DELETE FROM objects WHERE id = ?1", [id])?)).await?;
        }
        for id in abandoned {
            let lock = self.upload_lock(&id);
            let _alone = lock.write().await;
            self.remove_upload(&id).await?;
        }
        self.hash_old_objects().await
    }

    /// Removes an upload whose state is 2, which no save can take any more.
    /// Whoever calls this has its lock.
    pub async fn remove_upload(&self, id: &str) -> Result<()> {
        let (id, object) = (id.to_owned(), id.to_owned());
        self.io(move |store| store.remove(&object)).await?;
        self.forget_upload_lock(&id);
        self.db.run(move |tx| Ok(tx.execute("DELETE FROM uploads WHERE id = ?1 AND state = 2", [id])?)).await?;
        Ok(())
    }

    /// Works out the hashes of files from before the server kept them, a few
    /// at a time.
    async fn hash_old_objects(&self) -> Result<()> {
        let old = self.db.run(|tx| {
            let mut old = tx.prepare("SELECT id FROM objects WHERE hash IS NULL AND dropped_at IS NULL ORDER BY random() LIMIT 200")?;
            Ok(old.query_map((), |r| r.get(0))?.collect::<std::result::Result<Vec<String>, _>>()?)
        });
        for id in old.await? {
            // `verify` is what reports damage. The others still get theirs.
            if let Err(e) = self.hash_object(&id).await {
                tracing::warn!("no hash for {id}: {e:?}");
            }
        }
        Ok(())
    }

    async fn hash_object(&self, id: &str) -> Result<()> {
        let (id, name) = (id.to_owned(), id.to_owned());
        let object = Arc::new(self.io(move |store| store.open(&name)).await?);
        let mut parts = vec![];
        for index in 0..crate::store::chunks(object.size) {
            let object = object.clone();
            parts.push(self.io(move |_| Ok(crate::crypto::sha256(&object.read_chunk(index)?))).await?);
        }
        let hash = model::content_hash(parts.iter().map(|p| &p[..]));
        self.db.run(move |tx| Ok(tx.execute("UPDATE objects SET hash = ?2 WHERE id = ?1", (id, hash))?)).await?;
        Ok(())
    }
}

/// Records that the server starts, and whether it does so with other settings
/// than the last time.
pub async fn note_start(app: &App) -> Result<()> {
    let (now, fips) = (app.config.policy(), app.crypto.fips_mode);
    app.db
        .run(move |tx| {
            let by = By::server();
            let text = serde_json::Value::Object(now.clone()).to_string();
            let was = db::meta(tx, "policy")?.and_then(|was| serde_json::from_str::<serde_json::Map<_, _>>(&was).ok());
            let start = Entry::new(Event::ServerStart, &by).with("version", env!("CARGO_PKG_VERSION")).with("fips", fips);
            start.with("settings", &now).save(tx)?;
            if let Some(was) = was.filter(|was| *was != now) {
                let changed: Vec<_> = now.iter().filter(|(key, value)| was.get(*key) != Some(value)).collect();
                let names: Vec<_> = changed.iter().map(|(key, _)| key.as_str()).collect();
                let entry = Entry::new(Event::ChangeSettings, &by).saying(names.join(", "));
                let all = changed.into_iter().fold(entry, |entry, (key, value)| {
                    entry.with(key, serde_json::json!({ "was": was.get(key), "now": value }))
                });
                all.save(tx)?;
            }
            Ok(db::set_meta(tx, "policy", &text)?)
        })
        .await
}

pub async fn note_stop(app: &App) {
    audit::settle(app, true).await;
    if let Err(e) = app.db.run(|tx| Entry::new(Event::ServerStop, &By::server()).save(tx)).await {
        tracing::error!("the stop could not be recorded: {e:?}");
    }
}

/// Runs for as long as the server does.
pub async fn background(app: App) {
    let mut minute = tokio::time::interval(Duration::from_secs(60));
    minute.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut backed_up = (-1, -1);
    for count in 0u64.. {
        minute.tick().await;
        crate::auth::recheck_due(&app).await;
        audit::settle(&app, false).await;
        if count % 60 == 1 {
            if let Err(e) = app.tidy().await {
                tracing::warn!("housekeeping: {e:?}");
            }
            // What only the audit log knows of is worth a backup too.
            let entries = app.db.run(|tx| audit::last(tx)).await.unwrap_or(-1);
            let seq = (*app.db.changes().borrow(), entries);
            // Once a day even if nothing changed, so an old backup always means trouble.
            if seq != backed_up || count % 1440 == 1 {
                match app.back_up().await {
                    Ok(_) => backed_up = seq,
                    Err(e) => {
                        tracing::error!("the hourly backup failed: {e:?}");
                        let entry = Entry::new(Event::BackUp, &By::server()).failed("storage").saying(e.to_string());
                        _ = app.db.run(move |tx| entry.save(tx)).await;
                    }
                }
            }
        }
    }
}
