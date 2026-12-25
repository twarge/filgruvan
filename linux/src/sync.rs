//! Decides what is to be done, and does it, until both sides are the same.
//!
//! Each round looks at both sides anew. It does one kind of work, and then
//! starts over: first what the server has to know of the folders, then the
//! same here, and then contents. So a step that didn't happen, for whatever
//! reason, is simply found again.

use crate::{
    disk::{Disk, Look, What},
    drive::Place,
    error::{Error, Result},
    item::{Item, Kind},
    names, package,
    records::{Records, Recovered, Synced},
    seen::{self, AllSynced, Items, Seen},
    server::Server,
    transfer::{self, Job},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::task::JoinSet;

#[derive(Debug, Clone)]
pub struct Settings {
    /// How long something has to be left alone before it is touched or sent.
    pub quiet: Duration,
    /// How long a replaced file is kept, should a program still write to it.
    pub aside: Duration,
    /// From this many files on, a deletion waits for someone to say so.
    pub many: usize,
    /// How many files are sent or fetched at once.
    pub parallel: usize,
    /// How long contents are worked on before looking at everything again.
    pub stretch: Duration,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(2),
            aside: Duration::from_secs(60),
            many: 500,
            parallel: 8,
            stretch: Duration::from_secs(20),
        }
    }
}

/// What needs someone to look at it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Problem {
    pub path: String,
    pub why: String,
}

#[derive(Debug, Default, Clone)]
pub struct Outcome {
    pub problems: Vec<Problem>,
    /// What is in Recovered since a few days, and why.
    pub recovered: Vec<Problem>,
    /// When to look again, even if nothing happens.
    pub again: Option<Duration>,
    /// Files whose deletion waits for someone to say so.
    pub held: usize,
}

/// What all the work needs.
pub struct Work {
    pub server: Server,
    pub disk: Disk,
    pub settings: Settings,
    /// Whose files these are, for the names of conflicted copies.
    pub person: String,
    /// Where the tray looks.
    pub place: Place,
    records: Mutex<Records>,
}

impl Work {
    pub fn records(&self) -> MutexGuard<'_, Records> {
        self.records.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Gives something another name in its folder, so that it is out of the
    /// way and still easy to find.
    pub fn step_aside(&self, path: &Path, look: &Look) -> Result<PathBuf> {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        for number in 1..100 {
            let new = path.with_file_name(names::conflicted(&name, &self.person, number));
            if self.disk.look(&new)?.is_none() {
                self.disk.rename(path, look, &new)?;
                return Ok(new);
            }
        }
        Err(Error::Unfit("There are too many conflicted copies of it.".into()))
    }
}

const GONE: &str = "Its folder is gone, or isn’t shared with you any more.";

/// Something that failed isn't tried again and again.
struct Later {
    look: Option<Look>,
    rev: i64,
    at: Instant,
    pause: Duration,
    why: String,
}

pub struct Engine {
    pub work: Arc<Work>,
    folder: String,
    missing: HashMap<String, Instant>,
    later: HashMap<String, Later>,
    outcome: Outcome,
    /// What can't be sent before something else is done.
    waiting: Vec<PathBuf>,
    /// What someone said about many deletions, for as long as this goes on.
    /// How many files someone has said may be deleted at once.
    may_delete: usize,
    put_back: bool,
    /// Told how many files are left, now and then.
    pub tell: Box<dyn Fn(usize) + Send>,
}

/// Both sides, as they are in this round.
struct View {
    seen: Seen,
    items: Items,
    synced: AllSynced,
    /// What isn't in the trash, folders before what is in them.
    living: Vec<String>,
    alive: HashSet<String>,
    children: HashMap<String, Vec<String>>,
    by_name: HashMap<(String, String), String>,
}

impl View {
    fn new(seen: Seen, items: Items, synced: AllSynced) -> Self {
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        let mut living = VecDeque::new();
        for item in items.values().filter(|item| item.trashed.is_none()) {
            match &item.parent {
                None => living.push_back(item.id.clone()),
                Some(parent) => children.entry(parent.clone()).or_default().push(item.id.clone()),
            }
        }
        let mut view =
            Self { seen, items, synced, living: vec![], alive: HashSet::new(), children, by_name: HashMap::new() };
        while let Some(id) = living.pop_front() {
            if !view.alive.insert(id.clone()) {
                continue;
            }
            living.extend(view.children.get(&id).into_iter().flatten().cloned());
            let item = &view.items[&id];
            if let Some(parent) = &item.parent {
                view.by_name.insert((parent.clone(), names::key(&item.name)), id.clone());
            }
            view.living.push(id);
        }
        view
    }

    fn item(&self, id: &str) -> Option<&Arc<Item>> {
        self.alive.contains(id).then(|| &self.items[id])
    }

    /// The living item of this name.
    fn named(&self, parent: &str, name: &str) -> Option<&Arc<Item>> {
        self.item(self.by_name.get(&(parent.to_owned(), names::key(name)))?)
    }

    /// Which item the folder is that this is in, if it is one that others can be in.
    fn folder_of(&self, node: usize) -> Option<&str> {
        self.seen.nodes[self.seen.nodes[node].parent].id.as_deref()
    }

    fn learn(&mut self, item: &Item) {
        if let Some(parent) = &item.parent {
            self.by_name.insert((parent.clone(), names::key(&item.name)), item.id.clone());
        }
        self.items.insert(item.id.clone(), Arc::new(item.clone()));
        self.alive.insert(item.id.clone());
    }

    /// Whether something isn't where it was last, here.
    fn is_moved(&self, node: usize) -> bool {
        let Some(id) = &self.seen.nodes[node].id else { return false };
        let was = &self.synced[id];
        self.seen.nodes[node].text() != Some(&was.name) || self.folder_of(node) != was.parent.as_deref()
    }

    /// Whether it can't be told if something is there, as its folder can't be read.
    fn is_unseen(&self, id: &str) -> bool {
        let mut above = self.synced.get(id).and_then(|s| s.parent.clone());
        while let Some(id) = above {
            if self.seen.by_id.get(&id).is_some_and(|node| self.seen.nodes[*node].shut.is_some()) {
                return true;
            }
            above = self.synced.get(&id).and_then(|s| s.parent.clone());
        }
        false
    }

    /// An item and all that was in it here, itself last.
    fn synced_below(&self, id: &str) -> Vec<String> {
        let mut within: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in self.synced.values() {
            within.entry(s.parent.as_deref().unwrap_or_default()).or_default().push(&s.id);
        }
        let mut all = vec![id.to_owned()];
        let mut at = 0;
        while at < all.len() {
            let more: Vec<_> = within.get(all[at].as_str()).into_iter().flatten().map(|id| (*id).to_owned()).collect();
            all.extend(more);
            at += 1;
        }
        all.reverse();
        all
    }

    /// Whether there is something in this folder to send. A folder that only
    /// has things that stay here isn't worth sending; an empty one is.
    fn is_worth_sending(&self, node: usize) -> bool {
        let children = &self.seen.nodes[node].children;
        children.is_empty()
            || children.iter().any(|child| {
                let node = &self.seen.nodes[*child];
                !node.stays && node.shut.is_none() && (node.kind != Kind::Folder || self.is_worth_sending(*child))
            })
    }
}

/// Whether this is a folder in My Files, `mine`, that nobody else sees.
fn is_private_folder(item: &Item, mine: &str) -> bool {
    item.kind == Kind::Folder && item.parent.as_deref() == Some(mine) && item.trashed.is_none() && !item.shared && !item.is_share
}

/// Whether the server has the name that something has here.
fn is_served_as(synced: &Synced) -> bool {
    synced.served.is_empty()
        || names::composed(&synced.name) == synced.served
        || synced.name.contains('~') && {
            let local = names::local(&synced.served, &synced.id);
            local.to_str() == Some(&synced.name) || with_mark(&synced.served, &synced.id) == synced.name
        }
}

/// A name that nothing else has, for when two would have the same.
fn with_mark(name: &str, id: &str) -> String {
    let id: String = id.chars().filter(char::is_ascii_alphanumeric).take(6).collect();
    names::fit(name, &format!("~{id}"))
}

impl Engine {
    /// `folder` is what the folder on the disk is known by.
    pub fn new(server: Server, disk: Disk, records: Records, folder: String, person: String, settings: Settings) -> Self {
        let work = Work { server, disk, settings, person, place: Place::default(), records: Mutex::new(records) };
        Self {
            work: Arc::new(work),
            folder,
            missing: HashMap::new(),
            later: HashMap::new(),
            outcome: Outcome::default(),
            waiting: vec![],
            may_delete: 0,
            put_back: false,
            tell: Box::new(|_| {}),
        }
    }

    /// Works until both sides are the same, but for what has to wait or can't
    /// be done.
    pub async fn settle(&mut self) -> Result<Outcome> {
        {
            let records = self.work.records();
            self.may_delete = records.take_request("delete")?.unwrap_or(0);
            self.put_back = records.take_request("put-back")?.is_some();
        }
        // More rounds than this mean that two are undoing each other's work.
        for _ in 0..500 {
            self.outcome = Outcome::default();
            self.waiting.clear();
            self.work.disk.check(&self.folder)?;
            self.pull().await?;
            self.clear_old(false).await?;
            match self.round().await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(Error::Moved | Error::Busy) => self.again(self.work.settings.quiet),
                Err(e) => return Err(e),
            }
            if self.outcome.again.is_none() && self.outcome.held == 0 {
                for path in std::mem::take(&mut self.waiting) {
                    self.problem(&path, "It waits for another one to give up its name.");
                }
            }
            if self.outcome.again.is_none() && self.outcome.problems.is_empty() {
                self.tidy(Duration::ZERO)?;
            }
            self.outcome.problems.sort();
            self.outcome.problems.dedup();
            self.outcome.recovered = self.lately_recovered()?;
            return Ok(std::mem::take(&mut self.outcome));
        }
        tracing::warn!("this doesn’t come to an end; waiting for a while");
        self.outcome.again = Some(Duration::from_secs(60));
        Ok(std::mem::take(&mut self.outcome))
    }

    async fn round(&mut self) -> Result<bool> {
        let mut view = self.view()?;
        Ok(self.send_folders(&mut view).await? || self.follow(&mut view).await? || self.contents(&mut view).await?)
    }

    fn view(&self) -> Result<View> {
        let (items, synced) = {
            let records = self.work.records();
            (records.items.clone(), records.synced.clone())
        };
        let seen = seen::look(&self.work.disk, &synced, &items)?;
        let mut view = View::new(seen, items, synced);
        // A folder that was made anew in its old place is known by that from
        // now on. For files that is noted along with their contents.
        for node in view.seen.nodes.iter().filter(|node| node.kind.is_folder()) {
            let Some(id) = node.id.as_ref().filter(|id| view.alive.contains(*id)) else { continue };
            if !view.synced[id].is_same_one(&node.look) {
                let mut now = Synced::clone(&view.synced[id]);
                now.looks(&node.look);
                self.work.records().note(now.clone())?;
                view.synced.insert(id.clone(), Arc::new(now));
            }
        }
        self.dress_folders(&mut view)?;
        Ok(view)
    }

    /// Nothing can be added to a folder that may only be viewed, or go from
    /// it. Many programs save by putting a new file in the place of the old
    /// one, so it isn't enough that the files are read-only.
    fn dress_folders(&self, view: &mut View) -> Result<()> {
        let (mut viewed, mut changed) = (vec![], vec![]);
        for node in view.seen.nodes.iter().skip(1).filter(|node| node.kind.is_folder() && node.shut.is_none()) {
            let Some(id) = &node.id else { continue };
            // Something new that can't be sent, perhaps from when they could
            // still change this. They have to be able to take it out.
            let has_theirs = || node.children.iter().any(|child| view.seen.nodes[*child].id.is_none() || view.is_moved(*child));
            let is_viewed = match view.item(id) {
                Some(item) => !item.is_editable() && !has_theirs(),
                // It is about to go.
                None => view.synced[id].viewed,
            };
            let note = |viewed: bool| {
                let now = Synced { viewed, ..Synced::clone(&view.synced[id]) };
                self.work.records().note(now.clone()).map(|()| (id.clone(), Arc::new(now)))
            };
            // Noted first, so that one that is read-only for this is always
            // known.
            let mut now = None;
            if is_viewed && !view.synced[id].viewed {
                now = Some(note(true)?);
            }
            let done = if is_viewed == node.look.is_writable() && (is_viewed || view.synced[id].viewed) {
                self.work.disk.allow_entries(&node.path, !is_viewed)
            } else {
                Ok(())
            };
            match done {
                Err(e) if e.is_general() => return Err(e),
                Err(e) => tracing::info!("who may change {} isn’t right yet: {e}", node.path.display()),
                Ok(()) if !is_viewed && view.synced[id].viewed => now = Some(note(false)?),
                Ok(()) => {}
            }
            viewed.extend(is_viewed.then_some(node.look.inode));
            changed.extend(now);
        }
        view.synced.extend(changed);
        self.work.disk.set_viewed(viewed.into_iter());
        Ok(())
    }

    fn again(&mut self, after: Duration) {
        let after = after.max(Duration::from_millis(20));
        self.outcome.again = Some(self.outcome.again.map_or(after, |again| again.min(after)));
    }

    fn problem(&mut self, path: &Path, why: impl Into<String>) {
        self.outcome.problems.push(Problem { path: path.display().to_string(), why: why.into() });
    }

    /// Deals with what went wrong with one thing. What concerns everything is
    /// passed on.
    fn failed(&mut self, key: &str, path: &Path, look: Option<Look>, rev: i64, error: Error) -> Result<()> {
        if error.is_general() {
            return Err(error);
        }
        match error {
            Error::Moved | Error::Busy => self.again(self.work.settings.quiet),
            // The server knows better, and tells in the next round.
            Error::Refused(r) if ["not_found", "changed", "cycle", "upload_gone", "name_taken"].contains(&r.code.as_str()) => {
                tracing::debug!("{}: {}", path.display(), r.message);
                self.again(self.work.settings.quiet);
            }
            // Finding this out again costs nothing, and someone may just have
            // put it right.
            Error::Unfit(why) if !key.starts_with("contents:") => self.problem(path, why),
            error => {
                let why = error.to_string();
                tracing::info!("{}: {why}", path.display());
                let pause = self.later.get(key).map_or(Duration::from_secs(60), |last| (last.pause * 2).min(Duration::from_secs(3600)));
                self.later.insert(key.to_owned(), Later { look, rev, at: Instant::now() + pause, pause, why: why.clone() });
                self.problem(path, why);
            }
        }
        Ok(())
    }

    /// Whether this failed a while ago and nothing about it has changed. It
    /// still is a problem then.
    fn is_later(&mut self, key: &str, path: &Path, look: Option<Look>, rev: i64) -> bool {
        let Some(later) = self.later.get(key) else { return false };
        if later.look != look || later.rev != rev {
            self.later.remove(key);
            return false;
        }
        let (left, why) = (later.at.saturating_duration_since(Instant::now()), later.why.clone());
        if left.is_zero() {
            return false;
        }
        self.again(left);
        self.problem(path, why);
        true
    }

    // MARK: What the server has

    async fn pull(&mut self) -> Result<()> {
        let Some(mut cursor) = self.work.records().get("cursor")? else { return self.pull_all(None).await };
        loop {
            let news = match self.work.server.changes(&cursor).await {
                Err(e) if e.is("cursor_expired") => return Box::pin(self.pull_all(Some(cursor))).await,
                news => news?,
            };
            cursor.clone_from(&news.cursor);
            let is_done = !news.more;
            let mut unlisted = vec![];
            {
                let mut records = self.work.records();
                for item in news.changed.iter().filter(|item| item.kind.is_folder() && item.trashed.is_none()) {
                    // One that was out of sight may have things in it that
                    // nobody tells of.
                    if !records.items.get(&item.id).is_some_and(|known| known.trashed.is_none()) {
                        unlisted.push(item.id.clone());
                    }
                }
                records.learn(news.changed, &news.deleted, &unlisted, Some(&cursor))?;
            }
            if !is_done {
                continue;
            }
            let unlisted = self.work.records().unlisted()?;
            if unlisted.is_empty() {
                return Ok(());
            }
            for folder in unlisted {
                let found = list_below(&self.work.server, vec![folder.clone()]).await?;
                let mut records = self.work.records();
                records.learn(found, &[], &[], None)?;
                records.is_listed(&folder)?;
            }
            // Something may have moved from one folder to another in between.
        }
    }

    /// Asks for everything, at first or after a long time.
    async fn pull_all(&mut self, last: Option<String>) -> Result<()> {
        let tops = self.work.server.tops().await?;
        let cursor = tops.cursor.ok_or_else(|| Error::Offline("it didn’t answer as expected".into()))?;
        let folders = tops.items.iter().filter(|item| item.kind.is_folder()).map(|item| item.id.clone()).collect();
        let below = list_below(&self.work.server, folders).await?;
        let items: Items = tops.items.into_iter().chain(below).map(|item| (item.id.clone(), Arc::new(item))).collect();
        {
            let mut records = self.work.records();
            // The first part of a cursor changes when the server is restored
            // from a backup.
            if last.is_some_and(|last| last.split('-').next() != cursor.split('-').next()) {
                tracing::warn!("the server was restored from a backup: comparing everything");
                reconsider(&mut records, &items)?;
            }
            records.learn_all(items, &cursor)?;
        }
        Box::pin(self.pull()).await
    }

    /// For what turns out not to be as it was thought to be.
    async fn ask_about(&mut self, id: &str) -> Result<()> {
        match self.work.server.item(id).await {
            // The next round hears of that.
            Err(e) if e.is("not_found") => Ok(()),
            item => self.work.records().learn(vec![item?], &[], &[], None),
        }
    }

    // MARK: Old versions

    /// Throws away what was replaced or removed a while ago. If someone has
    /// written to it since, it comes back as a file of its own.
    /// With `all`, whatever may still be written to comes back too.
    pub async fn clear_old(&mut self, all: bool) -> Result<()> {
        let (kept, work) = (self.work.records().kept()?, self.work.clone());
        let disk = &work.disk;
        let mut soonest = None;
        for old in &kept {
            let age = Duration::from_nanos(crate::disk::now().saturating_sub(old.at).unsigned_abs());
            if age < self.work.settings.aside && !all {
                let left = self.work.settings.aside - age;
                soonest = Some(soonest.map_or(left, |s: Duration| s.min(left)));
                continue;
            }
            let Some(look) = disk.look_aside(&old.aside)?.filter(|look| look.inode == old.inode) else {
                // It didn't come to that. What was to take its place may be
                // left.
                disk.clear_aside(&old.aside)?;
                self.work.records().end_kept(&old.aside)?;
                continue;
            };
            let is_same = match &old.tree {
                Some(tree) => crate::disk::fingerprint(&disk.tree_aside(&old.aside)?) == *tree,
                None => (look.size, look.modified) == (old.size, old.modified),
            };
            let is_idle = look.what != crate::disk::What::File || disk.is_idle_aside(&old.aside)?;
            if !is_idle && !all {
                // Whoever writes to it isn't done.
                soonest = Some(self.work.settings.aside);
                continue;
            }
            if is_same && is_idle {
                disk.clear_aside(&old.aside)?;
            } else {
                let name = names::conflicted(&old.name, &self.work.person, 1);
                tracing::warn!("a program wrote to “{}” after it was replaced: it comes back as “{name}”", old.name);
                self.bring_back(&old.aside, old.parent.as_deref(), &name, all).await?;
            }
            self.work.records().end_kept(&old.aside)?;
        }
        if let Some(soonest) = soonest {
            self.again(soonest);
        }
        self.tidy(Duration::from_secs(24 * 3600))
    }

    /// Removes what is left of downloads that were cut off. What was replaced
    /// goes only when its time has come.
    fn tidy(&self, age: Duration) -> Result<()> {
        for (name, look) in self.work.disk.list_aside()? {
            let name = name.to_string_lossy();
            if !name.starts_with("old-") && look.quiet_for() >= age {
                self.work.disk.clear_aside(&name)?;
            }
        }
        Ok(())
    }

    async fn bring_back(&mut self, aside: &str, parent: Option<&str>, name: &str, leaving: bool) -> Result<()> {
        let mut is_recovered = false;
        let folder = parent.and_then(|id| self.place_of(id)).filter(|path| self.work.disk.look(path).is_ok_and(|look| look.is_some()));
        let folder = match folder {
            Some(folder) => folder,
            // Sign-out can run offline. Nothing here will be uploaded again.
            None if leaving => PathBuf::new(),
            None => {
                is_recovered = true;
                self.recovered().await?
            }
        };
        for number in 1..100 {
            let name = if number > 1 { names::fit(name, &format!(" {number}")) } else { name.to_owned() };
            let path = folder.join(name);
            match self.work.disk.put(aside, &path) {
                Err(Error::Moved) => {}
                Ok(_) if is_recovered => {
                    self.note_recovered(&path, GONE.into())?;
                    return self.unlock(&path);
                }
                done => return done.map(drop),
            }
        }
        Err(Error::Stop("A changed file can’t be brought back: all names for it are taken.".into()))
    }

    /// Where something was last.
    fn place_of(&self, id: &str) -> Option<PathBuf> {
        let records = self.work.records();
        let (mut names, mut at) = (vec![], Some(id.to_owned()));
        while let Some(id) = &at {
            let synced = records.synced.get(id)?;
            names.push(synced.name.clone());
            at.clone_from(&synced.parent);
        }
        Some(names.iter().rev().collect())
    }

    /// The folder for changes to what is gone, or may only be viewed. The Mac
    /// app has the same.
    async fn recovered(&mut self) -> Result<PathBuf> {
        let mine = {
            let records = self.work.records();
            let mine = records.items.values().find(|item| item.parent.is_none() && item.kind == Kind::Space && !item.shared);
            mine.and_then(|mine| records.synced.get(&mine.id)).cloned().ok_or(Error::Moved)?
        };
        let root = Path::new(&mine.name);
        if !self.work.disk.look(root)?.is_some_and(|look| mine.is_same_one(&look)) {
            return Err(Error::Moved);
        }
        for number in 1..=1000 {
            let name = if number == 1 { "Recovered".to_owned() } else { format!("Recovered {number}") };
            let mut path = root.join(&name);
            // The name alone doesn't tell us who can see the folder. Check
            // both the current server item and its identity on this disk.
            if let Some(look) = self.work.disk.look(&path)? {
                let known = {
                    let records = self.work.records();
                    records.synced.values().find(|s| s.parent.as_ref() == Some(&mine.id) && s.name == name && s.is_same_one(&look)).cloned()
                };
                let Some(known) = known.filter(|s| s.kind == Kind::Folder) else { continue };
                let item = match self.work.server.item(&known.id).await {
                    Err(e) if e.is("not_found") => continue,
                    answer => answer?,
                };
                if !is_private_folder(&item, &mine.id) {
                    continue;
                }
                if !self.work.disk.look(&path)?.is_some_and(|look| known.is_same_one(&look)) {
                    return Err(Error::Moved);
                }
            } else {
                let item = match self.work.server.make_folder(&mine.id, &name, crate::disk::now() / 1_000_000).await {
                    // Another device may have made it just now. One that was
                    // here before is moving or being deleted.
                    Err(Error::Refused(r)) if r.code == "name_taken" => match r.item {
                        Some(there) if is_private_folder(&there, &mine.id) && !self.work.records().synced.contains_key(&there.id) => *there,
                        _ => continue,
                    },
                    answer => answer?,
                };
                // The server may have it in capitals, say.
                let name = names::local(&item.name, &item.id).to_string_lossy().into_owned();
                path = root.join(&name);
                if self.work.disk.look(&path)?.is_some() {
                    continue;
                }
                let look = self.work.disk.make_folder(&path)?;
                let synced = Synced::new(&item, &name, &look);
                let mut records = self.work.records();
                let is_known = records.items.get(&item.id).is_some_and(|known| known.trashed.is_none());
                let unlisted = if is_known { vec![] } else { vec![item.id.clone()] };
                records.learn(vec![item], &[], &unlisted, None)?;
                records.note(synced)?;
            }
            return Ok(path);
        }
        Err(Error::Unfit("Couldn’t find a private folder for recovered files.".into()))
    }

    fn note_recovered(&self, path: &Path, why: String) -> Result<()> {
        let recovered = Recovered { path: path.display().to_string(), why, at: crate::disk::now() };
        self.work.records().note_recovered(&recovered)
    }

    /// What still is where it was put, and hasn't been told of for long.
    fn lately_recovered(&self) -> Result<Vec<Problem>> {
        const LONG: i64 = 7 * 86_400_000_000_000;
        let (all, mut lately) = (self.work.records().recovered()?, vec![]);
        for one in all {
            if crate::disk::now() - one.at < LONG && self.work.disk.look(Path::new(&one.path))?.is_some() {
                lately.push(Problem { path: one.path.clone(), why: one.why.clone() });
            } else {
                self.work.records().end_recovered(&one.path)?;
            }
        }
        lately.sort();
        Ok(lately)
    }

    /// Lets someone change what is theirs now. It was read-only as they may
    /// only view the original.
    fn unlock(&self, path: &Path) -> Result<()> {
        let done = match self.work.disk.look(path)? {
            Some(look) if look.what == What::Folder => package::allow_changes(&self.work, path, true),
            Some(look) if look.what == What::File && !look.is_writable() => self.work.disk.set_mode(path, &look, look.mode | 0o200).map(drop),
            _ => Ok(()),
        };
        match done {
            // It is all there, and they can do this themselves.
            Err(e) if !e.is_general() => {
                tracing::info!("{} may still be read-only: {e}", path.display());
                Ok(())
            }
            done => done,
        }
    }

    /// Moves something to where it isn't in anyone's way, with its changes.
    /// It is there as its folder is gone, or may only be viewed.
    async fn recover(&mut self, path: &Path, look: &Look, is_gone: bool) -> Result<()> {
        let (folder, name) = (self.recovered().await?, path.file_name().unwrap_or_default());
        tracing::warn!("{} was changed here, but can’t be sent: it goes to “{}”", path.display(), folder.display());
        let mut new = folder.join(name);
        if self.work.disk.look(&new)?.is_some() {
            let name = name.to_string_lossy();
            let free = (1..1000).map(|n| folder.join(names::conflicted(&name, &self.work.person, n)));
            new = free.into_iter().find(|path| self.work.disk.look(path).is_ok_and(|look| look.is_none())).ok_or(Error::Moved)?;
        }
        self.work.disk.rename(path, look, &new)?;
        let top = path.iter().next().unwrap_or_default().to_string_lossy();
        self.note_recovered(&new, if is_gone { GONE.into() } else { format!("You may only view “{top}”. This is your version.") })?;
        self.unlock(&new)
    }

    // MARK: Folders, from here to there

    async fn send_folders(&mut self, view: &mut View) -> Result<bool> {
        let mut progress = false;
        let mut stuck = vec![];
        for at in 1..view.seen.nodes.len() {
            let node = &view.seen.nodes[at];
            if node.stays || node.inside {
                continue;
            }
            if let Some(why) = node.shut.clone() {
                let path = node.path.clone();
                self.problem(&path, why);
                continue;
            }
            // Everything in a folder that the server doesn't have waits for it.
            if node.parent != 0 && !view.folder_of(at).is_some_and(|id| view.alive.contains(id)) {
                continue;
            }
            let (path, look) = (node.path.clone(), node.look);
            let key = format!("place:{}", path.display());
            let rev = node.id.as_ref().and_then(|id| view.item(id)).map_or(0, |item| item.content_rev);
            if self.is_later(&key, &path, Some(look), rev) {
                continue;
            }
            let done = match node.id.is_some() {
                true => self.send_move(view, at, &mut stuck).await,
                false => self.send_new(view, at, &mut stuck).await,
            };
            match done {
                Ok(Step::Nothing) => {}
                Ok(Step::Done) => progress = true,
                // The disk isn't as it was seen any more.
                Ok(Step::Stop) => return Ok(true),
                Err(e) => self.failed(&key, &path, Some(look), rev, e)?,
            }
        }
        if !progress {
            // One wants the name of another that can't move away yet, as when
            // two swap names. The other one has to let go first.
            for (path, id) in stuck {
                let (item, synced) = (&view.items[&id], view.synced[&id].clone());
                let name = with_mark(&synced.name, &id);
                if item.name == name || !item.is_editable() {
                    self.problem(&path, "It waits for another one to give up its name.");
                    continue;
                }
                let item = self.work.server.update(&id, &json!({ "name": name })).await?;
                let mut records = self.work.records();
                records.note(Synced { served: item.name.clone(), ..Synced::clone(&synced) })?;
                records.learn(vec![item], &[], &[], None)?;
                return Ok(true);
            }
        }
        Ok(progress || self.send_deletions(view).await?)
    }

    /// Something that both sides know, and that may have been moved here.
    async fn send_move(&mut self, view: &mut View, at: usize, stuck: &mut Vec<(PathBuf, String)>) -> Result<Step> {
        let node = &view.seen.nodes[at];
        let (id, path, look) = (node.id.clone().unwrap(), node.path.clone(), node.look);
        let Some(item) = view.item(&id).cloned() else { return Ok(Step::Nothing) };
        let was = view.synced[&id].clone();
        if item.kind == Kind::Link {
            let step = self.send_target(view, at, &item, &was).await?;
            if step != Step::Nothing {
                return Ok(step);
            }
        }
        let is_moved = view.is_moved(at);
        // What someone has at the top is put back by `follow`.
        if item.parent.is_none() || !is_moved && is_served_as(&was) {
            return Ok(Step::Nothing);
        }
        let Some(name) = view.seen.nodes[at].text().map(str::to_owned) else {
            return Err(Error::Unfit("Its name isn’t text.".into()));
        };
        let Some(parent) = view.folder_of(at).map(str::to_owned) else {
            return Err(Error::Unfit("Only what is in one of the folders here is synced.".into()));
        };
        let mut is_renamed = was.name != name || !is_served_as(&was);
        let mut patch = json!({});
        if was.parent.as_ref() != Some(&parent) && item.parent.as_ref() != Some(&parent) {
            patch["parent"] = json!(parent);
        }
        if is_renamed && item.name != names::composed(&name) {
            patch["name"] = json!(names::composed(&name));
        }
        // It may have come to the same on both sides.
        let is_new = patch.as_object().is_some_and(|patch| !patch.is_empty());
        let item = if is_new {
            let mut answer = self.work.server.update(&id, &patch).await;
            if answer.as_ref().is_err_and(|e| e.is("name_taken")) && !is_renamed && item.name != names::composed(&name) {
                // It was given another name there, which is taken where it
                // goes. The one that it has here isn't.
                is_renamed = true;
                patch["name"] = json!(names::composed(&name));
                answer = self.work.server.update(&id, &patch).await;
            }
            match answer {
                Err(Error::Refused(r)) if r.code == "name_taken" => {
                    if patch.get("parent").is_none() && item.parent.as_ref() != Some(&parent) {
                        // Someone moved it to where this name is taken. Only
                        // one of the two can be had, and that is the move.
                        // Without the name that the server has, `follow` does it.
                        self.work.records().note(Synced { name, served: String::new(), ..Synced::clone(&was) })?;
                        return Ok(Step::Stop);
                    }
                    let taken = r.item.map(|item| item.id).or_else(|| view.named(&parent, &name).map(|item| item.id.clone()));
                    let taken = taken.unwrap_or_default();
                    if view.synced.contains_key(&taken) {
                        let blocker = view.seen.by_id.get(&taken).copied();
                        if blocker.is_some_and(|node| !view.is_moved(node)) {
                            return Err(clash(&view.items[&taken].name));
                        }
                        if blocker.is_some() {
                            stuck.push((path, taken));
                        } else {
                            // It is deleted soon.
                            self.again(self.work.settings.quiet);
                        }
                        return Ok(Step::Nothing);
                    }
                    // Another one has just got this name elsewhere.
                    self.work.step_aside(&path, &look)?;
                    return Ok(Step::Stop);
                }
                Err(Error::Refused(r)) if r.code == "forbidden" => {
                    // It may not leave, or not go there. So it stays where it
                    // was, and what is here is a copy.
                    tracing::info!("{}: {}", path.display(), r.message);
                    let all = view.synced_below(&id);
                    for id in all.iter().filter(|id| view.synced.get(*id).is_some_and(|synced| synced.viewed)) {
                        if let Some(at) = view.seen.by_id.get(id) {
                            self.unlock(&view.seen.nodes[*at].path)?;
                        }
                    }
                    self.forget(&all)?;
                    return Ok(Step::Stop);
                }
                Err(Error::Refused(r)) if r.code == "cycle" => return self.untangle(view, at),
                item => item?,
            }
        } else {
            Item::clone(&item)
        };
        let served = if is_renamed { item.name.clone() } else { was.served.clone() };
        let now = Synced { parent: Some(parent), name, served, ..Synced::clone(&was) };
        view.learn(&item);
        view.synced.insert(id, Arc::new(now.clone()));
        let mut records = self.work.records();
        records.note(now)?;
        records.learn(vec![item], &[], &[], None)?;
        Ok(Step::Done)
    }

    /// This went into a folder here that someone else moved into this one. The
    /// server's order counts. So this leaves that folder, and then goes where
    /// the server has it.
    fn untangle(&mut self, view: &View, at: usize) -> Result<Step> {
        let mut top = at;
        while view.seen.nodes[top].parent != 0 {
            top = view.seen.nodes[top].parent;
            if view.is_moved(top) {
                // The server hears of this one first.
                self.again(self.work.settings.quiet);
                return Ok(Step::Nothing);
            }
        }
        let (node, space) = (&view.seen.nodes[at], &view.seen.nodes[top]);
        let (Some(id), Some(parent)) = (node.id.clone(), space.id.clone()) else { return Ok(Step::Nothing) };
        let was = &view.synced[&id];
        let name = with_mark(&was.name, &id);
        self.work.disk.rename(&node.path, &node.look, &space.path.join(&name))?;
        // Without the name that the server has, it is one to be moved.
        self.work.records().note(Synced { parent: Some(parent), name, served: String::new(), ..Synced::clone(was) })?;
        Ok(Step::Stop)
    }

    async fn send_target(&mut self, view: &View, at: usize, item: &Item, was: &Synced) -> Result<Step> {
        let node = &view.seen.nodes[at];
        if was.is_as(&node.look) {
            return Ok(Step::Nothing);
        }
        let target = self.work.disk.target(&node.path)?;
        let mut now = was.clone();
        now.looks(&node.look);
        if Some(&target) == was.target.as_ref() {
            // Only touched. Noting that isn't a step.
            self.work.records().note(now)?;
            return Ok(Step::Nothing);
        }
        if item.target != was.target && item.target.as_ref() != Some(&target) {
            self.forget(std::slice::from_ref(&item.id))?;
            self.work.step_aside(&node.path, &node.look)?;
            return Ok(Step::Stop);
        }
        now.target = Some(target.clone());
        if item.target.as_ref() != Some(&target) {
            // The server refuses if someone was faster.
            let patch = json!({ "target": target, "base": item.content_rev, "seen": item.meta_rev });
            match self.work.server.update(&item.id, &patch).await {
                Err(e) if e.is("changed") => {
                    self.ask_about(&item.id).await?;
                    return Ok(Step::Stop);
                }
                Err(e) if e.is("forbidden") => {
                    self.recover(&node.path, &node.look, false).await?;
                    self.forget(std::slice::from_ref(&item.id))?;
                    return Ok(Step::Stop);
                }
                item => self.work.records().learn(vec![item?], &[], &[], None)?,
            }
        }
        self.work.records().note(now)?;
        Ok(Step::Stop)
    }

    /// Something that only this computer has. Files and packages come later.
    async fn send_new(&mut self, view: &mut View, at: usize, stuck: &mut Vec<(PathBuf, String)>) -> Result<Step> {
        let node = &view.seen.nodes[at];
        let (path, look, kind) = (node.path.clone(), node.look, node.kind);
        let Some(name) = node.text().map(str::to_owned) else { return Err(Error::Unfit("Its name isn’t text.".into())) };
        let Some(parent) = view.folder_of(at).map(str::to_owned) else {
            // What is at the top may be on its way to its place.
            if view.items.values().any(|item| item.parent.is_none() && item.name == name && !view.synced.contains_key(&item.id)) {
                return self.adopt_top(view, at, &name);
            }
            return Err(Error::Unfit("Only what is in one of the folders here is synced.".into()));
        };
        if let Some(there) = view.named(&parent, &name).cloned() {
            if view.synced.contains_key(&there.id) {
                let holder = view.seen.by_id.get(&there.id);
                let was = &view.synced[&there.id];
                if there.parent != was.parent || there.name != was.served {
                    // It gets this name here only now, and `follow` makes
                    // room. Unless it was moved here as well: that comes
                    // first, and may be into this very folder.
                    if holder.is_some_and(|node| view.is_moved(*node)) {
                        stuck.push((path.clone(), there.id.clone()));
                    }
                    self.waiting.push(path);
                    return Ok(Step::Nothing);
                }
                if holder.is_some_and(|node| !view.is_moved(*node)) {
                    return Err(clash(&there.name));
                }
                if holder.is_some() {
                    // It is moving away, perhaps into this very folder.
                    stuck.push((path, there.id.clone()));
                } else {
                    // It is deleted soon.
                    self.waiting.push(path);
                }
                return Ok(Step::Nothing);
            }
            if there.name != names::composed(&name) {
                return Err(clash(&there.name));
            }
            let is_same = match (kind, there.kind) {
                (Kind::Folder, Kind::Folder) => true,
                (Kind::Link, Kind::Link) => Some(self.work.disk.target(&path)?) == there.target,
                // These are compared when it is their turn.
                (Kind::File, Kind::File) | (Kind::Package, Kind::Package) => return Ok(Step::Nothing),
                _ => false,
            };
            if !is_same {
                self.work.step_aside(&path, &look)?;
                return Ok(Step::Stop);
            }
            self.is_now(view, at, Synced::new(&there, &name, &look))?;
            return Ok(Step::Done);
        }
        let item = match kind {
            Kind::Folder if view.is_worth_sending(at) => {
                self.work.server.make_folder(&parent, &names::composed(&name), look.modified / 1_000_000).await?
            }
            Kind::Link => {
                if look.quiet_for() < self.work.settings.quiet {
                    self.again(self.work.settings.quiet);
                    return Ok(Step::Nothing);
                }
                self.work.server.make_link(&parent, &names::composed(&name), &self.work.disk.target(&path)?).await?
            }
            _ => return Ok(Step::Nothing),
        };
        view.learn(&item);
        self.work.records().learn(vec![item.clone()], &[], &[], None)?;
        self.is_now(view, at, Synced::new(&item, &name, &look))?;
        Ok(Step::Done)
    }

    fn adopt_top(&mut self, view: &mut View, at: usize, name: &str) -> Result<Step> {
        let top = view.items.values().find(|item| item.parent.is_none() && item.name == name && !view.synced.contains_key(&item.id));
        let Some(top) = top.cloned() else { return Ok(Step::Nothing) };
        let node = &view.seen.nodes[at];
        if node.kind != Kind::Folder || !top.kind.is_folder() {
            self.work.step_aside(&node.path, &node.look)?;
            return Ok(Step::Stop);
        }
        let look = node.look;
        self.is_now(view, at, Synced::new(&top, name, &look))?;
        Ok(Step::Done)
    }

    fn is_now(&self, view: &mut View, at: usize, synced: Synced) -> Result<()> {
        view.seen.nodes[at].id = Some(synced.id.clone());
        view.seen.by_id.insert(synced.id.clone(), at);
        view.synced.insert(synced.id.clone(), Arc::new(synced.clone()));
        self.work.records().note(synced)
    }

    fn forget(&self, ids: &[String]) -> Result<()> {
        let mut records = self.work.records();
        ids.iter().try_for_each(|id| records.forget(id))
    }

    // MARK: Deletions

    async fn send_deletions(&mut self, view: &View) -> Result<bool> {
        let missing: HashSet<&str> =
            view.synced.keys().filter(|id| !view.seen.by_id.contains_key(*id) && !view.is_unseen(id)).map(String::as_str).collect();
        self.missing.retain(|id, _| missing.contains(id.as_str()));
        if missing.is_empty() {
            return Ok(false);
        }
        if view.seen.restless {
            self.again(self.work.settings.quiet);
            return Ok(false);
        }
        // Many programs move something away for a moment when they save.
        let (now, quiet) = (Instant::now(), self.work.settings.quiet);
        let mut ripe = HashSet::new();
        let mut wait: Option<Duration> = None;
        for id in &missing {
            let age = now - *self.missing.entry((*id).to_owned()).or_insert(now);
            if age >= quiet {
                ripe.insert(*id);
            } else {
                wait = Some(wait.map_or(quiet - age, |w| w.max(quiet - age)));
            }
        }
        if let Some(wait) = wait {
            self.again(wait);
        }
        let mut forget = vec![];
        let mut delete = vec![];
        let mut files = 0;
        let mut covered: HashSet<&str> = HashSet::new();
        for id in view.living.iter().filter(|id| ripe.contains(id.as_str())) {
            let item = &view.items[id];
            if covered.contains(id.as_str()) {
                continue;
            }
            // A space can't be deleted from here. So it comes back, whole.
            if item.parent.is_none() {
                let below = view.synced_below(id);
                covered.extend(below.iter().filter_map(|id| missing.get(id.as_str())));
                forget.extend(below.into_iter().filter(|id| missing.contains(id.as_str())));
                continue;
            }
            match can_go(view, &ripe, id) {
                Fate::Go(count) if item.is_editable() => {
                    files += count;
                    delete.push(id.clone());
                    covered.extend(below(view, id));
                }
                // Changed there since, or not theirs to delete: it comes back.
                Fate::Go(_) | Fate::Stay => forget.push(id.clone()),
                Fate::Wait => {}
            }
        }
        // Neither side has these any more.
        let gone: Vec<_> = missing.iter().filter(|id| !view.alive.contains(**id)).map(|id| (*id).to_owned()).collect();
        forget.extend(gone);
        if self.put_back {
            forget.extend(delete.drain(..).flat_map(|id| view.synced_below(&id)).filter(|id| missing.contains(id.as_str())));
            files = 0;
        }
        self.forget(&forget)?;
        // A yes is for as many as were shown. If it is more by now, that is asked.
        if files >= self.work.settings.many && files > self.may_delete {
            self.outcome.held = files;
            return Ok(!forget.is_empty());
        }
        // This is noted before the server hears of it. After a crash in between,
        // what is here again could be taken for what is deleted there, and be
        // removed: a file that was moved over another one, or away and back.
        for id in delete.iter().flat_map(|id| view.synced_below(id)).filter(|id| missing.contains(id.as_str())) {
            self.work.records().amend(&id, Synced::let_go)?;
        }
        let mut progress = !forget.is_empty();
        for id in delete {
            let place = self.place_of(&id).unwrap_or_default();
            // The very last look: it can be back by now. What was seen there
            // before is another one that has its name.
            let is_other = |look: &Look| view.seen.nodes.iter().any(|node| node.look.inode == look.inode && node.path == place);
            if self.work.disk.look(&place)?.is_some_and(|look| look.what == view.synced[&id].what() && !is_other(&look)) {
                self.again(quiet);
                continue;
            }
            // Only what was seen may go. If someone changed it just now, it stays.
            let item = &view.items[&id];
            let patch = json!({ "trashed": true, "base": item.content_rev, "seen": item.meta_rev });
            match self.work.server.update(&id, &patch).await {
                Err(e) if e.is("changed") => {
                    self.ask_about(&id).await?;
                    return Ok(true);
                }
                Ok(item) => {
                    self.forget(&view.synced_below(&id).into_iter().filter(|id| missing.contains(id.as_str())).collect::<Vec<_>>())?;
                    self.work.records().learn(vec![item], &[], &[], None)?;
                    progress = true;
                }
                Err(e) if e.is("forbidden") => {
                    self.forget(&view.synced_below(&id).into_iter().filter(|id| missing.contains(id.as_str())).collect::<Vec<_>>())?;
                    progress = true;
                }
                Err(e) => self.failed(&format!("delete:{id}"), &place, None, 0, e)?,
            }
        }
        Ok(progress)
    }

    // MARK: Folders, from there to here

    async fn follow(&mut self, view: &mut View) -> Result<bool> {
        if self.remove_gone(view).await? {
            return Ok(true);
        }
        let mut progress = false;
        let mut paths: HashMap<String, PathBuf> = view.seen.by_id.iter().map(|(id, at)| (id.clone(), view.seen.nodes[*at].path.clone())).collect();
        let mut stuck = vec![];
        for id in view.living.clone() {
            let item = view.items[&id].clone();
            let folder = match &item.parent {
                None => PathBuf::new(),
                Some(parent) => match paths.get(parent) {
                    Some(path) if view.seen.by_id.get(parent).is_none_or(|at| view.seen.nodes[*at].shut.is_none()) => path.clone(),
                    // It waits for its folder.
                    _ => continue,
                },
            };
            let done = match view.seen.by_id.get(&id).copied() {
                Some(at) => self.follow_move(view, at, &item, &folder, &mut stuck),
                None if view.synced.contains_key(&id) => Ok(Step::Nothing),
                None => self.follow_new(view, &item, &folder, &mut stuck).map(|made| match made {
                    Some(path) => {
                        paths.insert(id.clone(), path);
                        Step::Done
                    }
                    None => Step::Nothing,
                }),
            };
            match done {
                Ok(Step::Nothing) => {}
                Ok(Step::Done) => progress = true,
                Ok(Step::Stop) => return Ok(true),
                Err(e) => self.failed(&format!("follow:{id}"), &folder.join(&item.name), None, item.content_rev, e)?,
            }
        }
        if !progress && let Some(&at) = stuck.iter().find(|at| !view.synced[view.seen.nodes[**at].id.as_ref().unwrap()].served.is_empty()) {
            // Two that get each other's names: one has to let go first.
            let node = &view.seen.nodes[at];
            let id = node.id.clone().unwrap_or_default();
            let was = view.synced[&id].clone();
            let name = with_mark(&was.name, &id);
            let mut now = Synced { name: name.clone(), served: String::new(), ..Synced::clone(&was) };
            let look = self.work.disk.rename(&node.path, &node.look, &node.path.with_file_name(&name))?;
            if was.is_as(&node.look) {
                now.looks(&look);
            }
            self.work.records().note(now)?;
            return Ok(true);
        }
        Ok(progress)
    }

    /// Something that both sides know, and that may have been moved there.
    fn follow_move(&mut self, view: &View, at: usize, item: &Item, folder: &Path, stuck: &mut Vec<usize>) -> Result<Step> {
        let node = &view.seen.nodes[at];
        let was = &view.synced[&item.id];
        if item.kind == Kind::Link && item.target != was.target && was.is_as(&node.look) {
            return self.follow_target(node.path.clone(), node.look, item, was);
        }
        let is_moved_here = view.is_moved(at);
        let is_moved_there = item.parent != was.parent || item.name != was.served;
        if !is_moved_there && !(is_moved_here && item.parent.is_none()) || is_moved_here && item.parent.is_some() {
            return Ok(Step::Nothing);
        }
        if !names::is_safe(&item.name) {
            return Err(Error::Unfit("It has a name that this computer can’t have.".into()));
        }
        let name = if item.name == was.served { was.name.clone() } else { names::local(&item.name, &item.id).to_string_lossy().into_owned() };
        let mut to = folder.join(&name);
        let mut now = Synced { parent: item.parent.clone(), name, served: item.name.clone(), ..Synced::clone(was) };
        if to != node.path && self.work.disk.look(&to)?.is_some() {
            let other = view.seen.nodes.iter().position(|node| node.path == to);
            match other.map(|other| (other, &view.seen.nodes[other])) {
                Some((other, there)) if there.id.is_some() => {
                    if is_leaving(view, other) {
                        stuck.push(other);
                        return Ok(Step::Nothing);
                    }
                    if view.is_moved(other) {
                        // Moved to this place here, while this one got it there.
                        self.work.step_aside(&to, &there.look)?;
                        return Ok(Step::Stop);
                    }
                    if item.parent.is_some() {
                        return Err(Error::Moved);
                    }
                    // Only at the top can two have the same name.
                    now.name = with_mark(&item.name, &item.id);
                    to = folder.join(&now.name);
                    if to != node.path && self.work.disk.look(&to)?.is_some() {
                        return Err(Error::Unfit("Its name is taken here.".into()));
                    }
                }
                Some((_, there)) if !there.stays => {
                    self.work.step_aside(&to, &there.look)?;
                    return Ok(Step::Stop);
                }
                _ => return Err(Error::Unfit("Something else here has its name, and isn’t synced.".into())),
            }
        }
        if to != node.path {
            let look = self.work.disk.rename(&node.path, &node.look, &to)?;
            if was.is_as(&node.look) {
                now.looks(&look);
            }
        }
        self.work.records().note(now)?;
        Ok(Step::Stop)
    }

    fn follow_target(&self, path: PathBuf, look: Look, item: &Item, was: &Synced) -> Result<Step> {
        let aside = format!("link-{}", item.id);
        self.work.disk.link_aside(&aside, item.target.as_deref().unwrap_or_default())?;
        let mut now = was.clone();
        now.looks(&self.work.disk.swap(&aside, &path, &look)?);
        now.target.clone_from(&item.target);
        self.work.records().note(now)?;
        self.work.disk.clear_aside(&aside)?;
        Ok(Step::Stop)
    }

    /// A folder or link that this computer doesn't have yet.
    fn follow_new(&mut self, view: &View, item: &Item, folder: &Path, stuck: &mut Vec<usize>) -> Result<Option<PathBuf>> {
        if item.kind.has_contents() {
            return Ok(None);
        }
        // What has this name here may be on its way into this very folder.
        let place = folder.join(names::local(&item.name, &item.id));
        let other = view.seen.nodes.iter().position(|node| node.path == place && node.id.is_some());
        if let Some(other) = other.filter(|other| item.parent.is_some() && is_leaving(view, *other) && !view.is_moved(*other)) {
            stuck.push(other);
            return Ok(None);
        }
        let (path, name) = self.free_place(view, item, folder)?;
        let look = if item.kind == Kind::Link {
            let aside = format!("link-{}", item.id);
            self.work.disk.link_aside(&aside, item.target.as_deref().unwrap_or_default())?;
            self.work.disk.put(&aside, &path)?
        } else {
            self.work.disk.make_folder(&path)?
        };
        self.work.records().note(Synced::new(item, &name, &look))?;
        Ok(Some(path))
    }

    /// Where something new goes.
    fn free_place(&self, view: &View, item: &Item, folder: &Path) -> Result<(PathBuf, String)> {
        if !names::is_safe(&item.name) {
            return Err(Error::Unfit("It has a name that this computer can’t have.".into()));
        }
        let name = names::local(&item.name, &item.id).to_string_lossy().into_owned();
        let path = folder.join(&name);
        if self.work.disk.look(&path)?.is_none() {
            return Ok((path, name));
        }
        let there = view.seen.nodes.iter().find(|node| node.path == path);
        match there {
            // Two at the top can have the same name.
            Some(there) if there.id.is_some() && item.parent.is_none() => {
                let name = with_mark(&item.name, &item.id);
                Ok((folder.join(&name), name))
            }
            Some(there) if there.stays => Err(Error::Unfit("Something else here has its name, and isn’t synced.".into())),
            // Whatever it is, it moves away or is compared first.
            _ => Err(Error::Moved),
        }
    }

    /// Removes what is gone from the server, unless it was changed here. What
    /// is in a folder comes before the folder.
    async fn remove_gone(&mut self, view: &mut View) -> Result<bool> {
        let mut removed: HashSet<usize> = HashSet::new();
        // Still there, and not because someone wants to keep it.
        let mut unsure: HashSet<usize> = HashSet::new();
        let mut progress = false;
        let mut keep = vec![];
        for at in (1..view.seen.nodes.len()).rev() {
            let node = &view.seen.nodes[at];
            let Some(id) = node.id.clone().filter(|id| !view.alive.contains(id)) else { continue };
            // A nested grant may survive the loss of its parent. Leave its
            // ancestors in place until follow_move has moved it out, or we
            // would recover the entire live subtree and forget its identity.
            // What someone moved in here is not waited for: `follow_move`
            // leaves that to `send_move`, which waits for this folder.
            let failed = node.shut.is_some() || node.children.iter().any(|child| {
                let living = view.seen.nodes[*child].id.as_ref().and_then(|id| view.item(id));
                unsure.contains(child) || living.is_some_and(|item| item.parent.is_none() || !view.is_moved(*child))
            });
            if failed {
                unsure.insert(at);
                continue;
            }
            let (path, look, was) = (node.path.clone(), node.look, view.synced[&id].clone());
            if was.is_let_go() {
                // It was deleted from here, and has come back since. So it is new.
                self.forget(&[id])?;
                progress = true;
                continue;
            }
            let done = if node.kind.is_folder() {
                if node.children.iter().all(|child| removed.contains(child)) {
                    self.work.disk.remove_folder(&path)
                } else {
                    keep.push(at);
                    continue;
                }
            } else {
                match transfer::is_unchanged(&self.work, &path, &look, &was).await {
                    Ok(true) => transfer::take_away(&self.work, &path, &look, &was),
                    Ok(false) => continue,
                    Err(e) => Err(e),
                }
            };
            match done {
                Ok(()) => {
                    self.forget(std::slice::from_ref(&id))?;
                    removed.insert(at);
                    progress = true;
                }
                Err(e) => {
                    unsure.insert(at);
                    self.failed(&format!("remove:{id}"), &path, Some(look), 0, e)?;
                }
            }
        }
        if progress {
            return Ok(true);
        }
        // Folders with something new or changed in them come back, with only that.
        for at in keep.into_iter().rev() {
            let node = &view.seen.nodes[at];
            let (id, path, look) = (node.id.clone().unwrap(), node.path.clone(), node.look);
            if !view.is_worth_sending(at) {
                // What stays here keeps its folder, which the server needn't
                // know of.
                self.forget(&[id])?;
                progress = true;
                continue;
            }
            // One above it may have come back just now.
            let parent = self.work.records().synced.get(&id).and_then(|s| s.parent.clone());
            let into = parent.as_deref().and_then(|parent| view.item(parent)).filter(|parent| parent.is_editable()).cloned();
            let Some(into) = into else {
                if parent.is_some_and(|parent| view.seen.by_id.contains_key(&parent) && !view.alive.contains(&parent)) {
                    continue;
                }
                // The whole of a shared folder that is shared no more.
                self.recover(&path, &look, true).await?;
                self.forget(&view.synced_below(&id))?;
                return Ok(true);
            };
            let name = names::composed(&view.synced[&id].name);
            match self.work.server.make_folder(&into.id, &name, look.modified / 1_000_000).await {
                Ok(item) => {
                    view.learn(&item);
                    let mut records = self.work.records();
                    records.learn(vec![item.clone()], &[], &[], None)?;
                    records.replace(&id, &item)?;
                    progress = true;
                    // The next one below looks for it by its new name.
                    view.seen.nodes[at].id = Some(item.id);
                }
                Err(e) if e.is("name_taken") => {
                    // Someone made another one there. This becomes a new
                    // folder, and the two become one.
                    self.forget(&[id])?;
                    return Ok(true);
                }
                Err(e) => self.failed(&format!("remove:{id}"), &path, Some(look), 0, e)?,
            }
        }
        Ok(progress)
    }

    // MARK: Contents

    async fn contents(&mut self, view: &mut View) -> Result<bool> {
        let jobs = self.jobs(view)?;
        let mut left = jobs.len();
        (self.tell)(left);
        let (begun, mut progress) = (Instant::now(), false);
        let mut jobs = jobs.into_iter();
        let mut running = JoinSet::new();
        let mut stopped = None;
        loop {
            while running.len() < self.work.settings.parallel && stopped.is_none() && begun.elapsed() < self.work.settings.stretch {
                let Some(job) = jobs.next() else { break };
                let work = self.work.clone();
                running.spawn(async move {
                    let done = transfer::run(&work, &job).await;
                    (job, done)
                });
            }
            let Some(done) = running.join_next().await else { break };
            let (job, done) = done.map_err(|e| Error::Stop(format!("A part of Filer broke: {e}")))?;
            left -= 1;
            (self.tell)(left);
            match done {
                Ok(()) => {
                    self.later.remove(&job.key());
                    progress = true;
                }
                Err(Error::Refused(r)) if r.code == "forbidden" && job.look.is_some() => {
                    progress |= self.recover_job(&job).await?;
                }
                Err(e) if e.is_general() => stopped = Some(e),
                Err(e) => {
                    self.failed(&job.key(), &job.path, job.look, job.item.as_ref().map_or(0, |i| i.content_rev), e)?;
                }
            }
        }
        match stopped {
            Some(e) => Err(e),
            None => Ok(progress || jobs.next().is_some()),
        }
    }

    /// Someone changed what they may only view. The change goes where it is
    /// theirs, and the other one is fetched again.
    async fn recover_job(&mut self, job: &Job) -> Result<bool> {
        let (Some(look), Some(was)) = (&job.look, &job.was) else {
            self.problem(&job.path, "It can’t be sent: you may only view this folder.");
            return Ok(false);
        };
        self.recover(&job.path, look, false).await?;
        self.forget(std::slice::from_ref(&was.id))?;
        Ok(true)
    }

    fn jobs(&mut self, view: &View) -> Result<Vec<Job>> {
        let mut jobs = vec![];
        let quiet = self.work.settings.quiet;
        for (at, node) in view.seen.nodes.iter().enumerate().skip(1) {
            if !node.kind.has_contents() || node.stays || node.inside || node.shut.is_some() {
                continue;
            }
            let Some(name) = node.text() else { continue };
            let folder = view.folder_of(at);
            // `send_folders` has said what is wrong with it.
            let Some(folder) = folder.and_then(|id| view.item(id)) else { continue };
            let was = node.id.as_ref().map(|id| view.synced[id].clone());
            let item = match &node.id {
                Some(id) => view.item(id).cloned(),
                None => match view.named(&folder.id, name) {
                    Some(there) if there.name != names::composed(name) => continue,
                    // It is to be compared with one that isn't here yet.
                    Some(there) if !view.synced.contains_key(&there.id) => Some(there.clone()),
                    Some(_) => continue,
                    None => None,
                },
            };
            let job = Job {
                path: node.path.clone(),
                look: Some(node.look),
                name: name.to_owned(),
                folder: folder.id.clone(),
                kind: node.kind,
                was,
                item,
            };
            if !transfer::is_needed(&self.work, &job)? {
                continue;
            }
            if was_moved_only(view, at) {
                // Its new place has to be known first.
                continue;
            }
            if self.is_later(&job.key(), &job.path, Some(node.look), job.item.as_ref().map_or(0, |i| i.content_rev)) {
                continue;
            }
            let age = node.look.quiet_for();
            if age < quiet && !job.is_unchanged_here() {
                self.again(quiet - age);
                continue;
            }
            if node.id.is_none() && !folder.is_editable() && job.item.is_none() {
                self.problem(&node.path, "It can’t be sent: you may only view this folder.");
                continue;
            }
            jobs.push(job);
        }
        for id in &view.living {
            let item = &view.items[id];
            if !item.kind.has_contents() || view.synced.contains_key(id) {
                continue;
            }
            let Some(folder) = &item.parent else { continue };
            let Some(at) = view.seen.by_id.get(folder).filter(|at| view.seen.nodes[**at].shut.is_none()) else { continue };
            let path = &view.seen.nodes[*at].path;
            let name = names::local(&item.name, id);
            let there = view.seen.nodes[*at].children.iter().map(|child| &view.seen.nodes[*child]).find(|node| node.name == name);
            if let Some(there) = there {
                // It is compared or moves away first, unless it isn't synced.
                if there.stays || there.shut.is_some() {
                    self.problem(&there.path, "Something else here has its name, and isn’t synced.");
                }
                continue;
            }
            let key = format!("contents:{id}");
            if self.is_later(&key, &path.join(&name), None, item.content_rev) {
                continue;
            }
            if !names::is_safe(&item.name) {
                self.problem(&path.join(OsStr::new("?")), format!("“{}” has a name that this computer can’t have.", item.name));
                continue;
            }
            jobs.push(Job {
                path: path.join(&name),
                look: None,
                name: name.to_string_lossy().into_owned(),
                folder: folder.clone(),
                kind: item.kind,
                was: None,
                item: Some(item.clone()),
            });
        }
        Ok(jobs)
    }
}

/// Whether something was moved here, and the server couldn't be told yet.
fn was_moved_only(view: &View, at: usize) -> bool {
    view.seen.nodes[at].id.as_ref().is_some_and(|id| view.alive.contains(id)) && view.is_moved(at)
}

fn clash(other: &str) -> Error {
    Error::Unfit(format!("It stays on this computer: to a Mac it has the same name as “{other}”. Give one of them another name."))
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Nothing,
    Done,
    /// Done, and what was seen isn't right any more.
    Stop,
}

enum Fate {
    /// With this many files in it.
    Go(usize),
    Stay,
    /// Until something else is done.
    Wait,
}

/// Whether the server has this somewhere else by now.
fn is_leaving(view: &View, node: usize) -> bool {
    view.seen.nodes[node].id.as_ref().is_some_and(|id| {
        let was = &view.synced[id];
        view.item(id).is_none_or(|item| item.parent != was.parent || item.name != was.served)
    })
}

/// Whether something that is gone here can go there: only if all that is in it
/// is gone here too, and nobody has changed it since.
fn can_go(view: &View, ripe: &HashSet<&str>, id: &str) -> Fate {
    let (item, Some(was)) = (&view.items[id], view.synced.get(id)) else { return Fate::Stay };
    if let Some(node) = view.seen.by_id.get(id) {
        // Either it was moved out of there here, which the server hears of
        // first, or someone has just moved it in.
        return if view.is_moved(*node) { Fate::Wait } else { Fate::Stay };
    }
    if !ripe.contains(id) {
        return Fate::Wait;
    }
    if item.content_rev != was.rev && item.kind.has_contents() || item.target != was.target {
        return Fate::Stay;
    }
    let mut count = usize::from(!item.kind.is_folder());
    let mut must_wait = false;
    let mut must_stay = false;
    for child in view.children.get(id).into_iter().flatten() {
        match can_go(view, ripe, child) {
            Fate::Go(files) => count += files,
            Fate::Stay => must_stay = true,
            Fate::Wait => must_wait = true,
        }
    }
    match (must_wait, must_stay) {
        (true, _) => Fate::Wait,
        (_, true) => Fate::Stay,
        _ => Fate::Go(count),
    }
}

/// An item and all that the server has in it.
fn below<'a>(view: &'a View, id: &'a str) -> Vec<&'a str> {
    let mut all = vec![id];
    let mut at = 0;
    while at < all.len() {
        all.extend(view.children.get(all[at]).into_iter().flatten().map(String::as_str));
        at += 1;
    }
    all
}

/// A restored server has forgotten the latest changes. What it lost is sent
/// again: nothing that is only here is taken for deleted or old.
fn reconsider(records: &mut Records, items: &Items) -> Result<()> {
    /// Revisions since a restore begin here, and follow no order.
    const SINCE: i64 = 1 << 52;
    for was in records.synced.values().cloned().collect::<Vec<_>>() {
        let Some(item) = items.get(&was.id) else {
            records.forget(&was.id)?;
            continue;
        };
        if !item.kind.has_contents() || item.content_rev == was.rev || item.hash.is_some() && item.hash == was.hash {
            continue;
        }
        let mut now = Synced::clone(&was);
        if item.content_rev < was.rev.min(SINCE) {
            // It has an older version, which this one follows.
            now.rev = item.content_rev;
        } else if item.content_rev >= SINCE {
            // Someone went on from an older version. Both are kept.
            now.rev = -1;
        } else {
            continue;
        }
        (now.hash, now.at, now.changed, now.tree) = (None, 0, 0, None);
        records.note(now)?;
    }
    Ok(())
}

/// All that is in these folders, however deep.
async fn list_below(server: &Server, folders: Vec<String>) -> Result<Vec<Item>> {
    let mut todo = folders;
    let mut found: Vec<Item> = vec![];
    let mut running = JoinSet::new();
    loop {
        while running.len() < 8
            && let Some(folder) = todo.pop()
        {
            let server = server.clone();
            running.spawn(async move {
                let mut items = vec![];
                let mut after: Option<String> = None;
                loop {
                    let page = match server.children(&folder, after.as_deref()).await {
                        // It went in the meantime. That is among the changes.
                        Err(e) if e.is("not_found") || e.is("invalid") => return Ok(items),
                        page => page?,
                    };
                    items.extend(page.items);
                    after = page.next;
                    if after.is_none() {
                        return Ok::<_, Error>(items);
                    }
                }
            });
        }
        let Some(done) = running.join_next().await else { return Ok(found) };
        let items = done.map_err(|e| Error::Stop(format!("A part of Filer broke: {e}")))??;
        todo.extend(items.iter().filter(|item| item.kind.is_folder()).map(|item| item.id.clone()));
        found.extend(items);
    }
}
