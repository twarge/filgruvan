//! Takes the files off this computer when someone signs out, or the server
//! ends the session. What the server doesn't have stays.

use crate::{
    disk::What,
    error::{Error, Result},
    item::Kind,
    names,
    seen,
    sync::Engine,
    transfer,
};
use std::{
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

/// Returns where the files are that were never sent, if there are any.
pub async fn leave(engine: &mut Engine) -> Result<Option<PathBuf>> {
    let work = engine.work.clone();
    // If this is cut off, it goes on the next time.
    work.records().set("leaving", "1")?;
    work.records().hurry()?;
    work.disk.is_leaving.store(true, Ordering::Relaxed);
    engine.clear_old(true).await?;
    let (synced, items) = {
        let records = work.records();
        (records.synced.clone(), records.items.clone())
    };
    let seen = seen::look(&work.disk, &synced, &items)?;
    // What stays is theirs, and they have to be able to clear it away.
    for node in seen.nodes.iter().filter(|node| node.kind.is_folder() && node.shut.is_none()) {
        if node.id.as_ref().is_some_and(|id| synced[id].viewed)
            && let Err(e) = work.disk.allow_entries(&node.path, true)
            && e.is_general()
        {
            return Err(e);
        }
    }
    let mut left = false;
    for (index, node) in seen.nodes.iter().enumerate().skip(1).rev() {
        (engine.tell)(index);
        let was = node.id.as_ref().map(|id| &synced[id]);
        let gone = match was {
            _ if node.inside => continue,
            Some(_) if node.kind.is_folder() && node.shut.is_none() => work.disk.remove_folder(&node.path),
            // Looked at once more: a file with several names shows it when one
            // of them goes.
            Some(was) if node.shut.is_none() => match work.disk.look(&node.path)?.filter(|now| now.inode == node.look.inode) {
                Some(now) => match transfer::is_unchanged(&work, &node.path, &now, was).await {
                    Ok(true) => transfer::take_away(&work, &node.path, &now, was),
                    Ok(false) => Err(Error::Moved),
                    Err(e) => Err(e),
                },
                None => Err(Error::Moved),
            },
            _ => Err(Error::Moved),
        };
        match gone {
            Ok(()) => work.records().forget(node.id.as_ref().unwrap())?,
            Err(e) if e.is_general() => return Err(e),
            // An empty folder isn't worth keeping, but here something is in it.
            Err(_) => left |= !(node.kind == Kind::Folder && was.is_some()) || node.look.what != What::Folder,
        }
    }
    engine.clear_old(true).await?;
    let root = work.disk.root.clone();
    if work.disk.list_aside()?.iter().any(|(name, _)| name.to_string_lossy().starts_with("old-")) {
        // It isn't known what this is, so it isn't thrown away.
        left = true;
    } else {
        std::fs::remove_dir_all(root.join(names::OWN))?;
    }
    if std::fs::remove_dir(&root).is_ok() {
        return Ok(None);
    }
    if !left {
        return Ok(Some(root));
    }
    Ok(Some(set_apart(&root)))
}

/// Gives the folder a name that says what is in it, so that the next one can
/// have its place.
fn set_apart(root: &Path) -> PathBuf {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    let day = jiff::Zoned::now().date();
    for number in 1..100 {
        let number = if number > 1 { format!(" {number}") } else { String::new() };
        let new = root.with_file_name(format!("{name} - Not Sent {day}{number}"));
        if !new.exists() {
            // If it can't be moved, being the top of a disk, it stays.
            return if std::fs::rename(root, &new).is_ok() { new } else { root.to_owned() };
        }
    }
    root.to_owned()
}
