//! Packages: folders that are one document to a Mac.
//!
//! What is in one isn't items of its own. Each version has a manifest, an
//! object like any other, that lists all of it: every folder, file and link,
//! and which object holds each file. So a package changes as a whole or not
//! at all, and its versions, conflicts and trash are those of a file.
//!
//! Files that stay the same from one version to the next share an object. A
//! client may name one that the package has or had, or that it has uploaded
//! itself. It can't name any other.

use super::*;

const LARGEST: usize = 200_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// From the top of the package, with `/` between names.
    pub path: String,
    /// A folder, a file or a link.
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(default)]
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// The object with its resource fork, and the hash of that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_hash: Option<String>,
    #[serde(default)]
    pub executable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(flatten)]
    pub details: Details,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Manifest {
    pub entries: Vec<Entry>,
}

/// Refuses a list that couldn't become a folder on a Mac, or that would reach
/// outside of it.
pub fn check(entries: &[Entry]) -> Result<()> {
    let refuse = |why: String| Err(Error::Invalid(why));
    if entries.len() > LARGEST {
        return refuse("There are too many files in that package.".into());
    }
    let mut folders = BTreeSet::from([String::new()]);
    let mut keys = BTreeSet::new();
    for entry in entries {
        let path = &entry.path;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        if path.starts_with('/') || name.is_empty() || name == "." || name == ".." || name.contains('\0') || length(name) > LONGEST_NAME {
            return refuse(format!("The package has a file with a name that can’t be used: “{path}”."));
        }
        // Its folder comes before it, and is one: not a link to elsewhere.
        if !folders.contains(parent) {
            return refuse(format!("The package has no folder for “{path}”."));
        }
        if !keys.insert(name_key(path)) {
            return refuse(format!("The package has two files whose names are the same to a Mac: “{path}”."));
        }
        let fits = match entry.kind {
            Kind::Folder => {
                folders.insert(path.clone());
                entry.object.is_none() && entry.fork.is_none() && entry.target.is_none()
            }
            Kind::File => entry.object.is_some() && entry.target.is_none(),
            Kind::Link => {
                clean_target(entry.target.as_deref().unwrap_or(""))?;
                entry.object.is_none() && entry.fork.is_none()
            }
            Kind::Space | Kind::Package => false,
        };
        if !fits {
            return refuse(format!("The package’s list makes no sense at “{path}”."));
        }
        entry.details.check()?;
    }
    Ok(())
}

/// Finds the objects of a new version of `item`, or of a new package, and
/// notes in `entries` what is known of them. The manifest itself isn't there
/// yet: see `Contents::object`.
pub fn gather(db: &Connection, access: &Access, item: Option<&str>, entries: &mut [Entry]) -> Result<Contents> {
    let mut contents = Contents { is_package: true, ..Contents::default() };
    let mut known: BTreeMap<String, (u64, Option<String>)> = BTreeMap::new();
    let mut kept = db.prepare_cached(
        "SELECT o.size, o.hash FROM uses u JOIN objects o ON o.id = u.object WHERE u.node = ?1 AND u.object = ?2 LIMIT 1",
    )?;
    let mut find = |id: &String| -> Result<(u64, Option<String>)> {
        if let Some(known) = known.get(id) {
            return Ok(known.clone());
        }
        let found = kept.query_row((item, id), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        let found = match found {
            Some(found) => found,
            None => {
                let new = finished_upload(db, access, id)?;
                contents.new.push(new.clone());
                (new.size, new.hash)
            }
        };
        contents.parts.insert(id.clone());
        known.insert(id.clone(), found.clone());
        Ok(found)
    };
    for entry in entries {
        if let Some(object) = &entry.object {
            (entry.size, entry.hash) = find(object)?;
            contents.size += entry.size;
        }
        if let Some(fork) = &entry.fork {
            let (size, hash) = find(fork)?;
            entry.fork_hash = hash;
            contents.size += size;
        }
    }
    Ok(contents)
}

/// The same for packages with the same in them, whichever objects hold it and
/// whenever it was written. None if that isn't known of some file in it.
pub fn hash(entries: &[Entry]) -> Option<String> {
    let mut lines = vec![];
    for e in entries {
        if e.object.is_some() && e.hash.is_none() || e.fork.is_some() && e.fork_hash.is_none() {
            return None;
        }
        let kind = e.kind.in_db();
        let what = (&e.path, kind, &e.hash, &e.fork_hash, e.executable, &e.target, &e.details.attributes);
        lines.push(serde_json::to_string(&what).unwrap());
    }
    lines.sort();
    Some(hex(&sha256(lines.join("\n").as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{World, at, over, trashed, uploaded};
    use super::*;

    fn entry(path: &str, kind: Kind, object: Option<&str>) -> Entry {
        let target = (kind == Kind::Link).then(|| "elsewhere".to_owned());
        Entry {
            path: path.into(), kind, object: object.map(str::to_owned), size: 0, hash: None, fork: None, fork_hash: None,
            executable: false, target, details: Details::default(),
        }
    }

    fn file(path: &str, object: &str) -> Entry {
        entry(path, Kind::File, Some(object))
    }

    impl World {
        /// As after `POST /api/uploads/{id}/finish`. Its hash is that of its name.
        fn upload(&self, user: &User, name: &str, size: u64) -> String {
            let new = NewObject { id: new_id(), size, hash: Some(content_hash([name.as_bytes()])) };
            self.db.run_blocking(|tx| uploaded(tx, user, &new)).unwrap();
            new.id
        }

        fn save(&self, user: &User, mut entries: Vec<Entry>, to: Commit) -> Result<Committed> {
            self.db.run_blocking(|db| {
                let access = Access::of(db, user)?;
                check(&entries)?;
                let mut contents = gather(db, &access, to.item.as_deref(), &mut entries)?;
                let manifest = NewObject { id: new_id(), size: 1, hash: hash(&entries) };
                contents.object = manifest.id.clone();
                uploaded(db, user, &manifest)?;
                contents.new.push(manifest);
                commit(db, &access, user, &new_id(), &contents, &to, 2)
            })
        }

        fn dropped(&self) -> usize {
            self.db.run_blocking(|tx| dropped_objects(tx, i64::MAX)).unwrap().len()
        }
    }

    #[test]
    fn lists_that_reach_outside_are_refused() {
        let (folder, link) = (|p| entry(p, Kind::Folder, None), |p| entry(p, Kind::Link, None));
        assert!(check(&[folder("a"), file("a/b", "o"), link("a/c"), file("..x", "o")]).is_ok());
        for bad in [
            vec![file("../a", "o")],
            vec![folder("a"), file("a/../../b", "o")],
            vec![file("/a", "o")],
            vec![file("", "o")],
            vec![folder("a"), file("a//b", "o")],
            vec![file("a/b", "o"), folder("a")],
            vec![link("a"), file("a/b", "o")],
            vec![file("a", "o"), file("a/b", "o")],
            vec![file("ß", "o"), file("SS", "o")],
            vec![entry("a", Kind::File, None)],
            vec![entry("a", Kind::Folder, Some("o"))],
            vec![entry("a", Kind::Package, None)],
            vec![file(&"x".repeat(256), "o")],
        ] {
            assert!(matches!(check(&bad), Err(Error::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_package_shares_what_stays_the_same() {
        let w = World::new();
        let (big, old, new) = (w.upload(&w.ann, "big", 500), w.upload(&w.ann, "old", 10), w.upload(&w.ann, "new", 20));
        let one = w.save(&w.ann, vec![file("big", &big), file("text", &old)], at(&w.team, "a.rtfd")).unwrap().item;
        assert_eq!((one.kind, one.size), (Kind::Package, 510));
        let used = || w.ann(|db, _| usage(db, &w.team)).unwrap();
        assert_eq!(used(), 511);
        let two = w.save(&w.ann, vec![file("big", &big), file("text", &new)], over(&one, one.content_rev)).unwrap().item;
        assert_eq!((two.size, used(), w.dropped()), (520, 532, 0), "500 of it only once");
        // The first version goes, and what only it used.
        let three = w.save(&w.ann, vec![file("big", &big)], over(&two, two.content_rev)).unwrap().item;
        assert_eq!((three.size, w.dropped()), (500, 2));
        // An old version brings back its files.
        let old_version = w.ann(|db, a| versions(db, a, &one.id)).unwrap()[1].id.clone();
        let back = w.ann(|db, a| restore_version(db, a, &w.ann, &one.id, &old_version, 2)).unwrap();
        assert_eq!((back.size, back.hash), (520, two.hash));
        assert!(w.ann(|db, a| part(db, a, &one.id, &new)).is_ok());
        w.ann(|db, a| update(db, a, &one.id, &trashed(true))).unwrap();
        w.ann(|db, a| delete(db, a, &one.id, None, None, true)).unwrap();
        assert_eq!(used(), 0);
        assert_eq!(w.db.run_blocking(|tx| Ok(tx.query_row("SELECT count(*) FROM objects WHERE dropped_at IS NULL", (), |r| r.get::<_, i64>(0))?)).unwrap(), 0);
    }

    #[test]
    fn only_ones_own_contents_can_be_named() {
        let w = World::new();
        let (anns, bobs) = (w.upload(&w.ann, "a", 5), w.upload(&w.bob, "b", 5));
        let private = w.save(&w.ann, vec![file("f", &anns)], at(&w.own, "p.rtfd")).unwrap().item;
        for stolen in [&anns, &new_id()] {
            assert!(w.save(&w.bob, vec![file("f", stolen)], at(&w.team, "p.rtfd")).is_err());
        }
        assert!(w.save(&w.ann, vec![file("f", &bobs)], over(&private, private.content_rev)).is_err());
        assert!(w.names(&w.team).is_empty());
    }

    #[test]
    fn packages_conflict_as_a_whole() {
        let w = World::new();
        let ids: Vec<String> = ["1", "2", "3"].iter().map(|n| w.upload(&w.ann, n, 1)).collect();
        let first = w.save(&w.ann, vec![file("a", &ids[0])], at(&w.team, "d.rtfd")).unwrap().item;
        let second = w.save(&w.ann, vec![file("a", &ids[1])], over(&first, first.content_rev)).unwrap().item;
        // Bob saves the same as Ann did: no conflict.
        let twin = w.upload(&w.bob, "2", 1);
        let same = w.save(&w.bob, vec![file("a", &twin)], over(&first, first.content_rev)).unwrap();
        assert!(same.conflict_copy.is_none() && same.item.content_rev == second.content_rev);
        // And something else, using what the package already had.
        let other = w.save(&w.bob, vec![file("a", &ids[0]), file("b", &ids[1])], over(&first, first.content_rev)).unwrap();
        let copy = other.conflict_copy.unwrap();
        assert_eq!((copy.kind, copy.size, other.item.size), (Kind::Package, 2, 1));
        assert!(copy.name.starts_with("d (Bob’s") && copy.name.ends_with(".rtfd"), "{}", copy.name);
        // It has its own hold on them.
        w.ann(|db, a| update(db, a, &first.id, &trashed(true))).unwrap();
        w.ann(|db, a| delete(db, a, &first.id, None, None, true)).unwrap();
        assert!(w.bob(|db, a| part(db, a, &copy.id, &ids[1])).is_ok());
        // A file can't take a package's place, nor the other way around.
        assert!(matches!(w.put(&w.ann, 1, over(&copy, copy.content_rev)), Err(Error::Invalid(_))));
    }
}
