//! Contents, in both directions.

use crate::{
    crypto::{self, PART},
    disk::{self, Look, Opened, complete, with_execution},
    error::{Error, Refusal, Result},
    item::{Committed, Item, Kind},
    names, package,
    records::{Kept, Synced, Upload},
    sync::Work,
};
use bytes::Bytes;
use serde_json::{Value, json};
use std::{
    os::unix::fs::FileExt,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::task::JoinSet;

/// A file that a program keeps open is sent all the same if nothing has
/// happened to it for this long.
const LEFT_ALONE: Duration = Duration::from_secs(60);

/// One file or package whose contents may differ.
pub struct Job {
    pub path: PathBuf,
    /// None if it isn't here yet.
    pub look: Option<Look>,
    pub name: String,
    /// The item that it is in.
    pub folder: String,
    pub kind: Kind,
    pub was: Option<Arc<Synced>>,
    /// None if the server doesn't have it, or not any more.
    pub item: Option<Arc<Item>>,
}

impl Job {
    pub fn key(&self) -> String {
        match (&self.was, &self.item) {
            (Some(was), _) => format!("contents:{}", was.id),
            (None, Some(item)) if self.look.is_none() => format!("contents:{}", item.id),
            _ => self.new_key(),
        }
    }

    fn new_key(&self) -> String {
        format!("contents:{}/{}", self.folder, self.name)
    }

    /// As far as can be told without reading it. A package is looked at more
    /// closely when it is its turn.
    pub fn is_unchanged_here(&self) -> bool {
        self.kind == Kind::Package || matches!((&self.was, &self.look), (Some(was), Some(look)) if was.is_as(look))
    }
}

/// Whether there is anything to do, or it has to be looked at more closely.
pub fn is_needed(work: &Work, job: &Job) -> Result<bool> {
    let (Some(was), Some(look)) = (&job.was, &job.look) else { return Ok(true) };
    let is_same = match job.kind {
        Kind::Package => match work.disk.tree(&job.path) {
            Ok(tree) => Some(disk::fingerprint(&tree)) == was.tree,
            // It is said when it is its turn.
            Err(_) => false,
        },
        _ => was.is_as(look),
    };
    let Some(item) = &job.item else { return Ok(!is_same) };
    let is_dressed = was.viewed != item.is_editable()
        && (job.kind == Kind::Package || look.is_executable() == was.executable && item.executable == was.executable);
    Ok(!is_same || item.content_rev != was.rev || !is_dressed)
}

pub async fn run(work: &Work, job: &Job) -> Result<()> {
    if job.kind == Kind::Package {
        return package::run(work, job).await;
    }
    match (&job.look, &job.was, &job.item) {
        (None, _, Some(item)) => fetch(work, job, item, None).await,
        (None, ..) => Ok(()),
        (Some(look), None, there) => send_new(work, job, look, there.as_deref()).await,
        (Some(look), Some(was), item) => exchange(work, job, look, Synced::clone(was), item.as_deref()).await,
    }
}

pub fn forbidden() -> Error {
    Error::Refused(Refusal { status: 403, code: "forbidden".into(), message: "You may only view this.".into(), item: None })
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::Stop(format!("A part of Filer broke: {e}")))?
}

pub async fn hash(opened: Opened) -> Result<(Opened, String)> {
    blocking(move || {
        let hash = opened.hash()?;
        Ok((opened, hash))
    })
    .await
}

/// Opens a file that looks as it was seen, and that nobody is at.
pub fn open(work: &Work, path: &Path, look: &Look) -> Result<Opened> {
    let opened = work.disk.open_file(path)?;
    if !opened.look.is_same(look) {
        return Err(Error::Moved);
    }
    if look.quiet_for() < LEFT_ALONE && !work.disk.is_idle(path)? {
        return Err(Error::Busy);
    }
    Ok(opened)
}

/// Whether something still is what was last in sync.
pub async fn is_unchanged(work: &Work, path: &Path, look: &Look, was: &Synced) -> Result<bool> {
    match was.kind {
        Kind::Package => package::is_unchanged(work, path, was).await,
        _ if was.is_as(look) => Ok(true),
        Kind::Link => Ok(Some(work.disk.target(path)?) == was.target),
        _ => {
            let hash = hash(open(work, path, look)?).await?.1;
            Ok(Some(&hash) == was.hash.as_ref() || was.coming.as_ref().is_some_and(|(_, coming)| *coming == hash))
        }
    }
}

/// Removes something that is gone from the server. It is kept aside for a
/// while, as anything that is replaced.
pub fn take_away(work: &Work, path: &Path, look: &Look, was: &Synced) -> Result<()> {
    let aside = keep(work, look, was, was.parent.clone(), was.tree.clone())?;
    work.disk.take_away(path, look, &aside)
}

/// Notes that something is about to go aside, and under which name.
pub fn keep(work: &Work, look: &Look, was: &Synced, parent: Option<String>, tree: Option<String>) -> Result<String> {
    let aside = format!("old-{}", crypto::new_id());
    work.records().keep(&Kept {
        aside: aside.clone(),
        parent,
        name: was.name.clone(),
        size: look.size,
        modified: look.modified,
        inode: look.inode,
        tree,
        at: disk::now(),
    })?;
    Ok(aside)
}

// MARK: Sending

async fn send_new(work: &Work, job: &Job, look: &Look, there: Option<&Item>) -> Result<()> {
    if go_on(work, job).await? {
        return Ok(());
    }
    let opened = open(work, &job.path, look)?;
    if let Some(there) = there {
        // Someone made one of the same name elsewhere.
        let is_same = there.kind == Kind::File && there.size == look.size && there.hash.is_some() && {
            Some(hash(opened).await?.1) == there.hash
        };
        if is_same {
            return work.records().note(Synced::new(there, &job.name, look));
        }
        return work.step_aside(&job.path, look).map(drop);
    }
    send(work, job, opened, None).await
}

async fn exchange(work: &Work, job: &Job, look: &Look, mut was: Synced, item: Option<&Item>) -> Result<()> {
    if go_on(work, job).await? {
        return Ok(());
    }
    if !was.is_as(look) {
        let (opened, hash) = hash(open(work, &job.path, look)?).await?;
        if Some(&hash) == was.hash.as_ref() {
            // Only touched.
        } else if let Some((rev, _)) = was.coming.take_if(|(_, coming)| *coming == hash) {
            // It had arrived just before this client was stopped.
            (was.rev, was.hash) = (rev, Some(hash));
        } else if let Some(item) = item.filter(|item| item.hash.as_ref() == Some(&hash)) {
            (was.rev, was.hash) = (item.content_rev, Some(hash));
        } else if item.is_some_and(|item| !item.is_editable()) {
            return Err(forbidden());
        } else {
            return send(work, job, opened, Some(hash)).await;
        }
        was.looks(look);
        work.records().note(was.clone())?;
    }
    let Some(item) = item else { return Ok(()) };
    if item.content_rev != was.rev {
        if item.hash.is_none() || item.hash != was.hash {
            return fetch(work, job, item, Some((look, was))).await;
        }
        was.rev = item.content_rev;
    }
    dress(work, job, look, was, item).await
}

/// Who may run and change a file.
async fn dress(work: &Work, job: &Job, look: &Look, mut was: Synced, item: &Item) -> Result<()> {
    let mut mode = look.mode;
    if look.is_executable() != was.executable && look.is_executable() != item.executable && item.is_editable() {
        let item = work.server.update(&item.id, &json!({ "executable": look.is_executable() })).await?;
        was.executable = item.executable;
        work.records().learn(vec![item], &[], &[], None)?;
    } else {
        was.executable = item.executable;
        mode = with_execution(mode, item.executable);
    }
    if was.viewed == item.is_editable() {
        mode = if item.is_editable() { mode | 0o200 } else { mode & !0o222 };
        was.viewed = !item.is_editable();
    }
    if mode != look.mode {
        was.looks(&work.disk.set_mode(&job.path, look, mode)?);
    }
    work.records().note(was)
}

/// If the answer to a commit got lost, asks again. The server gives the same
/// answer, or does it now. Either way it is known then what it has.
async fn go_on(work: &Work, job: &Job) -> Result<bool> {
    let begun = work.records().upload_since(&job.key(), job.was.as_ref().map(|was| was.rev))?;
    let Some(upload) = begun.filter(|upload| upload.hash.is_some()) else { return Ok(false) };
    commit(work, job, upload).await?;
    Ok(true)
}

/// Sends what is in a file. `None` for a hash that isn't known yet.
async fn send(work: &Work, job: &Job, opened: Opened, hash: Option<String>) -> Result<()> {
    let _moving = work.place.sending();
    let key = job.key();
    let look = opened.look;
    let base = job.was.as_ref().map(|was| was.rev);
    let begun = work.records().upload_since(&key, base)?.filter(|upload| upload.is_of(&look));
    let note = |upload: &str, hash: Option<String>| {
        let (size, modified, changed, inode) = (look.size, look.modified, look.changed, look.inode);
        let upload = Upload { upload: upload.to_owned(), size, modified, changed, inode, hash, base };
        work.records().note_upload(&key, &upload).map(|()| upload)
    };
    let (opened, (id, sent)) = if look.size <= PART as u64 {
        // The commit finishes it, so this takes one request less.
        let _turn = work.server.turns.acquire().await;
        let data = Bytes::from(opened.part(0)?);
        let (id, mine) = (work.server.begin(look.size).await?, crypto::hash_of(&data));
        if !data.is_empty() {
            work.server.send_part(&id, 0, data).await?;
        }
        (opened, (id, mine))
    } else {
        send_contents(work, opened, begun.map(|begun| begun.upload), |id| note(id, None).map(drop)).await?
    };
    // What was read has to be what the file is, and what the server has.
    if let Err(e) = opened.check() {
        work.records().end_upload(&key)?;
        work.server.discard(&id).await;
        return Err(e);
    }
    if hash.is_some_and(|hash| hash != sent) {
        work.records().end_upload(&key)?;
        return Err(Error::Moved);
    }
    commit(work, job, note(&id, Some(sent))?).await
}

/// Has the server store what is in a file, and says what that is called and
/// its hash. `begun` is one that was cut off.
pub async fn send_contents(
    work: &Work, opened: Opened, begun: Option<String>, note: impl Fn(&str) -> Result<()>,
) -> Result<(Opened, (String, String))> {
    let _moving = work.place.sending();
    if opened.look.size <= PART as u64 {
        let data = Bytes::from(opened.part(0)?);
        return Ok((opened, send_bytes(work, data).await?));
    }
    let received = match &begun {
        Some(id) => work.server.received(id).await.map(Some).or_else(|e| if e.is_general() { Err(e) } else { Ok(None) })?,
        None => None,
    };
    let (id, received) = match (begun, received) {
        (Some(id), Some(received)) => (id, received),
        _ => {
            let id = work.server.begin(opened.look.size).await?;
            note(&id)?;
            (id, vec![])
        }
    };
    let opened = Arc::new(opened);
    let mut left = (0..opened.parts()).filter(|part| !received.contains(part));
    let mut running = JoinSet::new();
    loop {
        while running.len() < 3
            && let Some(part) = left.next()
        {
            let (server, opened, id) = (work.server.clone(), opened.clone(), id.clone());
            running.spawn(async move {
                let _turn = server.turns.acquire().await;
                let data = blocking(move || opened.part(part)).await?;
                server.send_part(&id, part, data.into()).await
            });
        }
        let Some(done) = running.join_next().await else { break };
        done.map_err(|e| Error::Stop(format!("A part of Filer broke: {e}")))??;
    }
    let opened = Arc::into_inner(opened).ok_or(Error::Moved)?;
    // Parts from before the file was changed would show here.
    let (opened, mine) = hash(opened).await?;
    let sent = work.server.finish(&id).await?;
    if sent.hash.as_ref() != Some(&mine) {
        work.server.discard(&id).await;
        return Err(Error::Moved);
    }
    Ok((opened, (sent.id, mine)))
}

/// The same, for up to 4 MB. The server takes these for a part of something
/// only, not for a file.
async fn send_bytes(work: &Work, data: Bytes) -> Result<(String, String)> {
    let mine = crypto::hash_of(&data);
    let _turn = work.server.turns.acquire().await;
    let sent = work.server.send_small(data).await?;
    if sent.hash.as_ref().is_some_and(|hash| *hash != mine) {
        return Err(Error::Moved);
    }
    Ok((sent.id, mine))
}

/// What a commit says of the item that it is for.
pub fn destination(job: &Job, base: Option<i64>) -> Value {
    match &job.was {
        Some(was) => {
            let mut body = json!({ "item": was.id, "base": base.unwrap_or(was.rev) });
            if job.item.is_none() {
                // It comes back from the trash, to where it is here.
                body["parent"] = json!(job.folder);
                body["name"] = json!(names::composed(&job.name));
            }
            body
        }
        None => json!({ "parent": job.folder, "name": names::composed(&job.name), "on_conflict": "fail" }),
    }
}

/// Makes an upload the contents of its item.
async fn commit(work: &Work, job: &Job, upload: Upload) -> Result<()> {
    let key = job.key();
    let mut body = destination(job, upload.base);
    body["modified"] = json!(upload.modified.div_euclid(1_000_000));
    if let Some(look) = &job.look
        && job.was.as_ref().is_none_or(|was| was.executable != look.is_executable())
    {
        body["executable"] = json!(look.is_executable());
    }
    if let Some(item) = job.item.as_ref().filter(|item| job.was.is_some() && item.fork.is_some()) {
        // Nothing here can show the second stream of a Mac file. It is kept.
        let fork = read_all(work, &format!("/api/items/{}/fork", item.id)).await?;
        body["fork"] = json!(send_bytes(work, fork).await?.0);
    }
    let done = match work.server.commit(&upload.upload, &body).await {
        Err(Error::Refused(r)) if ["upload_gone", "part_damaged", "changed", "name_taken", "not_found", "forbidden", "invalid"].contains(&r.code.as_str()) => {
            let mut records = work.records();
            records.end_upload(&key)?;
            if let Some(was) = job.was.as_ref().filter(|_| r.code == "not_found") {
                // The server doesn't know it at all any more. So it is new.
                records.forget(&was.id)?;
            }
            return Err(Error::Refused(r));
        }
        done => done?,
    };
    let there = as_it_is_now(work, &done).await?;
    // It may have been changed since, both here and there. So what is noted is
    // what was sent, and not what is there now.
    let sent = Look {
        what: disk::What::File,
        size: upload.size,
        modified: upload.modified,
        changed: upload.changed,
        inode: upload.inode,
        born: job.look.as_ref().map_or(0, |look| look.born),
        mode: 0,
        device: 0,
    };
    let is_mine = |item: &Item| item.hash.is_none() || item.hash == upload.hash;
    let rev = |item: &Item| if is_mine(item) { item.content_rev } else { -1 };
    let executable = job.look.as_ref().is_some_and(Look::is_executable);
    if let Some(copy) = done.conflict_copy {
        tracing::info!("{} was changed on both sides: this one is now “{}”", job.path.display(), copy.name);
        let mut now = Synced { rev: rev(&copy), hash: upload.hash.clone(), executable, ..Synced::new(&copy, &copy.name, &sent) };
        now.parent = Some(job.folder.clone());
        {
            let mut records = work.records();
            records.note(now.clone())?;
            records.forget(&done.item.id)?;
            records.learn(there.into_iter().chain([copy.clone()]).collect(), &[], &[], None)?;
            records.end_upload(&key)?;
        }
        let look = job.look.as_ref().ok_or(Error::Moved)?;
        let look = work.disk.rename(&job.path, look, &job.path.with_file_name(&copy.name))?;
        if look.is_as_before(&sent) {
            now.looks(&look);
            work.records().note(now)?;
        }
        return Ok(());
    }
    let item = done.item;
    let mut now = Synced { rev: rev(&item), hash: upload.hash.clone(), executable, ..Synced::new(&item, &job.name, &sent) };
    match &job.was {
        // It may have been moved there since, which is still to be done here.
        Some(was) if job.item.is_some() => {
            (now.parent, now.served, now.viewed) = (was.parent.clone(), was.served.clone(), was.viewed);
        }
        _ => now.parent = Some(job.folder.clone()),
    }
    let mut records = work.records();
    records.note(now)?;
    records.learn(there.into_iter().collect(), &[], &[], None)?;
    records.end_upload(&key)
}

/// The item that something was just saved as.
pub async fn as_it_is_now(work: &Work, done: &Committed) -> Result<Option<Item>> {
    if !done.refresh {
        return Ok(Some(done.item.clone()));
    }
    match work.server.item(&done.item.id).await {
        Err(e) if e.is("not_found") => Ok(None),
        item => item.map(Some),
    }
}

async fn read_all(work: &Work, path: &str) -> Result<Bytes> {
    let mut download = work.server.contents(path, 0, None).await?;
    let mut all = vec![];
    while let Some(data) = download.next().await? {
        if all.len() + data.len() > PART {
            return Err(Error::Unfit("It has a second stream of contents that is too large to be kept. Change it on a Mac.".into()));
        }
        all.extend_from_slice(&data);
    }
    Ok(all.into())
}

// MARK: Fetching

/// Writes what the server has at `path` to a file aside, and goes on where it
/// was cut off. Returns its hash.
pub async fn download(work: &Work, path: &str, aside: &str, item: Option<&Item>, size: u64, hash_there: Option<&String>) -> Result<String> {
    let _moving = work.place.fetching();
    let key = format!("get:{aside}");
    let file = work.disk.continue_aside(aside)?;
    let mut at = file.metadata()?.len();
    let mut tag = work.records().upload(&key)?.map(|begun| begun.upload);
    if at > size || tag.is_none() {
        file.set_len(0)?;
        at = 0;
    }
    if at < size || size == 0 {
        let mut download = work.server.contents(path, at, tag.as_deref()).await?;
        if item.is_some_and(|item| download.revision.is_some_and(|rev| rev != item.content_rev)) {
            work.disk.clear_aside(aside)?;
            work.records().end_upload(&key)?;
            return Err(Error::Moved);
        }
        if download.from == 0 {
            file.set_len(0)?;
            at = 0;
            tag = download.tag.clone();
            if let Some(tag) = &tag {
                let begun = Upload { upload: tag.clone(), size, modified: 0, changed: 0, inode: 0, hash: None, base: None };
                work.records().note_upload(&key, &begun)?;
            }
        }
        while let Some(data) = download.next().await? {
            work.disk.fuse.step()?;
            if let Err(e) = file.write_all_at(&data, at) {
                if e.kind() == std::io::ErrorKind::StorageFull {
                    // Not even for later: nobody could do anything here.
                    work.disk.clear_aside(aside)?;
                }
                return Err(e.into());
            }
            at += data.len() as u64;
        }
        if at < size {
            return Err(Error::Offline("the connection ended".into()));
        }
    }
    drop(file);
    let (_, found) = hash(work.disk.open_aside(aside)?).await?;
    work.records().end_upload(&key)?;
    if at != size || hash_there.is_some_and(|hash| *hash != found) {
        work.disk.clear_aside(aside)?;
        return Err(Error::Unfit("It arrived damaged. It will be fetched again.".into()));
    }
    Ok(found)
}

/// Fetches a file and puts it in its place. `before` is what is there, which
/// is what was last in sync.
async fn fetch(work: &Work, job: &Job, item: &Item, before: Option<(&Look, Synced)>) -> Result<()> {
    if before.is_some() && !work.disk.is_idle(&job.path)? {
        return Err(Error::Busy);
    }
    let aside = format!("get-{}.{}", item.id, item.content_rev);
    let found = download(work, &format!("/api/items/{}/content", item.id), &aside, Some(item), item.size, item.hash.as_ref()).await?;
    let mut file = work.disk.continue_aside(&aside)?;
    let opened = before.as_ref().map(|_| work.disk.open_file(&job.path)).transpose()?;
    blocking({
        let (modified, executable, writable) = (item.modified, item.executable, item.is_editable());
        move || complete(&mut file, modified, executable, writable, opened.as_ref())
    })
    .await?;
    let Some((look, was)) = before else {
        let look = work.disk.put(&aside, &job.path)?;
        let now = Synced { hash: Some(found), viewed: !item.is_editable(), ..Synced::new(item, &job.name, &look) };
        return work.records().note(now);
    };
    work.records().note(Synced { coming: Some((item.content_rev, found.clone())), ..was.clone() })?;
    let old = keep(work, look, &was, Some(job.folder.clone()), None)?;
    work.disk.rename_aside(&aside, &old)?;
    let look = match work.disk.swap(&old, &job.path, look) {
        Err(e) if !e.is_general() => {
            // It is worth keeping for the next time.
            work.disk.rename_aside(&old, &aside)?;
            return Err(e);
        }
        look => look?,
    };
    let mut now = Synced {
        rev: item.content_rev,
        hash: Some(found),
        executable: item.executable,
        viewed: !item.is_editable(),
        coming: None,
        ..was
    };
    now.looks(&look);
    work.records().note(now)
}
