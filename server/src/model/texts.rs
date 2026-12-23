//! What documents say, and who may search in it. See `words` for how.
//!
//! The index knows nothing of access: it only says which files have a word.
//! The same query leaves those in the zones that someone sees. Results come
//! newest first. A score would count the files of others that have a word, too.

use super::{Access, Found, not_in_trash};
use crate::{
    error::Result,
    words::{Wanted, without_text},
};
use rusqlite::Connection;

/// A document whose text is yet to be taken out.
pub struct Waiting {
    /// Its contents in the store.
    pub contents: String,
    pub size: u64,
    /// The end of its name, such as `pdf`.
    pub ending: String,
}

/// The documents that changed after `since`, the newest first, and how far
/// that goes.
pub fn waiting(db: &Connection, since: i64) -> Result<(Vec<Waiting>, i64)> {
    let reached = db.query_row("SELECT value FROM meta WHERE key = 'seq'", (), |r| r.get(0))?;
    let mut query = db.prepare_cached(&format!(
        "SELECT v.object, v.size, n.name_key FROM nodes n JOIN versions v ON v.id = n.version
         WHERE n.zone IN (SELECT id FROM spaces UNION SELECT folder FROM grants) AND n.seq > ?1 AND n.trashed_at IS NULL AND {}
         GROUP BY v.object ORDER BY max(n.modified_at) DESC",
        without_text()
    ))?;
    let rows = query.query_map([since], |r| {
        let name: String = r.get(2)?;
        Ok(Waiting { contents: r.get(0)?, size: r.get(1)?, ending: name.rsplit('.').next().unwrap_or("").to_owned() })
    })?;
    Ok((rows.collect::<rusqlite::Result<_>>()?, reached))
}

/// Keeps a text with the contents that say it, unless those are gone by now.
/// What isn't kept is purged later.
pub fn add_text(db: &Connection, contents: &str, text: &str) -> Result<()> {
    let query = "INSERT INTO texts (contents, object) SELECT id, ?2 FROM objects WHERE id = ?1 ON CONFLICT DO NOTHING";
    if db.execute(query, (contents, text))? > 0 {
        db.execute("UPDATE objects SET dropped_at = NULL WHERE id = ?1", [text])?;
    }
    Ok(())
}

/// Files that say all this, the last changed first, on the connection of
/// `Words`.
pub fn search(db: &Connection, access: &Access, wanted: &Wanted, limit: usize) -> Result<Vec<Found>> {
    let mut query = db.prepare_cached(
        "SELECT n.id, n.parent FROM words.texts_index t JOIN words.files f ON f.id = t.rowid
             JOIN nodes n ON n.id = f.node JOIN versions v ON v.id = n.version AND v.object = f.contents
         WHERE t.texts_index MATCH ?1 AND n.trashed_at IS NULL AND n.zone IN (SELECT value FROM json_each(?2))
         ORDER BY n.modified_at DESC LIMIT ?3",
    )?;
    let (ids, words) = (access.ids(), wanted.query());
    not_in_trash(db, access, limit, |most| query.query_map((&words, &ids, most), |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
}

/// Where the text of a file is: taken out by `reader`, or the file itself.
pub fn text(db: &Connection, id: &str) -> Result<String> {
    let query = "SELECT coalesce(t.object, v.object) FROM nodes n JOIN versions v ON v.id = n.version LEFT JOIN texts t ON t.contents = v.object WHERE n.id = ?1";
    Ok(db.prepare_cached(query)?.query_row([id], |r| r.get(0))?)
}
