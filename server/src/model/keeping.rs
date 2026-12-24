//! Which folders someone wants downloaded on all their Macs.
//!
//! Only the places where someone chose are stored. The nearest one at or above
//! an item counts for it, so what is added or moved later needs nothing done.
//! It is one person's own choice: nobody else sees it, and it takes no right
//! to change anything. See docs/keep-downloaded.md.

use super::{Access, Item, Step, User, is_gone, item, line_of, next_seq, path};
use crate::{
    audit::{Entry, Event},
    error::{Error, Result},
};
use rusqlite::Connection;
use serde::Serialize;
use std::collections::BTreeMap;

pub(super) fn choices(db: &Connection, user: &User) -> Result<BTreeMap<String, bool>> {
    let mut query = db.prepare_cached("SELECT node, keep FROM keeps WHERE user = ?1 AND keep IS NOT NULL")?;
    Ok(query.query_map([&user.id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
}

/// The choices made or taken back since, and when.
pub(super) fn changed(db: &Connection, access: &Access, since: i64, limit: usize) -> Result<Vec<(i64, String)>> {
    let mut query =
        db.prepare_cached("SELECT seq, node FROM keeps WHERE user = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3")?;
    let rows = query.query_map((&access.user.id, since, limit as i64), |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

impl Access {
    /// The same, with other choices than the ones that this person's Macs share.
    pub fn keeping(self, choices: BTreeMap<String, bool>) -> Self {
        Self { keeps: choices, ..self }
    }
}

fn save(db: &Connection, access: &Access, id: &str, keep: Option<bool>) -> Result<()> {
    let old: Option<bool> = access.keeps.get(id).copied();
    if old != keep {
        db.execute(
            "INSERT OR REPLACE INTO keeps (user, node, keep, seq) VALUES (?1, ?2, ?3, ?4)",
            (&access.user.id, id, keep, next_seq(db)?),
        )?;
        Entry::new(Event::Keep, &access.by).item(db, id)?.with("keep", keep).with("was", old).save(db)?;
    }
    Ok(())
}

/// Chooses for an item and all that is in it, also where something else was
/// chosen before. None leaves it to its folder again.
pub fn choose(db: &Connection, access: &Access, id: &str, keep: Option<bool>) -> Result<Item> {
    item(db, access, id)?;
    if is_gone(db, id)? {
        return Err(Error::NotFound);
    }
    let steps = path(db, access, id)?;
    let around = steps.iter().rev().skip(1).find_map(|step| step.keep).unwrap_or(false);
    save(db, access, id, keep.filter(|keep| *keep != around))?;
    for other in access.keeps.keys().filter(|other| *other != id) {
        if line_of(db, other)?.iter().any(|step| step.id == id) {
            save(db, access, other, None)?;
        }
    }
    item(db, &Access::of(db, &access.user)?, id)
}

#[derive(Serialize)]
pub struct Kept {
    #[serde(flatten)]
    pub item: Item,
    pub path: Vec<Step>,
    /// What is to be downloaded for it: how many files and packages, and how
    /// large they are together.
    pub files: u64,
    pub bytes: u64,
    /// Items in it that aren't to be downloaded.
    pub except: Vec<String>,
}

/// All that this person wants downloaded, as far as they can see it.
pub fn kept(db: &Connection, access: &Access) -> Result<Vec<Kept>> {
    // Another choice further down counts for itself, or not at all.
    let mut sum = db.prepare_cached(
        "WITH RECURSIVE down(id) AS (
             SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id
             WHERE n.trashed_at IS NULL AND NOT EXISTS (
                 SELECT 1 FROM json_each(?2) WHERE value = n.id))
         SELECT count(*), coalesce(sum(v.size), 0) FROM down JOIN nodes n ON n.id = down.id
         LEFT JOIN versions v ON v.id = n.version WHERE n.kind != 'folder'",
    )?;
    let chosen = serde_json::to_string(&access.keeps.keys().collect::<Vec<_>>()).unwrap();
    let mut except: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for id in access.keeps.iter().filter(|(_, keep)| !**keep).map(|(id, _)| id) {
        let around = path(db, access, id)?.into_iter().rev().skip(1).find(|step| step.keep.is_some());
        if let Some(around) = around {
            except.entry(around.id).or_default().push(id.clone());
        }
    }
    let mut all = vec![];
    for id in access.keeps.iter().filter(|(_, keep)| **keep).map(|(id, _)| id) {
        let item = match item(db, access, id) {
            Err(Error::NotFound) => continue,
            item => item?,
        };
        if is_gone(db, id)? {
            continue;
        }
        let (files, bytes) = sum.query_row((id, &chosen), |r| Ok((r.get(0)?, r.get(1)?)))?;
        let except = except.remove(id).unwrap_or_default();
        all.push(Kept { path: path(db, access, id)?, item, files, bytes, except });
    }
    all.sort_by_cached_key(|kept| kept.path.iter().map(|step| super::name_key(&step.name)).collect::<Vec<_>>());
    Ok(all)
}

/// Adds the choices of a Mac that had its own. What is to be downloaded by
/// either is from now on. Those for what isn't there any more, or can't be
/// seen, are passed over.
pub fn merge(db: &Connection, access: &Access, more: &BTreeMap<String, bool>) -> Result<Vec<Kept>> {
    let mut paths: BTreeMap<&String, Vec<Step>> = BTreeMap::new();
    for id in access.keeps.keys().chain(more.keys()) {
        match item(db, access, id) {
            Err(Error::NotFound) => {}
            item => {
                item?;
                if !is_gone(db, id)? {
                    paths.insert(id, path(db, access, id)?);
                }
            }
        }
    }
    let says = |choices: &BTreeMap<String, bool>, path: &[Step]| {
        path.iter().rev().find_map(|step| choices.get(&step.id).copied()).unwrap_or(false)
    };
    let either = |path: &[Step]| says(&access.keeps, path) || says(more, path);
    for (id, path) in &paths {
        // Where one of the two chose nothing, what it says is what it says for
        // the next choice up.
        let above = path[..path.len() - 1].iter().rposition(|step| paths.contains_key(&step.id));
        let around = above.is_some_and(|at| either(&path[..=at]));
        // Two independent pins can move one inside the other. Preserve
        // that intent across a merge, even when the parent covers both.
        let independent = [&access.keeps, more].iter().any(|choices| {
            choices.get(*id) == Some(&true) && says(choices, &path[..path.len() - 1])
        });
        save(db, access, id, Some(either(path)).filter(|keep| *keep != around || independent))?;
    }
    kept(db, &Access::of(db, &access.user)?)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, follow, into, trashed};
    use super::super::*;
    use super::*;

    impl World {
        fn keep(&self, user: &User, id: &str, keep: Option<bool>) -> Option<bool> {
            self.as_user(user, |db, a| choose(db, a, id, keep)).unwrap().keep
        }

        /// The names of what someone keeps, with the number of files and bytes.
        fn kept(&self, user: &User) -> Vec<(String, u64, u64)> {
            let all = self.as_user(user, kept).unwrap();
            all.into_iter().map(|k| (k.item.name, k.files, k.bytes)).collect()
        }
    }

    #[test]
    fn the_nearest_choice_counts() {
        let w = World::new();
        let folder = w.folder(&w.own, "Plans");
        let inner = w.folder(&folder.id, "Old");
        w.file(&folder.id, "a");
        w.file(&inner.id, "b");
        assert_eq!(w.keep(&w.ann, &folder.id, Some(false)), None, "says nothing new");
        assert_eq!(w.keep(&w.ann, &folder.id, Some(true)), Some(true));
        assert_eq!(w.keep(&w.ann, &inner.id, Some(true)), None, "its folder says so already");
        assert_eq!(w.kept(&w.ann), [("Plans".into(), 2, 20)]);
        // Without one folder in it, and with one again in that.
        let deep = w.folder(&inner.id, "Deep");
        w.file(&deep.id, "c");
        assert_eq!(w.keep(&w.ann, &inner.id, Some(false)), Some(false));
        assert_eq!(w.keep(&w.ann, &deep.id, Some(true)), Some(true));
        assert_eq!(w.kept(&w.ann), [("Plans".into(), 1, 10), ("Deep".into(), 1, 10)]);
        // Choosing for the outer one is about all of it.
        w.keep(&w.ann, &folder.id, Some(true));
        assert_eq!(w.kept(&w.ann), [("Plans".into(), 3, 30)]);
        w.keep(&w.ann, &inner.id, Some(false));
        w.keep(&w.ann, &folder.id, None);
        assert_eq!(w.kept(&w.ann), []);
        assert_eq!(w.ann(|db, a| item(db, a, &inner.id)).unwrap().keep, None);
        // A whole space, a single file.
        let file = w.file(&w.own, "z");
        w.keep(&w.ann, &file.id, Some(true));
        assert_eq!(w.kept(&w.ann), [("z".into(), 1, 10)]);
        w.keep(&w.ann, &w.own, Some(true));
        assert_eq!(w.kept(&w.ann), [("Ann".into(), 4, 40)]);
    }

    #[test]
    fn only_the_person_who_chose_hears_of_it() {
        let w = World::new();
        let folder = w.folder(&w.team, "Plans");
        let inner = w.folder(&folder.id, "Old");
        w.ann(|db, a| choose(db, a, &folder.id, Some(true))).unwrap();
        w.ann(|db, a| choose(db, a, &inner.id, Some(false))).unwrap();
        let (for_ann, for_bob) = (w.ann(cursor).unwrap(), w.bob(cursor).unwrap());
        // This changes the outer one and takes back the inner one.
        w.ann(|db, a| choose(db, a, &folder.id, None)).unwrap();
        let mut both = vec![folder.id.clone(), inner.id.clone()];
        both.sort();
        for limit in [1, 9] {
            let (mut changed, deleted) = follow(&w, &w.ann, for_ann.clone(), limit);
            changed.sort();
            assert_eq!((&changed, deleted), (&both, vec![]));
            assert_eq!(follow(&w, &w.bob, for_bob.clone(), limit), (vec![], vec![]));
        }
        w.ann(|db, a| choose(db, a, &folder.id, Some(true))).unwrap();
        assert_eq!(w.bob(|db, a| item(db, a, &folder.id)).unwrap().keep, None);
        assert_eq!(w.bob(|db, a| path(db, a, &inner.id)).unwrap().iter().filter(|s| s.keep.is_some()).count(), 0);
        assert_eq!(w.kept(&w.bob), []);
        let now = w.ann(|db, a| item(db, a, &folder.id)).unwrap();
        assert_eq!(now.meta_rev, folder.meta_rev, "nothing about it changed");
        // Something else about it changes too: it comes once.
        let since = w.ann(cursor).unwrap();
        w.ann(|db, a| choose(db, a, &folder.id, None)).unwrap();
        w.ann(|db, a| update(db, a, &folder.id, &Patch { name: Some("New".into()), ..Patch::default() })).unwrap();
        let page = w.ann(|db, a| changes(db, a, &since, 9)).unwrap();
        assert_eq!(page.changed.iter().map(|i| (i.name.as_str(), i.keep)).collect::<Vec<_>>(), [("New", None)]);
    }

    #[test]
    fn a_mac_can_have_its_own_choices_and_add_them_later() {
        let w = World::new();
        let [a, b] = ["A", "B"].map(|name| w.folder(&w.own, name));
        let inner = w.folder(&a.id, "Inner");
        let deep = w.folder(&inner.id, "Deep");
        let hers = w.folder(&w.own, "Hers");
        for folder in [&a, &b, &inner, &deep, &hers] {
            w.file(&folder.id, "file");
        }
        let private = w.as_user(&w.bob, spaces).unwrap().into_iter().find(|s| !s.shared).unwrap().id;
        let own = |all: &[(&String, bool)]| all.iter().map(|(id, keep)| ((*id).clone(), *keep)).collect::<BTreeMap<_, _>>();
        let names = |all: Vec<Kept>| all.into_iter().map(|k| (k.item.name, k.files, k.except)).collect::<Vec<_>>();
        w.keep(&w.ann, &hers.id, Some(true));
        // What it would be, and nothing is stored.
        let mine = own(&[(&a.id, true), (&inner.id, false), (&private, true), (&"gone".into(), true)]);
        let apart = |choices: &BTreeMap<String, bool>| {
            let choices = choices.clone();
            w.db.run_blocking(|tx| kept(tx, &Access::of(tx, &w.ann)?.keeping(choices))).unwrap()
        };
        assert_eq!(names(apart(&mine)), [("A".into(), 1, vec![inner.id.clone()])]);
        assert_eq!(w.kept(&w.ann), [("Hers".into(), 1, 10)]);
        // Both together.
        let both = w.ann(|db, x| merge(db, x, &mine)).unwrap();
        assert_eq!(names(both), [("A".into(), 1, vec![inner.id.clone()]), ("Hers".into(), 1, vec![])]);
        let since = w.ann(cursor).unwrap();
        w.ann(|db, x| merge(db, x, &mine)).unwrap();
        assert_eq!(follow(&w, &w.ann, since, 9), (vec![], vec![]), "nothing new the second time");
        // Whatever one of them keeps is kept, also inside what the other leaves out.
        let both = w.ann(|db, x| merge(db, x, &own(&[(&deep.id, true)]))).unwrap();
        assert_eq!(names(both), [("A".into(), 1, vec![inner.id.clone()]), ("Deep".into(), 1, vec![]), ("Hers".into(), 1, vec![])]);
        let both = w.ann(|db, x| merge(db, x, &own(&[(&inner.id, true), (&deep.id, false)]))).unwrap();
        assert_eq!(names(both), [("A".into(), 3, vec![]), ("Hers".into(), 1, vec![])], "one choice says it all");
        let both = w.ann(|db, x| merge(db, x, &own(&[(&w.own, true), (&b.id, false), (&a.id, false)]))).unwrap();
        assert_eq!(names(both), [("Ann".into(), 4, vec![b.id.clone()])]);
        // What is in the trash meanwhile stays as it was.
        w.ann(|db, x| update(db, x, &b.id, &trashed(true))).unwrap();
        w.ann(|db, x| merge(db, x, &own(&[(&b.id, true)]))).unwrap();
        w.ann(|db, x| update(db, x, &b.id, &trashed(false))).unwrap();
        assert_eq!(w.ann(|db, x| item(db, x, &b.id)).unwrap().keep, Some(false));
    }

    #[test]
    fn filtered_keep_page_must_not_skip_next_choice() {
        let w = World::new();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|n| w.folder(&w.team, n));
        let since = w.ann(cursor).unwrap();
        for f in [&a, &b, &c, &d] {
            w.keep(&w.ann, &f.id, Some(true));
        }
        for f in [&a, &b, &c] {
            w.bob(|db, x| update(db, x, &f.id, &trashed(true))).unwrap();
        }
        for limit in [1, 2, 500] {
            let (changed, deleted) = follow(&w, &w.ann, since.clone(), limit);
            assert_eq!(changed, [d.id.clone()]);
            assert_eq!(deleted, [a.id.clone(), b.id.clone(), c.id.clone()]);
        }
    }

    #[test]
    fn independent_pins_survive_nesting_and_rejoining() {
        let w = World::new();
        let [parent, child, other] = ["parent", "child", "other"].map(|n| w.folder(&w.own, n));
        w.keep(&w.ann, &parent.id, Some(true));
        w.keep(&w.ann, &child.id, Some(true));
        w.ann(|db, x| update(db, x, &child.id, &into(&parent.id))).unwrap();
        let since = w.ann(cursor).unwrap();
        w.ann(|db, x| merge(db, x, &BTreeMap::new())).unwrap();
        assert_eq!(follow(&w, &w.ann, since, 1), (vec![], vec![]));
        w.ann(|db, x| merge(db, x, &BTreeMap::from([(other.id, true)]))).unwrap();
        w.ann(|db, x| update(db, x, &child.id, &into(&w.own))).unwrap();
        assert_eq!(w.ann(|db, x| item(db, x, &child.id)).unwrap().keep, Some(true));
    }

    #[test]
    fn a_choice_goes_where_its_folder_goes() {
        let w = World::new();
        let (folder, other) = (w.folder(&w.own, "Plans"), w.folder(&w.own, "Other"));
        let file = w.file(&folder.id, "a");
        w.keep(&w.ann, &folder.id, Some(true));
        w.ann(|db, a| update(db, a, &file.id, &into(&other.id))).unwrap();
        assert_eq!(w.kept(&w.ann), [("Plans".into(), 0, 0)]);
        w.ann(|db, a| update(db, a, &other.id, &into(&folder.id))).unwrap();
        assert_eq!(w.kept(&w.ann), [("Plans".into(), 1, 10)]);
        // Not in the trash, but again when it comes back.
        let thrown = w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        assert_eq!((thrown.keep, w.kept(&w.ann)), (None, vec![]));
        assert!(matches!(w.ann(|db, a| choose(db, a, &folder.id, None)), Err(Error::NotFound)));
        assert!(matches!(w.ann(|db, a| choose(db, a, &file.id, Some(true))), Err(Error::NotFound)));
        let back = w.ann(|db, a| update(db, a, &folder.id, &trashed(false))).unwrap();
        assert_eq!((back.keep, w.kept(&w.ann)), (Some(true), vec![("Plans".into(), 1, 10)]));
        // And away with it for good.
        w.ann(|db, a| delete(db, a, &folder.id, None, None, true)).unwrap();
        let left = w.db.run_blocking(|tx| Ok(tx.query_row("SELECT count(*) FROM keeps", (), |r| r.get::<_, i64>(0))?));
        assert_eq!(left.unwrap(), 0);
    }

    #[test]
    fn who_only_looks_may_choose_and_who_cannot_see_may_not() {
        let w = World::new();
        let folder = w.folder(&w.team, "Plans");
        w.file(&folder.id, "a");
        let set_role = |role: &str| {
            w.db.run_blocking(|tx| Ok(tx.execute("UPDATE grants SET role = ?1", [role])?)).unwrap();
        };
        set_role("viewer");
        assert_eq!(w.keep(&w.bob, &folder.id, Some(true)), Some(true));
        // Out of the group: nothing is told of it, also not that it was kept.
        let out = User { groups: vec![], ..w.bob.clone() };
        assert_eq!(w.kept(&out), []);
        let since = w.as_user(&out, cursor).unwrap();
        assert!(matches!(w.as_user(&out, |db, a| choose(db, a, &folder.id, None)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| choose(db, a, &w.own, Some(true))), Err(Error::NotFound)));
        // In a cursor's past there may be choices about what is out of sight now.
        w.keep(&w.bob, &folder.id, None);
        w.keep(&w.bob, &folder.id, Some(true));
        assert_eq!(follow(&w, &out, since, 9), (vec![], vec![]));
        assert_eq!(w.kept(&w.bob), [("Plans".into(), 1, 10)], "back in, it still is");
    }

    #[test]
    fn a_choice_taken_back_is_forgotten_in_the_end() {
        let w = World::new();
        let (a, b) = (w.folder(&w.own, "a"), w.folder(&w.own, "b"));
        for id in [&a.id, &b.id] {
            w.keep(&w.ann, id, Some(true));
        }
        w.keep(&w.ann, &a.id, None);
        for i in 0..5 {
            let file = w.file(&w.own, &format!("{i}"));
            w.ann(|db, a| delete(db, a, &file.id, None, None, true)).unwrap();
        }
        w.db.run_blocking(|tx| forget_tombstones(tx, 2)).unwrap();
        let left = w.db.run_blocking(|tx| {
            Ok(tx.query_row("SELECT group_concat(node) FROM keeps", (), |r| r.get::<_, String>(0))?)
        });
        assert_eq!(left.unwrap(), b.id);
    }
}
