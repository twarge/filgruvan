//! What is on the disk now, and which of it is what the server knows.
//!
//! The place counts first: many programs save to a new file and give it the
//! old one's name, and that has to stay the same document. Only what isn't
//! found at its place is looked for by its inode, which stays the same when
//! something is moved.

use crate::{
    disk::{Disk, Look, What},
    error::{Error, Result},
    item::{Item, Kind},
    names,
    records::Synced,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::OsString,
    path::PathBuf,
    sync::Arc,
};

#[derive(Debug)]
pub struct Node {
    pub path: PathBuf,
    pub name: OsString,
    pub look: Look,
    /// Zero for what is at the top, which is zero itself.
    pub parent: usize,
    pub children: Vec<usize>,
    /// Which item it is. None if it is new.
    pub id: Option<String>,
    pub kind: Kind,
    /// It doesn't belong on a server.
    pub stays: bool,
    /// Can't be looked into: unreadable, or another disk.
    pub shut: Option<String>,
    /// Part of a package.
    pub inside: bool,
}

impl Node {
    /// Its name as text. Others can't be on the server.
    pub fn text(&self) -> Option<&str> {
        self.name.to_str()
    }
}

pub struct Seen {
    /// Folders come before what is in them.
    pub nodes: Vec<Node>,
    pub by_id: HashMap<String, usize>,
    /// Something was moved while it was looked at. What seems to be missing
    /// may just have been missed.
    pub restless: bool,
}

pub type Items = HashMap<String, Arc<Item>>;
pub type AllSynced = HashMap<String, Arc<Synced>>;

fn walk(disk: &Disk, synced: &AllSynced) -> Result<Seen> {
    let known: HashSet<u64> = synced.values().map(|s| s.inode).collect();
    let top = Look { what: What::Folder, size: 0, modified: 0, changed: 0, inode: 0, born: 0, mode: 0o700, device: 0 };
    let root = Node {
        path: PathBuf::new(),
        name: OsString::new(),
        look: top,
        parent: 0,
        children: vec![],
        id: None,
        kind: Kind::Folder,
        stays: false,
        shut: None,
        inside: false,
    };
    let mut seen = Seen { nodes: vec![root], by_id: HashMap::new(), restless: false };
    let mut at = 0;
    while at < seen.nodes.len() {
        let node = &seen.nodes[at];
        if node.look.what != What::Folder || node.stays || node.shut.is_some() {
            at += 1;
            continue;
        }
        let entries = match disk.list(&node.path) {
            Ok(entries) => entries,
            // Without the top there is nothing to go by.
            Err(e) if at == 0 => return Err(Error::Stop(format!("{} can’t be read: {e}", disk.root.display()))),
            Err(Error::Moved) => {
                seen.restless = true;
                at += 1;
                continue;
            }
            Err(e) => {
                seen.nodes[at].shut = Some(format!("What is in it can’t be read. {e}"));
                at += 1;
                continue;
            }
        };
        let path = node.path.clone();
        for (name, look) in entries {
            if look.what == What::Other || at == 0 && name == names::OWN {
                continue;
            }
            let is_folder = look.what == What::Folder;
            let is_foreign = is_folder && !disk.is_ours(&look);
            // Something that is on the server already isn't left behind for its name.
            let is_library = is_folder && names::is_library(&name.to_string_lossy());
            let stays = (names::stays_here(&name) || is_library) && !known.contains(&look.inode);
            let new = seen.nodes.len();
            seen.nodes[at].children.push(new);
            seen.nodes.push(Node {
                path: path.join(&name),
                name,
                look,
                parent: at,
                children: vec![],
                id: None,
                kind: match look.what {
                    What::Folder => Kind::Folder,
                    What::Link => Kind::Link,
                    _ => Kind::File,
                },
                stays,
                shut: is_foreign.then(|| "It is on another disk. Only one disk is synced.".to_owned()),
                inside: false,
            });
        }
        at += 1;
    }
    Ok(seen)
}

type One = (u64, i64);

struct Match<'a> {
    seen: Seen,
    synced: &'a AllSynced,
    /// By the ID of the folder and the name in it.
    /// There can be two: one was deleted here, which the server doesn't know
    /// yet, and one has come from there since.
    places: HashMap<(Option<&'a str>, &'a str), Vec<&'a str>>,
    by_one: HashMap<One, Vec<&'a str>>,
    here: HashSet<One>,
}

impl Match<'_> {
    fn is(&mut self, node: usize, id: &str) {
        self.seen.nodes[node].kind = self.synced[id].kind;
        self.seen.nodes[node].stays = false;
        self.seen.nodes[node].id = Some(id.to_owned());
        self.seen.by_id.insert(id.to_owned(), node);
    }

    fn is_free(&self, id: &str, what: What) -> bool {
        !self.seen.by_id.contains_key(id) && self.synced[id].what() == what
    }

    /// Finds what is in this folder by name, and in the folders in it.
    fn places_in(&mut self, folder: usize) {
        let mut queue = VecDeque::from([folder]);
        while let Some(folder) = queue.pop_front() {
            for at in self.seen.nodes[folder].children.clone() {
                let node = &self.seen.nodes[at];
                let Some(name) = node.name.to_str() else { continue };
                let look = node.look;
                let ids = self.places.get(&(self.seen.nodes[folder].id.as_deref(), name)).into_iter().flatten();
                let free: Vec<&str> = ids.copied().filter(|id| self.is_free(id, look.what)).collect();
                let itself = free.iter().find(|id| self.synced[**id].is_same_one(&look));
                let Some(&id) = itself.or(free.first()) else { continue };
                let was = &self.synced[id];
                let is_elsewhere = !was.is_same_one(&look) && self.here.contains(&(was.inode, was.born));
                // Another one took its place, as when two swapped names.
                // Nobody saves a folder to a new one, but a file has to have
                // been known before.
                let is_other = || look.what == What::Folder || self.by_one.contains_key(&(look.inode, look.born));
                if is_elsewhere && is_other() {
                    continue;
                }
                self.is(at, id);
                if self.synced[id].kind.is_folder() {
                    queue.push_back(at);
                }
            }
        }
    }

    fn rest(&mut self, items: &Items, folders: &HashSet<(&str, String)>) {
        for at in 1..self.seen.nodes.len() {
            let node = &self.seen.nodes[at];
            let above = &self.seen.nodes[node.parent];
            if above.inside || above.kind == Kind::Package {
                self.seen.nodes[at].inside = true;
                continue;
            }
            if node.id.is_some() {
                continue;
            }
            let look = node.look;
            let found = self.by_one.get(&(look.inode, look.born)).and_then(|ids| ids.iter().find(|id| self.is_free(id, look.what)));
            if let Some(&id) = found {
                self.is(at, id);
                if self.synced[id].kind.is_folder() {
                    self.places_in(at);
                }
                continue;
            }
            // A new one. What it is to a Mac, unless the server has a plain
            // folder there.
            let Some(name) = node.name.to_str() else { continue };
            if look.what == What::Folder && names::is_package(name) {
                let is_folder = above.id.as_deref().is_some_and(|id| folders.contains(&(id, names::key(name))));
                if !is_folder && !items.is_empty() {
                    self.seen.nodes[at].kind = Kind::Package;
                }
            }
        }
    }
}

pub fn look(disk: &Disk, synced: &AllSynced, items: &Items) -> Result<Seen> {
    let seen = walk(disk, synced)?;
    let here = seen.nodes.iter().map(|node| (node.look.inode, node.look.born)).collect();
    let mut by_one: HashMap<One, Vec<&str>> = HashMap::new();
    for s in synced.values() {
        by_one.entry((s.inode, s.born)).or_default().push(&s.id);
    }
    // Two can have the same file, when one was moved over another and this
    // client was stopped before it noted that the first is gone. It belongs to
    // one that lives, and to the one that had it last. Otherwise it would be
    // removed along with the other.
    let lives = |id: &str| items.get(id).is_some_and(|item| item.trashed.is_none());
    by_one.values_mut().filter(|ids| ids.len() > 1).for_each(|ids| ids.sort_by_key(|id| (!lives(id), -synced[*id].at)));
    let mut places: HashMap<_, Vec<&str>> = HashMap::new();
    for s in synced.values() {
        places.entry((s.parent.as_deref(), s.name.as_str())).or_default().push(&s.id);
    }
    // First the one that the server has there, too.
    let is_there = |id: &str| items.get(id).is_some_and(|item| item.parent == synced[id].parent && item.name == synced[id].served);
    places.values_mut().filter(|ids| ids.len() > 1).for_each(|ids| ids.sort_by_key(|id| (!is_there(id), *id)));
    let mut matching = Match { seen, synced, places, by_one, here };
    matching.places_in(0);
    let folders = items.values().filter(|item| item.kind == Kind::Folder && names::is_package(&item.name) && item.trashed.is_none());
    let folders = folders.filter_map(|item| Some((item.parent.as_deref()?, names::key(&item.name)))).collect();
    matching.rest(items, &folders);
    Ok(matching.seen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::Synced;
    use std::{fs, path::Path, sync::Arc};

    struct Folder {
        dir: tempfile::TempDir,
        disk: Disk,
        synced: AllSynced,
    }

    impl Folder {
        fn new() -> Self {
            let dir = tempfile::tempdir_in(option_env!("CARGO_TARGET_TMPDIR").unwrap_or(".")).unwrap();
            let id = Disk::prepare(dir.path()).unwrap();
            let disk = Disk::open(dir.path(), &id).unwrap();
            Self { dir, disk, synced: HashMap::new() }
        }

        fn at(&self, path: &str) -> PathBuf {
            self.dir.path().join(path)
        }

        /// Makes a file or folder, and notes it as synced under its own path.
        fn add(&mut self, path: &str) {
            if let Some(folder) = path.strip_suffix('/') {
                fs::create_dir(self.at(folder)).unwrap();
            } else {
                fs::write(self.at(path), path).unwrap();
            }
            let (path, kind) = path.strip_suffix('/').map_or((path, Kind::File), |path| (path, Kind::Folder));
            let (parent, name) = path.rsplit_once('/').map_or((None, path), |(parent, name)| (Some(parent.to_owned()), name));
            let item = Item {
                id: path.to_owned(),
                parent,
                name: name.to_owned(),
                kind,
                size: 0,
                executable: false,
                content_rev: 1,
                meta_rev: 1,
                modified: 0,
                trashed: None,
                role: "editor".into(),
                shared: false,
                is_share: false,
                hash: None,
                fork: None,
                target: None,
            };
            let look = self.disk.look(Path::new(path)).unwrap().unwrap();
            self.synced.insert(path.to_owned(), Arc::new(Synced::new(&item, name, &look)));
        }

        fn mv(&self, from: &str, to: &str) {
            fs::rename(self.at(from), self.at(to)).unwrap();
        }

        /// Where each known item is, as `id=path`, and new ones as `=path`.
        fn look(&self) -> String {
            let seen = look(&self.disk, &self.synced, &HashMap::new()).unwrap();
            let shown = seen.nodes.iter().skip(1).map(|n| (n.id.clone().unwrap_or_default(), n.path.display().to_string()));
            let mut shown: Vec<_> = shown.filter(|(id, path)| id != path).map(|(id, path)| format!("{id}={path}")).collect();
            shown.sort();
            shown.join(" ")
        }
    }

    #[test]
    fn a_save_through_a_new_file_stays_the_same_item() {
        let mut f = Folder::new();
        f.add("a");
        fs::write(f.at("a.new"), "new").unwrap();
        f.mv("a.new", "a");
        assert_eq!(f.look(), "");
        // Vim's way: the old one is moved away first.
        f.mv("a", "a~");
        fs::write(f.at("a"), "newer").unwrap();
        assert_eq!(f.look(), "=a~");
        let mut f = Folder::new();
        f.add("a");
        f.mv("a", "a~");
        fs::write(f.at("a"), "newer").unwrap();
        assert_eq!(f.look(), "=a~");
    }

    #[test]
    fn follows_what_is_moved() {
        let mut f = Folder::new();
        for path in ["d/", "d/x", "d/e/", "d/e/y", "z"] {
            f.add(path);
        }
        f.mv("d", "m");
        assert_eq!(f.look(), "d/e/y=m/e/y d/e=m/e d/x=m/x d=m");
        f.mv("m/e/y", "y");
        assert_eq!(f.look(), "d/e/y=y d/e=m/e d/x=m/x d=m");
        // A new folder in the old one's place is another folder.
        fs::create_dir(f.at("d")).unwrap();
        assert_eq!(f.look(), "=d d/e/y=y d/e=m/e d/x=m/x d=m");
    }

    #[test]
    fn follows_two_that_swapped_names() {
        let mut f = Folder::new();
        for path in ["a", "b", "c/", "c/1", "e/", "e/2"] {
            f.add(path);
        }
        f.mv("a", "t");
        f.mv("b", "a");
        f.mv("t", "b");
        f.mv("c", "t");
        f.mv("e", "c");
        f.mv("t", "e");
        assert_eq!(f.look(), "a=b b=a c/1=e/1 c=e e/2=c/2 e=c");
    }

    /// One was deleted here, and another has come to its place since.
    #[test]
    fn knows_which_of_two_it_is() {
        for (gone, came) in [("a", "b"), ("b", "a")] {
            let mut f = Folder::new();
            f.add("a");
            f.add("b");
            fs::remove_file(f.at(gone)).unwrap();
            f.mv(came, gone);
            let place = f.synced[gone].name.clone();
            let mut moved = Synced::clone(&f.synced[came]);
            moved.name = place;
            f.synced.insert(came.to_owned(), Arc::new(moved));
            assert_eq!(f.look(), format!("{came}={gone}"));
        }
    }

    #[test]
    fn leaves_what_belongs_here() {
        let mut f = Folder::new();
        f.add("a.part");
        fs::write(f.at("b.part"), "x").unwrap();
        fs::create_dir_all(f.at("c.nosync/d")).unwrap();
        let seen = look(&f.disk, &f.synced, &HashMap::new()).unwrap();
        let stays: Vec<_> = seen.nodes.iter().filter(|n| n.stays).map(|n| n.path.display().to_string()).collect();
        assert_eq!(seen.nodes.len(), 4, "not even looked into");
        assert!(stays.len() == 2 && !stays.contains(&"a.part".to_owned()), "{stays:?}");
    }
}
