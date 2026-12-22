//! Spaces, folders and files: what people may do with them, and the record of
//! changes that clients synchronise from.
//!
//! Every person has a personal space, and shared spaces have members, by name
//! or by their Pocket ID group. Administrators manage spaces but can't look
//! inside one unless they are a member of it.
//!
//! Each change stamps the items it touches with the next number in one
//! sequence. "What changed since 41?" is then a simple question, whatever
//! happened in between.

use crate::{
    crypto::{hex, new_id, sha256},
    db::{self, meta, next_seq, now},
    error::{Error, Result},
};
use rusqlite::{Connection, OptionalExtension, Row, params, params_from_iter};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use unicode_normalization::UnicodeNormalization;

pub mod history;

#[derive(Debug, Clone, Serialize)]
pub struct User {
    pub id: String,
    pub name: String,
    pub email: String,
    pub groups: Vec<String>,
    pub is_admin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Viewer,
    Editor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Space,
    Folder,
    File,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: String,
    pub space: String,
    /// None for a space, which is at the top.
    pub parent: Option<String>,
    pub name: String,
    pub kind: Kind,
    pub size: u64,
    pub executable: bool,
    pub content_rev: i64,
    pub meta_rev: i64,
    pub created: i64,
    pub modified: i64,
    pub trashed: Option<i64>,
    pub role: Role,
    /// In a space other people can see.
    pub shared: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributes: Option<String>,
}

/// By a space's id: what someone may do there, and whether others see it.
type View = BTreeMap<String, (Role, bool)>;

/// The spaces a person can see, and what they may do in each.
pub struct Access {
    spaces: View,
    user: String,
    /// Stands for `spaces` in a cursor.
    stamp: String,
}

impl Access {
    pub fn of(db: &Connection, user: &User) -> Result<Self> {
        let mut spaces = BTreeMap::new();
        let mut own = db.prepare_cached("SELECT id FROM spaces WHERE owner = ?1")?;
        for id in own.query_map([&user.id], |r| r.get::<_, String>(0))? {
            spaces.insert(id?, (Role::Editor, false));
        }
        let mut memberships = db.prepare_cached(
            "SELECT space, role = 'editor' FROM members
             WHERE (kind = 'user' AND principal = ?1)
                OR (kind = 'group' AND principal IN (SELECT value FROM json_each(?2)))",
        )?;
        let groups = serde_json::to_string(&user.groups).unwrap();
        for row in memberships.query_map((&user.id, groups), |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
            let (id, editor) = row?;
            let role = if editor { Role::Editor } else { Role::Viewer };
            let entry = spaces.entry(id).or_insert((role, true));
            entry.0 = entry.0.max(role);
        }
        let mut text = meta(db, "epoch")?.unwrap_or_default();
        spaces.iter().for_each(|(id, (role, shared))| text += &format!("{id}{role:?}{shared}"));
        Ok(Self { spaces, user: user.id.clone(), stamp: hex(&sha256(text.as_bytes())[..6]) })
    }

    /// A JSON array of the spaces' ids, for `json_each`.
    fn ids(&self) -> String {
        serde_json::to_string(&self.spaces.keys().collect::<Vec<_>>()).unwrap()
    }

    fn item(&self, row: &Row) -> rusqlite::Result<Option<Item>> {
        let space: String = row.get("space")?;
        let Some(&(role, shared)) = self.spaces.get(&space) else { return Ok(None) };
        let parent: Option<String> = row.get("parent")?;
        let is_folder: bool = row.get("is_folder")?;
        Ok(Some(Item {
            id: row.get("id")?,
            space,
            kind: match (&parent, is_folder) {
                (None, _) => Kind::Space,
                (_, true) => Kind::Folder,
                _ => Kind::File,
            },
            parent,
            name: row.get("name")?,
            size: row.get("size")?,
            executable: row.get("executable")?,
            content_rev: row.get("content_rev")?,
            meta_rev: row.get("meta_rev")?,
            created: row.get("created_at")?,
            modified: row.get("modified_at")?,
            trashed: row.get("trashed_at")?,
            role,
            shared,
            attributes: row.get("attributes")?,
        }))
    }

    /// Something in the trash shows only to whoever put it there, or to the
    /// owner of the space it was in.
    fn shows_trashed(&self, item: &Item, trashed_by: Option<&str>) -> bool {
        item.trashed.is_none() || !item.shared || trashed_by == Some(&self.user)
    }

    fn cursor(&self, seq: i64) -> String {
        format!("{}-{seq}", self.stamp)
    }
}

const ITEM: &str = "SELECT n.*, coalesce((SELECT o.size FROM versions v JOIN objects o ON o.id = v.object
                    WHERE v.id = n.version), 0) AS size FROM nodes n ";

/// One item this person can see. Anything else doesn't exist, as far as the
/// answer tells.
pub fn item(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    db.prepare_cached(&format!("{ITEM} WHERE n.id = ?1"))?.query_row([id], |r| access.item(r))?.ok_or(Error::NotFound)
}

fn editable(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = item(db, access, id)?;
    if item.role < Role::Editor {
        return Err(Error::Forbidden("You can view this space, but not change it."));
    }
    Ok(item)
}

/// A folder that new things can go into.
fn destination(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let folder = editable(db, access, id)?;
    if folder.kind == Kind::File {
        return Err(Error::Invalid("That isn’t a folder.".into()));
    }
    if path(db, &folder.id)?.iter().any(|step| step.trashed) {
        return Err(Error::NotFound);
    }
    Ok(folder)
}

#[derive(Serialize)]
pub struct Step {
    pub id: String,
    pub name: String,
    pub trashed: bool,
}

/// From the space down to the item itself.
pub fn path(db: &Connection, id: &str) -> Result<Vec<Step>> {
    let mut query = db.prepare_cached(
        "WITH RECURSIVE up(id, parent, name, trashed, depth) AS (
             SELECT id, parent, name, trashed_at IS NOT NULL, 0 FROM nodes WHERE id = ?1
             UNION ALL SELECT n.id, n.parent, n.name, n.trashed_at IS NOT NULL, depth + 1
             FROM nodes n JOIN up ON n.id = up.parent)
         SELECT id, name, trashed FROM up ORDER BY depth DESC",
    )?;
    let steps = query.query_map([id], |r| Ok(Step { id: r.get(0)?, name: r.get(1)?, trashed: r.get(2)? }))?;
    Ok(steps.collect::<rusqlite::Result<_>>()?)
}

#[derive(Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    /// Pass as `after` for the next page.
    pub next: Option<String>,
}

pub fn spaces(db: &Connection, access: &Access) -> Result<Vec<Item>> {
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.parent IS NULL AND n.space IN (SELECT value FROM json_each(?1)) ORDER BY n.name_key"
    ))?;
    let items = query.query_map([access.ids()], |r| access.item(r))?;
    let mut items: Vec<Item> = items.filter_map(|i| i.transpose()).collect::<rusqlite::Result<_>>()?;
    items.sort_by_key(|i| i.shared); // The personal space first.
    Ok(items)
}

pub fn children(db: &Connection, access: &Access, id: &str, after: Option<&str>, limit: usize) -> Result<Page> {
    let folder = item(db, access, id)?;
    if folder.kind == Kind::File {
        return Err(Error::Invalid("That isn’t a folder.".into()));
    }
    // A name is unique among its siblings, so it can mark a place in the list
    // that stays right whatever is added or removed meanwhile.
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.parent = ?1 AND n.trashed_at IS NULL AND n.name_key > ?2 ORDER BY n.name_key LIMIT ?3"
    ))?;
    let rows = query.query_map((id, after.unwrap_or(""), limit as i64), |r| access.item(r))?;
    let items: Vec<Item> = rows.filter_map(|i| i.transpose()).collect::<rusqlite::Result<_>>()?;
    let next = (items.len() == limit).then(|| name_key(&items[limit - 1].name));
    Ok(Page { items, next })
}

pub fn trash(db: &Connection, access: &Access) -> Result<Vec<Item>> {
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.trashed_at IS NOT NULL AND n.space IN (SELECT value FROM json_each(?1))
         ORDER BY n.trashed_at DESC"
    ))?;
    let rows = query.query_map([access.ids()], |r| Ok((access.item(r)?, r.get::<_, Option<String>>("trashed_by")?)))?;
    let mut items = vec![];
    for row in rows {
        let (item, by) = row?;
        items.extend(item.filter(|i| access.shows_trashed(i, by.as_deref())));
    }
    Ok(items)
}

#[derive(Serialize)]
pub struct Found {
    #[serde(flatten)]
    pub item: Item,
    pub path: Vec<Step>,
}

pub fn search(db: &Connection, access: &Access, text: &str, limit: usize) -> Result<Vec<Found>> {
    let words: Vec<String> = text.split_whitespace().map(name_key).collect();
    if words.is_empty() {
        return Ok(vec![]);
    }
    let conditions = " AND instr(n.name_key, ?) > 0".repeat(words.len());
    let mut query = db.prepare(&format!(
        "{ITEM} WHERE n.parent IS NOT NULL AND n.space IN (SELECT value FROM json_each(?)) {conditions}
         ORDER BY n.modified_at DESC LIMIT ?"
    ))?;
    // More than asked for, as some may be in the trash.
    let values = [access.ids()].into_iter().chain(words).chain([(limit * 4).to_string()]);
    let rows = query.query_map(params_from_iter(values), |r| access.item(r))?;
    let mut found = vec![];
    for item in rows.filter_map(|i| i.transpose()) {
        let item = item?;
        let path = path(db, &item.id)?;
        if !path.iter().any(|step| step.trashed) {
            found.push(Found { item, path });
        }
        if found.len() == limit {
            break;
        }
    }
    Ok(found)
}

// MARK: - Changes

#[derive(Serialize)]
pub struct Changes {
    pub changed: Vec<Item>,
    pub deleted: Vec<String>,
    pub cursor: String,
    pub more: bool,
}

/// The present, as a cursor to ask for changes from.
pub fn cursor(db: &Connection, access: &Access) -> Result<String> {
    remember(db, access)?;
    let seq = db.query_row("SELECT value FROM meta WHERE key = 'seq'", (), |r| r.get(0))?;
    Ok(access.cursor(seq))
}

/// Notes what a cursor with this stamp could see, to tell later what differs.
fn remember(db: &Connection, access: &Access) -> Result<()> {
    let known = db.prepare_cached("SELECT 1 FROM views WHERE stamp = ?1")?.exists([&access.stamp])?;
    if !known {
        let spaces = serde_json::to_string(&access.spaces).unwrap();
        db.execute("INSERT INTO views VALUES (?1, ?2)", (&access.stamp, spaces))?;
    }
    Ok(())
}

/// What changed since a cursor, which is `stamp-seq`. While someone hears of
/// spaces they gained or lost it is `stamp-seq-new stamp-progress`.
pub fn changes(db: &Connection, access: &Access, since: &str, limit: usize) -> Result<Changes> {
    let mut parts = since.split('-');
    let stamp = parts.next().unwrap_or_default();
    let number = |text: Option<&str>| text.and_then(|t| t.parse::<i64>().ok());
    let since = number(parts.next()).ok_or(Error::CursorExpired)?;
    let oldest: i64 = meta(db, "tombstones_from")?.and_then(|s| s.parse().ok()).unwrap_or(0);
    if since < oldest {
        return Err(Error::CursorExpired);
    }
    if stamp != access.stamp {
        // Progress towards what was visible at some other time is worth nothing.
        let progress = if parts.next() == Some(&access.stamp) { number(parts.next()) } else { None };
        return changes_of_view(db, access, stamp, since, progress.unwrap_or(0), limit);
    }
    let ids = access.ids();
    let mut events: Vec<(i64, std::result::Result<Item, String>)> = vec![];
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.space IN (SELECT value FROM json_each(?1)) AND n.seq > ?2 ORDER BY n.seq LIMIT ?3"
    ))?;
    let rows = query.query_map((&ids, since, limit as i64 + 1), |r| {
        Ok((r.get::<_, i64>("seq")?, access.item(r)?, r.get::<_, Option<String>>("trashed_by")?))
    })?;
    for row in rows {
        let (seq, item, by) = row?;
        let Some(item) = item else { continue };
        let shows = access.shows_trashed(&item, by.as_deref());
        events.push((seq, if shows { Ok(item) } else { Err(item.id) }));
    }
    // Something moved between two visible spaces left one but isn't gone.
    let mut query = db.prepare_cached(
        "SELECT t.seq, t.node FROM tombstones t
         WHERE t.space IN (SELECT value FROM json_each(?1)) AND t.seq > ?2 AND NOT EXISTS (
             SELECT 1 FROM nodes n WHERE n.id = t.node AND n.space IN (SELECT value FROM json_each(?1)))
         ORDER BY t.seq LIMIT ?3",
    )?;
    let rows = query.query_map((&ids, since, limit as i64 + 1), |r| Ok((r.get(0)?, r.get(1)?)))?;
    for row in rows {
        let (seq, id) = row?;
        events.push((seq, Err(id)));
    }
    events.sort_by_key(|(seq, _)| *seq);
    let more = events.len() > limit;
    events.truncate(limit);
    let last = if more { events.last().unwrap().0 } else { 0 };
    let cursor = if more { access.cursor(last) } else { self::cursor(db, access)? };
    let (mut changed, mut deleted) = (vec![], vec![]);
    for (_, event) in events {
        match event {
            Ok(item) => changed.push(item),
            Err(id) => deleted.push(id),
        }
    }
    Ok(Changes { changed, deleted, cursor, more })
}

/// The difference between what the cursor's holder could see and what they can
/// see now. Macs can't be told to start over for this: they put it off for so
/// long that a new space would never seem to come.
fn changes_of_view(
    db: &Connection, access: &Access, stamp: &str, since: i64, progress: i64, limit: usize,
) -> Result<Changes> {
    let old: Option<String> =
        db.query_row("SELECT spaces FROM views WHERE stamp = ?1", [stamp], |r| r.get(0)).optional()?;
    let old: View = old.and_then(|text| serde_json::from_str(&text).ok()).ok_or(Error::CursorExpired)?;
    // Another role changes what may be done with every single item.
    let differs = |id: &&String| old.get(*id).is_some_and(|before| *before != access.spaces[*id]);
    let differing = serde_json::to_string(&access.spaces.keys().filter(differs).collect::<Vec<_>>()).unwrap();
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.space IN (SELECT value FROM json_each(?1)) AND n.seq > ?2 ORDER BY n.seq LIMIT ?3"
    ))?;
    let rows = query.query_map((differing, progress, limit as i64), |r| {
        Ok((r.get::<_, i64>("seq")?, access.item(r)?, r.get::<_, Option<String>>("trashed_by")?))
    })?;
    let (mut changed, mut seen, mut last) = (vec![], 0, progress);
    for row in rows {
        let (seq, item, by) = row?;
        (seen, last) = (seen + 1, seq);
        changed.extend(item.filter(|i| access.shows_trashed(i, by.as_deref())));
    }
    if seen == limit {
        let cursor = format!("{stamp}-{since}-{}-{last}", access.stamp);
        return Ok(Changes { changed, deleted: vec![], cursor, more: true });
    }
    // What is in a new space gets listed when someone opens it, and what was in
    // a lost one goes with it.
    for id in access.spaces.keys().filter(|id| !old.contains_key(*id)) {
        changed.push(item(db, access, id)?);
    }
    let mut deleted: Vec<String> = old.into_keys().filter(|id| !access.spaces.contains_key(id)).collect();
    // Except for what they had put in the trash, which is elsewhere on a Mac.
    let mut query = db.prepare_cached(
        "SELECT id FROM nodes WHERE trashed_by = ?1 AND trashed_at IS NOT NULL
         AND space IN (SELECT value FROM json_each(?2))",
    )?;
    let lost = serde_json::to_string(&deleted).unwrap();
    for id in query.query_map((&access.user, lost), |r| r.get(0))? {
        deleted.push(id?);
    }
    remember(db, access)?;
    Ok(Changes { changed, deleted, cursor: access.cursor(since), more: true })
}

// MARK: - Changing things

/// Two names are the same if a Mac's file system would say so.
pub fn name_key(name: &str) -> String {
    name.nfc().flat_map(char::to_lowercase).nfc().collect()
}

fn clean_name(name: &str) -> Result<String> {
    let name: String = name.nfc().collect();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(Error::Invalid("That name can’t be used.".into()));
    }
    if name.len() > 255 {
        return Err(Error::Invalid("That name is too long.".into()));
    }
    Ok(name)
}

fn sibling(db: &Connection, access: &Access, parent: &str, name: &str) -> Result<Option<Item>> {
    let mut query =
        db.prepare_cached(&format!("{ITEM} WHERE n.parent = ?1 AND n.name_key = ?2 AND n.trashed_at IS NULL"))?;
    Ok(query.query_row((parent, name_key(name)), |r| access.item(r)).optional()?.flatten())
}

/// `name`, or `name 2`, `name 3` and so on if it is taken.
fn free_name(db: &Connection, access: &Access, parent: &str, name: &str) -> Result<String> {
    if sibling(db, access, parent, name)?.is_none() {
        return Ok(name.to_owned());
    }
    let (stem, extension) = split_extension(name);
    for n in 2..10_000 {
        let candidate = format!("{stem} {n}{extension}");
        if sibling(db, access, parent, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    Err(Error::Invalid("Too many items here have that name.".into()))
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 => name.split_at(dot),
        _ => (name, ""),
    }
}

/// What a client knows about an item besides its name and contents.
#[derive(Debug, Default, Deserialize)]
pub struct Details {
    /// Milliseconds since 1970.
    pub created: Option<i64>,
    pub modified: Option<i64>,
    /// Finder tags and extended attributes, in a form only the Macs read.
    pub attributes: Option<String>,
}

impl Details {
    fn check(&self) -> Result<()> {
        match &self.attributes {
            Some(text) if text.len() > 256 << 10 => Err(Error::Invalid("There are too many extended attributes.".into())),
            _ => Ok(()),
        }
    }
}

fn insert(
    db: &Connection, parent: &Item, name: &str, is_folder: bool, executable: bool, details: &Details,
) -> Result<String> {
    details.check()?;
    let (id, now) = (new_id(), now());
    db.execute(
        "INSERT INTO nodes (id, space, parent, name, name_key, is_folder, executable, seq, created_at, modified_at,
             attributes)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            id, parent.space, parent.id, name, name_key(name), is_folder, executable, next_seq(db)?,
            details.created.unwrap_or(now), details.modified.unwrap_or(now), details.attributes
        ],
    )?;
    Ok(id)
}

pub fn create_folder(db: &Connection, access: &Access, parent: &str, name: &str, details: &Details) -> Result<Item> {
    let (parent, name) = (destination(db, access, parent)?, clean_name(name)?);
    if let Some(taken) = sibling(db, access, &parent.id, &name)? {
        return Err(Error::NameTaken(taken.into()));
    }
    let id = insert(db, &parent, &name, true, false, details)?;
    item(db, access, &id)
}

#[derive(Debug, Default, Deserialize)]
pub struct Patch {
    pub parent: Option<String>,
    pub name: Option<String>,
    pub trashed: Option<bool>,
    pub executable: Option<bool>,
    #[serde(flatten)]
    pub details: Details,
}

pub fn update(db: &Connection, access: &Access, id: &str, patch: &Patch) -> Result<Item> {
    let old = editable(db, access, id)?;
    if old.kind == Kind::Space {
        return Err(Error::Forbidden("Only an administrator can change a space itself."));
    }
    patch.details.check()?;
    if patch.trashed == Some(true) && old.trashed.is_none() {
        db.execute(
            "UPDATE nodes SET trashed_at = ?2, trashed_by = ?3, meta_rev = meta_rev + 1, seq = ?4 WHERE id = ?1",
            (id, now(), &access.user, next_seq(db)?),
        )?;
        return item(db, access, id);
    }
    let restoring = old.trashed.is_some() && (patch.trashed == Some(false) || patch.parent.is_some());
    let was_in = old.parent.as_deref().unwrap();
    let parent = match &patch.parent {
        Some(parent) => destination(db, access, parent)?,
        // Its folder may be gone too; then the space itself takes it back.
        None if restoring => destination(db, access, was_in).or_else(|_| destination(db, access, &old.space))?,
        None => item(db, access, was_in)?,
    };
    if path(db, &parent.id)?.iter().any(|step| step.id == id) {
        return Err(Error::Invalid("A folder can’t go inside itself.".into()));
    }
    let mut name = clean_name(patch.name.as_deref().unwrap_or(&old.name))?;
    if old.trashed.is_none() || restoring {
        match sibling(db, access, &parent.id, &name)? {
            Some(taken) if taken.id != id && restoring => name = free_name(db, access, &parent.id, &name)?,
            Some(taken) if taken.id != id => return Err(Error::NameTaken(taken.into())),
            _ => {}
        }
    }
    if parent.space != old.space {
        change_space(db, id, &old.space, &parent.space)?;
    }
    db.execute(
        "UPDATE nodes SET parent = ?2, name = ?3, name_key = ?4, executable = ?5, created_at = ?6, modified_at = ?7,
             trashed_at = iif(?8, NULL, trashed_at), trashed_by = iif(?8, NULL, trashed_by),
             meta_rev = meta_rev + 1, seq = ?9, attributes = coalesce(?10, attributes) WHERE id = ?1",
        params![
            id,
            parent.id,
            name,
            name_key(&name),
            patch.executable.unwrap_or(old.executable),
            patch.details.created.unwrap_or(old.created),
            patch.details.modified.unwrap_or(old.modified),
            restoring,
            next_seq(db)?,
            patch.details.attributes
        ],
    )?;
    item(db, access, id)
}

/// The item and everything below it.
const SUBTREE: &str = "WITH RECURSIVE down(id) AS (
    SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id) ";

fn subtree(db: &Connection, id: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(&format!("{SUBTREE} SELECT id FROM down"))?;
    Ok(query.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

fn change_space(db: &Connection, id: &str, from: &str, to: &str) -> Result<()> {
    check_quota(db, to, subtree_size(db, id)?)?;
    for node in subtree(db, id)? {
        // Each its own number, so that a page of changes can end anywhere.
        let seq = next_seq(db)?;
        db.execute("INSERT INTO tombstones VALUES (?1, ?2, ?3)", (seq, from, &node))?;
        db.execute("UPDATE nodes SET space = ?2, seq = ?3 WHERE id = ?1", (&node, to, seq))?;
    }
    Ok(())
}

fn subtree_size(db: &Connection, id: &str) -> Result<u64> {
    let query = format!(
        "{SUBTREE} SELECT coalesce(sum(o.size), 0) FROM down JOIN versions v ON v.node = down.id
         JOIN objects o ON o.id = v.object"
    );
    Ok(db.query_row(&query, [id], |r| r.get(0))?)
}

/// Deletes for good. The encrypted files stay on the NAS a few days more, so
/// that a restored backup of the database still finds them.
pub fn delete(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let old = editable(db, access, id)?;
    if old.kind == Kind::Space {
        return Err(Error::Forbidden("Only an administrator can delete a space."));
    }
    delete_tree(db, id, &old.space)?;
    Ok(old)
}

fn delete_tree(db: &Connection, id: &str, space: &str) -> Result<()> {
    // Children before their parents, as the foreign keys require.
    for node in subtree(db, id)?.iter().rev() {
        db.execute("DELETE FROM nodes WHERE id = ?1", [node])?;
        db.execute("INSERT INTO tombstones VALUES (?1, ?2, ?3)", (next_seq(db)?, space, node))?;
    }
    drop_unused_objects(db)
}

/// Notes which objects nothing refers to any more.
fn drop_unused_objects(db: &Connection) -> Result<()> {
    db.execute(
        "UPDATE objects SET dropped_at = ?1 WHERE dropped_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM versions WHERE object = objects.id)",
        [now()],
    )?;
    Ok(())
}

// MARK: - Contents

pub fn usage(db: &Connection, space: &str) -> Result<u64> {
    Ok(db.query_row(
        "SELECT coalesce(sum(o.size), 0) FROM nodes n JOIN versions v ON v.node = n.id JOIN objects o ON o.id = v.object
         WHERE n.space = ?1",
        [space],
        |r| r.get(0),
    )?)
}

fn check_quota(db: &Connection, space: &str, extra: u64) -> Result<()> {
    let quota: Option<u64> = db.query_row("SELECT quota FROM spaces WHERE id = ?1", [space], |r| r.get(0))?;
    match quota {
        Some(quota) if usage(db, space)? + extra > quota => Err(Error::OverQuota),
        _ => Ok(()),
    }
}

/// Where an upload's contents go.
#[derive(Debug, Default, Deserialize)]
pub struct Commit {
    /// Replace this file's contents…
    pub item: Option<String>,
    /// …if it still is at this revision. If not, both versions are kept.
    pub base: Option<i64>,
    /// Or make a new file here.
    pub parent: Option<String>,
    pub name: Option<String>,
    #[serde(default)]
    pub on_conflict: OnConflict,
    pub executable: Option<bool>,
    #[serde(flatten)]
    pub details: Details,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnConflict {
    #[default]
    Fail,
    Rename,
    Replace,
}

#[derive(Debug, Serialize)]
pub struct Committed {
    pub item: Item,
    /// The upload was based on an old version, and became this file instead.
    pub conflict_copy: Option<Item>,
}

/// What an upload became, if it was already committed: the client may not have
/// heard the answer, and asks again.
pub fn committed(db: &Connection, access: &Access, user: &User, object: &str) -> Result<Option<Committed>> {
    let query = "SELECT node FROM versions WHERE object = ?1 AND created_by = ?2 ORDER BY rowid LIMIT 1";
    let node: Option<String> = db.query_row(query, (object, &user.id), |r| r.get(0)).optional()?;
    node.map(|id| Ok(Committed { item: item(db, access, &id)?, conflict_copy: None })).transpose()
}

/// Checks a commit before its object is put in place, and names nothing yet.
pub fn check_commit(db: &Connection, access: &Access, commit: &Commit, size: u64) -> Result<()> {
    let target = match (&commit.item, &commit.parent, &commit.name) {
        (Some(id), ..) => editable(db, access, id)?,
        (None, Some(parent), Some(name)) => {
            let (parent, name) = (destination(db, access, parent)?, clean_name(name)?);
            if commit.on_conflict == OnConflict::Fail
                && let Some(taken) = sibling(db, access, &parent.id, &name)?
            {
                return Err(Error::NameTaken(taken.into()));
            }
            parent
        }
        _ => return Err(Error::Invalid("An upload needs an item, or a parent and a name.".into())),
    };
    if commit.item.is_some() && target.kind != Kind::File {
        return Err(Error::Invalid("Only a file has contents.".into()));
    }
    check_quota(db, &target.space, size)
}

/// Gives a stored object its place. `keep` is how many versions a file has.
pub fn commit(
    db: &Connection, access: &Access, user: &User, object: &str, size: u64, commit: &Commit, keep: usize,
) -> Result<Committed> {
    check_commit(db, access, commit, size)?;
    db.execute("INSERT INTO objects (id, size, created_at) VALUES (?1, ?2, ?3)", (object, size, now()))?;
    let new_file = |parent: &Item, name: &str| -> Result<Item> {
        let id = insert(db, parent, name, false, commit.executable.unwrap_or(false), &commit.details)?;
        add_version(db, &id, object, user)?;
        item(db, access, &id)
    };

    let existing = match (&commit.item, &commit.parent, &commit.name) {
        (Some(id), ..) => Some(editable(db, access, id)?),
        (_, Some(parent), Some(name)) if commit.on_conflict == OnConflict::Replace => {
            sibling(db, access, parent, name)?
        }
        _ => None,
    };
    let Some(existing) = existing else {
        let parent = destination(db, access, commit.parent.as_deref().unwrap())?;
        let name = free_name(db, access, &parent.id, &clean_name(commit.name.as_deref().unwrap())?)?;
        return Ok(Committed { item: new_file(&parent, &name)?, conflict_copy: None });
    };
    if existing.kind != Kind::File {
        return Err(Error::NameTaken(existing.into()));
    }
    if commit.base.is_some_and(|base| base != existing.content_rev) {
        // Someone saved in between. Neither version may be lost.
        let parent = destination(db, access, existing.parent.as_deref().unwrap())
            .or_else(|_| destination(db, access, &existing.space))?;
        let (stem, extension) = split_extension(&existing.name);
        let day = jiff::Zoned::now().date();
        let name = free_name(db, access, &parent.id, &format!("{stem} ({}’s conflicted copy {day}){extension}", user.name))?;
        return Ok(Committed { conflict_copy: Some(new_file(&parent, &name)?), item: existing });
    }
    add_version(db, &existing.id, object, user)?;
    db.execute(
        "UPDATE nodes SET content_rev = content_rev + 1, executable = ?2, modified_at = ?3, seq = ?4 WHERE id = ?1",
        (
            &existing.id, commit.executable.unwrap_or(existing.executable), commit.details.modified.unwrap_or(now()),
            next_seq(db)?,
        ),
    )?;
    prune_versions(db, &existing.id, keep)?;
    Ok(Committed { item: item(db, access, &existing.id)?, conflict_copy: None })
}

/// Gives a file new contents, which are then its current version.
fn add_version(db: &Connection, node: &str, object: &str, user: &User) -> Result<()> {
    let version = new_id();
    db.execute(
        "INSERT INTO versions (id, node, object, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5)",
        (&version, node, object, now(), &user.id),
    )?;
    db.execute("UPDATE nodes SET version = ?2 WHERE id = ?1", (node, &version))?;
    Ok(())
}

fn prune_versions(db: &Connection, node: &str, keep: usize) -> Result<()> {
    let removed = db.execute(
        "DELETE FROM versions WHERE node = ?1 AND id != (SELECT version FROM nodes WHERE id = ?1)
         AND id NOT IN (SELECT id FROM versions WHERE node = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)",
        (node, keep as i64),
    )?;
    if removed > 0 { drop_unused_objects(db) } else { Ok(()) }
}

#[derive(Serialize)]
pub struct Version {
    pub id: String,
    pub size: u64,
    pub created: i64,
    pub by: Option<String>,
    pub current: bool,
}

pub fn versions(db: &Connection, access: &Access, id: &str) -> Result<Vec<Version>> {
    item(db, access, id)?;
    let mut query = db.prepare_cached(
        "SELECT v.id, o.size, v.created_at, u.name, v.id = n.version FROM versions v
         JOIN objects o ON o.id = v.object JOIN nodes n ON n.id = v.node LEFT JOIN users u ON u.id = v.created_by
         WHERE v.node = ?1 ORDER BY v.created_at DESC, v.rowid DESC",
    )?;
    let rows = query.query_map([id], |r| {
        Ok(Version { id: r.get(0)?, size: r.get(1)?, created: r.get(2)?, by: r.get(3)?, current: r.get(4)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Makes an old version the current one, as a new version of its own.
pub fn restore_version(
    db: &Connection, access: &Access, user: &User, id: &str, version: &str, keep: usize,
) -> Result<Item> {
    editable(db, access, id)?;
    let object: String =
        db.query_row("SELECT object FROM versions WHERE id = ?1 AND node = ?2", (version, id), |r| r.get(0))?;
    add_version(db, id, &object, user)?;
    db.execute(
        "UPDATE nodes SET content_rev = content_rev + 1, modified_at = ?2, seq = ?3 WHERE id = ?1",
        (id, now(), next_seq(db)?),
    )?;
    prune_versions(db, id, keep)?;
    item(db, access, id)
}

/// The object to read for a file, and its item. `version` is for an old one.
pub fn contents(db: &Connection, access: &Access, id: &str, version: Option<&str>) -> Result<(Item, String, u64)> {
    let item = item(db, access, id)?;
    if item.kind != Kind::File {
        return Err(Error::Invalid("Only a file has contents.".into()));
    }
    let (object, size) = db.query_row(
        "SELECT o.id, o.size FROM nodes n JOIN versions v ON v.node = n.id AND v.id = coalesce(?2, n.version)
         JOIN objects o ON o.id = v.object WHERE n.id = ?1",
        (id, version),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    Ok((item, object, size))
}

// MARK: - Spaces

/// Makes a space. With an `owner`, it is that person's own.
pub fn create_space(db: &Connection, name: &str, owner: Option<&str>, quota: Option<u64>) -> Result<String> {
    let (id, name, now) = (new_id(), clean_name(name)?, now());
    db.execute("INSERT INTO spaces VALUES (?1, ?2, ?3, ?4)", (&id, owner, quota, now))?;
    db.execute(
        "INSERT INTO nodes (id, space, parent, name, name_key, is_folder, seq, created_at, modified_at)
         VALUES (?1, ?1, NULL, ?2, ?3, 1, ?4, ?5, ?5)",
        (&id, &name, name_key(&name), next_seq(db)?, now),
    )?;
    Ok(id)
}

pub fn rename_space(db: &Connection, id: &str, name: &str) -> Result<()> {
    let name = clean_name(name)?;
    let changed = db.execute(
        "UPDATE nodes SET name = ?2, name_key = ?3, meta_rev = meta_rev + 1, seq = ?4 WHERE id = ?1 AND parent IS NULL",
        (id, &name, name_key(&name), next_seq(db)?),
    )?;
    if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
}

pub fn delete_space(db: &Connection, id: &str) -> Result<()> {
    let owner: Option<String> = db.query_row("SELECT owner FROM spaces WHERE id = ?1", [id], |r| r.get(0))?;
    if owner.is_some() {
        return Err(Error::Forbidden("A personal space goes with its owner."));
    }
    delete_tree(db, id, id)?;
    db.execute("DELETE FROM spaces WHERE id = ?1", [id])?;
    Ok(())
}

// MARK: - Housekeeping

/// Deletes what has been in the trash since before `before`.
pub fn empty_old_trash(db: &Connection, before: i64) -> Result<usize> {
    let mut query = db.prepare("SELECT id, space FROM nodes WHERE trashed_at < ?1")?;
    let old: Vec<(String, String)> =
        query.query_map([before], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    for (id, space) in &old {
        // One may have been inside another, and gone with it.
        delete_tree(db, id, space)?;
    }
    Ok(old.len())
}

/// Objects nothing has referred to since before `before`.
pub fn dropped_objects(db: &Connection, before: i64) -> Result<Vec<String>> {
    let mut query = db.prepare("SELECT id FROM objects WHERE dropped_at < ?1 LIMIT 1000")?;
    Ok(query.query_map([before], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// Forgets deletions that every client has surely heard of. A cursor older
/// than this expires, and its client lists everything again.
pub fn forget_tombstones(db: &Connection, keep: i64) -> Result<()> {
    let from: i64 = db.query_row(
        "SELECT coalesce((SELECT seq FROM tombstones ORDER BY seq DESC LIMIT 1 OFFSET ?1), 0)",
        [keep],
        |r| r.get(0),
    )?;
    if from > 0 {
        db.execute("DELETE FROM tombstones WHERE seq <= ?1", [from])?;
        db::set_meta(db, "tombstones_from", &from.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    pub struct World {
        _dir: tempfile::TempDir,
        pub db: Db,
        pub ann: User,
        pub bob: User,
        /// Ann's own space, and one she shares with the group `team`.
        pub own: String,
        pub team: String,
    }

    impl World {
        pub fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let db = Db::open(&dir.path().join("db"), Some("store")).unwrap();
            let user = |name: &str, groups: &[&str]| User {
                id: name.to_lowercase(),
                name: name.into(),
                email: String::new(),
                groups: groups.iter().map(|g| g.to_string()).collect(),
                is_admin: false,
            };
            let (ann, bob) = (user("Ann", &["team"]), user("Bob", &["team"]));
            let (own, team) = db
                .run_blocking(|tx| {
                    for user in [&ann, &bob] {
                        tx.execute(
                            "INSERT INTO users VALUES (?1, ?1, ?2, '', '[]', 0, 0, 0)",
                            (&user.id, &user.name),
                        )?;
                    }
                    let own = create_space(tx, "Ann", Some("ann"), None)?;
                    create_space(tx, "Bob", Some("bob"), None)?;
                    let team = create_space(tx, "Team", None, Some(1000))?;
                    tx.execute("INSERT INTO members VALUES (?1, 'group', 'team', 'editor')", [&team])?;
                    Ok((own, team))
                })
                .unwrap();
            Self { _dir: dir, db, ann, bob, own, team }
        }

        fn as_user<T>(&self, user: &User, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.db.run_blocking(|tx| work(tx, &Access::of(tx, user)?))
        }

        pub fn ann<T>(&self, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.as_user(&self.ann, work)
        }

        pub fn bob<T>(&self, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.as_user(&self.bob, work)
        }

        pub fn put(&self, user: &User, size: u64, to: Commit) -> Result<Committed> {
            self.as_user(user, |db, a| commit(db, a, user, &new_id(), size, &to, 3))
        }

        pub fn file(&self, parent: &str, name: &str) -> Item {
            self.put(&self.ann, 10, at(parent, name)).unwrap().item
        }

        pub fn folder(&self, parent: &str, name: &str) -> Item {
            self.ann(|db, a| create_folder(db, a, parent, name, &Details::default())).unwrap()
        }

        pub fn names(&self, parent: &str) -> Vec<String> {
            let page = self.ann(|db, a| children(db, a, parent, None, 100)).unwrap();
            page.items.into_iter().map(|i| i.name).collect()
        }
    }

    pub fn at(parent: &str, name: &str) -> Commit {
        Commit { parent: Some(parent.into()), name: Some(name.into()), ..Commit::default() }
    }

    pub fn over(item: &Item, base: i64) -> Commit {
        Commit { item: Some(item.id.clone()), base: Some(base), ..Commit::default() }
    }

    pub fn trashed(yes: bool) -> Patch {
        Patch { trashed: Some(yes), ..Patch::default() }
    }

    pub fn into(parent: &str) -> Patch {
        Patch { parent: Some(parent.into()), ..Patch::default() }
    }

    #[test]
    fn nobody_sees_or_touches_another_persons_space() {
        let w = World::new();
        let file = w.file(&w.own, "diary.txt");
        assert!(matches!(w.bob(|db, a| item(db, a, &file.id)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| children(db, a, &w.own, None, 9)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| contents(db, a, &file.id, None)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| versions(db, a, &file.id)), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| update(db, a, &file.id, &trashed(true))), Err(Error::NotFound)));
        assert!(matches!(w.bob(|db, a| delete(db, a, &file.id)), Err(Error::NotFound)));
        assert!(matches!(w.put(&w.bob, 1, at(&w.own, "x")), Err(Error::NotFound)));
        assert!(matches!(w.put(&w.bob, 1, over(&file, 1)), Err(Error::NotFound)));
        assert!(w.bob(|db, a| search(db, a, "diary", 9)).unwrap().is_empty());
        assert_eq!(w.ann(|db, a| search(db, a, "DIA txt", 9)).unwrap().len(), 1);
        // Nor can a move carry something of his into it, or hers out to him.
        let shared = w.file(&w.team, "plan");
        assert!(matches!(w.bob(|db, a| update(db, a, &shared.id, &into(&w.own))), Err(Error::NotFound)));
    }

    #[test]
    fn viewers_only_view() {
        let w = World::new();
        let file = w.file(&w.team, "plan");
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE members SET role = 'viewer'", ())?)).unwrap();
        assert_eq!(w.bob(|db, a| item(db, a, &file.id)).unwrap().role, Role::Viewer);
        assert!(matches!(w.bob(|db, a| update(db, a, &file.id, &trashed(true))), Err(Error::Forbidden(_))));
        assert!(matches!(w.bob(|db, a| delete(db, a, &file.id)), Err(Error::Forbidden(_))));
        assert!(matches!(w.put(&w.bob, 1, over(&file, 1)), Err(Error::Forbidden(_))));
        assert!(matches!(w.put(&w.bob, 1, at(&w.team, "x")), Err(Error::Forbidden(_))));
    }

    #[test]
    fn names_clash_as_they_do_on_a_mac() {
        let w = World::new();
        w.file(&w.own, "Résumé.pdf");
        // Decomposed, and in capitals.
        let same = "RE\u{301}SUME\u{301}.PDF";
        assert!(matches!(w.put(&w.ann, 1, at(&w.own, same)), Err(Error::NameTaken(_))));
        let renamed = Commit { on_conflict: OnConflict::Rename, ..at(&w.own, "Résumé.pdf") };
        assert_eq!(w.put(&w.ann, 1, renamed).unwrap().item.name, "Résumé 2.pdf");
        for bad in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256)] {
            assert!(matches!(w.put(&w.ann, 1, at(&w.own, bad)), Err(Error::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_stale_save_keeps_both_versions() {
        let w = World::new();
        let file = w.file(&w.team, "notes.txt");
        let first = w.put(&w.ann, 20, over(&file, 1)).unwrap();
        assert_eq!((first.item.content_rev, first.item.size), (2, 20));
        let second = w.put(&w.bob, 30, over(&file, 1)).unwrap();
        assert_eq!((second.item.content_rev, second.item.size), (2, 20), "Ann's stays");
        let copy = second.conflict_copy.unwrap();
        assert!(copy.name.starts_with("notes (Bob’s conflicted copy ") && copy.name.ends_with(").txt"), "{}", copy.name);
        assert_eq!(copy.size, 30);
    }

    #[test]
    fn versions_are_kept_restored_and_pruned() {
        let w = World::new();
        let file = w.file(&w.own, "f");
        for size in 11..16 {
            w.put(&w.ann, size, over(&file, size as i64 - 10)).unwrap();
        }
        let sizes = |v: Vec<Version>| v.iter().map(|v| v.size).collect::<Vec<_>>();
        let list = w.ann(|db, a| versions(db, a, &file.id)).unwrap();
        let oldest = list.last().unwrap().id.clone();
        assert_eq!(sizes(list), [15, 14, 13]);
        assert_eq!(w.db.run_blocking(|tx| dropped_objects(tx, i64::MAX)).unwrap().len(), 3);
        let restored = w.ann(|db, a| restore_version(db, a, &w.ann, &file.id, &oldest, 3)).unwrap();
        assert_eq!((restored.size, restored.content_rev), (13, 7));
        assert_eq!(sizes(w.ann(|db, a| versions(db, a, &file.id)).unwrap()), [13, 15, 14]);
        assert_eq!(w.db.run_blocking(|tx| dropped_objects(tx, i64::MAX)).unwrap().len(), 3, "13 is still in use");
    }

    #[test]
    fn the_trash_gives_things_back() {
        let w = World::new();
        let folder = w.folder(&w.own, "a");
        let file = w.file(&folder.id, "f");
        w.ann(|db, a| update(db, a, &file.id, &trashed(true))).unwrap();
        w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        assert!(w.names(&w.own).is_empty());
        assert_eq!(w.ann(trash).unwrap().len(), 2);
        assert!(matches!(w.put(&w.ann, 1, at(&folder.id, "x")), Err(Error::NotFound)), "not into the trash");
        // Its folder is in the trash, so it comes back to the top.
        w.file(&w.own, "F");
        let back = w.ann(|db, a| update(db, a, &file.id, &trashed(false))).unwrap();
        assert_eq!((back.parent.as_deref(), back.name.as_str()), (Some(&*w.own), "f 2"));
        w.db.run_blocking(|tx| empty_old_trash(tx, i64::MAX)).unwrap();
        assert!(matches!(w.ann(|db, a| item(db, a, &folder.id)), Err(Error::NotFound)));
        assert_eq!(w.names(&w.own), ["F", "f 2"]);
    }

    #[test]
    fn trash_in_a_shared_space_is_private_to_who_trashed_it() {
        let w = World::new();
        let file = w.file(&w.team, "f");
        let since = w.bob(cursor).unwrap();
        w.ann(|db, a| update(db, a, &file.id, &trashed(true))).unwrap();
        assert_eq!(w.ann(trash).unwrap().len(), 1);
        assert!(w.bob(trash).unwrap().is_empty());
        assert_eq!(w.bob(|db, a| changes(db, a, &since, 9)).unwrap().deleted, [file.id.clone()]);
        w.ann(|db, a| update(db, a, &file.id, &trashed(false))).unwrap();
        assert_eq!(w.bob(|db, a| changes(db, a, &since, 9)).unwrap().changed.len(), 1);
    }

    #[test]
    fn a_folder_cannot_go_inside_itself() {
        let w = World::new();
        let a = w.folder(&w.own, "a");
        let b = w.folder(&a.id, "b");
        assert!(matches!(w.ann(|db, x| update(db, x, &a.id, &into(&b.id))), Err(Error::Invalid(_))));
        assert!(matches!(w.ann(|db, x| update(db, x, &a.id, &into(&a.id))), Err(Error::Invalid(_))));
        assert!(matches!(w.ann(|db, x| update(db, x, &w.own, &into(&w.team))), Err(Error::Forbidden(_))));
    }

    #[test]
    fn quotas_hold_for_uploads_and_moves() {
        let w = World::new();
        assert!(matches!(w.put(&w.ann, 1001, at(&w.team, "big")), Err(Error::OverQuota)));
        let folder = w.folder(&w.own, "d");
        w.put(&w.ann, 1001, at(&folder.id, "big")).unwrap();
        assert!(matches!(w.ann(|db, a| update(db, a, &folder.id, &into(&w.team))), Err(Error::OverQuota)));
        assert_eq!(w.names(&w.own), ["d"], "the failed move undid itself");
    }

    /// Follows the feed in pages of `limit`, as a client does.
    fn follow(w: &World, user: &User, mut since: String, limit: usize) -> (Vec<String>, Vec<String>) {
        let (mut changed, mut deleted) = (vec![], vec![]);
        loop {
            let page = w.as_user(user, |db, a| changes(db, a, &since, limit)).unwrap();
            changed.extend(page.changed.into_iter().map(|i| i.id));
            deleted.extend(page.deleted);
            since = page.cursor;
            if !page.more {
                return (changed, deleted);
            }
        }
    }

    #[test]
    fn no_change_is_lost_between_pages() {
        let w = World::new();
        let folder = w.folder(&w.team, "many");
        let mut ids: Vec<String> = (0..25).map(|i| w.file(&folder.id, &format!("{i}")).id).collect();
        ids.push(folder.id.clone());
        ids.sort();
        for limit in [1, 2, 7, 26, 100] {
            // Into her own space: Bob loses it all, Ann loses nothing.
            let (for_ann, for_bob) = (w.ann(cursor).unwrap(), w.bob(cursor).unwrap());
            w.ann(|db, a| update(db, a, &folder.id, &into(&w.own))).unwrap();
            let (changed, mut deleted) = follow(&w, &w.bob, for_bob.clone(), limit);
            deleted.sort();
            assert_eq!((changed.len(), &deleted), (0, &ids), "limit {limit}");
            let (mut changed, deleted) = follow(&w, &w.ann, for_ann, limit);
            changed.sort();
            assert_eq!((&changed, deleted.len()), (&ids, 0), "limit {limit}");
            // And back: they are his again.
            w.ann(|db, a| update(db, a, &folder.id, &into(&w.team))).unwrap();
            let (mut changed, deleted) = follow(&w, &w.bob, for_bob, limit);
            changed.sort();
            assert_eq!((&changed, deleted.len()), (&ids, 0), "limit {limit}");
        }
        let since = w.bob(cursor).unwrap();
        w.ann(|db, a| delete(db, a, &folder.id)).unwrap();
        let (_, mut deleted) = follow(&w, &w.bob, since, 4);
        deleted.sort();
        assert_eq!(deleted, ids);
    }

    #[test]
    fn a_cursor_expires_when_it_can_no_longer_be_answered() {
        let w = World::new();
        let since = w.ann(cursor).unwrap();
        for i in 0..5 {
            let file = w.file(&w.own, &format!("{i}"));
            w.ann(|db, a| delete(db, a, &file.id)).unwrap();
        }
        w.db.run_blocking(|tx| forget_tombstones(tx, 2)).unwrap();
        assert!(matches!(w.ann(|db, a| changes(db, a, &since, 9)), Err(Error::CursorExpired)), "forgotten deletions");
        let since = w.ann(cursor).unwrap();
        assert!(w.ann(|db, a| changes(db, a, &since, 9)).is_ok());
        assert!(matches!(w.ann(|db, a| changes(db, a, "nonsense", 9)), Err(Error::CursorExpired)));
    }

    #[test]
    fn gaining_and_losing_spaces_are_changes() {
        let w = World::new();
        let set = |sql: &str| _ = w.db.run_blocking(|tx| Ok(tx.execute(sql, ())?)).unwrap();
        let files: Vec<String> = (0..7).map(|i| w.file(&w.team, &format!("{i}")).id).collect();
        for limit in [1, 3, 8, 100] {
            let start = w.bob(cursor).unwrap();
            // Lost, along with something else happening.
            set("DELETE FROM members");
            let bobs: String = w.bob(|_, a| Ok(a.spaces.keys().next().unwrap().clone())).unwrap();
            let other = w.as_user(&w.bob, |db, a| create_folder(db, a, &bobs, &format!("{limit}"), &Details::default())).unwrap();
            assert_eq!(follow(&w, &w.bob, start, limit), (vec![other.id], vec![w.team.clone()]));
            // Gained: only the space itself, as nobody has looked inside.
            let without = w.bob(cursor).unwrap();
            set(&format!("INSERT INTO members VALUES ('{}', 'group', 'team', 'viewer')", w.team));
            assert_eq!(follow(&w, &w.bob, without, limit), (vec![w.team.clone()], vec![]));
            // Another role: everything in it.
            let viewer = w.bob(cursor).unwrap();
            set("UPDATE members SET role = 'editor'");
            let (mut changed, deleted) = follow(&w, &w.bob, viewer.clone(), limit);
            let mut all: Vec<_> = files.iter().chain([&w.team]).cloned().collect();
            (changed.sort(), all.sort());
            assert_eq!((changed, deleted), (all, vec![]));
            // There and back between two questions is no change.
            set("UPDATE members SET role = 'viewer'");
            assert_eq!(follow(&w, &w.bob, viewer, limit), (vec![], vec![]));
            set("UPDATE members SET role = 'editor'");
        }
        // What Bob threw away there leaves his trash too.
        let binned = w.file(&w.team, "binned").id;
        w.bob(|db, a| update(db, a, &binned, &trashed(true))).unwrap();
        let before = w.bob(cursor).unwrap();
        set("DELETE FROM members");
        assert_eq!(follow(&w, &w.bob, before, 9), (vec![], vec![w.team.clone(), binned.clone()]));
        set(&format!("INSERT INTO members VALUES ('{}', 'group', 'team', 'viewer')", w.team));
        // Lost again halfway through hearing about it.
        set("UPDATE members SET role = 'viewer'");
        let viewer = w.bob(cursor).unwrap();
        set("UPDATE members SET role = 'editor'");
        let half = w.bob(|db, a| changes(db, a, &viewer, 3)).unwrap();
        assert!(half.more && half.changed.len() == 3);
        set("DELETE FROM members");
        assert_eq!(follow(&w, &w.bob, half.cursor, 3), (vec![], vec![w.team.clone(), binned]));
    }

    #[test]
    fn listing_in_pages_misses_nothing() {
        let w = World::new();
        let mut names: Vec<String> = (0..23).map(|i| format!("File {i:02}")).collect();
        names.iter().rev().for_each(|name| drop(w.file(&w.own, name)));
        let (mut seen, mut after) = (vec![], None::<String>);
        loop {
            let page = w.ann(|db, a| children(db, a, &w.own, after.as_deref(), 5)).unwrap();
            seen.extend(page.items.into_iter().map(|i| i.name));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        names.sort();
        assert_eq!(seen, names);
    }
}
