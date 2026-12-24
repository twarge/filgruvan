//! The encrypted files on the NAS.
//!
//! ```text
//! <root>/STORE.json        says which store this is
//! <root>/objects/ab/<id>   finished files, never changed after
//! <root>/incoming/<id>     uploads in progress
//! <root>/backups/          encrypted copies of the metadata database
//! ```
//!
//! An object is a 4096-byte header, then its contents in 4 MiB chunks, each
//! sealed with AES-256-GCM under a key made for that object alone. The header
//! holds that key, wrapped by the master key. Each chunk is bound to its
//! object, its place and the object's length, so chunks cannot be swapped,
//! dropped or replayed without the read failing.
//!
//! If the NAS unmounts, its mount point becomes an ordinary local
//! directory. To avoid writing there, only `init` creates the top-level
//! directories. The server checks `STORE.json` before every commit.

use crate::{
    crypto::{Key, OVERHEAD, WRAPPED, new_id, sha256, unhex},
    keys::MasterKeys,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::Arc,
};

pub const CHUNK: u64 = 4 << 20;
const SEALED_CHUNK: u64 = CHUNK + OVERHEAD as u64;
const HEADER: usize = 4096;
const MAGIC: &[u8; 8] = b"FILGRUV1";
/// Where the two key slots start in the header, and the length of each.
const SLOTS: [usize; 2] = [64, 128];
const SLOT: usize = 16 + WRAPPED;

#[derive(Debug)]
pub enum StoreError {
    /// The NAS is not there, or not the right one.
    Unavailable(String),
    /// The NAS has no room.
    Full,
    /// What is stored is not what was written.
    Damaged(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(why) => write!(f, "the storage is unavailable: {why}"),
            Self::Full => f.write_str("the storage is full"),
            Self::Damaged(what) => write!(f, "damaged object: {what}"),
        }
    }
}
impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::Full,
            _ => Self::Unavailable(e.to_string()),
        }
    }
}

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Serialize, Deserialize)]
struct Marker {
    format: u32,
    store: String,
}

#[derive(Clone)]
pub struct Store {
    root: Arc<PathBuf>,
    id: Arc<str>,
    keys: Arc<MasterKeys>,
}

/// An object, open for reading or for writing.
pub struct Object {
    file: File,
    key: Key,
    id: [u8; 16],
    pub size: u64,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

impl Store {
    /// Makes an empty store in a folder that must exist already.
    pub fn init(root: &Path) -> Result<String> {
        if !root.is_dir() {
            return Err(StoreError::Unavailable(format!("{} is not a folder. Is the NAS mounted?", root.display())));
        }
        if root.join("STORE.json").exists() {
            return Err(StoreError::Unavailable(format!("{} already holds a store", root.display())));
        }
        for folder in ["objects", "incoming", "backups"] {
            match fs::create_dir(root.join(folder)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
                _ => {}
            }
        }
        let id = new_id();
        let marker = serde_json::to_vec_pretty(&Marker { format: 1, store: id.clone() }).unwrap();
        let file = OpenOptions::new().write(true).create_new(true).open(root.join("STORE.json"))?;
        file.write_all_at(&marker, 0)?;
        sync(&file)?;
        Ok(id)
    }

    /// The identifier of the store in a folder, if it holds one.
    pub fn identify(root: &Path) -> Result<String> {
        let path = root.join("STORE.json");
        let marker = fs::read(&path)
            .map_err(|e| StoreError::Unavailable(format!("{}: {e}. Is the NAS mounted?", path.display())))?;
        let marker: Marker =
            serde_json::from_slice(&marker).map_err(|_| StoreError::Damaged("STORE.json is unreadable".into()))?;
        if marker.format != 1 {
            return Err(StoreError::Unavailable(format!("store format {} is newer than this server", marker.format)));
        }
        Ok(marker.store)
    }

    pub fn new(root: &Path, id: &str, keys: MasterKeys) -> Self {
        Self { root: Arc::new(root.to_owned()), id: id.into(), keys: Arc::new(keys) }
    }

    pub fn keys(&self) -> &MasterKeys {
        &self.keys
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Fails unless the NAS is mounted and holds this very store.
    pub fn check(&self) -> Result<()> {
        if Self::identify(&self.root)? == *self.id {
            Ok(())
        } else {
            Err(StoreError::Unavailable(format!("{} holds a different store", self.root.display())))
        }
    }

    pub fn space(&self) -> Result<Space> {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(self.root.as_os_str().as_bytes()).unwrap();
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        let block = stat.f_frsize as u64;
        #[allow(clippy::unnecessary_cast)] // The field's type differs between platforms.
        Ok(Space { total: stat.f_blocks as u64 * block, free: stat.f_bavail as u64 * block })
    }

    fn object_path(&self, id: &str) -> PathBuf {
        self.root.join("objects").join(&id[..2]).join(id)
    }

    fn incoming_path(&self, id: &str) -> PathBuf {
        self.root.join("incoming").join(id)
    }

    /// Starts an object of exactly `size` bytes, to be filled in any order.
    pub fn create(&self, id: &str, size: u64) -> Result<Object> {
        self.create_at(&self.incoming_path(id), id, size)
    }

    fn create_at(&self, path: &Path, id: &str, size: u64) -> Result<Object> {
        self.check()?;
        let id = parse_id(id)?;
        let key = Key::generate();
        let (master, wrapped) = self.keys.wrap(&key);
        let mut header = vec![0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..24].copy_from_slice(&id);
        header[24..32].copy_from_slice(&size.to_le_bytes());
        header[32..40].copy_from_slice(&CHUNK.to_le_bytes());
        header[SLOTS[0]..][..16].copy_from_slice(&master);
        header[SLOTS[0] + 16..][..WRAPPED].copy_from_slice(&wrapped);
        let file = OpenOptions::new().read(true).write(true).create_new(true).open(path)?;
        file.write_all_at(&header, 0)?;
        Ok(Object { file, key, id, size })
    }

    /// Reopens an upload to continue it.
    pub fn resume(&self, id: &str) -> Result<Object> {
        self.open_at(&self.incoming_path(id), id, true)
    }

    pub fn open(&self, id: &str) -> Result<Object> {
        self.open_at(&self.object_path(id), id, false)
    }

    fn open_at(&self, path: &Path, id: &str, write: bool) -> Result<Object> {
        let file = OpenOptions::new().read(true).write(write).open(path).map_err(|e| match e.kind() {
            // Missing for certain only if the store itself is there.
            io::ErrorKind::NotFound if self.check().is_ok() => StoreError::Damaged(format!("{id} is missing")),
            _ => e.into(),
        })?;
        let object = self.read_header(file)?;
        if object.id != parse_id(id)? {
            return Err(StoreError::Damaged(format!("{id} holds another object")));
        }
        Ok(object)
    }

    fn read_header(&self, file: File) -> Result<Object> {
        let mut header = vec![0; HEADER];
        file.read_exact_at(&mut header, 0).map_err(cut_short)?;
        if &header[..8] != MAGIC || header[32..40] != CHUNK.to_le_bytes() {
            return Err(StoreError::Damaged("not an object of this store".into()));
        }
        let key = SLOTS
            .iter()
            .find_map(|at| {
                let slot = &header[*at..][..SLOT];
                self.keys.unwrap_key(slot[..16].try_into().unwrap(), slot[16..].try_into().unwrap())
            })
            .ok_or_else(|| StoreError::Damaged("no master key here opens it".into()))?;
        Ok(Object {
            file,
            key,
            id: header[8..24].try_into().unwrap(),
            size: u64::from_le_bytes(header[24..32].try_into().unwrap()),
        })
    }

    /// Puts a completely written upload in its place. It is on the NAS's disks,
    /// under its final name, when this returns.
    pub fn commit(&self, object: Object, id: &str) -> Result<()> {
        let expected = sealed_len(object.size);
        if object.file.metadata()?.len() != expected {
            return Err(StoreError::Damaged(format!("{id} is incomplete")));
        }
        sync(&object.file)?;
        drop(object);
        self.check()?;
        let path = self.object_path(id);
        let shard = path.parent().unwrap();
        // One level only: if `objects` itself is gone, this fails.
        match fs::create_dir(shard) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        fs::rename(self.incoming_path(id), &path)?;
        sync_folder(shard);
        Ok(())
    }

    /// All of a small object at once.
    pub fn write_whole(&self, id: &str, data: &[u8]) -> Result<()> {
        if self.space()?.free < 1 << 30 {
            return Err(StoreError::Full);
        }
        let object = self.create(id, data.len() as u64)?;
        for (index, chunk) in data.chunks(CHUNK as usize).enumerate() {
            object.write_chunk(index as u64, chunk)?;
        }
        self.commit(object, id)
    }

    /// Removes an object or an upload. Removing what isn't there succeeds.
    pub fn remove(&self, id: &str) -> Result<()> {
        parse_id(id)?;
        self.check()?;
        for path in [self.object_path(id), self.incoming_path(id)] {
            match fs::remove_file(path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Rewraps one object's key with the newest master key, and erases the copy
    /// the old one opened. The new copy is flushed before the old is touched,
    /// so a crash or lost connection at any point leaves the object readable.
    pub fn rewrap(&self, id: &str) -> Result<bool> {
        self.rewrap_at(&self.object_path(id))
    }

    pub fn rewrap_backup(&self, name: &str) -> Result<bool> {
        self.rewrap_at(&self.root.join("backups").join(name))
    }

    fn rewrap_at(&self, path: &Path) -> Result<bool> {
        let object = self.read_header(OpenOptions::new().read(true).write(true).open(path)?)?;
        let slot = |index: usize| -> Result<[u8; SLOT]> {
            let mut slot = [0; SLOT];
            object.file.read_exact_at(&mut slot, SLOTS[index] as u64)?;
            Ok(slot)
        };
        let opens = |slot: &[u8; SLOT]| {
            self.keys.unwrap_key(slot[..16].try_into().unwrap(), slot[16..].try_into().unwrap()).is_some()
        };
        let slots = [slot(0)?, slot(1)?];
        let current = self.keys.current().0;
        let done = slots.iter().position(|s| &s[..16] == current && opens(s));
        let new = match done {
            Some(index) if slots[1 - index] == [0; SLOT] => return Ok(false),
            Some(index) => index,
            None => {
                let spare = 1 - slots.iter().position(opens).expect("one slot opened it just now");
                let (master, wrapped) = self.keys.wrap(&object.key);
                object.file.write_all_at(&[&master[..], &wrapped[..]].concat(), SLOTS[spare] as u64)?;
                sync(&object.file)?;
                spare
            }
        };
        object.file.write_all_at(&[0; SLOT], SLOTS[1 - new] as u64)?;
        sync(&object.file)?;
        Ok(true)
    }

    /// Reads an object through, to find damage before someone needs the file.
    pub fn verify(&self, id: &str, size: u64) -> Result<()> {
        let object = self.open(id)?;
        if object.size != size {
            return Err(StoreError::Damaged(format!("{id} is {} bytes, not {size}", object.size)));
        }
        (0..chunks(size)).try_for_each(|index| object.read_chunk(index).map(drop))
    }

    /// Whether a commit had already put this object in place.
    pub fn is_committed(&self, id: &str) -> bool {
        self.object_path(id).exists()
    }

    // MARK: Backups of the database, which are objects in another folder

    pub fn write_backup(&self, name: &str, source: &Path) -> Result<()> {
        let source = File::open(source)?;
        let size = source.metadata()?.len();
        let (id, folder) = (new_id(), self.root.join("backups"));
        let temporary = folder.join(format!("{name}.partial"));
        _ = fs::remove_file(&temporary);
        let object = self.create_at(&temporary, &id, size)?;
        for index in 0..chunks(size) {
            let mut plain = vec![0; chunk_len(size, index)];
            source.read_exact_at(&mut plain, index * CHUNK)?;
            object.write_chunk(index, &plain)?;
        }
        sync(&object.file)?;
        fs::rename(&temporary, folder.join(name))?;
        sync_folder(&folder);
        Ok(())
    }

    pub fn read_backup(&self, name: &str, target: &Path) -> Result<()> {
        let object = self.read_header(File::open(self.root.join("backups").join(name))?)?;
        let target = OpenOptions::new().write(true).create_new(true).open(target)?;
        for index in 0..chunks(object.size) {
            target.write_all_at(&object.read_chunk(index)?, index * CHUNK)?;
        }
        target.sync_all()?;
        Ok(())
    }

    /// Names of the backups, oldest first.
    pub fn backups(&self) -> Result<Vec<String>> {
        let mut names = vec![];
        for entry in fs::read_dir(self.root.join("backups"))? {
            names.extend(entry?.file_name().into_string().ok().filter(|n| n.ends_with(".backup")));
        }
        names.sort();
        Ok(names)
    }

    pub fn remove_backup(&self, name: &str) -> Result<()> {
        Ok(fs::remove_file(self.root.join("backups").join(name))?)
    }
}

/// A chunk of an object in a store, still encrypted. It takes no key, so a
/// cache can do it too.
pub fn sealed_chunk(root: &Path, id: &str, size: u64, index: u64) -> Result<Vec<u8>> {
    let name = parse_id(id)?;
    let file = File::open(root.join("objects").join(&id[..2]).join(id))?;
    let mut header = [0; 40];
    file.read_exact_at(&mut header, 0).map_err(cut_short)?;
    let expected = [&MAGIC[..], &name, &size.to_le_bytes(), &CHUNK.to_le_bytes()].concat();
    if header[..] != expected || index >= chunks(size) {
        return Err(StoreError::Damaged(format!("{id} is another object, or has no such chunk")));
    }
    let mut sealed = vec![0; sealed_chunk_len(size, index)];
    file.read_exact_at(&mut sealed, HEADER as u64 + index * SEALED_CHUNK).map_err(cut_short)?;
    Ok(sealed)
}

pub fn sealed_chunk_len(size: u64, index: u64) -> usize {
    chunk_len(size, index) + OVERHEAD
}

impl Object {
    /// For someone who may read all that it opens, which is this object only.
    pub fn key(&self) -> &Key {
        &self.key
    }

    /// The authenticated context of a chunk.
    fn context(&self, index: u64) -> [u8; 32] {
        let mut context = [0; 32];
        context[..16].copy_from_slice(&self.id);
        context[16..24].copy_from_slice(&self.size.to_le_bytes());
        context[24..].copy_from_slice(&index.to_le_bytes());
        context
    }

    pub fn write_chunk(&self, index: u64, plain: &[u8]) -> Result<()> {
        assert!(index < chunks(self.size) && plain.len() == chunk_len(self.size, index), "a chunk of the wrong length");
        let sealed = self.key.seal(&self.context(index), plain);
        Ok(self.file.write_all_at(&sealed, HEADER as u64 + index * SEALED_CHUNK)?)
    }

    /// A receipt can survive a server restart. Flush its bytes before
    /// recording it, including the header on the first part.
    pub fn write_part(&self, index: u64, plain: &[u8]) -> Result<()> {
        self.write_chunk(index, plain)?;
        sync(&self.file)?;
        Ok(())
    }

    /// An interrupted write may leave a hole in a full-length object.
    pub fn matches_part(&self, index: u64, hash: &[u8]) -> Result<bool> {
        match self.read_chunk(index) {
            Ok(bytes) => Ok(sha256(&bytes) == hash),
            Err(StoreError::Damaged(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub fn read_chunk(&self, index: u64) -> Result<Vec<u8>> {
        let mut sealed = vec![0; sealed_chunk_len(self.size, index)];
        self.file.read_exact_at(&mut sealed, HEADER as u64 + index * SEALED_CHUNK).map_err(cut_short)?;
        self.key
            .open(&self.context(index), &sealed)
            .map_err(|e| StoreError::Damaged(format!("{}, chunk {index}: {e}", crate::crypto::hex(&self.id))))
    }
}

pub fn chunks(size: u64) -> u64 {
    size.div_ceil(CHUNK)
}

pub fn chunk_len(size: u64, index: u64) -> usize {
    (size - index * CHUNK).min(CHUNK) as usize
}

fn sealed_len(size: u64) -> u64 {
    HEADER as u64 + size + chunks(size) * OVERHEAD as u64
}

/// Identifiers become file names, so anything else must never get that far.
fn parse_id(id: &str) -> Result<[u8; 16]> {
    unhex(id).ok_or_else(|| StoreError::Damaged("not an object identifier".into()))
}

fn cut_short(e: io::Error) -> StoreError {
    match e.kind() {
        io::ErrorKind::UnexpectedEof => StoreError::Damaged("it has been cut short".into()),
        _ => e.into(),
    }
}

/// Flushes to the NAS. macOS asks the drive itself to flush, which a network
/// share may not support; an ordinary fsync is then the strongest there is.
fn sync(file: &File) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    file.sync_all().or_else(|e| match e.raw_os_error() {
        Some(libc::ENOTSUP | libc::EINVAL | libc::ENOTTY) if unsafe { libc::fsync(file.as_raw_fd()) } == 0 => Ok(()),
        _ => Err(e),
    })
}

/// Best effort: SMB has no way to flush a folder, and its servers write
/// renames through.
fn sync_folder(path: &Path) {
    _ = File::open(path).and_then(|d| sync(&d));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let id = Store::init(dir.path()).unwrap();
        let store = Store::new(dir.path(), &id, MasterKeys::generate());
        (dir, store)
    }

    fn put(store: &Store, data: &[u8]) -> String {
        let id = new_id();
        let object = store.create(&id, data.len() as u64).unwrap();
        for index in (0..chunks(data.len() as u64)).rev() {
            let at = (index * CHUNK) as usize;
            object.write_chunk(index, &data[at..at + chunk_len(object.size, index)]).unwrap();
        }
        store.commit(object, &id).unwrap();
        id
    }

    fn get(store: &Store, id: &str) -> Result<Vec<u8>> {
        let object = store.open(id)?;
        (0..chunks(object.size)).map(|i| object.read_chunk(i)).collect::<Result<Vec<_>>>().map(|c| c.concat())
    }

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 31 % 251) as u8).collect()
    }

    #[test]
    fn objects_round_trip_at_every_awkward_size() {
        let (_dir, store) = store();
        for len in [0, 1, CHUNK as usize - 1, CHUNK as usize, CHUNK as usize + 1, 2 * CHUNK as usize] {
            let data = sample(len);
            assert!(get(&store, &put(&store, &data)).unwrap() == data, "{len} bytes");
        }
    }

    #[test]
    fn nothing_readable_reaches_the_nas() {
        let (_dir, store) = store();
        let id = put(&store, &b"the quick brown fox ".repeat(1000));
        let raw = fs::read(store.object_path(&id)).unwrap();
        assert!(!raw.windows(9).any(|w| w == b"brown fox"));
    }

    #[test]
    fn tampering_is_noticed() {
        let (_dir, store) = store();
        let data = sample(3 * CHUNK as usize);
        let id = put(&store, &data);
        let path = store.object_path(&id);
        let good = fs::read(&path).unwrap();
        let (header, sealed) = (HEADER, SEALED_CHUNK as usize);
        let damaged = |bytes: Vec<u8>| {
            fs::write(&path, bytes).unwrap();
            matches!(get(&store, &id), Err(StoreError::Damaged(_)))
        };
        let mut flipped = good.clone();
        flipped[header + 100] ^= 1;
        assert!(damaged(flipped), "a flipped bit");
        let mut swapped = good.clone();
        let (a, b) = swapped[header..].split_at_mut(sealed);
        a.swap_with_slice(&mut b[..sealed]);
        assert!(damaged(swapped), "two chunks swapped");
        let mut shorter = good[..header + 2 * sealed].to_vec();
        shorter[24..32].copy_from_slice(&(2 * CHUNK).to_le_bytes());
        assert!(damaged(shorter), "the end cut off and the length rewritten to match");
        fs::write(&path, &good).unwrap();
        let other = put(&store, &data);
        fs::copy(store.object_path(&other), &path).unwrap();
        assert!(matches!(get(&store, &id), Err(StoreError::Damaged(_))), "one object in another's place");
    }

    /// The NAS unmounts and leaves an empty folder where it was.
    #[test]
    fn an_unmounted_share_is_never_written_to() {
        let (dir, store) = store();
        let id = new_id();
        let object = store.create(&id, 3).unwrap();
        object.write_chunk(0, b"abc").unwrap();
        let away = tempfile::tempdir().unwrap();
        for entry in fs::read_dir(dir.path()).unwrap() {
            let entry = entry.unwrap();
            fs::rename(entry.path(), away.path().join(entry.file_name())).unwrap();
        }
        assert!(matches!(store.commit(object, &id), Err(StoreError::Unavailable(_))));
        assert!(matches!(store.create(&new_id(), 3), Err(StoreError::Unavailable(_))));
        assert!(matches!(store.open(&id), Err(StoreError::Unavailable(_))), "missing, not damaged");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        // Another store mounted at the same place is just as wrong.
        Store::init(dir.path()).unwrap();
        assert!(matches!(store.create(&new_id(), 3), Err(StoreError::Unavailable(_))));
    }

    #[test]
    fn an_upload_resumes_and_an_incomplete_one_is_refused() {
        let (_dir, store) = store();
        let (id, data) = (new_id(), sample(CHUNK as usize + 5));
        let object = store.create(&id, data.len() as u64).unwrap();
        object.write_chunk(0, &data[..CHUNK as usize]).unwrap();
        assert!(matches!(store.commit(object, &id), Err(StoreError::Damaged(_))));
        let object = store.resume(&id).unwrap();
        object.write_chunk(1, &data[CHUNK as usize..]).unwrap();
        store.commit(object, &id).unwrap();
        assert!(get(&store, &id).unwrap() == data);
    }

    #[test]
    fn rotating_the_master_key_keeps_every_object() {
        let (dir, first) = store();
        let id = put(&first, b"kept");
        let path = dir.path().join("k");
        first.keys().save(&path, false).unwrap();
        for _ in 0..3 {
            let mut keys = MasterKeys::load(&path).unwrap();
            keys.rotate();
            keys.save(&path, true).unwrap();
            let both = Store::new(dir.path(), &first.id, MasterKeys::load(&path).unwrap());
            assert!(both.rewrap(&id).unwrap());
            assert!(!both.rewrap(&id).unwrap(), "already done");
            keys.retire_old();
            keys.save(&path, true).unwrap();
            let after = Store::new(dir.path(), &first.id, keys);
            assert_eq!(get(&after, &id).unwrap(), b"kept");
        }
    }

    #[test]
    fn a_backup_comes_back_whole() {
        let (dir, store) = store();
        let (source, target) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&source, sample(CHUNK as usize + 9)).unwrap();
        store.write_backup("1.backup", &source).unwrap();
        store.write_backup("2.backup", &source).unwrap();
        assert_eq!(store.backups().unwrap(), ["1.backup", "2.backup"]);
        store.read_backup("2.backup", &target).unwrap();
        assert!(fs::read(&source).unwrap() == fs::read(&target).unwrap());
    }

    #[test]
    fn identifiers_cannot_leave_the_store() {
        let (_dir, store) = store();
        assert!(store.remove("../../etc/passwd").is_err());
        assert!(store.open("../STORE.json-------------------").is_err());
    }
}
