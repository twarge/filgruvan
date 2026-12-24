//! Packages: folders that are one document to a Mac. They are sent, fetched
//! and replaced as a whole. The files in one that stay the same aren't sent or
//! fetched again.

use crate::{
    crypto,
    disk::{self, Leaf, Look, What, complete},
    error::{Error, Result},
    item::{Entry, Item, Kind, Manifest},
    names,
    records::{Synced, Upload},
    sync::Work,
    transfer::{self, Job},
};
use serde_json::json;
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

/// What is in a package here, all of it read.
async fn read(work: &Work, path: &Path, leaves: &[Leaf]) -> Result<Vec<Entry>> {
    let mut entries = vec![];
    for leaf in leaves {
        let mut entry = Entry {
            path: leaf.path.clone(),
            kind: Kind::Folder,
            object: None,
            size: 0,
            hash: None,
            fork: None,
            fork_hash: None,
            executable: false,
            target: leaf.target.clone(),
            created: None,
            modified: Some(leaf.look.modified.div_euclid(1_000_000)),
            attributes: None,
        };
        match leaf.look.what {
            What::File => {
                let opened = transfer::open(work, &path.join(&leaf.path), &leaf.look)?;
                entry.kind = Kind::File;
                entry.size = leaf.look.size;
                entry.executable = leaf.look.is_executable();
                entry.hash = Some(transfer::hash(opened).await?.1);
            }
            What::Link => entry.kind = Kind::Link,
            _ => {}
        }
        entries.push(entry);
    }
    Ok(entries)
}

/// Whether two lists say the same, but for when things were made and what
/// only a Mac knows.
fn is_same(a: &[Entry], b: &[Entry]) -> bool {
    fn essence(entries: &[Entry]) -> Vec<(&str, Kind, Option<&str>, bool, Option<&str>)> {
        let stays = |e: &&Entry| !e.path.split('/').any(|name| names::stays_here(name.as_ref()));
        let mut all: Vec<_> = entries
            .iter()
            .filter(stays)
            .map(|e| (e.path.as_str(), e.kind, e.hash.as_deref(), e.kind == Kind::File && e.executable, e.target.as_deref()))
            .collect();
        all.sort_by_key(|e| e.0);
        all
    }
    essence(a) == essence(b)
}

fn known(was: &Synced) -> Vec<Entry> {
    was.manifest.as_deref().and_then(|list| serde_json::from_str(list).ok()).unwrap_or_default()
}

async fn manifest(work: &Work, id: &str) -> Result<Manifest> {
    work.server.get(&format!("/api/items/{id}/manifest"), &[]).await
}

pub async fn is_unchanged(work: &Work, path: &Path, was: &Synced) -> Result<bool> {
    let leaves = work.disk.tree(path)?;
    Ok(Some(disk::fingerprint(&leaves)) == was.tree || is_same(&read(work, path, &leaves).await?, &known(was)))
}

pub async fn run(work: &Work, job: &Job) -> Result<()> {
    let Some(look) = &job.look else {
        return match &job.item {
            Some(item) => fetch(work, job, item, None).await,
            None => Ok(()),
        };
    };
    let leaves = work.disk.tree(&job.path)?;
    let tree = disk::fingerprint(&leaves);
    let is_as_before = job.was.as_ref().is_some_and(|was| was.tree.as_ref() == Some(&tree));
    let mut entries = vec![];
    if !is_as_before {
        if leaves.iter().map(|leaf| &leaf.look).chain([look]).any(|look| look.quiet_for() < work.settings.quiet) {
            return Err(Error::Busy);
        }
        entries = read(work, &job.path, &leaves).await?;
    }
    let Some(was) = &job.was else {
        if let Some(there) = &job.item {
            // Someone made one of the same name elsewhere.
            let list = manifest(work, &there.id).await?;
            if there.kind == Kind::Package && is_same(&entries, &list.entries) {
                return note(work, job, &list.item, look, tree, &list.entries, false);
            }
            return work.step_aside(&job.path, look).map(drop);
        }
        return send(work, job, look, tree, entries).await;
    };
    let mut was = Synced::clone(was);
    if !is_as_before {
        if !is_same(&entries, &known(&was)) {
            if let Some(item) = job.item.as_ref().filter(|item| item.content_rev != was.rev) {
                let list = manifest(work, &item.id).await?;
                if is_same(&entries, &list.entries) {
                    return note(work, job, &list.item, look, tree, &list.entries, was.viewed);
                }
            }
            if job.item.as_ref().is_some_and(|item| !item.is_editable()) {
                return Err(transfer::forbidden());
            }
            return send(work, job, look, tree, entries).await;
        }
        was.tree = Some(tree.clone());
        was.looks(look);
        work.records().note(was.clone())?;
    }
    match &job.item {
        Some(item) if item.content_rev != was.rev => fetch(work, job, item, Some((look, was, tree))).await,
        Some(item) if was.viewed == item.is_editable() => {
            allow_changes(work, &job.path, item.is_editable())?;
            (was.viewed, was.tree) = (!item.is_editable(), Some(disk::fingerprint(&work.disk.tree(&job.path)?)));
            work.records().note(was)
        }
        _ => Ok(()),
    }
}

/// Makes the files in a package writable, or read-only for someone who may
/// only view it. Its folders stay writable, or it couldn't be replaced. With
/// `yes` this is also for a folder that was viewed, and all in it.
pub fn allow_changes(work: &Work, path: &Path, yes: bool) -> Result<()> {
    if yes {
        work.disk.allow_entries(path, true)?;
    }
    let leaves = work.disk.tree(path)?;
    for leaf in leaves.iter().filter(|leaf| yes && leaf.look.what == What::Folder && !leaf.look.is_writable()) {
        work.disk.allow_entries(&path.join(&leaf.path), true)?;
    }
    for leaf in leaves.iter().filter(|leaf| leaf.look.what == What::File) {
        let mode = if yes { leaf.look.mode | 0o200 } else { leaf.look.mode & !0o222 };
        if mode != leaf.look.mode {
            work.disk.set_mode(&path.join(&leaf.path), &leaf.look, mode)?;
        }
    }
    Ok(())
}

/// `viewed` is whether the files in it are read-only for that.
fn note(work: &Work, job: &Job, item: &Item, look: &Look, tree: String, entries: &[Entry], viewed: bool) -> Result<()> {
    let mut now = Synced::new(item, &job.name, look);
    (now.tree, now.manifest) = (Some(tree), serde_json::to_string(entries).ok());
    now.viewed = viewed;
    match &job.was {
        // It may have been moved there since, which is still to be done here.
        Some(was) if job.item.is_some() => (now.parent, now.served) = (was.parent.clone(), was.served.clone()),
        _ => now.parent = Some(job.folder.clone()),
    }
    work.records().note(now)
}

async fn send(work: &Work, job: &Job, look: &Look, tree: String, mut entries: Vec<Entry>) -> Result<()> {
    let key = job.key();
    let before = job.was.as_deref().map(known).unwrap_or_default();
    let objects: HashMap<_, _> = before.iter().filter_map(|e| Some((e.hash.clone()?, e.object.clone()?))).collect();
    let places: HashMap<_, _> = before.iter().map(|e| (e.path.as_str(), e)).collect();
    let looks: HashMap<_, _> = work.disk.tree(&job.path)?.into_iter().map(|leaf| (leaf.path, leaf.look)).collect();
    for entry in &mut entries {
        if let Some(old) = places.get(entry.path.as_str()).filter(|old| old.kind == entry.kind) {
            (entry.created, entry.attributes) = (old.created, old.attributes.clone());
            (entry.fork, entry.fork_hash) = (old.fork.clone(), old.fork_hash.clone());
        }
        if entry.kind != Kind::File {
            continue;
        }
        entry.object = entry.hash.as_ref().and_then(|hash| objects.get(hash).cloned());
        if entry.object.is_none() {
            let look = looks.get(&entry.path).ok_or(Error::Moved)?;
            let opened = transfer::open(work, &job.path.join(&entry.path), look)?;
            let (opened, (id, hash)) = transfer::send_contents(work, opened, None, |_| Ok(())).await?;
            opened.check()?;
            if entry.hash.as_ref() != Some(&hash) {
                return Err(Error::Moved);
            }
            entry.object = Some(id);
        }
    }
    // All of it has to be from one moment.
    if disk::fingerprint(&work.disk.tree(&job.path)?) != tree {
        return Err(Error::Moved);
    }
    let base = job.was.as_ref().map(|was| was.rev);
    let begun = work.records().upload_since(&key, base)?.filter(|begun| begun.hash.as_ref() == Some(&tree));
    let begun = begun.unwrap_or_else(|| Upload {
        upload: crypto::new_id(),
        size: look.size,
        modified: look.modified,
        changed: look.changed,
        inode: look.inode,
        hash: Some(tree.clone()),
        base,
    });
    work.records().note_upload(&key, &begun)?;
    let mut body = transfer::destination(job, begun.base);
    body["key"] = json!(begun.upload);
    body["entries"] = json!(entries);
    // The folder's own time says little. What is in it does.
    let newest = entries.iter().filter_map(|entry| entry.modified).max();
    body["modified"] = json!(newest.unwrap_or(look.modified.div_euclid(1_000_000)));
    let done = match work.server.commit_package(&body).await {
        Err(Error::Refused(r)) => {
            let mut records = work.records();
            records.end_upload(&key)?;
            if let Some(was) = job.was.as_ref().filter(|_| r.code == "not_found") {
                records.forget(&was.id)?;
            }
            return Err(Error::Refused(r));
        }
        done => done?,
    };
    // If they may change it only now, it is made writable next.
    let viewed = job.was.as_ref().is_some_and(|was| was.viewed);
    if let Some(copy) = &done.conflict_copy {
        let there = transfer::as_it_is_now(work, &done).await?;
        let list = manifest(work, &copy.id).await?;
        let mut now = Synced::new(copy, &copy.name, look);
        (now.tree, now.manifest) = (Some(tree), serde_json::to_string(&list.entries).ok());
        now.parent = Some(job.folder.clone());
        now.viewed = viewed;
        {
            let mut records = work.records();
            records.note(now)?;
            records.forget(&done.item.id)?;
            records.learn(there.into_iter().chain([copy.clone()]).collect(), &[], &[], None)?;
            records.end_upload(&key)?;
        }
        return work.disk.rename(&job.path, look, &job.path.with_file_name(&copy.name)).map(drop);
    }
    // The list has what these objects are called from now on. It may be a
    // later one, if this was asked about again.
    let list = manifest(work, &done.item.id).await?;
    let item = if is_same(&entries, &list.entries) { list.item.clone() } else { Item { content_rev: -1, ..list.item.clone() } };
    note(work, job, &item, look, tree, if item.content_rev < 0 { &entries } else { &list.entries }, viewed)?;
    let mut records = work.records();
    records.learn(vec![list.item], &[], &[], None)?;
    records.end_upload(&key)
}

async fn fetch(work: &Work, job: &Job, item: &Item, before: Option<(&Look, Synced, String)>) -> Result<()> {
    let list = manifest(work, &item.id).await?;
    if list.item.content_rev != item.content_rev {
        return Err(Error::Moved);
    }
    // What is here already needn't be fetched.
    let mut here: HashMap<String, (PathBuf, Look)> = HashMap::new();
    if let Some((_, was, _)) = &before {
        let hashes: HashMap<_, _> = known(was).into_iter().filter_map(|e| Some((e.path, e.hash?))).collect();
        for leaf in work.disk.tree(&job.path)? {
            if let Some(hash) = hashes.get(&leaf.path) {
                here.insert(hash.clone(), (job.path.join(&leaf.path), leaf.look));
            }
        }
    }
    let aside = format!("get-{}.{}", item.id, item.content_rev);
    let folder = work.disk.folder_aside(&aside)?;
    for entry in &list.entries {
        match entry.kind {
            Kind::Folder => folder.folder(&entry.path)?,
            Kind::Link => folder.link(&entry.path, entry.target.as_deref().unwrap_or_default())?,
            _ => {
                let object = entry.object.as_deref().ok_or_else(|| Error::Unfit("The server’s list of it makes no sense.".into()))?;
                let mut file = folder.file(&entry.path)?;
                let from = match entry.hash.as_ref().and_then(|hash| here.get(hash)) {
                    Some((path, look)) => {
                        let opened = work.disk.open_file(path)?;
                        if !opened.look.is_same(look) {
                            return Err(Error::Moved);
                        }
                        opened
                    }
                    None => {
                        let part = format!("part-{}-{object}", item.id);
                        let path = format!("/api/items/{}/parts/{object}", item.id);
                        transfer::download(work, &path, &part, None, entry.size, entry.hash.as_ref()).await?;
                        work.disk.open_aside(&part)?
                    }
                };
                io::copy(&mut &from.file, &mut file)?;
                from.check()?;
                complete(&mut file, entry.modified.unwrap_or(item.modified), entry.executable, item.is_editable(), None)?;
                work.disk.clear_aside(&format!("part-{}-{object}", item.id))?;
            }
        }
    }
    folder.flush()?;
    let tree = disk::fingerprint(&work.disk.tree_aside(&aside)?);
    let Some((look, was, old_tree)) = before else {
        let look = work.disk.put(&aside, &job.path)?;
        return note(work, job, item, &look, tree, &list.entries, !item.is_editable());
    };
    for leaf in work.disk.tree(&job.path)?.iter().filter(|leaf| leaf.look.what == What::File) {
        if !work.disk.is_idle(&job.path.join(&leaf.path))? {
            return Err(Error::Busy);
        }
    }
    if disk::fingerprint(&work.disk.tree(&job.path)?) != old_tree {
        return Err(Error::Moved);
    }
    let old = transfer::keep(work, look, &was, Some(job.folder.clone()), Some(old_tree))?;
    work.disk.rename_aside(&aside, &old)?;
    let look = work.disk.swap(&old, &job.path, look)?;
    note(work, job, item, &look, tree, &list.entries, !item.is_editable())
}
