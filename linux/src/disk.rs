//! The folder on this computer. All access goes folder by folder from the top
//! and refuses links on the way, so that nothing outside is ever touched.
//!
//! Whatever replaces or removes something checks right before that it still is
//! what it was when that was decided.

use crate::{
    crypto::{self, ContentHash, PART},
    error::{Error, Result},
    names,
    server::Fuse,
    watch::Watch,
};
use rustix::{
    fs::{AtFlags, CWD, Dir, FileType, Mode, OFlags, RenameFlags, fsync, mkdirat, openat, readlinkat, renameat_with, symlinkat, unlinkat},
    io::Errno,
};
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::FileExt},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const FOLDER: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
/// Without waiting, should it be a pipe by now.
const FILE: OFlags = OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::NONBLOCK);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Folder,
    File,
    Link,
    /// A socket or a device.
    Other,
}

/// How something on the disk looks from outside. Times are in nanoseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    pub what: What,
    pub size: u64,
    pub modified: i64,
    /// When anything about it changed last. No program can set this.
    pub changed: i64,
    pub inode: u64,
    /// Inodes are used again. With this it is still the same one.
    pub born: i64,
    pub mode: u32,
    pub device: u64,
}

impl Look {
    /// Whether it has the same contents, as far as can be told from outside.
    pub fn is_same(&self, other: &Self) -> bool {
        self.changed == other.changed && self.is_as_before(other)
    }

    /// The same, for something that this client moved itself in between.
    pub fn is_as_before(&self, other: &Self) -> bool {
        (self.what, self.size, self.modified, self.inode) == (other.what, other.size, other.modified, other.inode)
    }

    pub fn is_executable(&self) -> bool {
        self.mode & 0o100 != 0
    }

    pub fn is_writable(&self) -> bool {
        self.mode & 0o222 != 0
    }

    /// How long nothing has happened to it. A clock that was set back must not
    /// keep it waiting forever.
    pub fn quiet_for(&self) -> Duration {
        let age = now().saturating_sub(self.changed.max(self.modified.min(now())));
        if age < 0 { Duration::MAX } else { Duration::from_nanos(age as u64) }
    }
}

/// In nanoseconds since 1970.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64)
}

pub struct Disk {
    pub root: PathBuf,
    top: OwnedFd,
    aside: OwnedFd,
    device: u64,
    pub fuse: Fuse,
    pub watch: Option<Arc<Watch>>,
    /// When all goes, what is removed needn't be flushed each time. After a
    /// power cut, some of it is there again and is looked at once more.
    pub is_leaving: AtomicBool,
    /// The folders that are read-only as they may only be viewed, by inode,
    /// and by how many each is being changed just now.
    viewed: Mutex<HashMap<u64, usize>>,
}

/// A folder in which something is about to change. If it is read-only as it
/// may only be viewed, it is writable until this is dropped. If this program
/// is killed meanwhile, the next one makes it read-only again.
struct Changing<'a> {
    folder: OwnedFd,
    viewed: Option<(&'a Disk, u64)>,
}

impl std::ops::Deref for Changing<'_> {
    type Target = OwnedFd;
    fn deref(&self) -> &OwnedFd {
        &self.folder
    }
}

impl AsFd for Changing<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.folder.as_fd()
    }
}

impl Drop for Changing<'_> {
    fn drop(&mut self) {
        let Some((disk, inode)) = self.viewed else { return };
        let mut viewed = disk.viewed();
        let Some(count) = viewed.get_mut(&inode) else { return };
        *count -= 1;
        if *count == 0
            && let Err(e) = allow_entries(&self.folder, false)
        {
            tracing::debug!("a folder stays writable for now: {e}");
        }
    }
}

fn allow_entries(folder: &OwnedFd, yes: bool) -> Result<()> {
    let mode = look_at(folder)?.mode;
    let new = if yes { mode | 0o200 } else { mode & !0o222 };
    if new != mode {
        rustix::fs::fchmod(folder, Mode::from_raw_mode(new as _))?;
    }
    Ok(())
}

impl Disk {
    /// Makes a folder ready to be synced, and says by what it can be known.
    pub fn prepare(root: &Path) -> Result<String> {
        let why = |e: std::io::Error| Error::Stop(format!("{} can’t be used: {e}", root.display()));
        // Others on this computer have no business here, unless someone who
        // had the folder already wants it otherwise.
        let private = |path: &Path| std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        if !root.exists() {
            std::fs::create_dir_all(root).and_then(|()| private(root)).map_err(why)?;
        }
        let own = root.join(names::OWN);
        std::fs::create_dir_all(own.join("aside")).and_then(|()| private(&own)).map_err(why)?;
        let id = crypto::new_id();
        std::fs::write(own.join("id"), &id).map_err(why)?;
        let disk = Self::open(root, &id)?;
        disk.try_out().map_err(|e| {
            Error::Stop(format!(
                "{} is on a disk that can’t swap two files in one step ({e}). Filer needs that to replace a file safely. \
                 Disks of this computer can do it; network drives and most USB sticks can’t.",
                root.display()
            ))
        })?;
        Ok(id)
    }

    /// Opens the folder, if it is the one that was set up and not, say, the
    /// empty place where a disk should be.
    pub fn open(root: &Path, id: &str) -> Result<Self> {
        let missing = |why: &str| {
            Error::Stop(format!("{} {why}. Nothing is synced until it is back as it was. If a disk is missing, connect it.", root.display()))
        };
        let top = openat(CWD, root, FOLDER, Mode::empty()).map_err(|_| missing("isn’t there or can’t be opened"))?;
        let own = openat(&top, names::OWN, FOLDER, Mode::empty()).map_err(|_| missing("isn’t the folder that was set up"))?;
        let mut found = String::new();
        if let Ok(file) = openat(&own, "id", FILE, Mode::empty()) {
            _ = File::from(file).take(100).read_to_string(&mut found);
        }
        if found != id {
            return Err(missing("isn’t the folder that was set up"));
        }
        let aside = openat(&own, "aside", FOLDER, Mode::empty()).map_err(|_| missing("has lost a part that Filer needs"))?;
        let device = look_at(&top)?.device;
        Ok(Self { root: root.to_owned(), top, aside, device, fuse: Fuse::default(), watch: None, is_leaving: AtomicBool::new(false), viewed: Mutex::default() })
    }

    /// Whether the folder is still where it was.
    pub fn check(&self, id: &str) -> Result<()> {
        let there = Self::open(&self.root, id)?;
        if look_at(&there.top)?.inode != look_at(&self.top)?.inode || there.device != self.device {
            return Err(Error::Stop(format!("{} was replaced while it was synced.", self.root.display())));
        }
        Ok(())
    }

    /// Whether this disk can do what is needed.
    fn try_out(&self) -> Result<()> {
        let (a, b) = ("try-1", "try-2");
        let clean = || [a, b].iter().for_each(|name| _ = unlinkat(&self.aside, *name, AtFlags::empty()));
        clean();
        self.create_aside(a)?;
        self.create_aside(b)?;
        let tried = renameat_with(&self.aside, a, &self.aside, b, RenameFlags::EXCHANGE)
            .and_then(|()| match renameat_with(&self.aside, a, &self.aside, b, RenameFlags::NOREPLACE) {
                Err(Errno::EXIST) => Ok(()),
                Ok(()) => Err(Errno::NOTSUP),
                Err(e) => Err(e),
            });
        clean();
        Ok(tried?)
    }

    fn folder(&self, path: &Path) -> Result<OwnedFd> {
        let mut folder = openat(&self.top, ".", FOLDER, Mode::empty())?;
        for name in path {
            folder = openat(&folder, name, FOLDER, Mode::empty()).map_err(|e| match e {
                Errno::NOTDIR | Errno::LOOP | Errno::NOENT => Error::Moved,
                e => e.into(),
            })?;
        }
        Ok(folder)
    }

    /// The folder that something is in, and its name there.
    fn place<'a>(&self, path: &'a Path) -> Result<(OwnedFd, &'a OsStr)> {
        let name = path.file_name().ok_or(Error::Moved)?;
        Ok((self.folder(path.parent().unwrap_or(Path::new("")))?, name))
    }

    /// How something looks. None if it isn't there.
    pub fn look(&self, path: &Path) -> Result<Option<Look>> {
        let (folder, name) = match self.place(path) {
            Err(Error::Moved) => return Ok(None),
            other => other?,
        };
        look_in(&folder, name)
    }

    pub fn is_ours(&self, look: &Look) -> bool {
        look.device == self.device
    }

    /// All that is in a folder. It is watched from before that on, so that
    /// nothing slips through in between.
    pub fn list(&self, path: &Path) -> Result<Vec<(OsString, Look)>> {
        let folder = self.folder(path)?;
        if let Some(watch) = &self.watch {
            watch.add(&folder);
        }
        list(&folder)
    }

    pub fn target(&self, path: &Path) -> Result<String> {
        let (folder, name) = self.place(path)?;
        target_in(&folder, name)
    }

    pub fn open_file(&self, path: &Path) -> Result<Opened> {
        let (folder, name) = self.place(path)?;
        open_in(&folder, name)
    }

    // MARK: Changes

    fn viewed(&self) -> MutexGuard<'_, HashMap<u64, usize>> {
        self.viewed.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    /// Which folders this program made read-only. In others that are, someone
    /// wants it so, and nothing is changed there.
    pub fn set_viewed(&self, folders: impl Iterator<Item = u64>) {
        let mut viewed = self.viewed();
        viewed.retain(|_, count| *count > 0);
        for inode in folders {
            viewed.entry(inode).or_default();
        }
    }

    fn change(&self, folder: OwnedFd) -> Result<Changing<'_>> {
        let inode = look_at(&folder)?.inode;
        let mut viewed = self.viewed();
        let Some(count) = viewed.get_mut(&inode) else { return Ok(Changing { folder, viewed: None }) };
        if *count == 0 {
            allow_entries(&folder, true)?;
        }
        *count += 1;
        Ok(Changing { folder, viewed: Some((self, inode)) })
    }

    /// The same as `place`, for something that is about to change there.
    fn place_to_change<'a>(&self, path: &'a Path) -> Result<(Changing<'_>, &'a OsStr)> {
        let (folder, name) = self.place(path)?;
        Ok((self.change(folder)?, name))
    }

    /// Whether anything can be added to a folder, or go from it.
    pub fn allow_entries(&self, path: &Path, yes: bool) -> Result<()> {
        self.fuse.step()?;
        let folder = self.folder(path)?;
        if yes {
            // Or it would be read-only again after the next change in it.
            self.viewed().remove(&look_at(&folder)?.inode);
        }
        allow_entries(&folder, yes)
    }

    pub fn make_folder(&self, path: &Path) -> Result<Look> {
        let (folder, name) = self.place_to_change(path)?;
        self.fuse.step()?;
        mkdirat(&folder, name, Mode::from_raw_mode(0o777))?;
        fsync(&folder)?;
        self.fuse.step()?;
        look_in(&folder, name)?.ok_or(Error::Moved)
    }

    /// Moves something that looks as expected to where nothing is yet.
    pub fn rename(&self, from: &Path, expected: &Look, to: &Path) -> Result<Look> {
        tracing::trace!("rename {from:?} {to:?}");
        let ((folder, name), (into, new)) = (self.place_to_change(from)?, self.place_to_change(to)?);
        if !look_in(&folder, name)?.is_some_and(|now| now.inode == expected.inode && now.what == expected.what) {
            return Err(Error::Moved);
        }
        // Linux wants to write to a folder that goes into another one.
        let _moved = (expected.what == What::Folder && from.parent() != to.parent()).then(|| self.change(self.folder(from)?)).transpose()?;
        self.fuse.step()?;
        move_to(&folder, name, &into, new)?;
        fsync(&into)?;
        fsync(&folder)?;
        self.fuse.step()?;
        look_in(&into, new)?.ok_or(Error::Moved)
    }

    /// Removes a folder, unless something is in it.
    pub fn remove_folder(&self, path: &Path) -> Result<()> {
        let (folder, name) = self.place_to_change(path)?;
        self.fuse.step()?;
        unlinkat(&folder, name, AtFlags::REMOVEDIR)?;
        fsync(&folder)?;
        self.fuse.step()
    }

    /// Changes who may do what with a file, and nothing else.
    pub fn set_mode(&self, path: &Path, expected: &Look, mode: u32) -> Result<Look> {
        let mut opened = self.open_file(path)?;
        if !opened.look.is_same(expected) {
            return Err(Error::Moved);
        }
        self.fuse.step()?;
        rustix::fs::fchmod(&opened.file, Mode::from_raw_mode(mode as _))?;
        opened.look_again()
    }

    /// Puts something prepared aside where nothing is yet.
    pub fn put(&self, aside: &str, path: &Path) -> Result<Look> {
        tracing::trace!("put {aside:?} {path:?}");
        let (folder, name) = self.place_to_change(path)?;
        let prepared = self.look_aside(aside)?.ok_or(Error::Moved)?;
        self.fuse.step()?;
        move_to(&self.aside, OsStr::new(aside), &folder, name)?;
        fsync(&folder)?;
        self.fuse.step()?;
        since(&folder, name, prepared)
    }

    /// Swaps something prepared aside with what is there, which then is aside.
    /// Whoever starts to write to it in this instant is held up by the kernel
    /// until it is done. What they then write goes to the old one, so that is
    /// kept and looked at again later.
    pub fn swap(&self, aside: &str, path: &Path, expected: &Look) -> Result<Look> {
        tracing::trace!("swap {aside:?} {path:?}");
        let (folder, name) = self.place_to_change(path)?;
        let prepared = self.look_aside(aside)?.ok_or(Error::Moved)?;
        let _held = hold_in(&folder, name, expected)?;
        self.fuse.step()?;
        let swap = || renameat_with(&self.aside, aside, &folder, name, RenameFlags::EXCHANGE);
        swap()?;
        if !look_in(&self.aside, OsStr::new(aside))?.is_some_and(|old| old.is_as_before(expected)) {
            swap()?;
            return Err(Error::Moved);
        }
        fsync(&folder)?;
        fsync(&self.aside)?;
        self.fuse.step()?;
        since(&folder, name, prepared)
    }

    /// Takes something away that looks as expected, and keeps it aside.
    pub fn take_away(&self, path: &Path, expected: &Look, aside: &str) -> Result<()> {
        tracing::trace!("take_away {path:?} {aside:?}");
        let (folder, name) = self.place_to_change(path)?;
        let _held = hold_in(&folder, name, expected)?;
        self.fuse.step()?;
        move_to(&folder, name, &self.aside, OsStr::new(aside))?;
        if !look_in(&self.aside, OsStr::new(aside))?.is_some_and(|old| old.is_as_before(expected)) {
            move_to(&self.aside, OsStr::new(aside), &folder, name)?;
            return Err(Error::Moved);
        }
        if !self.is_leaving.load(Ordering::Relaxed) {
            fsync(&self.aside)?;
            fsync(&folder)?;
        }
        self.fuse.step()
    }

    // MARK: Aside

    pub fn create_aside(&self, name: &str) -> Result<File> {
        let flags = OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(openat(&self.aside, name, flags, Mode::from_raw_mode(0o666))?.into())
    }

    /// One that was begun earlier, or a new one.
    pub fn continue_aside(&self, name: &str) -> Result<File> {
        let flags = OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        let open = || openat(&self.aside, name, flags, Mode::from_raw_mode(0o666));
        let opened = match open() {
            // It was complete, and read-only as it may only be viewed, but
            // didn't get to its place.
            Err(Errno::ACCESS) => {
                let begun = self.open_aside(name)?;
                rustix::fs::fchmod(&begun.file, Mode::from_raw_mode((begun.look.mode | 0o200) as _))?;
                open()
            }
            opened => opened,
        };
        Ok(opened?.into())
    }

    pub fn link_aside(&self, name: &str, target: &str) -> Result<()> {
        self.clear_aside(name)?;
        Ok(symlinkat(target, &self.aside, name)?)
    }

    pub fn folder_aside(&self, name: &str) -> Result<Aside> {
        self.clear_aside(name)?;
        mkdirat(&self.aside, name, Mode::from_raw_mode(0o777))?;
        Ok(Aside(openat(&self.aside, name, FOLDER, Mode::empty())?))
    }

    pub fn open_aside(&self, name: &str) -> Result<Opened> {
        open_in(&self.aside, OsStr::new(name))
    }

    pub fn look_aside(&self, name: &str) -> Result<Option<Look>> {
        look_in(&self.aside, OsStr::new(name))
    }

    pub fn rename_aside(&self, from: &str, to: &str) -> Result<()> {
        move_to(&self.aside, OsStr::new(from), &self.aside, OsStr::new(to))
    }

    /// Whether nobody has a file open to write. This doesn't keep anyone from
    /// it afterwards.
    pub fn is_idle(&self, path: &Path) -> Result<bool> {
        Ok(self.open_file(path)?.is_idle())
    }

    pub fn list_aside(&self) -> Result<Vec<(OsString, Look)>> {
        // Listing moves the place in an open folder, so a new one each time.
        list(&openat(&self.aside, ".", FOLDER, Mode::empty())?)
    }

    pub fn tree_aside(&self, name: &str) -> Result<Vec<Leaf>> {
        tree(&openat(&self.aside, name, FOLDER, Mode::empty())?)
    }

    /// Whether nobody is writing to it.
    pub fn is_idle_aside(&self, name: &str) -> Result<bool> {
        Ok(is_idle(&open_in(&self.aside, OsStr::new(name))?.file))
    }

    pub fn clear_aside(&self, name: &str) -> Result<()> {
        remove_all(&self.aside, OsStr::new(name))
    }

    // MARK: Packages

    pub fn tree(&self, path: &Path) -> Result<Vec<Leaf>> {
        tree(&self.folder(path)?)
    }
}

/// A folder being prepared aside.
pub struct Aside(OwnedFd);

impl Aside {
    fn place<'a>(&self, path: &'a str) -> Result<(OwnedFd, &'a str)> {
        let mut folder = openat(&self.0, ".", FOLDER, Mode::empty())?;
        let mut names: Vec<_> = path.split('/').collect();
        let last = names.pop().unwrap_or_default();
        if !names.iter().chain([&last]).all(|name| names::is_safe(name)) {
            return Err(Error::Unfit(format!("The package has a file with a name that can’t be used: “{path}”.")));
        }
        for name in names {
            folder = openat(&folder, name, FOLDER, Mode::empty())?;
        }
        Ok((folder, last))
    }

    pub fn folder(&self, path: &str) -> Result<()> {
        let (folder, name) = self.place(path)?;
        Ok(mkdirat(&folder, name, Mode::from_raw_mode(0o777))?)
    }

    pub fn link(&self, path: &str, target: &str) -> Result<()> {
        let (folder, name) = self.place(path)?;
        Ok(symlinkat(target, &folder, name)?)
    }

    pub fn file(&self, path: &str) -> Result<File> {
        let (folder, name) = self.place(path)?;
        let flags = OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(openat(&folder, name, flags, Mode::from_raw_mode(0o666))?.into())
    }

    /// Has all of it on the disk for certain.
    pub fn flush(&self) -> Result<()> {
        for leaf in tree(&self.0)?.iter().filter(|leaf| leaf.look.what == What::Folder) {
            let (folder, name) = self.place(&leaf.path)?;
            fsync(openat(&folder, name, FOLDER, Mode::empty())?)?;
        }
        Ok(fsync(&self.0)?)
    }
}

/// Something in a package.
#[derive(Debug, Clone)]
pub struct Leaf {
    /// From the top of the package, with `/` between names.
    pub path: String,
    pub look: Look,
    pub target: Option<String>,
}

/// Tells whether anything in a package changed, without reading it.
pub fn fingerprint(leaves: &[Leaf]) -> String {
    let lines = leaves.iter().map(|leaf| {
        let look = &leaf.look;
        // What is written to a folder shows in what is in it.
        let times = if look.what == What::Folder { (0, 0) } else { (look.modified, look.changed) };
        format!("{:?} {:?} {:?} {} {} {:o}\n", leaf.path, look.what, times, look.size * u64::from(look.what == What::File), look.inode, look.mode)
    });
    crypto::hex(&crypto::sha256(lines.collect::<String>().as_bytes()))
}

fn tree(top: &OwnedFd) -> Result<Vec<Leaf>> {
    fn add(folder: &OwnedFd, above: &str, all: &mut Vec<Leaf>) -> Result<()> {
        let mut entries = list(folder)?;
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, look) in entries {
            if names::stays_here(&name) || look.what == What::Other {
                continue;
            }
            let text = name.to_str().ok_or_else(|| Error::Unfit(format!("“{}” in it has a name that isn’t text.", name.to_string_lossy())))?;
            let path = if above.is_empty() { text.to_owned() } else { format!("{above}/{text}") };
            let target = (look.what == What::Link).then(|| target_in(folder, &name)).transpose()?;
            all.push(Leaf { path: path.clone(), look, target });
            if look.what == What::Folder {
                add(&openat(folder, &name, FOLDER, Mode::empty())?, &path, all)?;
            }
        }
        Ok(())
    }
    let mut all = vec![];
    add(&openat(top, ".", FOLDER, Mode::empty())?, "", &mut all)?;
    Ok(all)
}

/// A file being read. What is read from it belongs to how it looked, unless it
/// looks different afterwards.
pub struct Opened {
    pub file: File,
    pub look: Look,
}

impl Opened {
    pub fn look_again(&mut self) -> Result<Look> {
        self.look = look_at(&self.file)?;
        Ok(self.look)
    }

    /// Whether it still is what was opened.
    pub fn check(&self) -> Result<()> {
        if look_at(&self.file)?.is_same(&self.look) { Ok(()) } else { Err(Error::Moved) }
    }

    pub fn is_idle(&self) -> bool {
        is_idle(&self.file)
    }

    /// One of the parts in which contents are sent. Shorter only at the end.
    pub fn part(&self, number: u64) -> Result<Vec<u8>> {
        let from = number * PART as u64;
        let mut data = vec![0; (self.look.size.saturating_sub(from)).min(PART as u64) as usize];
        self.file.read_exact_at(&mut data, from).map_err(|e| match e.kind() {
            std::io::ErrorKind::UnexpectedEof => Error::Moved,
            _ => Error::Disk(e),
        })?;
        Ok(data)
    }

    pub fn parts(&self) -> u64 {
        self.look.size.div_ceil(PART as u64)
    }

    pub fn hash(&self) -> Result<String> {
        let mut hash = ContentHash::default();
        for number in 0..self.parts() {
            hash.part(&self.part(number)?);
        }
        self.check()?;
        Ok(hash.done())
    }
}

/// Gives a file that is being prepared all but its contents, and has it on the
/// disk for certain. `modified` is in milliseconds.
pub fn complete(file: &mut File, modified: i64, executable: bool, writable: bool, before: Option<&Opened>) -> Result<()> {
    let mut mode = match before {
        Some(before) => {
            copy_attributes(&before.file, file);
            before.look.mode & 0o777
        }
        None => look_at(&*file)?.mode & 0o666,
    };
    mode = with_execution(mode, executable);
    mode = if writable { mode | 0o200 } else { mode & !0o222 };
    rustix::fs::fchmod(&*file, Mode::from_raw_mode(mode as _))?;
    file.set_modified(from_millis(modified))?;
    file.flush()?;
    Ok(file.sync_all()?)
}

/// Who may read it may run it, or nobody.
pub fn with_execution(mode: u32, executable: bool) -> u32 {
    if executable { mode | (mode & 0o444) >> 2 } else { mode & !0o111 }
}

fn from_millis(at: i64) -> SystemTime {
    let distance = Duration::from_millis(at.unsigned_abs());
    if at < 0 { UNIX_EPOCH - distance } else { UNIX_EPOCH + distance }
}

/// Attributes that programs and people have set. If the disk doesn't take one,
/// the file is still worth having.
fn copy_attributes(from: &File, to: &File) {
    let mut names = vec![0u8; 64 << 10];
    let Ok(len) = rustix::fs::flistxattr(from, &mut names[..]) else { return };
    for name in names[..len].split(|b| *b == 0).filter(|name| name.starts_with(b"user.")) {
        let mut value = vec![0u8; 64 << 10];
        if let Ok(len) = rustix::fs::fgetxattr(from, OsStr::from_bytes(name), &mut value[..]) {
            _ = rustix::fs::fsetxattr(to, OsStr::from_bytes(name), &value[..len], rustix::fs::XattrFlags::empty());
        }
    }
}

/// How something looks that was put in its place a moment ago. If someone has
/// been at it since, that has to show: then it is how it was before.
fn since(folder: &OwnedFd, name: &OsStr, prepared: Look) -> Result<Look> {
    Ok(look_in(folder, name)?.filter(|now| now.is_as_before(&prepared)).unwrap_or(prepared))
}

fn move_to(from: &OwnedFd, name: &OsStr, to: &OwnedFd, new: &OsStr) -> Result<()> {
    renameat_with(from, name, to, new, RenameFlags::NOREPLACE).map_err(|e| match e {
        Errno::EXIST | Errno::NOTEMPTY => Error::Moved,
        e => e.into(),
    })
}

/// Checks that something looks as expected, and that nobody has it open to
/// write. While the answer is kept, nobody can.
fn hold_in(folder: &OwnedFd, name: &OsStr, expected: &Look) -> Result<Option<Opened>> {
    let now = look_in(folder, name)?.ok_or(Error::Moved)?;
    match expected.what {
        What::File => {
            let opened = open_in(folder, name)?;
            if !opened.look.is_same(expected) {
                return Err(Error::Moved);
            }
            // The other way around, someone could write in between.
            if !opened.is_idle() {
                return Err(Error::Busy);
            }
            opened.check()?;
            Ok(Some(opened))
        }
        // A folder's times change with what is in it, which was looked at.
        What::Folder if (now.what, now.inode) == (What::Folder, expected.inode) && now.is_as_before(expected) => Ok(None),
        What::Link if now.is_same(expected) => Ok(None),
        _ => Err(Error::Moved),
    }
}

fn open_in(folder: &OwnedFd, name: &OsStr) -> Result<Opened> {
    let file: File = match openat(folder, name, FILE, Mode::empty()) {
        Ok(file) => file.into(),
        Err(Errno::LOOP) => return Err(Error::Moved),
        Err(Errno::ACCESS | Errno::PERM) => return Err(Error::Unfit("You aren’t allowed to read it.".into())),
        Err(e) => return Err(e.into()),
    };
    let look = look_at(&file)?;
    if look.what != What::File {
        return Err(Error::Moved);
    }
    Ok(Opened { file, look })
}

fn list(folder: &OwnedFd) -> Result<Vec<(OsString, Look)>> {
    let mut entries = vec![];
    for entry in Dir::read_from(folder)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        // It may be gone again already.
        if let Some(look) = look_in(folder, name)? {
            entries.push((name.to_owned(), look));
        }
    }
    Ok(entries)
}

fn target_in(folder: &OwnedFd, name: &OsStr) -> Result<String> {
    let target = readlinkat(folder, name, Vec::new()).map_err(|e| if e == Errno::INVAL { Error::Moved } else { e.into() })?;
    target.into_string().map_err(|_| Error::Unfit("It is a link to a name that isn’t text.".into()))
}

fn remove_all(folder: &OwnedFd, name: &OsStr) -> Result<()> {
    match look_in(folder, name)? {
        None => Ok(()),
        Some(look) if look.what == What::Folder => {
            let inside = openat(folder, name, FOLDER, Mode::empty())?;
            for (name, _) in list(&inside)? {
                remove_all(&inside, &name)?;
            }
            Ok(unlinkat(folder, name, AtFlags::REMOVEDIR)?)
        }
        Some(_) => Ok(unlinkat(folder, name, AtFlags::empty())?),
    }
}

#[cfg(target_os = "linux")]
fn look_with(folder: &impl AsFd, name: &OsStr, flags: AtFlags) -> rustix::io::Result<Look> {
    use rustix::fs::{StatxFlags, statx};
    let s = statx(folder, name, flags | AtFlags::SYMLINK_NOFOLLOW, StatxFlags::BASIC_STATS | StatxFlags::BTIME)?;
    let nanos = |t: rustix::fs::StatxTimestamp| t.tv_sec.saturating_mul(1_000_000_000).saturating_add(i64::from(t.tv_nsec));
    Ok(Look {
        what: what(FileType::from_raw_mode(s.stx_mode.into())),
        size: s.stx_size,
        modified: nanos(s.stx_mtime),
        changed: nanos(s.stx_ctime),
        inode: s.stx_ino,
        born: if s.stx_mask & StatxFlags::BTIME.bits() == 0 { 0 } else { nanos(s.stx_btime) },
        mode: u32::from(s.stx_mode) & 0o7777,
        device: rustix::fs::makedev(s.stx_dev_major, s.stx_dev_minor),
    })
}

#[cfg(target_os = "linux")]
fn look_at(file: &impl AsFd) -> Result<Look> {
    Ok(look_with(file, OsStr::new(""), AtFlags::EMPTY_PATH)?)
}

#[cfg(target_os = "macos")]
fn look_with(folder: &impl AsFd, name: &OsStr, _: AtFlags) -> rustix::io::Result<Look> {
    rustix::fs::statat(folder, name, AtFlags::SYMLINK_NOFOLLOW).map(from_stat)
}

#[cfg(target_os = "macos")]
fn look_at(file: &impl AsFd) -> Result<Look> {
    Ok(rustix::fs::fstat(file).map(from_stat)?)
}

#[cfg(target_os = "macos")]
fn from_stat(s: rustix::fs::Stat) -> Look {
    let nanos = |seconds: i64, more: i64| seconds.saturating_mul(1_000_000_000).saturating_add(more);
    Look {
        what: what(FileType::from_raw_mode(s.st_mode)),
        size: s.st_size as u64,
        modified: nanos(s.st_mtime, s.st_mtime_nsec),
        changed: nanos(s.st_ctime, s.st_ctime_nsec),
        inode: s.st_ino,
        born: nanos(s.st_birthtime, s.st_birthtime_nsec),
        mode: u32::from(s.st_mode) & 0o7777,
        device: s.st_dev as u64,
    }
}

fn look_in(folder: &OwnedFd, name: &OsStr) -> Result<Option<Look>> {
    match look_with(folder, name, AtFlags::empty()) {
        Ok(look) => Ok(Some(look)),
        Err(Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

fn what(kind: FileType) -> What {
    match kind {
        FileType::Directory => What::Folder,
        FileType::RegularFile => What::File,
        FileType::Symlink => What::Link,
        _ => What::Other,
    }
}

/// Whether nobody has a file open to write. As long as `file` stays open after
/// that, the kernel holds up anyone who wants to.
#[cfg(target_os = "linux")]
fn is_idle(file: &File) -> bool {
    use std::os::fd::AsRawFd;
    static ONCE: std::sync::Once = std::sync::Once::new();
    // The kernel tells of someone who waits with this signal. It would end
    // the program otherwise. We are done in an instant anyway.
    ONCE.call_once(|| unsafe {
        libc::signal(libc::SIGIO, libc::SIG_IGN);
    });
    let answer = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLEASE, libc::F_RDLCK) };
    // Other errors mean that it can't be known, as for someone else's file.
    answer == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN)
}

#[cfg(not(target_os = "linux"))]
fn is_idle(_: &File) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    fn new() -> (tempfile::TempDir, Disk) {
        let dir = tempfile::tempdir_in(option_env!("CARGO_TARGET_TMPDIR").unwrap_or(".")).unwrap();
        let id = Disk::prepare(dir.path()).unwrap();
        let disk = Disk::open(dir.path(), &id).unwrap();
        (dir, disk)
    }

    fn prepared(disk: &Disk, name: &str, text: &str) {
        disk.create_aside(name).unwrap().write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn swaps_only_what_is_as_expected() {
        let (dir, disk) = new();
        let path = Path::new("a.txt");
        fs::write(dir.path().join(path), "one").unwrap();
        let before = disk.look(path).unwrap().unwrap();
        fs::write(dir.path().join(path), "changed").unwrap();
        prepared(&disk, "x", "two");
        assert!(matches!(disk.swap("x", path, &before), Err(Error::Moved)));
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), b"changed");
        let before = disk.look(path).unwrap().unwrap();
        disk.swap("x", path, &before).unwrap();
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), b"two");
        assert_eq!(fs::read(dir.path().join(".filer/aside/x")).unwrap(), b"changed", "the old one is kept");
    }

    #[test]
    fn never_replaces_what_it_does_not_know() {
        let (dir, disk) = new();
        fs::write(dir.path().join("a"), "mine").unwrap();
        prepared(&disk, "x", "theirs");
        assert!(matches!(disk.put("x", Path::new("a")), Err(Error::Moved)));
        fs::write(dir.path().join("b"), "other").unwrap();
        let b = disk.look(Path::new("b")).unwrap().unwrap();
        assert!(matches!(disk.rename(Path::new("b"), &b, Path::new("a")), Err(Error::Moved)));
        assert_eq!(fs::read(dir.path().join("a")).unwrap(), b"mine");
        fs::create_dir(dir.path().join("full")).unwrap();
        fs::write(dir.path().join("full/x"), "x").unwrap();
        assert!(disk.remove_folder(Path::new("full")).is_err());
    }

    #[test]
    fn goes_through_no_link() {
        let (dir, disk) = new();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("way")).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), dir.path().join("file")).unwrap();
        assert!(disk.open_file(Path::new("way/secret")).is_err());
        assert!(disk.open_file(Path::new("file")).is_err());
        assert!(disk.look(Path::new("way/secret")).unwrap().is_none());
        prepared(&disk, "x", "x");
        assert!(disk.put("x", Path::new("way/new")).is_err());
        assert!(!outside.path().join("new").exists());
        disk.folder_aside("p").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join(".filer/aside/p/way")).unwrap();
        disk.clear_aside("p").unwrap();
        assert!(outside.path().join("secret").exists());
    }

    #[test]
    fn knows_its_own_folder() {
        let (dir, disk) = new();
        let id = fs::read_to_string(dir.path().join(".filer/id")).unwrap();
        disk.check(&id).unwrap();
        fs::remove_file(dir.path().join(".filer/id")).unwrap();
        assert!(matches!(disk.check(&id), Err(Error::Stop(_))));
        assert!(matches!(Disk::open(&dir.path().join("nowhere"), &id), Err(Error::Stop(_))));
    }

    #[test]
    fn a_replaced_file_keeps_its_mode() {
        let (dir, disk) = new();
        let path = dir.path().join("a");
        fs::write(&path, "one").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let before = disk.open_file(Path::new("a")).unwrap();
        let mut new = disk.create_aside("x").unwrap();
        complete(&mut new, 1_000_000_000_123, true, true, Some(&before)).unwrap();
        let look = disk.swap("x", Path::new("a"), &before.look).unwrap();
        assert_eq!((look.mode, look.modified), (0o700, 1_000_000_000_123_000_000));
        assert_eq!(with_execution(0o644, true), 0o755);
        assert_eq!(with_execution(0o755, false), 0o644);
    }

    /// The kernel has to say that someone is still writing.
    #[cfg(target_os = "linux")]
    #[test]
    fn waits_for_who_is_writing() {
        let (dir, disk) = new();
        let path = Path::new("a");
        fs::write(dir.path().join(path), "one").unwrap();
        let writer = fs::OpenOptions::new().write(true).open(dir.path().join(path)).unwrap();
        prepared(&disk, "x", "two");
        let look = disk.look(path).unwrap().unwrap();
        assert!(!disk.open_file(path).unwrap().is_idle());
        assert!(matches!(disk.swap("x", path, &look), Err(Error::Busy)));
        assert!(matches!(disk.take_away(path, &look, "y"), Err(Error::Busy)));
        drop(writer);
        disk.swap("x", path, &look).unwrap();
        assert_eq!(fs::read(dir.path().join(path)).unwrap(), b"two");
    }

    /// Someone who opens a file while it is replaced waits, and isn't harmed.
    #[cfg(target_os = "linux")]
    #[test]
    fn holds_up_who_wants_to_write() {
        let (dir, disk) = new();
        fs::write(dir.path().join("a"), "one").unwrap();
        let opened = disk.open_file(Path::new("a")).unwrap();
        assert!(opened.is_idle());
        let path = dir.path().join("a");
        let writer = std::thread::spawn(move || {
            let begun = std::time::Instant::now();
            fs::OpenOptions::new().append(true).open(path).unwrap();
            begun.elapsed()
        });
        std::thread::sleep(Duration::from_millis(300));
        drop(opened);
        assert!(writer.join().unwrap() >= Duration::from_millis(200));
    }
}
