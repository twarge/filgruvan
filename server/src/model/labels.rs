//! Labels, such as CUI: what has one must stay among the people it is shared
//! with. So no public link shows it. Administrators can keep it from agents too:
//! see `agents::Reach::may_see`.
//!
//! What is in a labelled folder always has a label too. That is noted with
//! each item, so that one keeps it when it is moved out, and every client
//! hears of it like of any other change. See docs/labels.md.

use super::*;

/// Where the list is among the server's own notes.
const LIST: &str = "labels";
/// Until an administrator says otherwise.
const FIRST: &str = "CUI";
/// It has to fit on a small sign, and beside a name in Finder.
const LONGEST: usize = 20;
const MOST: usize = 10;

const NOT_YOURS: &str = "Only those who decide with whom this is shared can take its label away.";

/// Those that people can choose from. Anything else that has one keeps it.
pub fn list(db: &Connection) -> Result<Vec<String>> {
    let list = meta(db, LIST)?.and_then(|text| serde_json::from_str(&text).ok());
    Ok(list.unwrap_or_else(|| vec![FIRST.into()]))
}

pub fn set_list(db: &Connection, by: &By, new: &[String]) -> Result<Vec<String>> {
    let new: Vec<String> = new.iter().map(|label| clean(label)).collect::<Result<_>>()?;
    if new.len() > MOST {
        return Err(Error::Invalid(format!("There can be {MOST} labels at most.")));
    }
    if new.iter().map(|label| name_key(label)).collect::<HashSet<_>>().len() < new.len() {
        return Err(Error::Invalid("That label is there already.".into()));
    }
    let was = list(db)?;
    if was != new {
        let words = if new.is_empty() { "none".into() } else { new.join(", ") };
        Entry::new(Event::SetLabels, by).with("was", &was).with("now", &new).saying(words).save(db)?;
        db::set_meta(db, LIST, &serde_json::to_string(&new).unwrap())?;
    }
    Ok(new)
}

fn clean(label: &str) -> Result<String> {
    let label: String = label.trim().nfc().collect();
    if label.is_empty() || length(&label) > LONGEST || label.chars().any(char::is_control) {
        return Err(Error::Invalid(format!("A label needs between 1 and {LONGEST} characters.")));
    }
    Ok(label)
}

/// Whether there is such a label. One that isn't on the list any more still
/// is while something has it.
fn is_known(db: &Connection, label: &str) -> Result<bool> {
    Ok(list(db)?.iter().any(|one| one == label)
        || db.prepare_cached("SELECT 1 FROM nodes WHERE label = ?1")?.exists([label])?)
}

/// Those on the list, and any other that something still has.
pub fn every(db: &Connection) -> Result<BTreeSet<String>> {
    let mut query = db.prepare_cached("SELECT DISTINCT label FROM nodes WHERE label IS NOT NULL")?;
    let used = query.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(list(db)?.into_iter().chain(used).collect())
}

pub(super) fn of(db: &Connection, id: &str) -> Result<Option<String>> {
    Ok(db.prepare_cached("SELECT label FROM nodes WHERE id = ?1")?.query_row([id], |r| r.get(0))?)
}

/// Gives an item and all in it a label, another one, or none.
pub fn set(db: &Connection, access: &Access, id: &str, label: Option<&str>) -> Result<Item> {
    let old = editable(db, access, id)?;
    if old.label.is_some() && old.label.as_deref() != label && !old.can_unlabel {
        access.kept_from.replace(Some(old.id));
        return Err(Error::Forbidden(NOT_YOURS));
    }
    change(db, &access.by, id, label)?;
    item(db, access, id)
}

/// The same by an administrator, who has been let in already and may not see
/// what is in it.
pub fn remove(db: &Connection, by: &By, id: &str) -> Result<()> {
    change(db, by, id, None)
}

fn change(db: &Connection, by: &By, id: &str, label: Option<&str>) -> Result<()> {
    let was = of(db, id)?;
    if was.as_deref() == label {
        return Ok(());
    }
    match label {
        Some(label) if !is_known(db, label)? => return Err(Error::Invalid(format!("This server has no label “{label}”."))),
        Some(_) => {}
        None => {
            let query = "SELECT up.label IS NOT NULL FROM nodes n JOIN nodes up ON up.id = n.parent WHERE n.id = ?1";
            if db.prepare_cached(query)?.query_row([id], |r| r.get(0)).optional()?.unwrap_or(false) {
                return Err(Error::Invalid("The folder it is in has a label, which counts for all in it. Move it out of there first.".into()));
            }
        }
    }
    let items = put(db, id, was.as_deref(), label)?;
    let entry = Entry::new(Event::Label, by).item(db, id)?.with("was", &was).with("label", label).with("items", items);
    entry.saying(label.unwrap_or("none")).save(db)
}

/// Puts a label on an item and on what is in it, down to where something has
/// another than `was`. Returns on how many.
fn put(db: &Connection, id: &str, was: Option<&str>, label: Option<&str>) -> Result<usize> {
    let mut query = db.prepare_cached(
        "WITH RECURSIVE down(id) AS (
             SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id WHERE n.label IS ?2)
         SELECT id FROM down",
    )?;
    let nodes = query.query_map((id, was), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let mut set = db.prepare_cached("UPDATE nodes SET label = ?2, meta_rev = ?3, seq = ?3 WHERE id = ?1")?;
    for node in &nodes {
        // Each its own number, so that a page of changes can end anywhere.
        set.execute((node, label, next_seq(db)?))?;
    }
    Ok(nodes.len())
}

/// What goes into a labelled folder takes on its label, unless it has one.
pub(super) fn take_on(db: &Connection, id: &str, folder: &str) -> Result<()> {
    if let Some(label) = of(db, folder)?
        && of(db, id)?.is_none()
    {
        put(db, id, None, Some(&label))?;
    }
    Ok(())
}

/// The label of something new: what it came with, as a copy does, or else that
/// of its folder.
pub(super) fn for_new(db: &Connection, folder: &str, wish: Option<&str>) -> Result<Option<String>> {
    match wish {
        Some(wish) if is_known(db, wish)? => Ok(Some(wish.into())),
        _ => of(db, folder),
    }
}

/// What has a label, without what only has it because its folder does.
const TOPS: &str = "SELECT n.id, n.label, n.name, n.kind, s.owner IS NULL, u.name FROM nodes n
    LEFT JOIN nodes up ON up.id = n.parent JOIN spaces s ON s.id = n.space LEFT JOIN users u ON u.id = s.owner
    WHERE n.label IS NOT NULL AND n.trashed_at IS NULL";
/// Nobody reads more of them.
const LONGEST_LIST: usize = 1000;

/// What someone can see that has a label.
pub fn found(db: &Connection, access: &Access) -> Result<Vec<Found>> {
    let mut query = db.prepare_cached(&format!(
        "{TOPS} AND n.zone IN (SELECT value FROM json_each(?1))
             AND (up.id IS NULL OR up.label IS NOT n.label OR up.zone NOT IN (SELECT value FROM json_each(?1)))
         ORDER BY n.label, n.name_key"
    ))?;
    let ids = query.query_map([access.ids()], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let mut found = vec![];
    for id in ids {
        if found.len() < LONGEST_LIST && !is_gone(db, &id)? {
            found.push(Found { item: item(db, access, &id)?, path: path(db, access, &id)? });
        }
    }
    Ok(found)
}

/// Something with a label, for administrators. They see that, not what is in it.
#[derive(Debug, Serialize)]
pub struct Labelled {
    pub id: String,
    pub label: String,
    pub name: String,
    pub kind: Kind,
    /// Whose files it is among, or none for a shared space.
    pub owner: Option<String>,
}

pub fn all(db: &Connection) -> Result<Vec<Labelled>> {
    let mut query = db.prepare_cached(&format!("{TOPS} AND (up.id IS NULL OR up.label IS NOT n.label) ORDER BY n.label, n.name_key"))?;
    let rows = query.query_map((), |r| {
        let kind = match r.get_ref(3)?.as_str()? {
            "folder" => Kind::Folder,
            "link" => Kind::Link,
            "package" => Kind::Package,
            _ => Kind::File,
        };
        let owner = if r.get(4)? { None } else { r.get(5)? };
        Ok(Labelled { id: r.get(0)?, label: r.get(1)?, name: r.get(2)?, kind, owner })
    })?;
    let mut all = vec![];
    for one in rows {
        let one = one?;
        if all.len() < LONGEST_LIST && !is_gone(db, &one.id)? {
            all.push(one);
        }
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, into, over, trashed};
    use super::*;

    impl World {
        fn label(&self, user: &User, item: &Item, label: Option<&str>) -> Result<Item> {
            self.as_user(user, |db, a| set(db, a, &item.id, label))
        }

        fn label_of(&self, item: &Item) -> Option<String> {
            self.db.run_blocking(|db| of(db, &item.id)).unwrap()
        }
    }

    const CUI: Option<&str> = Some("CUI");

    fn cui() -> Option<String> {
        Some("CUI".into())
    }

    #[test]
    fn a_folder_labels_all_in_it() {
        let w = World::new();
        let folder = w.folder(&w.own, "plans");
        let inner = w.folder(&folder.id, "inner");
        let file = w.file(&inner.id, "drawing");
        let beside = w.file(&w.own, "beside");
        let labelled = w.label(&w.ann, &folder, CUI).unwrap();
        assert_eq!((labelled.label.clone(), labelled.can_unlabel), (cui(), true));
        assert!(labelled.meta_rev > folder.meta_rev && labelled.content_rev == folder.content_rev);
        assert_eq!((w.label_of(&inner), w.label_of(&file), w.label_of(&beside)), (cui(), cui(), None));
        // Also what comes later, whatever it is and however it comes.
        assert_eq!(w.file(&inner.id, "new").label, cui());
        assert_eq!(w.folder(&inner.id, "new folder").label, cui());
        w.ann(|db, a| update(db, a, &beside.id, &into(&inner.id))).unwrap();
        assert_eq!(w.label_of(&beside), cui());
        // It can't lose it there, but keeps it outside, until someone says so.
        assert!(matches!(w.label(&w.ann, &beside, None), Err(Error::Invalid(_))));
        w.ann(|db, a| update(db, a, &beside.id, &into(&w.own))).unwrap();
        assert_eq!(w.label_of(&beside), cui());
        assert_eq!(w.label(&w.ann, &beside, None).unwrap().label, None);
        assert_eq!(w.label(&w.ann, &folder, None).unwrap().label, None);
        assert_eq!((w.label_of(&inner), w.label_of(&file)), (None, None));
    }

    #[test]
    fn another_label_inside_stays() {
        let w = World::new();
        w.db.run_blocking(|db| set_list(db, &By::server(), &["CUI".into(), " ITAR ".into()])).unwrap();
        let folder = w.folder(&w.own, "plans");
        let inner = w.folder(&folder.id, "inner");
        let deep = w.file(&inner.id, "deep");
        w.label(&w.ann, &inner, Some("ITAR")).unwrap();
        w.label(&w.ann, &folder, CUI).unwrap();
        let same = w.file(&inner.id, "same");
        w.label(&w.ann, &same, CUI).unwrap();
        w.label(&w.ann, &folder, None).unwrap();
        // What is in the other one still has to have some label.
        assert_eq!((w.label_of(&folder), w.label_of(&inner).as_deref(), w.label_of(&deep).as_deref()), (None, Some("ITAR"), Some("ITAR")));
        assert_eq!(w.label_of(&same), cui());
        let found = |names: &[&str]| {
            assert_eq!(w.ann(found).unwrap().iter().map(|f| f.item.name.as_str()).collect::<Vec<_>>(), names);
        };
        found(&["same", "inner"]);
        w.ann(|db, a| update(db, a, &inner.id, &trashed(true))).unwrap();
        found(&[]);
        assert!(w.db.run_blocking(|db| all(db)).unwrap().is_empty());
        w.ann(|db, a| update(db, a, &inner.id, &trashed(false))).unwrap();
        assert_eq!(w.db.run_blocking(|db| all(db)).unwrap().len(), 2);
    }

    #[test]
    fn only_those_who_share_it_take_a_label_away() {
        let w = World::new();
        let folder = w.folder(&w.own, "plans");
        let file = w.file(&folder.id, "drawing");
        let bob = |role| (sharing::Principal { kind: "user".into(), principal: "bob".into() }, Some(role));
        let share = |(to, role)| w.ann(|db, a| sharing::share(db, a, &folder.id, &to, role)).unwrap();
        share(bob(Role::Viewer));
        assert!(matches!(w.label(&w.bob, &file, CUI), Err(Error::Forbidden(_))));
        share(bob(Role::Editor));
        let labelled = w.label(&w.bob, &file, CUI).unwrap();
        assert!(!labelled.can_unlabel);
        assert!(matches!(w.label(&w.bob, &file, None), Err(Error::Forbidden(_))));
        assert_eq!(w.label(&w.ann, &file, None).unwrap().label, None);
        w.label(&w.bob, &file, CUI).unwrap();
        w.db.run_blocking(|db| remove(db, &By::server(), &file.id)).unwrap();
        assert_eq!(w.label_of(&file), None);
    }

    #[test]
    fn copies_keep_the_label() {
        let w = World::new();
        let file = w.file(&w.own, "drawing");
        w.label(&w.ann, &file, CUI).unwrap();
        // Saved over what someone else changed meanwhile.
        w.put(&w.ann, 11, over(&file, file.content_rev)).unwrap();
        let copy = w.put(&w.ann, 12, over(&file, file.content_rev)).unwrap().conflict_copy.unwrap();
        assert_eq!(copy.label, cui());
        // Finder says what its copy was like. Not just anything counts.
        let wish = |name: &str, label: &str| {
            let details = Details { label: Some(label.into()), ..Details::default() };
            w.ann(|db, a| create_folder(db, a, &w.own, name, &details)).unwrap().label
        };
        assert_eq!((wish("a", "CUI"), wish("b", "Nonsense")), (cui(), None));
    }

    #[test]
    fn the_list_is_kept_in_order() {
        let w = World::new();
        let set = |labels: &[&str]| {
            let labels: Vec<String> = labels.iter().map(|&label| label.into()).collect();
            w.db.run_blocking(|db| set_list(db, &By::server(), &labels))
        };
        let file = w.file(&w.own, "drawing");
        w.label(&w.ann, &file, CUI).unwrap();
        assert!(set(&["CUI", "cui"]).is_err() && set(&[""]).is_err() && set(&["x".repeat(21).as_str()]).is_err());
        assert!(set(&[]).unwrap().is_empty());
        // What has it keeps it, and can lose it.
        assert_eq!(w.label_of(&file), cui());
        assert_eq!(w.label(&w.ann, &file, None).unwrap().label, None);
        assert!(matches!(w.label(&w.ann, &file, CUI), Err(Error::Invalid(_))));
    }
}
