//! What documents say, and who may search in it. See `words` for how.
//!
//! The index knows nothing of access: it only says which files have a word.
//! The same query leaves those in the zones that someone sees. Results come
//! newest first. A score would count the files of others that have a word, too.

use super::{Access, Found, Item, Kind, NewObject, Role, editable, item, not_in_trash, take};
use crate::{
    error::Result,
    words::{Wanted, without_text},
};
use rusqlite::Connection;

/// Whether someone may add the text of a file as it is now. The first one
/// stays, so that nobody can put another in its place.
pub fn wants_text(db: &Connection, access: &Access, id: &str, revision: i64) -> Result<bool> {
    let item = editable(db, access, id)?;
    let query = "SELECT 1 FROM texts t JOIN versions v ON v.object = t.contents JOIN nodes n ON n.version = v.id WHERE n.id = ?1";
    Ok(item.kind == Kind::File && item.content_rev == revision && !db.prepare_cached(query)?.exists([id])?)
}

/// Keeps a text with the contents that say it, as `add_picture` does. An empty
/// one is kept too, so that no Mac looks for it again.
pub fn add_text(db: &Connection, access: &Access, id: &str, revision: i64, text: &NewObject) -> Result<()> {
    if wants_text(db, access, id, revision)? {
        take(db, text)?;
        let query = "INSERT INTO texts (contents, object) SELECT v.object, ?2 FROM nodes n JOIN versions v ON v.id = n.version WHERE n.id = ?1";
        db.execute(query, (id, &text.id))?;
    }
    Ok(())
}

/// Some documents without a text that this person may add one to. Any will do,
/// so that several Macs don't all begin with the same.
pub fn missing_texts(db: &Connection, access: &Access, limit: usize) -> Result<Vec<Item>> {
    let zones = access.zones.iter().filter(|(_, seen)| seen.role == Role::Editor).map(|(id, _)| id);
    let zones = serde_json::to_string(&zones.collect::<Vec<_>>()).unwrap();
    let mut query = db.prepare_cached(&format!(
        "SELECT n.id FROM nodes n JOIN versions v ON v.id = n.version WHERE n.zone IN (SELECT value FROM json_each(?1))
         AND n.trashed_at IS NULL AND {} ORDER BY random() LIMIT ?2",
        without_text()
    ))?;
    let ids: Vec<String> = query.query_map((zones, limit), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    ids.iter().map(|id| item(db, access, id)).collect()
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

/// Where the text of a file is: taken out by a Mac, or the file itself.
pub fn text(db: &Connection, id: &str) -> Result<String> {
    let query = "SELECT coalesce(t.object, v.object) FROM nodes n JOIN versions v ON v.id = n.version LEFT JOIN texts t ON t.contents = v.object WHERE n.id = ?1";
    Ok(db.prepare_cached(query)?.query_row([id], |r| r.get(0))?)
}
