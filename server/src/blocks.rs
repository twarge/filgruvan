//! What a file is made of, block by block, so that a device with an older copy
//! can find what it has of it and fetch only the rest.
//!
//! Little of a file stays where it was: a changed slide moves all that comes
//! after it in the presentation. So the device looks for each block at every
//! place in its copy, as rsync does. The quick sum can be moved along byte by
//! byte and says where to look closer. The hash decides.
//!
//! A list tells something about the contents, so it is encrypted like them, and
//! given only to those who may read them. It is made when it is first asked for,
//! and stays with its contents.

use crate::{
    app::App,
    crypto::{new_id, sha256},
    db::now,
    error::Result,
    model,
    store::chunks,
};
use rusqlite::{Connection, OptionalExtension};
use std::time::Duration;

pub const BLOCK: usize = 64 << 10;
/// Smaller files are quicker fetched than compared.
pub const SMALLEST: u64 = 1 << 20;
/// A quick sum, the lowest byte first, and a SHA-256.
pub const ENTRY: usize = 4 + 32;
/// Before a connection seems dead. The list is made to its end all the same.
const PATIENCE: Duration = Duration::from_secs(20);

/// The bytes as the digits of a number, of which 64 bits are kept. The upper
/// half of them is the better one.
fn quick(block: &[u8]) -> u32 {
    const FACTOR: u64 = 0x9e37_79b9_7f4a_7c15;
    (block.iter().fold(0u64, |sum, &byte| sum.wrapping_mul(FACTOR).wrapping_add(byte.into())) >> 32) as u32
}

fn entries(chunk: &[u8]) -> Vec<u8> {
    chunk.chunks(BLOCK).flat_map(|block| quick(block).to_le_bytes().into_iter().chain(sha256(block))).collect()
}

fn known(db: &Connection, contents: &str) -> Result<Option<(String, u64)>> {
    let query = "SELECT o.id, o.size FROM blocks b JOIN objects o ON o.id = b.object WHERE b.contents = ?1";
    Ok(db.prepare_cached(query)?.query_row([contents], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
}

/// The object with the list of these contents, and its size. None if it isn't
/// ready yet: whoever asks again soon gets it.
pub async fn list(app: &App, contents: &str) -> Result<Option<(String, u64)>> {
    let id = contents.to_owned();
    if let Some(known) = app.db.run(move |tx| known(tx, &id)).await? {
        return Ok(Some(known));
    }
    let making = tokio::spawn(make(app.clone(), contents.to_owned()));
    match tokio::time::timeout(PATIENCE, making).await {
        Ok(Ok(made)) => made.map(Some),
        Ok(Err(e)) => Err(crate::error::Error::Internal(format!("a list of blocks: {e}"))),
        Err(_) => Ok(None),
    }
}

/// Reads the contents once, however many devices ask at the same time.
async fn make(app: App, contents: String) -> Result<(String, u64)> {
    let lock = app.upload_lock(&contents);
    let _alone = lock.write().await;
    let id = contents.clone();
    if let Some(known) = app.db.run(move |tx| known(tx, &id)).await? {
        return Ok(known);
    }
    let name = contents.clone();
    let object = std::sync::Arc::new(app.io(move |store| store.open(&name)).await?);
    let mut list = Vec::with_capacity(object.size.div_ceil(BLOCK as u64) as usize * ENTRY);
    for index in 0..chunks(object.size) {
        let object = object.clone();
        list.extend(app.io(move |_| Ok(entries(&object.read_chunk(index)?))).await?);
    }
    let (new, size) = (new_id(), list.len() as u64);
    let hashes: Vec<_> = list.chunks(crate::store::CHUNK as usize).map(sha256).collect();
    let hash = model::content_hash(hashes.iter().map(|hash| &hash[..]));
    // Known to the database first, as one to be purged, so that nothing stays
    // behind unnoticed.
    let row = (new.clone(), size, now(), hash);
    app.db.run(move |tx| Ok(tx.execute("INSERT INTO objects (id, size, created_at, dropped_at, hash) VALUES (?1, ?2, ?3, ?3, ?4)", row)?)).await?;
    let object = new.clone();
    app.io(move |store| store.write_whole(&object, &list)).await?;
    let (id, object) = (contents.clone(), new.clone());
    app.db
        .run(move |tx| {
            // The contents can be gone by now.
            let query = "INSERT INTO blocks SELECT id, ?2 FROM objects WHERE id = ?1";
            if tx.execute(query, (&id, &object))? > 0 {
                tx.execute("UPDATE objects SET dropped_at = NULL WHERE id = ?1", [&object])?;
            }
            Ok(())
        })
        .await?;
    app.forget_upload_lock(&contents);
    Ok((new, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Mac app has the same in `BlocksTests`.
    #[test]
    fn the_quick_sum_is_what_devices_expect() {
        assert_eq!(quick(b""), 0);
        let block: Vec<u8> = (0..BLOCK).map(|i| (i * 7 % 253) as u8).collect();
        assert_eq!(entries(&block)[..4], quick(&block).to_le_bytes());
        assert_eq!(entries(&vec![1; 3 * BLOCK + 1]).len(), 4 * ENTRY);
        assert_eq!((quick(b"filer"), quick(&block)), (2_885_681_353, 3_374_390_629));
    }
}
