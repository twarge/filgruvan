//! What happened to one file or package, when, and who did it.
//!
//! Each line stays for as long as the file does, also when the contents it is
//! about are no longer kept. So that apps that save every few seconds don't
//! fill it, one person's saves in one sitting are one line.
//!
//! Whoever sees a file sees all changes of its contents, as they see its
//! versions. The rest only shows if it happened where they can see it, unless
//! the server is set to tell all (`full_timelines`).

use super::*;

/// Saves with no longer a pause than this between them are one line…
const PAUSE: i64 = 10 * 60_000;
/// …up to this long.
const SITTING: i64 = 60 * 60_000;
/// By how much a file's own date has to differ to be worth telling.
const CLEARLY: i64 = 10 * 60_000;

/// How a file got the contents it has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Source<'a> {
    New,
    Save,
    /// Saved while someone else had saved this one.
    Conflict(&'a str),
    /// Brought back beside this one, which is elsewhere now.
    Copy(&'a str),
    /// Brought back from a version of this moment.
    Old(i64),
}

/// Adds new contents to the timeline, and says on which line they are.
/// `dated` is when the file says it was changed.
pub(super) fn note_contents(
    db: &Connection, node: &str, user: &str, at: i64, source: Source, size: u64, dated: Option<i64>,
) -> rusqlite::Result<i64> {
    let (what, other, dated) = match source {
        Source::New => ("made", None, dated),
        Source::Save => ("saved", None, dated),
        Source::Conflict(of) => ("conflict", Some(of), dated),
        Source::Copy(of) => ("copied", Some(of), dated),
        Source::Old(then) => ("restored", None, Some(then)),
    };
    if source == Source::Save {
        let mut goes_on = db.prepare_cached(
            "UPDATE timeline SET at = ?2, saves = saves + 1, size = ?4, dated = ?5
             WHERE id = (SELECT id FROM timeline WHERE node = ?1 AND at <= ?2 ORDER BY at DESC, id DESC LIMIT 1)
                 AND what = 'saved' AND user = ?3 AND at > ?2 - ?6 AND since > ?2 - ?7 RETURNING id",
        )?;
        let line = goes_on.query_row(params![node, at, user, size, dated, PAUSE, SITTING], |r| r.get(0)).optional()?;
        if let Some(line) = line {
            return Ok(line);
        }
    }
    db.prepare_cached(
        "INSERT INTO timeline (node, what, user, since, at, size, dated, other) VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7)
         RETURNING id",
    )?
    .query_row(params![node, what, user, at, size, dated, other], |r| r.get(0))
}

/// Adds something else that was done to a file or package, which is as it is
/// after that. Of folders and links nothing is kept.
pub(super) fn note(db: &Connection, node: &str, user: &str, what: &str, other: Option<&str>) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO timeline (node, what, user, since, at, other, name, folder, zone)
         SELECT id, ?2, ?3, ?4, ?4, ?5, name, parent, zone FROM nodes WHERE id = ?1 AND kind IN ('file', 'package')",
    )?
    .execute((node, what, user, now(), other))?;
    Ok(())
}

/// Fills the timeline with what an older database still knows: the versions it
/// kept, and names and places without who changed them.
pub fn recall(db: &Connection) -> rusqlite::Result<()> {
    // Their names went with them.
    db.execute(
        "INSERT INTO former SELECT id, 'someone who has left' FROM
             (SELECT created_by AS id FROM versions UNION SELECT trashed_by FROM nodes WHERE trashed_by IS NOT NULL)
         WHERE id NOT IN (SELECT id FROM users)",
        (),
    )?;
    // The zone of the time isn't known. Without it, only those who can see the
    // folder see what happened there.
    db.execute(
        "WITH p AS (
             SELECT p.*, n.trashed_by, lag(p.name) OVER w AS was, lag(p.parent) OVER w AS origin,
                 lag(p.until) OVER w AS gone, lead(p.since) OVER w AS next
             FROM places p JOIN nodes n ON n.id = p.node WHERE n.kind IN ('file', 'package')
             WINDOW w AS (PARTITION BY p.node ORDER BY p.since, p.rowid))
         INSERT INTO timeline (node, what, user, since, at, other, name, folder)
             SELECT node, 'trashed', iif(next IS NULL, trashed_by, NULL), until, until, NULL, name, parent FROM p
                 WHERE until IS NOT NULL AND (next IS NULL OR next > until)
             UNION ALL SELECT node, 'back', NULL, since, since, NULL, name, parent FROM p WHERE gone < since
             UNION ALL SELECT node, 'moved', NULL, since, since, origin, name, parent FROM p WHERE origin != parent
             UNION ALL SELECT node, 'renamed', NULL, since, since, was, name, parent FROM p WHERE was != name",
        (),
    )?;
    let mut all = db.prepare(
        "SELECT v.id, v.node, v.created_by, v.created_at, v.size,
             abs(v.created_at - (SELECT min(since) FROM places WHERE node = v.node)) < 1000
         FROM versions v ORDER BY v.node, v.created_at, v.rowid",
    )?;
    type Row = (String, String, String, i64, u64, Option<bool>);
    let all = all.query_map((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
    let all: Vec<Row> = all.collect::<rusqlite::Result<_>>()?;
    let mut before = None;
    for (version, node, user, at, size, at_first) in &all {
        let is_first = before.replace(node) != Some(node) && *at_first == Some(true);
        let source = if is_first { Source::New } else { Source::Save };
        let line = note_contents(db, node, user, *at, source, *size, None)?;
        db.prepare_cached("UPDATE versions SET line = ?2 WHERE id = ?1")?.execute((version, line))?;
    }
    db::set_meta(db, "timeline_since", &now().to_string())
}

#[derive(Debug, Serialize)]
pub struct Line {
    pub id: i64,
    /// `made`, `saved`, `conflict`, `copied` or `restored`, all with contents;
    /// or `renamed`, `moved`, `trashed` or `back`.
    pub what: String,
    /// When the server heard of it; of several saves, of the first and the last.
    pub since: i64,
    pub at: i64,
    pub saves: u32,
    /// None if that isn't known.
    pub by: Option<String>,
    pub size: Option<u64>,
    /// When the file says it was changed, if that is clearly another time. For
    /// something brought back, from when that is.
    pub dated: Option<i64>,
    /// The name it got, and the one it had.
    pub name: Option<String>,
    pub was: Option<String>,
    /// The folders it moved between, if this person can see them.
    pub from: Option<String>,
    pub to: Option<String>,
    /// What it is a copy of, likewise.
    pub of: Option<String>,
    /// The contents that are still kept, the newest first.
    pub versions: Vec<Version>,
}

#[derive(Debug, Serialize)]
pub struct Timeline {
    /// The newest first.
    pub lines: Vec<Line>,
    /// Pass as `before` for the next page.
    pub next: Option<i64>,
    /// Since when all is recorded, if the file is older than that.
    pub complete_since: Option<i64>,
}

/// The name of something, for those who can see it.
fn name_of(db: &Connection, access: &Access, id: Option<&String>) -> Result<Option<String>> {
    match id.map(|id| item(db, access, id)) {
        Some(Err(Error::NotFound)) | None => Ok(None),
        Some(item) => Ok(Some(item?.name)),
    }
}

/// `full` also tells of what happened out of this person's sight, but still
/// names no folders there.
pub fn timeline(
    db: &Connection, access: &Access, id: &str, before: Option<i64>, limit: usize, full: bool,
) -> Result<Timeline> {
    if !matches!(item(db, access, id)?.kind, Kind::File | Kind::Package) {
        return Err(Error::Invalid("Only a file has a timeline.".into()));
    }
    let mut versions = versions(db, access, id)?;
    let mut query = db.prepare_cached(
        "SELECT t.id, what, since, at, saves, coalesce(u.name, f.name) AS by_name, size, dated, other, t.name, folder, zone
         FROM timeline t LEFT JOIN users u ON u.id = t.user LEFT JOIN former f ON f.id = t.user
         WHERE node = ?1 AND (?2 IS NULL OR (at, t.id) < (SELECT at, id FROM timeline WHERE id = ?2))
         ORDER BY at DESC, t.id DESC",
    )?;
    let mut rows = query.query((id, before))?;
    let (mut lines, mut more) = (vec![], false);
    while let Some(r) = rows.next()? {
        let (other, folder, zone): (Option<String>, Option<String>, Option<String>) =
            (r.get("other")?, r.get("folder")?, r.get("zone")?);
        let mut line = Line {
            id: r.get("id")?, what: r.get("what")?, since: r.get("since")?, at: r.get("at")?, saves: r.get("saves")?,
            by: r.get("by_name")?, size: r.get("size")?, dated: r.get("dated")?,
            name: None, was: None, from: None, to: None, of: None, versions: vec![],
        };
        if let Some(folder) = &folder {
            let to = name_of(db, access, Some(folder))?;
            let from = if line.what == "moved" { name_of(db, access, other.as_ref())? } else { None };
            if !full && to.is_none() && from.is_none() && !zone.is_some_and(|zone| access.sees(&zone)) {
                continue;
            }
            match &*line.what {
                "moved" => (line.from, line.to) = (from, to),
                "renamed" => (line.name, line.was) = (r.get("name")?, other),
                _ => {}
            }
        } else {
            line.of = name_of(db, access, other.as_ref())?;
            line.versions = versions.extract_if(.., |v| v.line == Some(line.id)).collect();
            if !["restored", "copied"].contains(&&*line.what) {
                line.dated = line.dated.filter(|dated| (dated - line.at).abs() > CLEARLY);
            }
        }
        if lines.len() == limit {
            more = true;
            break;
        }
        lines.push(line);
    }
    let made: Option<i64> = db.query_row("SELECT min(since) FROM places WHERE node = ?1", [id], |r| r.get(0))?;
    let complete_since = meta(db, "timeline_since")?.and_then(|s| s.parse().ok());
    Ok(Timeline {
        next: lines.last().filter(|_| more).map(|line| line.id),
        complete_since: complete_since.filter(|since| made.is_none_or(|made| made < *since)),
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, into, over, trashed};
    use super::*;

    fn seen(w: &World, user: &User, file: &Item) -> Vec<Line> {
        w.as_user(user, |db, a| timeline(db, a, &file.id, None, 100, false)).unwrap().lines
    }

    /// Each line in a few words, the oldest first.
    fn told(w: &World, user: &User, file: &Item) -> Vec<String> {
        let words = |line: Line| {
            let more = [("", line.was), ("from ", line.from), ("to ", line.to), ("of ", line.of)];
            let more = more.into_iter().filter_map(|(word, name)| Some(format!(" {word}{}", name?)));
            let saves = if line.saves > 1 { format!(" x{}", line.saves) } else { String::new() };
            format!("{} {}{saves}{}", line.by.as_deref().unwrap_or("?"), line.what, more.collect::<String>())
        };
        seen(w, user, file).into_iter().rev().map(words).collect()
    }

    fn change(w: &World, user: &User, file: &Item, patch: Patch) -> Item {
        w.as_user(user, |db, a| update(db, a, &file.id, &patch)).unwrap()
    }

    fn named(name: &str) -> Patch {
        Patch { name: Some(name.into()), ..Patch::default() }
    }

    fn save(w: &World, user: &User, file: &Item, size: u64) -> Item {
        let now = w.as_user(user, |db, a| item(db, a, &file.id)).unwrap();
        w.put(user, size, over(&now, now.content_rev)).unwrap().item
    }

    /// Lets time pass for all that was done so far.
    fn later(w: &World, minutes: i64) {
        let sql = format!(
            "UPDATE timeline SET since = since - {0}, at = at - {0}, dated = dated - {0}; UPDATE versions SET created_at = created_at - {0},
             replaced_at = replaced_at - {0}; UPDATE places SET since = since - {0}, until = until - {0};",
            minutes * 60_000
        );
        w.db.run_blocking(|tx| Ok(tx.execute_batch(&sql)?)).unwrap();
    }

    fn share(w: &World, folder: &Item, role: Option<Role>) {
        let bob = sharing::Principal { kind: "user".into(), principal: "bob".into() };
        w.ann(|db, a| sharing::share(db, a, &folder.id, &bob, role)).unwrap();
    }

    fn not_found<T>(answer: Result<T>) -> bool {
        matches!(answer, Err(Error::NotFound))
    }

    #[test]
    fn each_way_to_change_a_file_is_noted_once() {
        let w = World::new();
        let (d, e) = (w.folder(&w.team, "d"), w.folder(&w.team, "e"));
        let file = w.file(&d.id, "a");
        save(&w, &w.bob, &file, 11);
        change(&w, &w.ann, &file, named("b"));
        change(&w, &w.bob, &file, into(&e.id));
        change(&w, &w.ann, &file, trashed(true));
        w.file(&e.id, "b");
        change(&w, &w.bob, &file, trashed(false));
        change(&w, &w.ann, &file, Patch { name: Some("c".into()), ..into(&d.id) });
        let first = w.ann(|db, a| versions(db, a, &file.id)).unwrap().pop().unwrap();
        w.ann(|db, a| restore_version(db, a, &w.ann, &file.id, &first.id, 3)).unwrap();
        // Without a stop in the Trash, and saved by someone who hasn't heard.
        later(&w, 20);
        w.ann(|db, a| delete(db, a, &file.id, None, None, false)).unwrap();
        let now = w.ann(|db, a| item(db, a, &file.id)).unwrap();
        let new = Commit { name: Some("n".into()), parent: Some(e.id.clone()), ..over(&now, now.content_rev) };
        w.put(&w.bob, 12, new).unwrap();
        let expected = [
            "Ann made", "Bob saved", "Ann renamed a", "Bob moved from d to e", "Ann trashed", "Bob back", "Bob renamed b",
            "Ann moved from e to d", "Ann renamed b 2", "Ann restored",
        ];
        assert_eq!(told(&w, &w.bob, &file)[..10], expected);
        let rest = told(&w, &w.bob, &file)[10..].join(", ");
        assert_eq!(rest, "Ann trashed, Bob saved, Bob back, Bob moved from d to e, Bob renamed c");
        let lines = seen(&w, &w.ann, &file);
        let restored = lines.iter().find(|line| line.what == "restored").unwrap();
        assert!(restored.dated.is_some_and(|then| then <= restored.at) && restored.size == Some(10));
        assert_eq!(lines.iter().flat_map(|line| &line.versions).filter(|v| v.current).count(), 1);
    }

    #[test]
    fn what_changes_nothing_leaves_no_line() {
        let w = World::new();
        let (d, file) = (w.folder(&w.own, "d"), w.file(&w.own, "f"));
        let details = Details { created: Some(5), modified: Some(6), attributes: Some("tags".into()) };
        change(&w, &w.ann, &file, Patch { executable: Some(true), details, ..Patch::default() });
        change(&w, &w.ann, &file, Patch { name: Some("f".into()), ..into(&w.own) });
        save(&w, &w.ann, &file, 10); // The same contents.
        change(&w, &w.ann, &d, named("e"));
        assert_eq!(told(&w, &w.ann, &file), ["Ann made"]);
        assert!(matches!(w.ann(|db, a| timeline(db, a, &d.id, None, 9, false)), Err(Error::Invalid(_))));
        let count = |tx: &rusqlite::Transaction| Ok(tx.query_row("SELECT count(*) FROM timeline", (), |r| r.get::<_, i64>(0))?);
        assert_eq!(w.db.run_blocking(count).unwrap(), 1, "nothing of folders");
        // It goes with the file.
        w.ann(|db, a| delete(db, a, &file.id, None, None, true)).unwrap();
        assert_eq!(w.db.run_blocking(count).unwrap(), 0);
    }

    #[test]
    fn saves_close_together_are_one_line_and_outlive_their_contents() {
        let w = World::new();
        let file = w.file(&w.team, "f");
        for size in 11..15 {
            later(&w, 4);
            save(&w, &w.ann, &file, size);
        }
        later(&w, 11);
        save(&w, &w.ann, &file, 15);
        save(&w, &w.bob, &file, 16);
        change(&w, &w.bob, &file, named("g"));
        save(&w, &w.bob, &file, 17);
        assert_eq!(told(&w, &w.ann, &file), ["Ann made", "Ann saved x4", "Ann saved", "Bob saved", "Bob renamed f", "Bob saved"]);
        // Three are kept, each on the line of its save.
        let lines = seen(&w, &w.ann, &file);
        let kept: Vec<_> = lines.iter().map(|l| (l.size.unwrap_or(0), l.versions.iter().map(|v| v.size).collect::<Vec<_>>())).collect();
        assert_eq!(kept, [(17, vec![17]), (0, vec![]), (16, vec![16]), (15, vec![15]), (14, vec![]), (10, vec![])]);
        assert_eq!((lines[4].at - lines[4].since) / 60_000, 12);
        // Someone who never pauses gets a new line each hour.
        let other = w.file(&w.own, "h");
        for size in 20..40 {
            save(&w, &w.ann, &other, size);
            later(&w, 9);
        }
        assert_eq!(told(&w, &w.ann, &other), ["Ann made", "Ann saved x7", "Ann saved x7", "Ann saved x6"]);
    }

    #[test]
    fn a_page_at_a_time() {
        let w = World::new();
        let file = w.file(&w.own, "0");
        for n in 1..6 {
            change(&w, &w.ann, &file, named(&n.to_string()));
        }
        let (mut all, mut before) = (vec![], None);
        for expected in [4, 2] {
            let page = w.ann(|db, a| timeline(db, a, &file.id, before, 4, false)).unwrap();
            assert_eq!((page.lines.len(), page.next.is_some(), page.complete_since), (expected, expected == 4, None));
            before = page.next;
            all.extend(page.lines.into_iter().map(|line| line.id));
        }
        assert_eq!(all, seen(&w, &w.ann, &file).iter().map(|line| line.id).collect::<Vec<_>>());
    }

    #[test]
    fn conflicts_and_copies_say_of_what() {
        let w = World::new();
        let (d, file) = (w.folder(&w.team, "d"), w.file(&w.team, "f"));
        later(&w, 20);
        let then = now() - 60_000;
        save(&w, &w.ann, &file, 11);
        let stale = Commit { details: Details { modified: Some(then - 3_600_000), ..Details::default() }, ..over(&file, file.content_rev) };
        let copy = w.put(&w.bob, 12, stale).unwrap().conflict_copy.unwrap();
        assert_eq!(told(&w, &w.ann, &copy), ["Bob conflict of f"]);
        assert_eq!(seen(&w, &w.ann, &copy)[0].dated, Some(then - 3_600_000), "he was offline");
        assert_eq!(told(&w, &w.ann, &file), ["Ann made", "Ann saved"]);
        // Brought back where it was, as it is elsewhere now.
        change(&w, &w.ann, &file, into(&d.id));
        let done = w.ann(|db, a| history::restore(db, a, &w.ann, &w.team, &[file.id.clone()], then, 9)).unwrap();
        assert_eq!(told(&w, &w.bob, &done.items[0]), ["Ann copied of f"]);
        // Once Bob can't see that any more, he isn't told its name.
        change(&w, &w.ann, &file, into(&w.own));
        assert_eq!(told(&w, &w.bob, &done.items[0]), ["Ann copied"]);
        assert_eq!(told(&w, &w.bob, &copy), ["Bob conflict"]);
    }

    #[test]
    fn only_those_who_see_the_file_and_only_what_happened_in_sight() {
        let w = World::new();
        let (private, plans) = (w.folder(&w.own, "Private"), w.folder(&w.own, "Plans"));
        let (file, inside) = (w.file(&private.id, "Layoffs"), w.file(&plans.id, "x"));
        change(&w, &w.ann, &file, named("Outlook"));
        change(&w, &w.ann, &file, trashed(true));
        change(&w, &w.ann, &file, trashed(false));
        save(&w, &w.ann, &file, 11);
        change(&w, &w.ann, &inside, named("y"));
        let ask = |file: &Item| w.bob(|db, a| timeline(db, a, &file.id, None, 9, false));
        assert!(not_found(ask(&file)) && not_found(ask(&inside)));
        // Shared later, to view: with what happened in it before, as with versions.
        share(&w, &plans, Some(Role::Viewer));
        assert_eq!(told(&w, &w.bob, &inside), ["Ann made", "Ann renamed x"]);
        assert!(not_found(ask(&file)));
        // Moved there: nothing of what it was called where he can't see.
        change(&w, &w.ann, &file, into(&plans.id));
        assert_eq!(told(&w, &w.bob, &file), ["Ann made", "Ann saved", "Ann moved to Plans"]);
        change(&w, &w.ann, &file, named("Outlook 2027"));
        change(&w, &w.ann, &file, into(&private.id));
        assert!(not_found(ask(&file)));
        change(&w, &w.ann, &file, named("Secret"));
        change(&w, &w.ann, &file, Patch { name: Some("Outlook".into()), ..into(&plans.id) });
        // Unless the server tells all, but it never names a folder he can't see.
        let full = w.as_user(&w.bob, |db, a| timeline(db, a, &file.id, None, 100, true)).unwrap().lines;
        let named: Vec<_> = full.iter().rev().filter_map(|l| Some((&*l.what, l.was.as_deref()?, l.name.as_deref()?))).collect();
        assert_eq!(named[0], ("renamed", "Layoffs", "Outlook"));
        assert_eq!(full.len(), seen(&w, &w.ann, &file).len());
        assert!(full.iter().any(|l| l.what == "trashed") && !format!("{full:?}").contains("Private"));
        let bobs = told(&w, &w.bob, &file);
        assert_eq!(bobs[2..], ["Ann moved to Plans", "Ann renamed Outlook", "Ann moved from Plans", "Ann moved to Plans", "Ann renamed Secret"]);
        share(&w, &plans, None);
        assert!(not_found(ask(&file)) && not_found(ask(&inside)));
        // For Ann nothing is missing, also when a folder is gone for good.
        change(&w, &w.ann, &private, trashed(true));
        w.ann(|db, a| delete(db, a, &private.id, None, None, true)).unwrap();
        assert_eq!(told(&w, &w.ann, &file)[..5], ["Ann made", "Ann renamed Layoffs", "Ann trashed", "Ann back", "Ann saved"]);
    }

    #[test]
    fn people_keep_their_names() {
        let w = World::new();
        let file = w.file(&w.team, "f");
        save(&w, &w.bob, &file, 11);
        w.db.run_blocking(|tx| {
            tx.execute("UPDATE spaces SET owner = NULL WHERE owner = 'bob'", ())?;
            Ok(tx.execute("DELETE FROM users WHERE id = 'bob'", ())?)
        }).unwrap();
        assert_eq!(told(&w, &w.ann, &file), ["Ann made", "Bob saved"]);
        assert_eq!(w.ann(|db, a| versions(db, a, &file.id)).unwrap()[0].by.as_deref(), Some("Bob"));
    }

    #[test]
    fn an_older_database_tells_what_it_knows() {
        let w = World::new();
        let (d, private) = (w.folder(&w.team, "d"), w.folder(&w.own, "p"));
        let (file, gone) = (w.file(&w.team, "a"), w.file(&private.id, "s"));
        let pause = || std::thread::sleep(std::time::Duration::from_millis(3));
        for (user, patch) in [(&w.bob, named("b")), (&w.ann, into(&d.id)), (&w.ann, trashed(true)), (&w.bob, trashed(false))] {
            pause();
            change(&w, user, &file, patch);
        }
        change(&w, &w.ann, &gone, named("t"));
        change(&w, &w.ann, &gone, into(&w.team));
        pause();
        change(&w, &w.bob, &gone, trashed(true));
        later(&w, 30);
        for size in [11, 12, 13] {
            save(&w, &w.bob, &file, size); // The first version goes.
        }
        // Bob's name is lost, as before version 5.
        let old = "DROP TABLE timeline; DROP TRIGGER removed; DROP TABLE former; ALTER TABLE versions DROP COLUMN line;
                   UPDATE spaces SET owner = NULL WHERE owner = 'bob'; DELETE FROM users WHERE id = 'bob';
                   PRAGMA user_version = 4;";
        w.db.run_blocking(|tx| Ok(tx.execute_batch(old)?)).unwrap();
        let before = now();
        let w = World { db: db::Db::open(&w.dir.path().join("db"), None).unwrap(), ..w };
        let left = "someone who has left";
        assert_eq!(told(&w, &w.ann, &file), ["? renamed a", "? moved from Team to d", "? trashed", "? back", &format!("{left} saved x3")]);
        let page = w.ann(|db, a| timeline(db, a, &file.id, None, 9, false)).unwrap();
        assert!(page.complete_since.is_some_and(|since| since >= before));
        assert_eq!(page.lines[0].versions.iter().map(|v| v.size).collect::<Vec<_>>(), [13, 12, 11]);
        assert_eq!(told(&w, &w.ann, &gone), ["Ann made", "? renamed s", "? moved from p to Team", &format!("{left} trashed")]);
        // From here on all is known.
        change(&w, &w.ann, &file, named("c"));
        assert_eq!(told(&w, &w.ann, &file).last().unwrap(), "Ann renamed b");
        let new = w.file(&w.own, "new");
        assert_eq!(w.ann(|db, a| timeline(db, a, &new.id, None, 9, false)).unwrap().complete_since, None);
        // Opening it again adds nothing.
        db::Db::open(&w.dir.path().join("db"), None).unwrap();
        assert_eq!(told(&w, &w.ann, &file).len(), 6);
    }
}
