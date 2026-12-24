//! Reconstruct a folder at a point in time.
//!
//! SQLite triggers record each item's name and parent in `places`. Joining
//! that history with the file contents tracked by `versions` lets us recover
//! both the folder layout and the file versions at the requested time.
//!
//! Apply current permissions even when browsing the past. An item moved
//! outside the user's access stays hidden. Permanently deleted items drop
//! out of history because there's nothing left to restore.

use super::*;

/// Something in a folder of the past.
#[derive(Debug, Clone, Serialize)]
pub struct Past {
    pub id: String,
    /// Its name at the time.
    pub name: String,
    pub kind: Kind,
    /// Of a file or package: what it held. None if that version is no longer kept.
    pub version: Option<String>,
    pub size: u64,
    /// When it got those contents.
    pub modified: Option<i64>,
    pub now: Now,
}

/// What has become of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Now {
    Same,
    /// A file with other contents.
    Changed,
    /// In another folder, or here under another name.
    Moved,
    /// In the trash, by itself or with a folder.
    Deleted,
}

#[derive(Serialize)]
pub struct Moment {
    pub at: i64,
    /// From the space down to the folder, with the names of the time.
    pub path: Vec<Step>,
    /// Whether the folder was there at all.
    pub existed: bool,
    pub role: Role,
    pub items: Vec<Past>,
}

const THEN: &str = "p.since <= ?2 AND (p.until IS NULL OR p.until > ?2)";

/// Where an item was: its folder and its name.
fn place(db: &Connection, id: &str, at: i64) -> Result<Option<(String, String)>> {
    let mut query = db.prepare_cached(&format!("SELECT p.parent, p.name FROM places p WHERE p.node = ?1 AND {THEN}"))?;
    Ok(query.query_row((id, at), |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
}

fn folder(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let folder = with_past(db, access, id)?;
    if folder.kind.is_folder() { Ok(folder) } else { Err(Error::Invalid("That isn’t a folder.".into())) }
}

pub fn moment(db: &Connection, access: &Access, id: &str, at: i64) -> Result<Moment> {
    let here = folder(db, access, id)?;
    let existed = here.within.is_none() || place(db, id, at)?.is_some();
    let path = if existed { path_then(db, access, &here, at)? } else { path(db, access, id)? };
    let items = if existed { contents_of(db, access, &here, at)? } else { vec![] };
    Ok(Moment { at, path, existed, role: here.role, items })
}

fn path_then(db: &Connection, access: &Access, folder: &Item, at: i64) -> Result<Vec<Step>> {
    let (mut steps, mut up) = (vec![], Some(folder.clone()));
    while let Some(item) = up.take() {
        let (parent, name) = place(db, &item.id, at)?.map_or((None, item.name), |(parent, name)| (Some(parent), name));
        steps.push(Step { id: item.id, name, trashed: false, keep: None, zone: item.zone });
        // It ends at the space, or where someone's sight does.
        up = match parent.map(|parent| super::item(db, access, &parent)) {
            Some(Err(Error::NotFound)) | None => None,
            Some(parent) => Some(parent?),
        };
    }
    steps.reverse();
    Ok(steps)
}

fn contents_of(db: &Connection, access: &Access, folder: &Item, at: i64) -> Result<Vec<Past>> {
    let folder_gone = is_gone(db, &folder.id)?;
    let mut query = db.prepare_cached(&format!(
        "SELECT n.*, 0 AS size, NULL AS hash, NULL AS fork_hash, 0 AS picture, 0 AS linked, p.name AS old_name, v.id AS old_version,
                coalesce(v.size, 0) AS old_size, v.created_at AS old_modified,
                n.version AS version_now
         FROM places p JOIN nodes n ON n.id = p.node
         LEFT JOIN versions v ON v.id = (SELECT id FROM versions WHERE node = n.id AND created_at <= ?2
             AND (replaced_at IS NULL OR replaced_at > ?2) ORDER BY created_at DESC, rowid DESC LIMIT 1)
         WHERE p.parent = ?1 AND {THEN} ORDER BY n.kind = 'folder' DESC, p.name"
    ))?;
    let rows = query.query_map((&folder.id, at), |r| {
        let Some(item) = access.item(r)? else { return Ok(None) };
        let version: Option<String> = r.get("old_version")?;
        let same = version == r.get("version_now")?;
        let past = Past {
            id: item.id.clone(),
            name: r.get("old_name")?,
            kind: item.kind,
            size: r.get("old_size")?,
            modified: r.get("old_modified")?,
            version,
            now: if same { Now::Same } else { Now::Changed },
        };
        Ok(Some((item, past)))
    })?;
    let mut items = vec![];
    for row in rows {
        let Some((item, mut past)) = row? else { continue };
        let here = item.parent.as_ref() == Some(&folder.id);
        let gone = item.trashed.is_some() || if here { folder_gone } else { is_gone(db, &item.id)? };
        // It went to where they may only see what is there now.
        if !item.past && gone {
            continue;
        }
        if !item.past && past.now == Now::Changed {
            past.version = None;
        }
        if gone {
            past.now = Now::Deleted;
        } else if !here || item.name != past.name {
            past.now = Now::Moved;
        }
        items.push(past);
    }
    Ok(items)
}

/// When something changed in a folder or below it, or to a file; the newest
/// first. Each is the end of a minute, an hour or a day in which something
/// did, coarser the longer ago it was, as in Time Machine.
pub fn moments(db: &Connection, access: &Access, id: &str) -> Result<Vec<i64>> {
    let of_file = !with_past(db, access, id)?.kind.is_folder();
    const DAY: i64 = 86_400_000;
    let now = now();
    let mut query = db.prepare_cached(
        "WITH RECURSIVE under(id) AS (SELECT ?1 UNION SELECT p.node FROM places p JOIN under ON p.parent = under.id),
         shown(id) AS (SELECT n.id FROM under JOIN nodes n ON n.id = under.id
             WHERE (n.id != ?1 OR ?2) AND n.zone IN (SELECT value FROM json_each(?3))),
         changes(at) AS (
             SELECT since FROM places WHERE node IN shown
             UNION SELECT until FROM places WHERE node IN shown AND until IS NOT NULL
             UNION SELECT created_at FROM versions WHERE node IN shown)
         SELECT max(at) FROM changes
         GROUP BY CASE WHEN at > ?4 THEN at / 60000 WHEN at > ?5 THEN at / 3600000 ELSE at / 86400000 END
         ORDER BY 1 DESC LIMIT 1000",
    )?;
    let rows = query.query_map((id, of_file, access.ids(), now - DAY, now - 30 * DAY), |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Debug, Default, Serialize)]
pub struct Restored {
    /// What was asked for, as it is now.
    pub items: Vec<Item>,
    /// How many things came back or got their old contents.
    pub restored: usize,
    /// Files whose contents of that time are no longer kept.
    pub missing: usize,
}

/// Brings things back from a folder as it was at `at`, and what was in them.
///
/// Nothing is lost by it. A file still in its place gets its old contents as
/// a new version. A deleted one leaves the trash. One that has moved elsewhere
/// stays there, and a copy appears in the old place. Whatever has been added
/// since is left alone.
pub fn restore(
    db: &Connection, access: &Access, user: &User, from: &str, ids: &[String], at: i64, keep: usize,
) -> Result<Restored> {
    let from = folder(db, access, from)?;
    if from.role < Role::Editor {
        return Err(Error::Forbidden("You can view this, but not change it."));
    }
    let then = contents_of(db, access, &from, at)?;
    let into = home(db, access, &from, at)?;
    let mut work = Work { db, access, user, at, keep, done: Restored::default() };
    for id in ids {
        let past = then.iter().find(|past| past.id == *id).ok_or(Error::NotFound)?;
        let id = work.bring(past, &into)?;
        work.done.items.extend(id.map(|id| item(db, access, &id)).transpose()?);
    }
    Ok(work.done)
}

/// Where a folder of the past has its place now: itself, or if it is in the
/// trash, a folder of its name where it was.
fn home(db: &Connection, access: &Access, folder: &Item, at: i64) -> Result<Item> {
    if !is_gone(db, &folder.id)? {
        return destination(db, access, &folder.id);
    }
    let Some((parent, name)) = place(db, &folder.id, at)? else { return top_of(db, access, folder) };
    let parent = match item(db, access, &parent) {
        Ok(parent) => home(db, access, &parent, at)?,
        Err(Error::NotFound) => top_of(db, access, folder)?,
        Err(e) => return Err(e),
    };
    folder_named(db, access, &parent.id, &name).map(|(folder, _)| folder)
}

/// The folder of that name, and whether it had to be made.
fn folder_named(db: &Connection, access: &Access, parent: &str, name: &str) -> Result<(Item, bool)> {
    match sibling(db, access, parent, name)? {
        Some(there) if there.kind.is_folder() => Ok((there, false)),
        _ => {
            let name = free_name(db, parent, name)?;
            Ok((create_folder(db, access, parent, &name, &Details::default())?, true))
        }
    }
}

struct Work<'a> {
    db: &'a Connection,
    access: &'a Access,
    user: &'a User,
    at: i64,
    keep: usize,
    done: Restored,
}

impl Work<'_> {
    /// Brings one thing back into the folder `into`, and says what it is now.
    fn bring(&mut self, past: &Past, into: &Item) -> Result<Option<String>> {
        let (db, access) = (self.db, self.access);
        let current = item(db, access, &past.id)?;
        if is_gone(db, &past.id)? {
            // Out of the trash, or out of a folder that is in there.
            let name = free_name(db, &into.id, &past.name)?;
            let patch = Patch { parent: Some(into.id.clone()), name: Some(name), ..Patch::default() };
            update(db, access, &past.id, &patch)?;
            self.done.restored += 1;
        } else if current.parent.as_ref() != Some(&into.id) || current.name != past.name {
            return self.copy(past, &current, into);
        }
        if past.kind.is_folder() {
            self.fill(&current, &item(db, access, &past.id)?)?;
        } else if past.kind == Kind::Link {
            // It has no versions: where it pointed is where it points.
        } else if let Some(version) = &past.version {
            if self.held(version)? != self.holds_now(&past.id)? {
                restore_version(db, access, self.user, &past.id, version, self.keep)?;
                self.done.restored += usize::from(past.now != Now::Deleted);
            }
        } else {
            self.done.missing += 1;
        }
        Ok(Some(past.id.clone()))
    }

    /// Everything that was in the folder `was`, into `into`.
    fn fill(&mut self, was: &Item, into: &Item) -> Result<()> {
        contents_of(self.db, self.access, was, self.at)?.iter().try_for_each(|past| self.bring(past, into).map(drop))
    }

    /// For what lives elsewhere now.
    fn copy(&mut self, past: &Past, current: &Item, into: &Item) -> Result<Option<String>> {
        let (db, access) = (self.db, self.access);
        if past.kind.is_folder() {
            // A case-only rename still occupies the old lookup key. Never
            // fill the renamed folder with its own historical contents.
            let name = if current.parent.as_ref() == Some(&into.id) && name_key(&current.name) == name_key(&past.name) {
                with_suffix(&past.name, " 2")
            } else {
                past.name.clone()
            };
            let (folder, made) = folder_named(db, access, &into.id, &name)?;
            self.done.restored += usize::from(made);
            self.fill(current, &folder)?;
            return Ok(Some(folder.id));
        }
        // A previous restore may have needed a numbered name. Reuse that
        // result too, stopping at the first free name.
        let held = past.version.as_deref().map(|version| self.held(version)).transpose()?.flatten();
        for n in 1..10_000 {
            let name = if n == 1 { past.name.clone() } else { with_suffix(&past.name, &format!(" {n}")) };
            let Some(there) = sibling(db, access, &into.id, &name)? else { break };
            if n == 1 && there.id == current.id {
                continue;
            }
            if (past.kind == Kind::Link && there.target == current.target)
                || (held.is_some() && self.holds_now(&there.id)? == held)
            {
                return Ok(Some(there.id));
            }
        }
        let details = Details {
            created: Some(current.created),
            modified: past.modified,
            attributes: current.attributes.clone(),
            label: current.label.clone(),
        };
        if past.kind == Kind::Link {
            let name = free_name(db, &into.id, &past.name)?;
            let target = current.target.as_deref().unwrap_or("");
            self.done.restored += 1;
            return Ok(Some(create_link(db, access, &into.id, &name, target, &details)?.id));
        }
        let Some(version) = &past.version else {
            self.done.missing += 1;
            return Ok(None);
        };
        let query = "SELECT executable, attributes FROM versions WHERE id = ?1";
        let (executable, attributes): (Option<bool>, Option<String>) =
            db.query_row(query, [version], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let details = if executable.is_some() { Details { attributes, ..details } } else { details };
        let contents = contents_of_version(db, &past.id, version)?;
        // A copy is charged for each object, including the fork and package manifest.
        let save = Saving { db, access, user: self.user, contents: &contents, commit: &Commit::default() };
        let id = save.make(into, &past.name, &details, executable.or(Some(current.executable)), Source::Copy(&past.id))?.id;
        self.done.restored += 1;
        Ok(Some(id))
    }

    /// The objects of a version, which say all about its contents.
    fn held(&self, version: &str) -> Result<Option<(String, Option<String>)>> {
        let query = "SELECT object, fork FROM versions WHERE id = ?1";
        Ok(self.db.query_row(query, [version], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }

    fn holds_now(&self, id: &str) -> Result<Option<(String, Option<String>)>> {
        let query = "SELECT v.object, v.fork FROM nodes n JOIN versions v ON v.id = n.version WHERE n.id = ?1";
        Ok(self.db.query_row(query, [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, at as to, into, over, trashed};
    use super::*;

    impl World {
        /// A moment that is surely between what came before and what comes.
        fn tick(&self) -> i64 {
            let pause = || std::thread::sleep(std::time::Duration::from_millis(3));
            pause();
            let at = now();
            pause();
            at
        }

        fn then(&self, folder: &str, at: i64) -> Vec<(String, u64, Now)> {
            let moment = self.ann(|db, a| moment(db, a, folder, at)).unwrap();
            moment.items.into_iter().map(|p| (p.name, p.size, p.now)).collect()
        }

        fn back(&self, folder: &str, at: i64, ids: &[&Item]) -> Result<Restored> {
            let ids: Vec<String> = ids.iter().map(|i| i.id.clone()).collect();
            self.ann(|db, a| restore(db, a, &self.ann, folder, &ids, at, 50))
        }

        fn change(&self, item: &Item, patch: Patch) -> Item {
            self.ann(|db, a| update(db, a, &item.id, &patch)).unwrap()
        }
    }

    fn named(name: &str) -> Patch {
        Patch { name: Some(name.into()), ..Patch::default() }
    }

    fn is(name: &str, size: u64, now: Now) -> (String, u64, Now) {
        (name.into(), size, now)
    }

    #[test]
    fn a_folder_looks_as_it_did() {
        let w = World::new();
        let start = w.tick();
        let d = w.folder(&w.own, "d");
        let (a, b) = (w.file(&w.own, "a"), w.file(&w.own, "b"));
        let c = w.file(&w.own, "c");
        let first = w.tick();
        w.put(&w.ann, 20, over(&a, a.content_rev)).unwrap();
        w.change(&b, into(&d.id));
        w.change(&c, trashed(true));
        let second = w.tick();
        w.change(&d, named("e"));
        w.file(&w.own, "z");

        assert!(w.then(&w.own, start).is_empty());
        let now_then = [is("d", 0, Now::Moved), is("a", 10, Now::Changed), is("b", 10, Now::Moved), is("c", 10, Now::Deleted)];
        assert_eq!(w.then(&w.own, first), now_then);
        assert_eq!(w.then(&w.own, second), [is("d", 0, Now::Moved), is("a", 20, Now::Same)]);
        assert_eq!(w.then(&w.own, now()).len(), 3);
        assert!(w.then(&d.id, first).is_empty());
        assert_eq!(w.then(&d.id, second), [is("b", 10, Now::Same)]);
        let names = |at| {
            let m = w.ann(|db, a| moment(db, a, &d.id, at)).unwrap();
            (m.existed, m.path.into_iter().map(|s| s.name).collect::<Vec<_>>())
        };
        assert_eq!(names(second), (true, vec!["Ann".into(), "d".into()]));
        assert_eq!(names(now()), (true, vec!["Ann".into(), "e".into()]));
        assert!(!names(start).0);
    }

    #[test]
    fn everything_comes_back_and_nothing_is_lost() {
        let w = World::new();
        let d = w.folder(&w.own, "d");
        let sub = w.folder(&d.id, "sub");
        let (kept, gone, moved, deep) =
            (w.file(&d.id, "kept"), w.file(&d.id, "gone"), w.file(&d.id, "moved"), w.file(&sub.id, "deep"));
        let then = w.tick();
        w.put(&w.ann, 20, over(&kept, kept.content_rev)).unwrap();
        w.change(&gone, trashed(true));
        w.change(&moved, into(&w.own));
        w.change(&sub, trashed(true));
        w.file(&d.id, "new");
        w.file(&d.id, "gone");

        let done = w.back(&w.own, then, &[&d]).unwrap();
        assert_eq!((done.restored, done.missing, done.items[0].id.as_str()), (4, 0, &*d.id));
        assert_eq!(w.names(&d.id), ["gone", "gone 2", "kept", "moved", "new", "sub"]);
        assert_eq!(w.names(&sub.id), ["deep"]);
        assert_eq!(w.names(&w.own), ["d", "moved"], "the moved one stays where it is now");
        let versions = w.ann(|db, a| versions(db, a, &kept.id)).unwrap();
        assert_eq!(versions.iter().map(|v| v.size).collect::<Vec<_>>(), [10, 20, 10], "the newer one is kept");
        // Again changes nothing more.
        assert_eq!(w.back(&w.own, then, &[&d]).unwrap().restored, 0);
        assert_eq!(w.ann(|db, a| item(db, a, &deep.id)).unwrap().size, 10);
    }

    #[test]
    fn links_come_back_as_links() {
        let w = World::new();
        let d = w.folder(&w.own, "d");
        let link = w.ann(|db, a| create_link(db, a, &d.id, "l", "there", &Details::default())).unwrap();
        let then = w.tick();
        w.change(&link, into(&w.own));
        for _ in 0..2 {
            w.back(&d.id, then, &[&link]).unwrap();
        }
        let copy = w.ann(|db, a| sibling(db, a, &d.id, "l")).unwrap().unwrap();
        assert_eq!((copy.kind, copy.target.as_deref(), w.names(&d.id).len()), (Kind::Link, Some("there"), 1));
    }

    #[test]
    fn from_inside_a_deleted_folder() {
        let w = World::new();
        let d = w.folder(&w.own, "d");
        let sub = w.folder(&d.id, "sub");
        let (one, _two) = (w.file(&sub.id, "one"), w.file(&sub.id, "two"));
        let then = w.tick();
        w.change(&d, trashed(true));
        assert_eq!(w.then(&sub.id, then), [is("one", 10, Now::Deleted), is("two", 10, Now::Deleted)]);
        let done = w.back(&sub.id, then, &[&one]).unwrap();
        let path = w.ann(|db, a| path(db, a, &done.items[0].id)).unwrap();
        assert_eq!(path.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Ann", "d", "sub", "one"]);
        assert!(path.iter().all(|s| !s.trashed));
        assert_eq!(done.items[0].id, one.id, "itself, with all its versions");
        assert_eq!(w.names(&w.own), ["d"]);
        assert_eq!(w.ann(trash).unwrap().len(), 1, "the rest is still in the trash");
    }

    #[test]
    fn folders_that_traded_places() {
        let w = World::new();
        let (a, f) = (w.folder(&w.own, "a"), w.file(&w.own, "f"));
        let b = w.folder(&a.id, "b");
        w.change(&f, into(&b.id));
        let then = w.tick();
        w.change(&b, into(&w.own));
        w.change(&a, into(&b.id));
        w.back(&w.own, then, &[&a]).unwrap();
        assert_eq!(w.names(&w.own), ["a", "b"]);
        let copy = w.ann(|db, x| sibling(db, x, &w.own, "a")).unwrap().unwrap();
        assert_ne!(copy.id, a.id);
        let inner = w.ann(|db, x| sibling(db, x, &copy.id, "b")).unwrap().unwrap();
        assert_eq!(w.names(&inner.id), ["f"]);
        assert_eq!(w.names(&b.id), ["a", "f"]);
    }

    #[test]
    fn the_past_follows_todays_permissions() {
        let w = World::new();
        let (secret, plan) = (w.file(&w.team, "secret"), w.file(&w.team, "plan"));
        let then = w.tick();
        w.change(&secret, into(&w.own));
        w.change(&plan, trashed(true));
        let seen = w.bob(|db, a| moment(db, a, &w.team, then)).unwrap();
        assert_eq!(seen.items.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["plan"]);
        assert!(matches!(w.bob(|db, a| moment(db, a, &w.own, then)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| moments(db, a, &w.own)), Err(Error::NotFound)));
        let ask = |ids: Vec<String>| w.bob(|db, a| restore(db, a, &w.bob, &w.team, &ids, then, 50));
        assert!(matches!(ask(vec![secret.id.clone()]), Err(Error::NotFound)));
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE grants SET role = 'viewer'", ())?)).unwrap();
        assert!(matches!(ask(vec![plan.id.clone()]), Err(Error::Forbidden(_))));
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE grants SET role = 'editor'", ())?)).unwrap();
        assert_eq!(ask(vec![plan.id.clone()]).unwrap().restored, 1);
    }

    #[test]
    fn contents_no_longer_kept_are_not_made_up() {
        let w = World::new();
        let file = w.file(&w.own, "f");
        let mut middle = 0;
        for rev in 1..6 {
            let now = w.ann(|db, a| item(db, a, &file.id)).unwrap();
            w.put(&w.ann, 10 + rev, over(&now, now.content_rev)).unwrap(); // Keeps three.
            if rev == 1 {
                middle = w.tick();
            }
        }
        let then = w.ann(|db, a| moment(db, a, &w.own, middle)).unwrap();
        assert!(then.items[0].version.is_none());
        assert_eq!(w.back(&w.own, middle, &[&file]).unwrap().missing, 1);
        assert_eq!(w.ann(|db, a| item(db, a, &file.id)).unwrap().size, 15);
        // Nor is there anything left of what was deleted for good.
        w.ann(|db, a| delete(db, a, &file.id, None, None, true)).unwrap();
        assert!(w.then(&w.own, middle).is_empty());
    }

    #[test]
    fn moments_are_those_when_something_changed() {
        let w = World::new();
        let (d, other) = (w.folder(&w.own, "d"), w.folder(&w.own, "other"));
        let file = w.file(&d.id, "f");
        let ago = |days: i64| now() - days * 86_400_000;
        let set = |query: &str, at: i64, id: &str| w.db.run_blocking(|tx| Ok(tx.execute(query, (at, id))?)).unwrap();
        set("UPDATE places SET since = ?1 WHERE node = ?2", ago(100), &d.id);
        set("UPDATE places SET since = ?1 WHERE node = ?2", ago(90), &file.id);
        set("UPDATE versions SET created_at = ?1 WHERE node = ?2", ago(90), &file.id);
        set("UPDATE places SET since = ?1 WHERE node = ?2", ago(50), &other.id);
        let count = |id: &str| w.ann(|db, a| moments(db, a, id)).unwrap().len();
        assert_eq!((count(&w.own), count(&d.id), count(&file.id), count(&other.id)), (3, 1, 1, 0));
        w.put(&w.ann, 11, over(&file, file.content_rev)).unwrap();
        w.change(&file, trashed(true));
        assert_eq!((count(&w.own), count(&d.id), count(&other.id)), (4, 2, 0), "a minute's changes are one moment");
        let all = w.ann(|db, a| moments(db, a, &w.own)).unwrap();
        assert!(all.is_sorted_by(|a, b| a > b));
        assert!(w.then(&d.id, all[0]).is_empty());
        assert_eq!(w.then(&d.id, all[1]), [is("f", 10, Now::Deleted)]);
    }

    #[test]
    fn renamed_items_are_copied_back_without_reverting_the_new_name() {
        let w = World::new();
        let folder = w.folder(&w.own, "folder");
        let file = w.file(&w.own, "old");
        w.file(&folder.id, "child");
        let then = w.tick();
        w.change(&folder, named("elsewhere"));
        w.change(&file, named("new"));
        w.put(&w.ann, 20, over(&file, file.content_rev)).unwrap();
        let done = w.back(&w.own, then, &[&file, &folder]).unwrap();
        assert_ne!(done.items[0].id, file.id);
        assert_eq!(done.items[0].size, 10);
        assert_eq!(w.ann(|db, a| item(db, a, &file.id)).unwrap().size, 20);
        assert_eq!(w.names(&done.items[1].id), ["child"]);
        assert_eq!(w.names(&folder.id), ["child"]);
        assert_eq!(w.names(&w.own), ["elsewhere", "folder", "new", "old"]);
        assert_eq!(w.back(&w.own, then, &[&file, &folder]).unwrap().restored, 0);
    }

    #[test]
    fn a_case_only_rename_keeps_both_folders() {
        let w = World::new();
        let folder = w.folder(&w.own, "notes");
        let file = w.file(&folder.id, "a");
        let then = w.tick();
        w.change(&folder, named("Notes"));
        w.put(&w.ann, 20, over(&file, file.content_rev)).unwrap();
        let done = w.back(&w.own, then, &[&folder]).unwrap();
        assert_eq!(done.items[0].name, "notes 2");
        assert_eq!(w.ann(|db, a| item(db, a, &file.id)).unwrap().size, 20);
        assert_eq!(w.back(&w.own, then, &[&folder]).unwrap().restored, 0);
    }

    #[test]
    fn restored_copies_count_resource_forks_towards_the_limit() {
        let w = World::new();
        let object = |size| NewObject { id: new_id(), size, hash: None };
        let contents = Contents::of_file(object(1)).with_fork(Some(object(500)));
        let file = w.ann(|db, a| {
            for new in &contents.new {
                super::super::tests::uploaded(db, &w.ann, new)?;
            }
            commit(db, a, &w.ann, &new_id(), &contents, &to(&w.team, "icon"), 2)
        }).unwrap().item;
        let then = w.tick();
        let d = w.folder(&w.team, "d");
        w.change(&file, into(&d.id));
        assert!(matches!(w.back(&w.team, then, &[&file]), Err(Error::OverQuota)));
        assert_eq!(w.names(&w.team), ["d"]);
        assert_eq!(w.ann(|db, _| usage(db, &w.team)).unwrap(), 501);
    }

    #[test]
    fn copies_count_towards_the_limit() {
        let w = World::new();
        let big = w.put(&w.ann, 600, to(&w.team, "big")).unwrap().item;
        let then = w.tick();
        let d = w.folder(&w.team, "d");
        w.change(&big, into(&d.id));
        assert!(matches!(w.back(&w.team, then, &[&big]), Err(Error::OverQuota)));
        assert_eq!(w.names(&w.team), ["d"]);
    }
}
