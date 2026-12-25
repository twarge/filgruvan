//! Who sees what, access checks and the change log used for sync.
//!
//! Each user has a personal space, and there are shared ones. A folder in any
//! of them can be shared too. Grants say with whom: people, or groups. Admins
//! manage all that, but need a grant to read what is there.
//!
//! A zone is all that has the same grants: a space or a shared folder, without
//! the shared folders further down. Every item knows its zone, and `Access`
//! knows the zones someone can see. See docs/sharing.md.
//!
//! All items touched by a change get the same sequence number. A single
//! sequence across spaces lets a client ask “What changed since 41?” with
//! one cursor.

use crate::{
    audit::{self, By, Entry, Event, Origin},
    crypto::{hex, new_id, sha256},
    db::{self, meta, next_seq, now},
    error::{Error, Result},
};
use caseless::Caseless;
use rusqlite::{Connection, OptionalExtension, Row, ToSql, params, params_from_iter};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};
use unicode_normalization::UnicodeNormalization;

pub mod agents;
pub mod history;
pub mod keeping;
pub mod labels;
pub mod links;
pub mod package;
pub mod sharing;
pub mod texts;
pub mod timeline;

use timeline::{Source, note};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Space,
    Folder,
    File,
    /// A symbolic link. It is kept as text and never followed here.
    Link,
    /// A folder that is one document to a Mac. It changes as a whole.
    Package,
}

impl Kind {
    /// Whether other items can be in it.
    pub fn is_folder(self) -> bool {
        matches!(self, Self::Space | Self::Folder)
    }

    fn in_db(self) -> &'static str {
        match self {
            Self::Space | Self::Folder => "folder",
            Self::File => "file",
            Self::Link => "link",
            Self::Package => "package",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub id: String,
    /// The one at the top that it is in: a space, or a shared folder.
    pub space: String,
    /// None for what is at the top.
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
    /// Whether this person also sees what it was before, and what was deleted
    /// from it. Only said if not.
    #[serde(skip_serializing_if = "is_yes")]
    pub past: bool,
    /// Other people can see it.
    pub shared: bool,
    /// A folder that is itself shared. At the top, its kind is `Space`.
    pub is_share: bool,
    /// Whose shared folder it is, if not this person's: someone, or a space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// A folder that this person may share with others.
    pub can_share: bool,
    /// They may make public links to it, if the server lets anyone.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub can_link: bool,
    /// It has a public link, as those are told who could make one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
    /// Such as CUI, see `labels`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// It has one, which this person may take away or change.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub can_unlabel: bool,
    /// A shared folder that this person can't move or delete, as they can't
    /// change the folder it is in.
    pub fixed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attributes: Option<String>,
    /// Tells its contents from others, once worked out: see `content_hash`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// The hash of a file's resource fork, if it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fork: Option<String>,
    /// Whether there is a small picture of what is in it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub picture: bool,
    /// Where a link points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// In the trash, but not in this person's Trash in Finder. That shouldn't
    /// empty what others threw away, nor show what was to be gone at once.
    /// The web shows it, see `all_trash`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// What this person chose for it, see `keeping`. Unset if it goes with its
    /// folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<bool>,
    /// The folder it is in, even if this person can't see that.
    #[serde(skip)]
    within: Option<String>,
    /// The nearest shared folder at or above it, else its space. Two items with
    /// the same one are seen by the same people.
    zone: String,
    /// The space it lives in, and counts for.
    #[serde(skip)]
    home: String,
}

impl Item {
    fn place(&self) -> Place {
        Place { folder: self.id.clone(), zone: self.zone.clone(), space: self.home.clone() }
    }
}

/// A folder to put things in.
struct Place {
    folder: String,
    zone: String,
    space: String,
}

/// The hash of some contents, from those of its `CHUNK`-long parts. Parts
/// arrive in any order, so nothing has to be read twice for it.
pub fn content_hash<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    hex(&sha256(&parts.into_iter().collect::<Vec<_>>().concat()))
}

/// What someone may do in a zone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Seen {
    role: Role,
    /// Only in a saved cursor. Some pages of this zone may already have
    /// been delivered with another role. Always finish refreshing it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    partial: bool,
    /// Others see it too.
    shared: bool,
    /// They may change things here, but only through a share: not theirs to pass on.
    #[serde(default)]
    received: bool,
    /// They also see what was there before: earlier versions, and what is in
    /// the trash. Left out if so, as it always was in older cursors.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    past: bool,
    #[serde(default)]
    root: Root,
}

fn yes() -> bool {
    true
}

fn is_yes(yes: &bool) -> bool {
    *yes
}

/// The setting `viewers_see_past`, as the database has it while the server runs.
const PAST: &str = "viewers_see_past";

/// Notes what the server is set to. Macs hear of a change as of one of a role.
pub fn let_viewers_see_past(db: &Connection, yes: bool) -> Result<()> {
    Ok(crate::db::set_meta(db, PAST, if yes { "yes" } else { "no" })?)
}

/// How the folder at the top of a zone shows. All of it is unset for a space.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Root {
    /// They can't see the folder it is in.
    top: bool,
    /// See `Item::fixed`.
    fixed: bool,
    /// If something else at the top has its name.
    name: Option<String>,
    /// See `Item::owner`.
    #[serde(default)]
    owner: Option<String>,
}

type View = BTreeMap<String, Seen>;

/// The zones a person can see, and what they may do in each. Nothing else
/// decides that.
pub struct Access {
    zones: View,
    /// Of each zone, the one at the top that it is in.
    tops: BTreeMap<String, String>,
    user: User,
    /// What they want downloaded on their Macs, and what not. This is no part
    /// of what they can see, so `stamp` says nothing about it.
    keeps: BTreeMap<String, bool>,
    /// Restoring the same backup twice can produce the same SQLite sequence
    /// on two independent branches. Clients must not compare those as equal.
    /// After which number each branch began, and its name.
    restores: Vec<(i64, String)>,
    /// Stands for `zones` in a cursor.
    stamp: String,
    /// Who asks and from where, for the audit log.
    by: By,
    /// The last item that is there but was kept from them, for the same.
    kept_from: RefCell<Option<String>>,
}

/// A zone as the database has it.
struct Zone {
    id: String,
    name: String,
    space: String,
    /// The zone of the folder it is in. None for a space.
    above: Option<String>,
}

fn restores(db: &Connection) -> Result<Vec<(i64, String)>> {
    let mut query = db.prepare_cached("SELECT seq, epoch FROM restores ORDER BY seq")?;
    Ok(query.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
}

impl Access {
    pub fn of(db: &Connection, user: &User) -> Result<Self> {
        let mut query = db.prepare_cached(
            "SELECT n.id, n.name, n.space, up.zone FROM nodes n LEFT JOIN nodes up ON up.id = n.parent
             WHERE n.id IN (SELECT id FROM spaces UNION SELECT folder FROM grants)",
        )?;
        let zones = query.query_map((), |r| {
            Ok((r.get(0)?, Zone { id: r.get(0)?, name: r.get(1)?, space: r.get(2)?, above: r.get(3)? }))
        })?;
        let zones: BTreeMap<String, Zone> = zones.collect::<rusqlite::Result<_>>()?;
        let own: Option<String> = db
            .prepare_cached("SELECT id FROM spaces WHERE owner = ?1")?
            .query_row([&user.id], |r| r.get(0))
            .optional()?;
        let mut granted: BTreeMap<String, Role> = BTreeMap::new();
        let mut grants = db.prepare_cached(
            "SELECT folder, max(role = 'editor') FROM grants
             WHERE (kind = 'user' AND principal = ?1)
                OR (kind = 'group' AND principal IN (SELECT value FROM json_each(?2)))
                OR (kind = 'local' AND principal IN (SELECT team FROM team_members WHERE user = ?1))
             GROUP BY folder",
        )?;
        let groups = serde_json::to_string(&user.groups).unwrap();
        for row in grants.query_map((&user.id, groups), |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (folder, editor) = row?;
            granted.insert(folder, if editor { Role::Editor } else { Role::Viewer });
        }
        if let Some(own) = &own {
            granted.insert(own.clone(), Role::Editor);
        }
        let past = meta(db, PAST)?.is_some_and(|text| text == "yes");
        let mut access = Self {
            zones: View::new(),
            tops: BTreeMap::new(),
            user: user.clone(),
            keeps: keeping::choices(db, user)?,
            restores: restores(db)?,
            stamp: String::new(),
            by: By::user(&user.id, &user.name, Origin::default()),
            kept_from: RefCell::default(),
        };
        let mut done = BTreeSet::new();
        for id in zones.keys() {
            // From the space down, as access to a folder is access to all in it.
            let (mut line, mut up) = (vec![], Some(id));
            while let Some(zone) = up.filter(|id| !done.contains(*id)).and_then(|id| zones.get(id)) {
                line.push(zone);
                up = zone.above.as_ref();
            }
            for zone in line.into_iter().rev() {
                done.insert(zone.id.clone());
                access.look_at(db, zone, granted.get(&zone.id).copied(), own.as_ref(), past)?;
            }
        }
        access.name_apart(db, &zones)?;
        access.stamp = view_stamp(db, &access.zones)?;
        Ok(access)
    }

    /// The same, for a request from there.
    pub fn from(mut self, from: Origin) -> Self {
        self.by.from = from;
        self
    }

    pub fn by(&self) -> &By {
        &self.by
    }

    pub fn kept_from(&self) -> Option<String> {
        self.kept_from.borrow().clone()
    }

    /// Adds a zone if it can be seen. The one above it has had its turn.
    fn look_at(
        &mut self, db: &Connection, zone: &Zone, granted: Option<Role>, own: Option<&String>, past: bool,
    ) -> Result<()> {
        let above = zone.above.as_ref().and_then(|above| self.zones.get(above)).map(|seen| seen.role);
        let Some(role) = granted.max(above) else { return Ok(()) };
        let is_space = zone.above.is_none();
        let top = !is_space && above.is_none();
        // What is above it is out of sight, so they can't tell that it is in the trash.
        if top && line_of(db, &zone.id)?.iter().any(|step| step.trashed) {
            return Ok(());
        }
        let through_space = if is_space { Some(role) } else { self.zones.get(&zone.space).map(|seen| seen.role) };
        let owner = if is_space || own == Some(&zone.space) { None } else { Some(sharing::home(db, &zone.space)?.name) };
        let seen = Seen {
            role,
            partial: false,
            shared: own != Some(&zone.id),
            received: role > through_space.unwrap_or(Role::Viewer),
            past: past || role == Role::Editor,
            root: Root { top, fixed: !is_space && above != Some(Role::Editor), name: None, owner },
        };
        self.zones.insert(zone.id.clone(), seen);
        let within = zone.above.as_ref().and_then(|above| self.tops.get(above)).filter(|_| !top);
        self.tops.insert(zone.id.clone(), within.unwrap_or(&zone.id).clone());
        Ok(())
    }

    /// Gives a shared folder at the top another name if that one is taken there.
    fn name_apart(&mut self, db: &Connection, zones: &BTreeMap<String, Zone>) -> Result<()> {
        let at_top = |id: &&String| self.tops[*id] == **id;
        let (shares, spaces): (Vec<&String>, Vec<&String>) =
            self.zones.keys().filter(at_top).partition(|id| self.zones[*id].root.top);
        let mut taken: BTreeSet<String> = spaces.iter().map(|id| name_key(&zones[*id].name)).collect();
        // The one that was shared first keeps its name.
        let mut since = db.prepare_cached("SELECT min(created_at) FROM grants WHERE folder = ?1")?;
        let since = shares.into_iter().map(|id| Ok((since.query_row([id], |r| r.get::<_, i64>(0))?, id.clone())));
        let mut shares: Vec<(i64, String)> = since.collect::<Result<_>>()?;
        shares.sort();
        for (_, id) in shares {
            let zone = &zones[&id];
            if taken.insert(name_key(&zone.name)) {
                continue;
            }
            let from = sharing::home(db, &zone.space)?.name.replace('/', "-");
            let mut names = (1..).map(|n| match n {
                1 => at_end(&zone.name, &format!(" ({from})")),
                n => at_end(&zone.name, &format!(" ({from} {n})")),
            });
            let name = names.find(|name| taken.insert(name_key(name))).unwrap();
            self.zones.get_mut(&id).unwrap().root.name = Some(name);
        }
        Ok(())
    }

    /// A JSON array of the zones' ids, for `json_each`.
    fn ids(&self) -> String {
        serde_json::to_string(&self.zones.keys().collect::<Vec<_>>()).unwrap()
    }

    fn sees(&self, zone: &str) -> bool {
        self.zones.contains_key(zone)
    }

    /// Whether they decide with whom the folders there are shared.
    fn may_share(&self, zone: &str) -> bool {
        self.zones.get(zone).is_some_and(|seen| seen.role == Role::Editor && !seen.received)
    }

    /// Keep the existing integer wire format, including exact representation
    /// in JavaScript. The feed and version history keep their ordered sequence.
    ///
    /// What is as old as the backup keeps its number. Otherwise each Mac would
    /// fetch all it has again, and find a conflict in every edit made offline.
    fn revision(&self, seq: i64) -> i64 {
        let Some((_, epoch)) = self.restores.iter().rev().find(|(from, _)| seq > *from) else { return seq };
        let digest = sha256(format!("{epoch}:{seq}").as_bytes());
        let value = i64::from_be_bytes(digest[..8].try_into().unwrap());
        (1 << 52) | (value & ((1 << 52) - 1))
    }

    fn item(&self, row: &Row) -> rusqlite::Result<Option<Item>> {
        let (id, zone): (String, String) = (row.get("id")?, row.get("zone")?);
        let Some(seen) = self.zones.get(&zone) else { return Ok(None) };
        let within: Option<String> = row.get("parent")?;
        let is_share = id == zone && within.is_some();
        let root = if is_share { seen.root.clone() } else { Root::default() };
        let trashed: Option<i64> = row.get("trashed_at")?;
        let by: Option<String> = row.get("trashed_by")?;
        let quietly: bool = row.get("trashed_quietly")?;
        let label: Option<String> = row.get("label")?;
        // Nothing with a label is shown by a public link.
        let public = label.is_none() && trashed.is_none() && self.may_share(&zone);
        let parent = within.clone().filter(|_| !root.top);
        let kind = match (&parent, row.get_ref("kind")?.as_str()?) {
            (None, _) => Kind::Space,
            (_, "folder") => Kind::Folder,
            (_, "link") => Kind::Link,
            (_, "package") => Kind::Package,
            _ => Kind::File,
        };
        Ok(Some(Item {
            space: self.tops[&zone].clone(),
            can_share: kind == Kind::Folder && trashed.is_none() && self.may_share(&zone),
            can_link: matches!(kind, Kind::Folder | Kind::File | Kind::Package) && public,
            linked: public && row.get("linked")?,
            can_unlabel: label.is_some() && self.may_share(&zone),
            label,
            kind,
            parent,
            name: root.name.map_or_else(|| row.get("name"), Ok)?,
            size: row.get("size")?,
            executable: row.get("executable")?,
            content_rev: self.revision(row.get("content_rev")?),
            meta_rev: self.revision(row.get("meta_rev")?),
            created: row.get("created_at")?,
            modified: row.get("modified_at")?,
            trashed,
            hidden: trashed.is_some() && (quietly || !seen.past || seen.shared && by.as_ref() != Some(&self.user.id)),
            role: seen.role,
            past: seen.past,
            shared: seen.shared,
            is_share,
            owner: root.owner,
            fixed: root.fixed,
            attributes: row.get("attributes")?,
            hash: row.get("hash")?,
            fork: row.get("fork_hash")?,
            picture: row.get("picture")?,
            target: row.get("target")?,
            keep: self.keeps.get(&id).copied().filter(|_| trashed.is_none()),
            within,
            home: row.get("space")?,
            zone,
            id,
        }))
    }

    fn cursor(&self, seq: i64) -> String {
        format!("{}-{seq}", self.stamp)
    }
}

const ITEM: &str = "SELECT n.*, coalesce(v.size, 0) AS size, o.hash AS hash, f.hash AS fork_hash,
                    EXISTS (SELECT 1 FROM pictures p WHERE p.contents = v.object) AS picture,
                    EXISTS (SELECT 1 FROM links l WHERE l.node = n.id) AS linked FROM nodes n
                    LEFT JOIN versions v ON v.id = n.version LEFT JOIN objects o ON o.id = v.object
                    LEFT JOIN objects f ON f.id = v.fork ";

fn shown(access: &Access, row: &Row) -> rusqlite::Result<Option<Item>> {
    Ok(access.item(row)?.filter(|item| !item.hidden))
}

/// One item this person can see. Anything else doesn't exist, as far as the
/// answer tells.
pub fn item(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = known(db, access, id)?;
    if !item.past && is_gone(db, id)? {
        access.kept_from.replace(Some(item.id));
        return Err(Error::NotFound);
    }
    Ok(item)
}

/// The same, also if it is in a trash that they may not look into.
fn known(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    db.prepare_cached(&format!("{ITEM} WHERE n.id = ?1"))?.query_row([id], |r| access.item(r))?.ok_or_else(|| {
        access.kept_from.replace(Some(id.to_owned()));
        Error::NotFound
    })
}

/// One of which they may also see what it was before.
fn with_past(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = item(db, access, id)?;
    if !item.past {
        access.kept_from.replace(Some(item.id));
        return Err(Error::Forbidden("You can view what is here now, but not earlier versions."));
    }
    Ok(item)
}

fn editable(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let item = item(db, access, id)?;
    if item.role < Role::Editor {
        access.kept_from.replace(Some(item.id));
        return Err(Error::Forbidden("You can view this, but not change it."));
    }
    Ok(item)
}

/// A folder that new things can go into.
fn destination(db: &Connection, access: &Access, id: &str) -> Result<Item> {
    let folder = editable(db, access, id)?;
    if !folder.kind.is_folder() {
        return Err(Error::Invalid("That isn’t a folder.".into()));
    }
    if is_gone(db, &folder.id)? {
        return Err(Error::NotFound);
    }
    Ok(folder)
}

#[derive(Serialize)]
pub struct Step {
    pub id: String,
    pub name: String,
    pub trashed: bool,
    /// See `Item::keep`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep: Option<bool>,
    #[serde(skip)]
    zone: String,
}

/// From the space down to the item itself, whoever may see that.
fn line_of(db: &Connection, id: &str) -> Result<Vec<Step>> {
    let mut query = db.prepare_cached(
        "WITH RECURSIVE up(id, parent, name, trashed, zone, depth) AS (
             SELECT id, parent, name, trashed_at IS NOT NULL, zone, 0 FROM nodes WHERE id = ?1
             UNION ALL SELECT n.id, n.parent, n.name, n.trashed_at IS NOT NULL, n.zone, depth + 1
             FROM nodes n JOIN up ON n.id = up.parent)
         SELECT id, name, trashed, zone FROM up ORDER BY depth DESC",
    )?;
    let steps = query.query_map([id], |r| {
        Ok(Step { id: r.get(0)?, name: r.get(1)?, trashed: r.get(2)?, keep: None, zone: r.get(3)? })
    })?;
    Ok(steps.collect::<rusqlite::Result<_>>()?)
}

/// From what this person has at the top down to the item itself.
pub fn path(db: &Connection, access: &Access, id: &str) -> Result<Vec<Step>> {
    let steps = line_of(db, id)?.into_iter().skip_while(|step| !access.sees(&step.zone));
    let named = steps.map(|step| {
        let name = access.zones.get(&step.id).and_then(|seen| seen.root.name.clone());
        Step { name: name.unwrap_or(step.name), keep: access.keeps.get(&step.id).copied(), ..step }
    });
    Ok(named.collect())
}

/// In the trash, by itself or with a folder.
fn is_gone(db: &Connection, id: &str) -> Result<bool> {
    Ok(line_of(db, id)?.iter().any(|step| step.trashed))
}

#[derive(Serialize)]
pub struct Page {
    pub items: Vec<Item>,
    /// Pass as `after` for the next page.
    pub next: Option<String>,
}

/// All that someone has at the top: spaces, and folders shared with them.
pub fn spaces(db: &Connection, access: &Access) -> Result<Vec<Item>> {
    let tops = access.tops.iter().filter(|(id, top)| id == top);
    let mut items = tops.map(|(id, _)| item(db, access, id)).collect::<Result<Vec<_>>>()?;
    // The personal space first, and folders after spaces.
    items.sort_by_cached_key(|i| (i.shared, i.is_share, name_key(&i.name)));
    Ok(items)
}

pub fn children(db: &Connection, access: &Access, id: &str, after: Option<&str>, limit: usize) -> Result<Page> {
    let folder = item(db, access, id)?;
    if !folder.kind.is_folder() {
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

/// The one of this name, if there is one.
pub fn child(db: &Connection, access: &Access, id: &str, name: &str) -> Result<Page> {
    item(db, access, id)?;
    Ok(Page { items: sibling(db, access, id, name)?.into_iter().collect(), next: None })
}

/// What one person has been deleting.
#[derive(Debug, Serialize)]
pub struct Deletions {
    /// Files, also those in folders.
    pub files: usize,
    pub now: i64,
}

fn deleted_since(db: &Connection, access: &Access, since: i64) -> Result<Vec<Item>> {
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.trashed_at > ?2 AND n.trashed_by = ?3 AND n.zone IN (SELECT value FROM json_each(?1))
         ORDER BY n.trashed_at DESC"
    ))?;
    let rows = query.query_map((access.ids(), since, &access.user.id), |r| access.item(r))?;
    // What they may only view by now is no longer theirs to put back.
    let rows = rows.filter_map(|i| i.transpose()).filter(|i| i.as_ref().map_or(true, |i| i.past));
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn deletions(db: &Connection, access: &Access, since: i64) -> Result<Deletions> {
    let mut count = db.prepare_cached(&format!(
        "{SUBTREE} SELECT count(*) FROM down JOIN nodes n ON n.id = down.id WHERE n.kind != 'folder'"
    ))?;
    let mut files = 0;
    for item in deleted_since(db, access, since)? {
        files += count.query_row([&item.id], |r| r.get::<_, usize>(0))?;
    }
    Ok(Deletions { files, now: now() })
}

/// Takes it all back, but for what went after `until`. Where to, `update` decides.
pub fn undo_deletions(db: &Connection, access: &Access, since: i64, until: Option<i64>) -> Result<usize> {
    let mut gone = deleted_since(db, access, since)?;
    gone.retain(|item| until.is_none_or(|until| item.trashed.is_none_or(|at| at <= until)));
    let back = Patch { trashed: Some(false), ..Patch::default() };
    let mut done = 0;
    for item in gone {
        match update(db, access, &item.id, &back) {
            Ok(_) => done += 1,
            Err(Error::Forbidden(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}

#[derive(Debug, Serialize)]
pub struct Trashed {
    #[serde(flatten)]
    pub item: Item,
    pub by: Option<String>,
    /// Whether it's this person's to throw away for good.
    pub mine: bool,
}

/// All that was deleted where someone can see it, by anyone and in any way.
pub fn all_trash(db: &Connection, access: &Access) -> Result<Vec<Trashed>> {
    let mut query = db.prepare_cached(&format!(
        "SELECT i.*, u.name AS by_name FROM ({ITEM} WHERE n.trashed_at IS NOT NULL
             AND n.zone IN (SELECT value FROM json_each(?1))) i LEFT JOIN users u ON u.id = i.trashed_by
         ORDER BY i.trashed_at DESC"
    ))?;
    let rows = query.query_map([access.ids()], |r| {
        let Some(item) = access.item(r)?.filter(|item| item.past) else { return Ok(None) };
        let mine = !item.shared || r.get::<_, Option<String>>("trashed_by")?.as_ref() == Some(&access.user.id);
        Ok(Some(Trashed { mine: mine && item.role == Role::Editor, by: r.get("by_name")?, item }))
    })?;
    Ok(rows.filter_map(|i| i.transpose()).collect::<rusqlite::Result<_>>()?)
}

/// What the Trash in Finder holds.
pub fn trash(db: &Connection, access: &Access) -> Result<Vec<Item>> {
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.trashed_at IS NOT NULL AND n.zone IN (SELECT value FROM json_each(?1))
         ORDER BY n.trashed_at DESC"
    ))?;
    let rows = query.query_map([access.ids()], |r| shown(access, r))?;
    Ok(rows.filter_map(|i| i.transpose()).collect::<rusqlite::Result<_>>()?)
}

#[derive(Serialize)]
pub struct Found {
    #[serde(flatten)]
    pub item: Item,
    pub path: Vec<Step>,
}

/// What has all these words in its name, the last changed first. People see
/// this while they type, and nothing else gets at the database meanwhile. So
/// it reads one index, and only the zones that are theirs.
pub fn search(db: &Connection, access: &Access, text: &str, limit: usize) -> Result<Vec<Found>> {
    let words: Vec<String> = text.split_whitespace().map(name_key).collect();
    if words.is_empty() {
        return Ok(vec![]);
    }
    let conditions = " AND instr(name_key, ?) > 0".repeat(words.len());
    let mut query = db.prepare_cached(&format!(
        "SELECT id, parent FROM nodes INDEXED BY nodes_by_name WHERE parent IS NOT NULL AND trashed_at IS NULL
         AND zone IN (SELECT value FROM json_each(?)) {conditions} ORDER BY modified_at DESC LIMIT ?"
    ))?;
    let ids = access.ids();
    not_in_trash(db, access, limit, |most| {
        let values = [&ids].into_iter().chain(&words).map(|v| v as &dyn ToSql).chain([&most as &dyn ToSql]);
        let rows = query.query_map(params_from_iter(values), |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    })
}

/// The first of what `ask` finds, which is an item and its folder, without
/// what is in the trash with a folder.
fn not_in_trash(
    db: &Connection, access: &Access, limit: usize, mut ask: impl FnMut(usize) -> rusqlite::Result<Vec<(String, String)>>,
) -> Result<Vec<Found>> {
    // Whether a folder is in the trash, by itself or with another.
    let mut gone: HashMap<String, bool> = HashMap::new();
    let (mut found, mut most) = (vec![], limit * 2);
    loop {
        let rows = ask(most)?;
        for (id, parent) in &rows {
            if found.len() == limit {
                break;
            }
            if !gone.contains_key(parent) {
                gone.insert(parent.clone(), path(db, access, parent)?.iter().any(|step| step.trashed));
            }
            if !gone[parent] {
                found.push(Found { item: item(db, access, id)?, path: path(db, access, id)? });
            }
        }
        if found.len() == limit || rows.len() < most {
            return Ok(found);
        }
        // Too much of it is in the trash.
        found.clear();
        most *= 8;
    }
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
    remember(db, &access.stamp, &access.zones)?;
    let seq = db.query_row("SELECT value FROM meta WHERE key = 'seq'", (), |r| r.get(0))?;
    Ok(access.cursor(seq))
}

fn view_stamp(db: &Connection, zones: &View) -> Result<String> {
    let text = meta(db, "epoch")?.unwrap_or_default() + &serde_json::to_string(zones).unwrap();
    Ok(hex(&sha256(text.as_bytes())[..6]))
}

/// Notes what a cursor with this stamp could see, to tell later what differs.
fn remember(db: &Connection, stamp: &str, zones: &View) -> Result<()> {
    let known = db.prepare_cached("SELECT 1 FROM views WHERE stamp = ?1")?.exists([stamp])?;
    if !known {
        let zones = serde_json::to_string(zones).unwrap();
        db.execute("INSERT INTO views VALUES (?1, ?2)", (stamp, zones))?;
    }
    Ok(())
}

/// What changed since a cursor, which is `stamp-seq`. While someone hears of
/// zones they gained or lost it is `stamp-seq-new stamp-progress`.
///
/// Macs keep a deleted folder until they have heard of the deletion of each
/// thing in it, so all of those are named as well, and before the folder:
/// macOS 27 can stay stuck on one that comes first.
pub fn changes(db: &Connection, access: &Access, since: &str, limit: usize) -> Result<Changes> {
    let mut parts = since.split('-');
    let stamp = parts.next().unwrap_or_default();
    let number = |text: Option<&str>| text.and_then(|t| t.parse::<i64>().ok());
    let since = number(parts.next()).ok_or(Error::CursorExpired)?;
    let oldest: i64 = meta(db, "tombstones_from")?.and_then(|s| s.parse().ok()).unwrap_or(0);
    if since < oldest {
        return Err(Error::CursorExpired);
    }
    let target = parts.next();
    if stamp != access.stamp || target.is_some() {
        let interrupted = target.is_some_and(|t| t != access.stamp);
        let progress = if interrupted { 0 } else { number(parts.next()).unwrap_or(0) };
        return changes_of_view(db, access, stamp, since, progress, interrupted, limit);
    }
    let ids = access.ids();
    enum Event {
        Changed(Box<Item>),
        /// In the trash, and still with all that is in it.
        Hidden(String),
        Gone(String),
        // An invisible choice still consumed a row from the bounded query.
        // Count it for pagination so we never skip an unread choice.
        Skipped,
    }
    let mut events: Vec<(i64, Event)> = vec![];
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.zone IN (SELECT value FROM json_each(?1)) AND n.seq > ?2 ORDER BY n.seq LIMIT ?3"
    ))?;
    let rows = query.query_map((&ids, since, limit as i64 + 1), |r| {
        Ok((r.get::<_, i64>("seq")?, shown(access, r)?, r.get::<_, String>("id")?))
    })?;
    for row in rows {
        let (seq, item, id) = row?;
        events.push((seq, item.map_or(Event::Hidden(id), |item| Event::Changed(Box::new(item)))));
    }
    // Something moved between two visible zones left one but isn't gone.
    let mut query = db.prepare_cached(
        "SELECT t.seq, t.node FROM tombstones t
         WHERE t.zone IN (SELECT value FROM json_each(?1)) AND t.seq > ?2 AND NOT EXISTS (
             SELECT 1 FROM nodes n WHERE n.id = t.node AND n.zone IN (SELECT value FROM json_each(?1)))
         ORDER BY t.seq LIMIT ?3",
    )?;
    let rows = query.query_map((&ids, since, limit as i64 + 1), |r| Ok((r.get(0)?, r.get(1)?)))?;
    for row in rows {
        let (seq, id) = row?;
        events.push((seq, Event::Gone(id)));
    }
    // Only this person hears of their own choices.
    for (seq, id) in keeping::changed(db, access, since, limit + 1)? {
        match item(db, access, &id) {
            Ok(item) if !item.hidden => events.push((seq, Event::Changed(Box::new(item)))),
            Ok(_) | Err(Error::NotFound) => events.push((seq, Event::Skipped)),
            Err(e) => return Err(e),
        }
    }
    events.sort_by_key(|(seq, _)| *seq);
    let more = events.len() > limit;
    events.truncate(limit);
    let last = if more { events.last().unwrap().0 } else { 0 };
    let cursor = if more { access.cursor(last) } else { self::cursor(db, access)? };
    let (mut changed, mut deleted): (Vec<Item>, _) = (vec![], vec![]);
    for (_, event) in events {
        match event {
            Event::Changed(item) if in_gone_folder(db, access, &item)? => deleted.push(item.id),
            Event::Changed(item) => changed.push(*item),
            Event::Hidden(id) => deleted.extend(gone_with(db, &id)?),
            Event::Gone(id) => deleted.push(id),
            Event::Skipped => {}
        }
    }
    once(&mut deleted);
    let mut seen = HashSet::new();
    changed.retain(|item| seen.insert(item.id.clone()));
    Ok(Changes { changed, deleted, cursor, more })
}

/// Leaves only the first of each.
fn once(ids: &mut Vec<String>) {
    let mut seen = HashSet::new();
    ids.retain(|id| seen.insert(id.clone()));
}

/// What someone can no longer see now that this is in the trash, itself last. What was
/// there before it has been told of, or is still to be seen in their own trash.
fn gone_with(db: &Connection, id: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(
        "WITH RECURSIVE down(id) AS (
             SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id WHERE n.trashed_at IS NULL)
         SELECT id FROM down",
    )?;
    let mut ids: Vec<String> = query.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    ids.reverse();
    Ok(ids)
}

/// Whether this is in a folder in the trash that this person's Mac doesn't show.
pub fn in_gone_folder(db: &Connection, access: &Access, item: &Item) -> Result<bool> {
    if item.trashed.is_some() {
        return Ok(false);
    }
    match path(db, access, &item.id)?.iter().rev().find(|step| step.trashed) {
        Some(folder) => Ok(known(db, access, &folder.id)?.hidden),
        None => Ok(false),
    }
}

/// The difference between what the cursor's holder could see and what they can
/// see now. Macs can't be told to start over for this: they put it off for so
/// long that a new space would never seem to come.
fn changes_of_view(
    db: &Connection, access: &Access, stamp: &str, since: i64, progress: i64, interrupted: bool, limit: usize,
) -> Result<Changes> {
    let old: Option<String> =
        db.query_row("SELECT zones FROM views WHERE stamp = ?1", [stamp], |r| r.get(0)).optional()?;
    let mut old: View = old.and_then(|text| serde_json::from_str(&text).ok()).ok_or(Error::CursorExpired)?;
    // Older servers did not mark partially delivered zones. If an old
    // comparison was interrupted we cannot tell which ones need repairing.
    let legacy = interrupted && !old.values().any(|seen| seen.partial);
    // Another role changes what may be done with every single item.
    let differs = |(id, seen): &(&String, &Seen)| {
        old.get(*id).is_some_and(|before| legacy || Seen { root: seen.root.clone(), ..before.clone() } != **seen)
    };
    let differing: Vec<&String> = access.zones.iter().filter(differs).map(|(id, _)| id).collect();
    let ids = serde_json::to_string(&differing).unwrap();
    let mut query = db.prepare_cached(&format!(
        "{ITEM} WHERE n.zone IN (SELECT value FROM json_each(?1)) AND n.seq > ?2 ORDER BY n.seq LIMIT ?3"
    ))?;
    let rows = query.query_map((ids, progress, limit as i64), |r| {
        Ok((r.get::<_, i64>("seq")?, access.item(r)?))
    })?;
    let (mut changed, mut deleted, mut seen, mut last) = (vec![], vec![], 0, progress);
    for row in rows {
        let (seq, item) = row?;
        (seen, last) = (seen + 1, seq);
        // It may have been in their own trash, which they can't use any more.
        if let Some(item) = item.as_ref().filter(|item| item.trashed.is_some() && !item.past) {
            deleted.extend(gone_with(db, &item.id)?);
        }
        let item = item.filter(|item| !item.hidden);
        if let Some(item) = item
            && !in_gone_folder(db, access, &item)?
        {
            changed.push(item);
        }
    }
    if seen == limit {
        // Each page is applied immediately. Preserve the original roots
        // for moves and deletions, but mark roles that may now be mixed.
        // A reversal must replay them even if the final view equals the first.
        let mut marked = false;
        for id in differing {
            let zone = old.get_mut(id).unwrap();
            marked |= !zone.partial;
            zone.partial = true;
        }
        let stamp = if marked {
            let stamp = view_stamp(db, &old)?;
            remember(db, &stamp, &old)?;
            stamp
        } else {
            stamp.to_owned()
        };
        let cursor = format!("{stamp}-{since}-{}-{last}", access.stamp);
        once(&mut deleted);
        return Ok(Changes { changed, deleted, cursor, more: true });
    }
    // What is in a new one gets listed when someone opens it. One that isn't at
    // the top is found in the same way.
    for (id, seen) in &access.zones {
        let moved = match old.get(id) {
            Some(before) => before.root != seen.root,
            None => access.tops[id] == *id,
        };
        if !moved {
            continue;
        }
        // With the folders it is in, which may be new as well.
        for step in path(db, access, id)? {
            if !changed.iter().any(|item| item.id == step.id)
                && let Some(item) = Some(known(db, access, &step.id)?).filter(|item| !item.hidden)
                && !in_gone_folder(db, access, &item)?
            {
                changed.push(item);
            }
        }
    }
    // A lost one goes with all that was in it, whether or not it still exists.
    let mut query = db.prepare_cached(
        "SELECT node FROM tombstones t WHERE zone = ?1 AND seq > ?2 AND NOT EXISTS (
             SELECT 1 FROM nodes n WHERE n.id = t.node AND n.zone IN (SELECT value FROM json_each(?3)))
         ORDER BY seq",
    )?;
    let ids = access.ids();
    let mut lost = db.prepare_cached(&format!(
        "{SUBTREE} SELECT down.id FROM down LEFT JOIN nodes n ON n.id = down.id
         WHERE n.id IS NULL OR n.zone NOT IN (SELECT value FROM json_each(?2))"
    ))?;
    for zone in old.into_keys().filter(|id| !access.sees(id)) {
        for id in query.query_map((&zone, since, &ids), |r| r.get(0))? {
            deleted.push(id?);
        }
        let mut all = lost.query_map((&zone, &ids), |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        all.reverse();
        deleted.append(&mut all);
    }
    once(&mut deleted);
    remember(db, &access.stamp, &access.zones)?;
    Ok(Changes { changed, deleted, cursor: access.cursor(since), more: true })
}

// MARK: - Changing things

/// Two names are the same if a Mac's file system would say so. APFS folds case
/// as Unicode defines it, in which `ß` is `SS`. This agrees with it on every
/// character there is, as of macOS 27. (The first step knows newer scripts.)
pub fn name_key(name: &str) -> String {
    name.nfd().flat_map(char::to_lowercase).default_case_fold().nfd().collect()
}

/// What a name may be long on a Mac, in units of UTF-16.
pub const LONGEST_NAME: usize = 255;

pub fn length(name: &str) -> usize {
    name.encode_utf16().count()
}

fn clean_name(name: &str) -> Result<String> {
    let name: String = name.nfc().collect();
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
        return Err(Error::Invalid("That name can’t be used.".into()));
    }
    if length(&name) > LONGEST_NAME {
        return Err(Error::Invalid("That name is too long.".into()));
    }
    Ok(name)
}

/// The name with something added before its extension, and shortened if it
/// would become too long.
pub fn with_suffix(name: &str, suffix: &str) -> String {
    match name.rfind('.') {
        Some(dot) if dot > 0 && length(&name[dot..]) < 100 => at_end(&name[..dot], &format!("{suffix}{}", &name[dot..])),
        _ => at_end(name, suffix),
    }
}

fn at_end(name: &str, suffix: &str) -> String {
    let mut name = name.to_owned();
    while length(&name) + length(suffix) > LONGEST_NAME && name.pop().is_some() {}
    name + suffix
}

fn sibling(db: &Connection, access: &Access, parent: &str, name: &str) -> Result<Option<Item>> {
    let mut query =
        db.prepare_cached(&format!("{ITEM} WHERE n.parent = ?1 AND n.name_key = ?2 AND n.trashed_at IS NULL"))?;
    Ok(query.query_row((parent, name_key(name)), |r| access.item(r)).optional()?.flatten())
}

/// What has that name there, even if this person can't see it.
fn taken(db: &Connection, parent: &str, name: &str) -> Result<Option<String>> {
    let mut query =
        db.prepare_cached("SELECT id FROM nodes WHERE parent = ?1 AND name_key = ?2 AND trashed_at IS NULL")?;
    Ok(query.query_row((parent, name_key(name)), |r| r.get(0)).optional()?)
}

/// `name`, or `name 2`, `name 3` and so on if it is taken.
fn free_name(db: &Connection, parent: &str, name: &str) -> Result<String> {
    if taken(db, parent, name)?.is_none() {
        return Ok(name.to_owned());
    }
    for n in 2..10_000 {
        let candidate = with_suffix(name, &format!(" {n}"));
        if taken(db, parent, &candidate)?.is_none() {
            return Ok(candidate);
        }
    }
    Err(Error::Invalid("Too many items here have that name.".into()))
}

/// What a client knows about an item besides its name and contents.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Details {
    /// Milliseconds since 1970.
    pub created: Option<i64>,
    pub modified: Option<i64>,
    /// Finder tags and extended attributes, in a form only the Macs read.
    pub attributes: Option<String>,
    /// For something new that is a copy, the label of what it was made from.
    /// What is there already gets another with `labels::set`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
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
    db: &Connection, parent: &Item, name: &str, kind: Kind, executable: bool, details: &Details,
) -> Result<String> {
    details.check()?;
    let (id, now) = (new_id(), now());
    db.execute(
        "INSERT INTO nodes (id, space, zone, parent, name, name_key, kind, executable, seq, content_rev, meta_rev,
             created_at, modified_at, attributes, label)
         VALUES (?1, ?2, ?12, ?3, ?4, ?5, ?6, ?7, ?8, ?8, ?8, ?9, ?10, ?11, ?13)",
        params![
            id, parent.home, parent.id, name, name_key(name), kind.in_db(), executable, next_seq(db)?,
            details.created.unwrap_or(now), details.modified.unwrap_or(now), details.attributes, parent.zone,
            labels::for_new(db, &parent.id, details.label.as_deref())?
        ],
    )?;
    Ok(id)
}

pub fn create_folder(db: &Connection, access: &Access, parent: &str, name: &str, details: &Details) -> Result<Item> {
    let (parent, name) = (destination(db, access, parent)?, clean_name(name)?);
    if let Some(taken) = sibling(db, access, &parent.id, &name)? {
        return Err(Error::NameTaken(taken.into()));
    }
    let id = insert(db, &parent, &name, Kind::Folder, false, details)?;
    Entry::new(Event::CreateFolder, &access.by).item(db, &id)?.save(db)?;
    item(db, access, &id)
}

/// A link can point anywhere, also to nothing. Where it does is up to the Mac
/// it is on.
fn clean_target(target: &str) -> Result<&str> {
    if target.is_empty() || target.len() > 4096 || target.contains('\0') {
        return Err(Error::Invalid("That link can’t be kept.".into()));
    }
    Ok(target)
}

pub fn create_link(
    db: &Connection, access: &Access, parent: &str, name: &str, target: &str, details: &Details,
) -> Result<Item> {
    let (parent, name) = (destination(db, access, parent)?, clean_name(name)?);
    if let Some(taken) = sibling(db, access, &parent.id, &name)? {
        return Err(Error::NameTaken(taken.into()));
    }
    let id = insert(db, &parent, &name, Kind::Link, false, details)?;
    db.execute("UPDATE nodes SET target = ?2 WHERE id = ?1", (&id, clean_target(target)?))?;
    Entry::new(Event::CreateLink, &access.by).item(db, &id)?.save(db)?;
    item(db, access, &id)
}

#[derive(Debug, Default, Deserialize)]
pub struct Patch {
    /// The versions observed before trashing or retargeting an item.
    pub base: Option<i64>,
    pub seen: Option<i64>,
    pub parent: Option<String>,
    pub name: Option<String>,
    pub trashed: Option<bool>,
    pub executable: Option<bool>,
    /// Of a link.
    pub target: Option<String>,
    #[serde(flatten)]
    pub details: Details,
}

impl Patch {
    fn only_moves_to_trash(&self) -> bool {
        let Details { created, modified, attributes, label: _ } = &self.details;
        self.parent.is_none() && self.name.is_none() && self.executable.is_none() && self.target.is_none()
            && created.is_none() && modified.is_none() && attributes.is_none()
    }
}

const FIXED: &str = "Only those who can change the folder this is in can move or delete it.";
const SHARED: &str = "This is shared with others, or something in it is. Only those who may share things, both where it is and there, can move it there.";

/// The zone of the folder that something is in.
fn zone_around(db: &Connection, item: &Item) -> Result<String> {
    if !item.is_share {
        return Ok(item.zone.clone());
    }
    Ok(db.query_row("SELECT zone FROM nodes WHERE id = ?1", [&item.within], |r| r.get(0))?)
}

/// The shared folder that something is in, or else what it is in at the top.
fn top_of(db: &Connection, access: &Access, item: &Item) -> Result<Item> {
    destination(db, access, &zone_around(db, item)?).or_else(|_| destination(db, access, &item.space))
}

pub fn update(db: &Connection, access: &Access, id: &str, patch: &Patch) -> Result<Item> {
    let old = editable(db, access, id)?;
    let Some(was_in) = &old.within else {
        return Err(Error::Forbidden("Only an administrator can change a space itself."));
    };
    patch.details.check()?;
    if old.fixed && (patch.parent.is_some() || patch.trashed.is_some()) {
        return Err(Error::Forbidden(FIXED));
    }
    if patch.base.is_some_and(|base| base != old.content_rev) || patch.seen.is_some_and(|seen| seen != old.meta_rev) {
        return Err(Error::Changed);
    }
    let trash = patch.trashed == Some(true) && old.trashed.is_none();
    if trash && patch.only_moves_to_trash() {
        return put_in_trash(db, access, id, false);
    }
    let restoring = old.trashed.is_some() && (patch.trashed == Some(false) || patch.parent.is_some());
    let around = zone_around(db, &old)?;
    let parent = match &patch.parent {
        Some(parent) => destination(db, access, parent)?.place(),
        // Its folder may be gone too.
        None if restoring => destination(db, access, was_in).or_else(|_| top_of(db, access, &old))?.place(),
        None => Place { folder: was_in.clone(), zone: around.clone(), space: old.home.clone() },
    };
    if line_of(db, &parent.folder)?.iter().any(|step| step.id == id) {
        return Err(Error::Cycle);
    }
    // Or an editor could share a folder elsewhere and then bring it back, or
    // take one away with its shares and then decide about those.
    let may_share = access.may_share(&around) && access.may_share(&parent.zone);
    if around != parent.zone && !may_share && takes_share(db, id)? {
        return Err(Error::Forbidden(SHARED));
    }
    let target = patch.target.as_deref().map(clean_target).transpose()?;
    if target.is_some() && old.kind != Kind::Link {
        return Err(Error::Invalid("Only a link points somewhere.".into()));
    }
    let was: String = db.query_row("SELECT name FROM nodes WHERE id = ?1", [id], |r| r.get(0))?;
    let mut name = was.clone();
    if let Some(new) = patch.name.as_deref().map(clean_name).transpose()?
        && new != old.name
    {
        name = new;
    }
    if (old.trashed.is_none() || restoring)
        && let Some(other) = taken(db, &parent.folder, &name)?.filter(|other| other != id)
    {
        match item(db, access, &other) {
            Ok(other) if !restoring => return Err(Error::NameTaken(other.into())),
            // Whoever renames a shared folder may not see what else is there.
            Ok(_) | Err(Error::NotFound) => name = free_name(db, &parent.folder, &name)?,
            Err(e) => return Err(e),
        }
    }
    let path_was = audit::path(db, id)?;
    move_into(db, id, &parent)?;
    db.execute(
        "UPDATE nodes SET parent = ?2, name = ?3, name_key = ?4, executable = ?5, created_at = ?6, modified_at = ?7,
             trashed_at = iif(?8, NULL, trashed_at), trashed_by = iif(?8, NULL, trashed_by),
             trashed_quietly = iif(?8, 0, trashed_quietly), meta_rev = ?9, seq = ?9,
             attributes = coalesce(?10, attributes), target = coalesce(?11, target),
             content_rev = iif(?11 IS NULL, content_rev, ?9) WHERE id = ?1",
        params![
            id,
            parent.folder,
            name,
            name_key(&name),
            patch.executable.unwrap_or(old.executable),
            patch.details.created.unwrap_or(old.created),
            patch.details.modified.unwrap_or(old.modified),
            restoring,
            next_seq(db)?,
            patch.details.attributes,
            target
        ],
    )?;
    note_details(db, id)?;
    let user = &access.user.id;
    let log = |event| Entry::new(event, &access.by).item(db, id);
    if restoring {
        note(db, id, user, "back", None)?;
        log(Event::Restore)?.save(db)?;
    }
    if parent.folder != *was_in {
        note(db, id, user, "moved", Some(was_in))?;
        // In another zone, other people see it.
        log(Event::Move)?.with("was_in", was_in).with("now_in", &parent.folder).with("path_was", &path_was)
            .with("other_access", around != parent.zone).save(db)?;
    }
    if old.label.is_none()
        && let Some(label) = labels::of(db, id)?
    {
        let entry = log(Event::Label)?.with("label", &label).with("items", subtree(db, id)?.len());
        entry.saying(label).because("moved").save(db)?;
    }
    if name != was {
        note(db, id, user, "renamed", Some(&was))?;
        log(Event::Rename)?.with("was", &was).with("name", &name).saying(format!("{was} to {name}")).save(db)?;
    }
    if target.is_some_and(|target| old.target.as_deref() != Some(target)) {
        log(Event::ChangeLink)?.with("was", &old.target).with("target", target).save(db)?;
    }
    let details = &patch.details;
    let changed = [
        ("executable", patch.executable.is_some_and(|now| now != old.executable)),
        ("created", details.created.is_some_and(|now| now != old.created)),
        ("modified", details.modified.is_some_and(|now| now != old.modified)),
        ("attributes", details.attributes.is_some() && details.attributes != old.attributes),
    ];
    let changed: Vec<_> = changed.into_iter().filter_map(|(what, changed)| changed.then_some(what)).collect();
    if !changed.is_empty() {
        log(Event::ChangeDetails)?.with("changed", changed).save(db)?;
    }
    if trash {
        return put_in_trash(db, access, id, false);
    }
    // Where a shared folder shows, and as what, may be different now.
    if old.is_share { item(db, &Access::of(db, &access.user)?, id) } else { item(db, access, id) }
}

fn put_in_trash(db: &Connection, access: &Access, id: &str, quietly: bool) -> Result<Item> {
    db.execute(
        "UPDATE nodes SET trashed_at = ?2, trashed_by = ?3, trashed_quietly = ?4, meta_rev = ?5, seq = ?5 WHERE id = ?1",
        (id, now(), &access.user.id, quietly, next_seq(db)?),
    )?;
    note(db, id, &access.user.id, "trashed", None)?;
    let entry = Entry::new(Event::Trash, &access.by).item(db, id)?.with("items", subtree(db, id)?.len());
    // A Mac said to delete it at once. Only the web shows it from here on.
    if quietly { entry.with("at_once", true).save(db)? } else { entry.save(db)? }
    item(db, access, id)
}

/// The item and everything below it.
const SUBTREE: &str = "WITH RECURSIVE down(id) AS (
    SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id) ";

/// The same without what is in the trash there.
const KEPT: &str = "WITH RECURSIVE down(id) AS (
    SELECT ?1 UNION ALL SELECT n.id FROM nodes n JOIN down ON n.parent = down.id WHERE n.trashed_at IS NULL) ";

fn subtree(db: &Connection, id: &str) -> Result<Vec<String>> {
    let mut query = db.prepare_cached(&format!("{SUBTREE} SELECT id FROM down"))?;
    Ok(query.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// An item and everything below it that is moved takes on the zone and space of
/// where it goes. Shared folders in it, or itself, stay zones. What was thrown
/// away in it before stays behind: others may see things where it goes.
fn move_into(db: &Connection, id: &str, to: &Place) -> Result<()> {
    let (space, zone, above): (String, String, String) = db.query_row(
        "SELECT n.space, n.zone, up.zone FROM nodes n JOIN nodes up ON up.id = n.parent WHERE n.id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    let around = if zone == id { above } else { zone };
    if around != to.zone {
        leave_trash(db, id, &around, None)?;
    }
    if space != to.space {
        check_quota(db, &to.space, subtree_size(db, id)?)?;
        for node in subtree(db, id)? {
            db.execute("UPDATE nodes SET space = ?2 WHERE id = ?1", (node, &to.space))?;
        }
    }
    if around != to.zone {
        let mut query = db.prepare_cached(&format!(
            "{SUBTREE} SELECT n.id, n.zone FROM down CROSS JOIN nodes n ON n.id = down.id WHERE n.zone NOT IN (SELECT id FROM down)"
        ))?;
        let nodes = query.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        change_zone(db, nodes, &to.zone)?;
    }
    labels::take_on(db, id, &to.folder)
}

/// `nodes` come with the zones they are in, folders before what is in them. A
/// query for them needs `CROSS JOIN`, or SQLite may put them in another order.
fn change_zone(db: &Connection, mut nodes: Vec<(String, String)>, to: &str) -> Result<()> {
    nodes.retain(|(_, zone)| zone != to);
    // Each its own number, so that a page of changes can end anywhere. They go
    // before their folders and come after them, as Macs want to hear it.
    for (node, zone) in nodes.iter().rev() {
        db.execute("INSERT INTO tombstones VALUES (?1, ?2, ?3)", (next_seq(db)?, zone, node))?;
    }
    for (node, _) in &nodes {
        db.execute("UPDATE nodes SET zone = ?2, seq = ?3 WHERE id = ?1", (node, to, next_seq(db)?))?;
    }
    Ok(())
}

fn subtree_size(db: &Connection, id: &str) -> Result<u64> {
    let query = format!(
        "{SUBTREE}, held(object, node) AS (
             SELECT v.object, v.node FROM down JOIN versions v ON v.node = down.id
             UNION SELECT u.object, u.node FROM down JOIN uses u ON u.node = down.id)
         SELECT coalesce(sum(o.size), 0) FROM held JOIN objects o ON o.id = held.object"
    );
    Ok(db.query_row(&query, [id], |r| r.get(0))?)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deleted {
    ForGood,
    /// It waits in the web's trash.
    Quietly,
    /// It already did.
    Before,
}

/// Deletes for good what is in the trash. Anything else, which a Mac says to
/// delete at once, goes into the web's trash and out of everyone's sight:
/// there may be something in it that the Mac hadn't heard of, or someone may
/// have typed `rm -r` in the wrong place. The encrypted files stay on the NAS
/// a few days after that, so that a restored backup of the database still
/// finds them.
///
/// With a `base`, it isn't deleted if it has other contents by now. With
/// `seen`, its `meta_rev` as the client knows it, what someone has thrown away
/// since stays in the trash.
pub fn delete(
    db: &Connection, access: &Access, id: &str, base: Option<i64>, seen: Option<i64>, for_good: bool,
) -> Result<(Item, Deleted)> {
    let old = editable(db, access, id)?;
    if old.within.is_none() {
        return Err(Error::Forbidden("Only an administrator can delete a space."));
    }
    if old.fixed {
        return Err(Error::Forbidden(FIXED));
    }
    if base.is_some_and(|base| base != old.content_rev) {
        return Err(Error::Changed);
    }
    // Others may see something in it, too.
    let shared = old.shared || holds_share(db, id)?;
    let above: Vec<String> = line_of(db, id)?.into_iter().filter(|step| step.trashed).map(|step| step.id).collect();
    if !for_good && above.is_empty() {
        return Ok((put_in_trash(db, access, id, true)?, Deleted::Quietly));
    }
    let mut whose = db.prepare_cached("SELECT trashed_by, trashed_quietly FROM nodes WHERE id = ?1")?;
    let whose = above.iter().map(|id| Ok(whose.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?));
    let whose: Vec<(Option<String>, bool)> = whose.collect::<Result<_>>()?;
    if for_good && shared && above.is_empty() {
        return Err(Error::Forbidden("What others can see has to go in the trash first."));
    }
    if for_good && shared && whose.iter().any(|(by, _)| by.as_ref() != Some(&access.user.id)) {
        return Err(Error::Forbidden("Only the person who deleted this can delete it for good. After a while it goes by itself."));
    }
    // A child of a trashed folder still has its old revisions. Only an
    // explicitly trashed item with the observed generation can be purged by Finder.
    let unseen = old.trashed.is_none() || seen != Some(old.meta_rev);
    if !for_good && (unseen || whose.iter().any(|(by, quietly)| *quietly || by.as_ref() != Some(&access.user.id))) {
        // A Mac asks again if it didn't hear the answer, or deletes what it
        // doesn't know to be in the trash already.
        return Ok((old, Deleted::Before));
    }
    if shared {
        // It is still theirs to put back.
        leave_trash(db, id, &zone_around(db, &old)?, Some(&access.user.id))?;
    }
    log_deletion(db, &access.by, id)?.save(db)?;
    links::end_in(db, &access.by, id)?;
    delete_tree(db, id)?;
    Ok((old, Deleted::ForGood))
}

fn holds_share(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.prepare_cached(&format!("{SUBTREE} SELECT 1 FROM down JOIN grants g ON g.folder = down.id"))?.exists([id])?)
}

/// Whether something shared would move along with it.
fn takes_share(db: &Connection, id: &str) -> Result<bool> {
    Ok(db.prepare_cached(&format!("{KEPT} SELECT 1 FROM down JOIN grants g ON g.folder = down.id"))?.exists([id])?)
}

/// Takes what was thrown away in a folder out of it, except by `user`, without
/// showing it to anyone who couldn't see it. `around` is the zone the folder is in.
fn leave_trash(db: &Connection, folder: &str, around: &str, user: Option<&str>) -> Result<()> {
    let within: HashSet<String> = subtree(db, folder)?.into_iter().collect();
    let mut query = db.prepare_cached(
        "WITH RECURSIVE down(id, theirs) AS (
             SELECT ?1, 0
             UNION ALL SELECT n.id, n.trashed_at IS NOT NULL AND (?2 IS NULL OR n.trashed_by IS NOT ?2)
                 FROM nodes n JOIN down ON n.parent = down.id WHERE NOT down.theirs)
         SELECT n.id, iif(n.zone = n.id, up.zone, n.zone) FROM down JOIN nodes n ON n.id = down.id
         JOIN nodes up ON up.id = n.parent WHERE theirs",
    )?;
    // What moves out can leave things behind in the folder in turn.
    loop {
        let theirs = query.query_map((folder, user), |r| Ok((r.get(0)?, r.get(1)?)))?;
        let theirs: Vec<(String, String)> = theirs.collect::<rusqlite::Result<_>>()?;
        if theirs.is_empty() {
            return Ok(());
        }
        for (id, zone) in theirs {
            leave_above(db, &id, folder, if within.contains(&zone) { around } else { &zone })?;
        }
    }
}

/// Moves something in the trash to the nearest folder above `folder` that is in this zone.
fn leave_above(db: &Connection, id: &str, folder: &str, zone: &str) -> Result<()> {
    let line = line_of(db, folder)?;
    let to = line.iter().rev().skip(1).find(|step| step.zone == zone);
    let to = &to.ok_or_else(|| Error::Internal(format!("{folder} is not in zone {zone}")))?.id;
    let space = db.query_row("SELECT space FROM nodes WHERE id = ?1", [to], |r| r.get(0))?;
    move_into(db, id, &Place { folder: to.clone(), zone: zone.into(), space })?;
    db.execute("UPDATE nodes SET parent = ?2, meta_rev = ?3, seq = ?3 WHERE id = ?1", (id, to, next_seq(db)?))?;
    Ok(())
}

/// To be saved before `delete_tree`, while it is known what is there.
fn log_deletion(db: &Connection, by: &By, id: &str) -> Result<Entry> {
    Ok(Entry::new(Event::Delete, by).item(db, id)?.with("items", subtree(db, id)?.len()))
}

fn delete_tree(db: &Connection, id: &str) -> Result<()> {
    let mut objects = BTreeSet::new();
    let mut held = db.prepare_cached(
        "SELECT object FROM versions WHERE node = ?1 UNION SELECT object FROM uses WHERE node = ?1",
    )?;
    // Children before their parents, as the foreign keys require.
    for node in subtree(db, id)?.iter().rev() {
        for object in held.query_map([node], |r| r.get::<_, String>(0))? {
            objects.insert(object?);
        }
        let zone: Option<String> =
            db.query_row("DELETE FROM nodes WHERE id = ?1 RETURNING zone", [node], |r| r.get(0)).optional()?;
        if let Some(zone) = zone {
            db.execute("INSERT INTO tombstones VALUES (?1, ?2, ?3)", (next_seq(db)?, zone, node))?;
        }
    }
    release(db, &objects)
}

/// Notes which of these objects nothing refers to any more.
fn release<'a>(db: &Connection, objects: impl IntoIterator<Item = &'a String>) -> Result<()> {
    let mut query = db.prepare_cached(
        "UPDATE objects SET dropped_at = ?2 WHERE id = ?1 AND dropped_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM versions WHERE object = ?1) AND NOT EXISTS (SELECT 1 FROM uses WHERE object = ?1)
         AND NOT EXISTS (SELECT 1 FROM pictures WHERE object = ?1) AND NOT EXISTS (SELECT 1 FROM texts WHERE object = ?1)
         AND NOT EXISTS (SELECT 1 FROM blocks WHERE object = ?1)",
    )?;
    let now = now();
    for id in objects {
        query.execute((id, now))?;
    }
    Ok(())
}

// MARK: - Contents

pub fn usage(db: &Connection, space: &str) -> Result<u64> {
    Ok(db.query_row(
        "WITH held(object, node) AS (
             SELECT v.object, n.id FROM nodes n JOIN versions v ON v.node = n.id WHERE n.space = ?1
             UNION SELECT u.object, n.id FROM nodes n JOIN uses u ON u.node = n.id WHERE n.space = ?1)
         SELECT coalesce(sum(o.size), 0) FROM held JOIN objects o ON o.id = held.object",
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

/// Where new contents go, and all that comes with them. It happens together.
#[derive(Debug, Default, Deserialize)]
pub struct Commit {
    /// Give this file or package new contents…
    pub item: Option<String>,
    /// …if it still is at this revision. If not, both versions are kept.
    pub base: Option<i64>,
    /// The folder of a new one, or where `item` moves.
    pub parent: Option<String>,
    /// The name of a new one, or the new name of `item`.
    pub name: Option<String>,
    /// Whether `item` is to be in the trash. If this doesn't say so, but it is,
    /// then whoever saves it hasn't heard, and it comes back out.
    #[serde(default)]
    pub trashed: bool,
    #[serde(default)]
    pub on_conflict: OnConflict,
    /// The item and metadata generation shown in the web Replace dialog.
    pub replacing: Option<String>,
    pub seen: Option<i64>,
    pub executable: Option<bool>,
    /// A finished upload with the file's resource fork.
    pub fork: Option<String>,
    /// A finished upload with a small picture of what is in it.
    pub picture: Option<String>,
    #[serde(flatten)]
    pub details: Details,
}

/// Something in the store that the database doesn't know yet.
#[derive(Debug, Clone)]
pub struct NewObject {
    pub id: String,
    pub size: u64,
    pub hash: Option<String>,
}

/// What a file or package is to hold.
#[derive(Debug, Default)]
pub struct Contents {
    /// The file itself, or a package's manifest.
    pub object: String,
    /// Of the file, or of all files in the package.
    pub size: u64,
    pub fork: Option<String>,
    /// All else that is in it: the files of a package, and the fork.
    pub parts: BTreeSet<String>,
    pub new: Vec<NewObject>,
    pub is_package: bool,
}

impl Contents {
    pub fn of_file(new: NewObject) -> Self {
        Self { object: new.id.clone(), size: new.size, new: vec![new], ..Self::default() }
    }

    pub fn with_fork(mut self, fork: Option<NewObject>) -> Self {
        if let Some(fork) = fork {
            self.fork = Some(fork.id.clone());
            self.parts.insert(fork.id.clone());
            self.new.push(fork);
        }
        self
    }

    fn kind(&self) -> Kind {
        if self.is_package { Kind::Package } else { Kind::File }
    }

    fn arriving(&self) -> u64 {
        self.new.iter().map(|o| o.size).sum()
    }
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
    /// A later save has superseded the contents acknowledged by this receipt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub refresh: bool,
}

/// What was answered to this commit before: the client may not have heard it,
/// and asks again.
pub fn answered(db: &Connection, access: &Access, key: &str) -> Result<Option<Committed>> {
    let query = "SELECT item, copy FROM answers WHERE key = ?1 AND user = ?2";
    let found: Option<(String, Option<String>)> =
        db.query_row(query, (key, &access.user.id), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((id, copy)) = found else { return Ok(None) };
    let conflict_copy = copy.map(|copy| item(db, access, &copy)).transpose()?;
    // Keep today's permissions, name and location. Only acknowledge the bytes
    // that were actually saved, even if another writer has already replaced them.
    let mut saved = item(db, access, &id)?;
    let query = "SELECT revision, size, hash, fork, modified FROM answer_contents WHERE key = ?1";
    let mut statement = db.prepare_cached(query)?;
    let mut rows = statement.query([key])?;
    // A pre-upgrade receipt has no reliable base. Fail closed and let the
    // client submit again using its original base.
    let row = rows.next()?.ok_or(Error::Changed)?;
    let revision = row.get(0)?;
    let refresh = saved.content_rev != revision;
    if refresh {
        saved.content_rev = revision;
        saved.size = row.get(1)?;
        saved.hash = row.get(2)?;
        saved.fork = row.get(3)?;
        saved.modified = row.get(4)?;
        saved.picture = false;
    }
    Ok(Some(Committed { item: saved, conflict_copy, refresh }))
}

/// Someone's own upload that is complete and in its place in the store.
pub fn finished_upload(db: &Connection, access: &Access, id: &str) -> Result<NewObject> {
    let query = "SELECT size, hash FROM uploads WHERE id = ?1 AND user = ?2 AND state = 1";
    let found = db.prepare_cached(query)?.query_row((id, &access.user.id), |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    // Another save may just have taken it. The client has to send it again.
    let (size, hash) = found.ok_or(Error::UploadGone)?;
    Ok(NewObject { id: id.to_owned(), size, hash })
}

/// Checks a commit before anything is put in place, and names nothing yet.
/// `size` is what will arrive.
pub fn check_commit(db: &Connection, access: &Access, commit: &Commit, kind: Kind, size: u64) -> Result<()> {
    commit.details.check()?;
    if commit.on_conflict == OnConflict::Replace && commit.item.is_some() {
        return Err(Error::Invalid("Replace needs a folder and a name.".into()));
    }
    let target = match (&commit.item, &commit.parent, &commit.name) {
        (Some(id), ..) => {
            let target = editable(db, access, id)?;
            if target.kind != kind {
                return Err(Error::Invalid("That isn’t the same kind of thing any more.".into()));
            }
            target
        }
        (None, Some(parent), Some(name)) => {
            let (parent, name) = (destination(db, access, parent)?, clean_name(name)?);
            let taken = sibling(db, access, &parent.id, &name)?;
            if let Some(taken) = taken {
                // Checked again in the transaction that actually saves it.
                if commit.on_conflict == OnConflict::Fail
                    || commit.on_conflict == OnConflict::Replace
                        && (taken.kind != kind || commit.replacing.as_ref() != Some(&taken.id)
                            || commit.base != Some(taken.content_rev) || commit.seen != Some(taken.meta_rev))
                {
                    return Err(Error::NameTaken(taken.into()));
                }
            } else if commit.on_conflict == OnConflict::Replace {
                return Err(Error::Changed);
            }
            parent
        }
        _ => return Err(Error::Invalid("An upload needs an item, or a parent and a name.".into())),
    };
    check_quota(db, &target.home, size)
}

/// Gives contents their place, with their name and all else about them. `key`
/// is what the client may ask about again; `keep` is how many versions a file has.
pub fn commit(
    db: &Connection, access: &Access, user: &User, key: &str, contents: &Contents, commit: &Commit, keep: usize,
) -> Result<Committed> {
    check_commit(db, access, commit, contents.kind(), contents.arriving())?;
    contents.new.iter().try_for_each(|new| take(db, new))?;
    let existing = match (&commit.item, &commit.parent, &commit.name) {
        (Some(id), ..) => Some(editable(db, access, id)?),
        (_, Some(parent), Some(name)) if commit.on_conflict == OnConflict::Replace => sibling(db, access, parent, name)?,
        _ => None,
    };
    let work = Saving { db, access, user, contents, commit };
    let mut done = match existing {
        None => {
            let parent = destination(db, access, commit.parent.as_deref().unwrap())?;
            let name = clean_name(commit.name.as_deref().unwrap())?;
            Committed { item: work.make(&parent, &name, &commit.details, commit.executable, Source::New)?, conflict_copy: None, refresh: false }
        }
        Some(existing) => {
            let stale = commit.base.is_some_and(|base| base != existing.content_rev);
            let same = work.holds_the_same(&existing)?;
            if stale && !same {
                // Someone saved in between. Neither version may be lost.
                let conflict_copy = Some(work.copy_beside(&existing)?);
                Committed { item: item(db, access, &existing.id)?, conflict_copy, refresh: false }
            } else {
                // In this order the old version keeps its own details, and a
                // move to another space counts the new contents.
                if !same {
                    put_version(db, access, &existing.id, contents, user, commit.details.modified, Source::Save)?;
                    prune_versions(db, &existing.id, keep)?;
                }
                work.settle(&existing)?;
                Committed { item: item(db, access, &existing.id)?, conflict_copy: None, refresh: false }
            }
        }
    };
    release(db, contents.new.iter().map(|new| &new.id))?;
    if let Some(picture) = &commit.picture {
        let saved = done.conflict_copy.as_mut().unwrap_or(&mut done.item);
        // Without it the file is saved just as well.
        if let Ok(picture) = finished_upload(db, access, picture) {
            add_picture(db, access, &saved.id, saved.content_rev, &picture)?;
            saved.picture = item(db, access, &saved.id)?.picture;
        }
    }
    let copy = done.conflict_copy.as_ref().map(|copy| &copy.id);
    db.execute("INSERT INTO answers VALUES (?1, ?2, ?3, ?4, ?5)", (key, &access.user.id, &done.item.id, copy, now()))?;
    let saved = &done.item;
    db.execute(
        "INSERT INTO answer_contents VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        (key, saved.content_rev, saved.size, &saved.hash, &saved.fork, saved.modified),
    )?;
    Ok(done)
}

/// Makes an upload one of the objects that the database knows.
fn take(db: &Connection, new: &NewObject) -> Result<()> {
    let row = (&new.id, new.size, &new.hash, now());
    db.execute("INSERT INTO objects (id, size, hash, created_at) VALUES (?1, ?2, ?3, ?4)", row)?;
    // Not one that is being removed: its file may be gone already.
    if db.execute("DELETE FROM uploads WHERE id = ?1 AND state < 2", [&new.id])? == 0 {
        return Err(Error::Unavailable(format!("upload {} is gone", new.id)));
    }
    Ok(())
}

/// Larger than any small picture has to be.
pub const LARGEST_PICTURE: u64 = 1 << 20;

/// Whether someone may add a picture to a file as it is now. The first one
/// stays, so that nobody can put another in its place.
pub fn wants_picture(db: &Connection, access: &Access, id: &str, revision: i64) -> Result<bool> {
    let item = editable(db, access, id)?;
    Ok(matches!(item.kind, Kind::File | Kind::Package) && item.content_rev == revision && !item.picture)
}

/// Keeps a picture with the contents that it shows. It stays with them through
/// every version that has them, goes when they do, and counts for no one's quota.
pub fn add_picture(db: &Connection, access: &Access, id: &str, revision: i64, picture: &NewObject) -> Result<()> {
    if picture.size == 0 || picture.size > LARGEST_PICTURE || !wants_picture(db, access, id, revision)? {
        // The upload is cleaned up like any other that nothing took.
        return Ok(());
    }
    take(db, picture)?;
    let query = "INSERT INTO pictures SELECT v.object, ?2 FROM nodes n JOIN versions v ON v.id = n.version WHERE n.id = ?1";
    db.execute(query, (id, &picture.id))?;
    Ok(())
}

/// The picture of a file's current version or an old one, and its size. None
/// if nobody has sent one.
pub fn picture(db: &Connection, access: &Access, id: &str, version: Option<&str>) -> Result<Option<(String, u64)>> {
    let (_, object, _) = contents(db, access, id, version)?;
    let query = "SELECT o.id, o.size FROM pictures p JOIN objects o ON o.id = p.object WHERE p.contents = ?1";
    Ok(db.prepare_cached(query)?.query_row([object], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)
}

struct Saving<'a> {
    db: &'a Connection,
    access: &'a Access,
    user: &'a User,
    contents: &'a Contents,
    commit: &'a Commit,
}

impl Saving<'_> {
    fn make(
        &self, parent: &Item, name: &str, details: &Details, executable: Option<bool>, source: Source,
    ) -> Result<Item> {
        let (db, access) = (self.db, self.access);
        // What it shares with another counts for each.
        let mut size = 0;
        for object in self.contents.parts.iter().chain([&self.contents.object]) {
            size += db.prepare_cached("SELECT size FROM objects WHERE id = ?1")?.query_row([object], |r| r.get::<_, u64>(0))?;
        }
        check_quota(db, &parent.home, size)?;
        let name = free_name(db, &parent.id, name)?;
        let id = insert(db, parent, &name, self.contents.kind(), executable.unwrap_or(false), details)?;
        put_version(db, access, &id, self.contents, self.user, details.modified, source)?;
        item(db, access, &id)
    }

    fn holds_the_same(&self, item: &Item) -> Result<bool> {
        let hash = |id: &String| -> Result<Option<String>> {
            Ok(self.db.query_row("SELECT hash FROM objects WHERE id = ?1", [id], |r| r.get(0))?)
        };
        let mine = hash(&self.contents.object)?;
        let fork = self.contents.fork.as_ref().map(hash).transpose()?.flatten();
        Ok(mine.is_some() && mine == item.hash && fork == item.fork)
    }

    /// For contents based on an old version. A new name was meant for them
    /// too, not for what someone else saved.
    fn copy_beside(&self, item: &Item) -> Result<Item> {
        let (db, access, commit) = (self.db, self.access, self.commit);
        let parent = match &commit.parent {
            Some(parent) => destination(db, access, parent)?,
            None => destination(db, access, &living_folder(db, access, item)?)?,
        };
        let name = clean_name(commit.name.as_deref().unwrap_or(&item.name))?;
        let day = jiff::Zoned::now().date();
        let name = with_suffix(&name, &format!(" ({}’s conflicted copy {day})", self.user.name));
        let details = Details {
            created: commit.details.created.or(Some(item.created)),
            modified: commit.details.modified,
            attributes: commit.details.attributes.clone().or(item.attributes.clone()),
            label: item.label.clone(),
        };
        self.make(&parent, &name, &details, commit.executable.or(Some(item.executable)), Source::Conflict(&item.id))
    }

    /// Everything about the item but its contents.
    fn settle(&self, item: &Item) -> Result<()> {
        let (db, access, commit) = (self.db, self.access, self.commit);
        // `Replace` found it by its place and name.
        let named = |value: &Option<String>| commit.item.as_ref().and(value.clone());
        let mut patch = Patch {
            parent: named(&commit.parent),
            name: named(&commit.name),
            executable: commit.executable,
            details: commit.details.clone(),
            ..Patch::default()
        };
        let gone = is_gone(db, &item.id)?;
        if commit.trashed {
            patch.trashed = (!gone).then_some(true);
        } else if gone {
            let parent = patch.parent.take().map_or_else(|| living_folder(db, access, item), Ok)?;
            let name = clean_name(patch.name.as_deref().unwrap_or(&item.name))?;
            if item.parent.as_ref() != Some(&parent) || item.trashed.is_some() {
                patch.name = Some(free_name(db, &parent, &name)?);
            }
            (patch.parent, patch.trashed) = (Some(parent), Some(false));
        }
        if patch.trashed.is_some() || !patch.only_moves_to_trash() {
            update(db, access, &item.id, &patch)?;
        }
        Ok(())
    }
}

/// The nearest folder above an item that isn't in the trash.
fn living_folder(db: &Connection, access: &Access, item: &Item) -> Result<String> {
    let mut above = path(db, access, &item.id)?;
    above.pop();
    let living = above.iter().position(|step| step.trashed).unwrap_or(above.len());
    above.truncate(living);
    Ok(above.pop().ok_or(Error::NotFound)?.id)
}

/// Gives a file or package new contents, which are then its current version.
fn put_version(
    db: &Connection, access: &Access, node: &str, contents: &Contents, user: &User, modified: Option<i64>, source: Source,
) -> Result<()> {
    let (version, now, rev) = (new_id(), now(), next_seq(db)?);
    let line = timeline::note_contents(db, node, &user.id, now, source, contents.size, modified)?;
    let used: BTreeSet<String> = uses_at(db, node, None)?;
    for gone in used.difference(&contents.parts) {
        db.prepare_cached("UPDATE uses SET until = ?3 WHERE node = ?1 AND object = ?2 AND until IS NULL")?
            .execute((node, gone, rev))?;
    }
    for new in contents.parts.difference(&used) {
        db.prepare_cached("INSERT INTO uses VALUES (?1, ?2, ?3, NULL)")?.execute((node, new, rev))?;
    }
    db.execute(
        "INSERT INTO versions (id, node, object, created_at, created_by, rev, size, fork, line)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![version, node, contents.object, now, user.id, rev, contents.size, contents.fork, line],
    )?;
    db.execute(
        "UPDATE nodes SET version = ?2, content_rev = ?3, seq = ?3, modified_at = ?4 WHERE id = ?1",
        (node, &version, rev, modified.unwrap_or(now)),
    )?;
    let (event, of, then) = match source {
        Source::New => (Event::Upload, None, None),
        Source::Save => (Event::Save, None, None),
        Source::Conflict(of) => (Event::ConflictCopy, Some(of), None),
        Source::Copy(of) => (Event::Copy, Some(of), None),
        Source::Old(then) => (Event::RestoreVersion, None, Some(then)),
    };
    let mut entry = Entry::new(event, &access.by).item(db, node)?.with("version", &version).with("size", contents.size);
    if let Some(of) = of {
        entry = entry.with("of", of);
    }
    if let Some(then) = then {
        entry = entry.with("saved_at", then);
    }
    entry.save(db)?;
    note_details(db, node)
}

/// Has the current version remember what its file is like, to bring that back
/// with it.
fn note_details(db: &Connection, node: &str) -> Result<()> {
    db.execute(
        "UPDATE versions SET (executable, attributes) = (SELECT executable, attributes FROM nodes WHERE id = ?1)
         WHERE id = (SELECT version FROM nodes WHERE id = ?1)",
        [node],
    )?;
    Ok(())
}

/// What a node needed besides its versions' own objects, at a revision or now.
fn uses_at(db: &Connection, node: &str, rev: Option<i64>) -> Result<BTreeSet<String>> {
    let mut query = db.prepare_cached(
        "SELECT object FROM uses WHERE node = ?1
         AND iif(?2 IS NULL, until IS NULL, since <= ?2 AND (until IS NULL OR until > ?2))",
    )?;
    Ok(query.query_map((node, rev), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}

/// What a version held.
fn contents_of_version(db: &Connection, node: &str, version: &str) -> Result<Contents> {
    let query = "SELECT v.object, v.size, v.fork, v.rev, n.kind = 'package' FROM versions v JOIN nodes n ON n.id = v.node
                 WHERE v.id = ?1 AND v.node = ?2";
    let (object, size, fork, rev, is_package) = db
        .query_row(query, (version, node), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
    Ok(Contents { object, size, fork, parts: uses_at(db, node, Some(rev))?, new: vec![], is_package })
}

fn prune_versions(db: &Connection, node: &str, keep: usize) -> Result<()> {
    let mut old = db.prepare_cached(
        "DELETE FROM versions WHERE node = ?1 AND id != (SELECT version FROM nodes WHERE id = ?1)
         AND id NOT IN (SELECT id FROM versions WHERE node = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2)
         RETURNING object",
    )?;
    let mut objects: Vec<String> =
        old.query_map((node, keep as i64), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    if objects.is_empty() {
        return Ok(());
    }
    let mut old = db.prepare_cached(
        "DELETE FROM uses WHERE node = ?1 AND until <= (SELECT min(rev) FROM versions WHERE node = ?1) RETURNING object",
    )?;
    for object in old.query_map([node], |r| r.get(0))? {
        objects.push(object?);
    }
    release(db, &objects)
}

#[derive(Debug, Serialize)]
pub struct Version {
    pub id: String,
    pub size: u64,
    pub created: i64,
    pub by: Option<String>,
    pub current: bool,
    /// On which line of the timeline it is.
    #[serde(skip)]
    line: Option<i64>,
}

pub fn versions(db: &Connection, access: &Access, id: &str) -> Result<Vec<Version>> {
    with_past(db, access, id)?;
    let mut query = db.prepare_cached(
        "SELECT v.id, v.size, v.created_at, coalesce(u.name, f.name), v.id = n.version, v.line FROM versions v
         JOIN nodes n ON n.id = v.node LEFT JOIN users u ON u.id = v.created_by LEFT JOIN former f ON f.id = v.created_by
         WHERE v.node = ?1 ORDER BY v.created_at DESC, v.rowid DESC",
    )?;
    let rows = query.query_map([id], |r| {
        Ok(Version { id: r.get(0)?, size: r.get(1)?, created: r.get(2)?, by: r.get(3)?, current: r.get(4)?, line: r.get(5)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Makes an old version the current one, as a new version of its own. What the
/// file was like at the time comes back too.
pub fn restore_version(
    db: &Connection, access: &Access, user: &User, id: &str, version: &str, keep: usize,
) -> Result<Item> {
    editable(db, access, id)?;
    let contents = contents_of_version(db, id, version)?;
    // Not known of versions from before the server kept it.
    let query = "SELECT executable, attributes, created_at FROM versions WHERE id = ?1";
    let (executable, attributes, then): (Option<bool>, Option<String>, i64) =
        db.query_row(query, [version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if let Some(executable) = executable {
        let query = "UPDATE nodes SET executable = ?2, attributes = ?3, meta_rev = ?4 WHERE id = ?1";
        db.execute(query, (id, executable, attributes, next_seq(db)?))?;
    }
    put_version(db, access, id, &contents, user, None, Source::Old(then))?;
    prune_versions(db, id, keep)?;
    item(db, access, id)
}

/// The size of one of the objects in a package, or of a file's resource fork.
/// Those of earlier versions too, so that a download can finish though someone
/// saves meanwhile. Only a manifest names them, which `contents` keeps from
/// those who may not see the past.
pub fn part(db: &Connection, access: &Access, id: &str, object: &str) -> Result<u64> {
    item(db, access, id)?;
    let query = "SELECT o.size FROM uses u JOIN objects o ON o.id = u.object WHERE u.node = ?1 AND u.object = ?2 LIMIT 1";
    Ok(db.prepare_cached(query)?.query_row((id, object), |r| r.get(0))?)
}

/// The fork of a file's current version.
pub fn fork(db: &Connection, access: &Access, id: &str) -> Result<(Item, String)> {
    let item = item(db, access, id)?;
    let query = "SELECT v.fork FROM nodes n JOIN versions v ON v.id = n.version WHERE n.id = ?1";
    let fork: Option<String> = db.query_row(query, [id], |r| r.get(0))?;
    Ok((item, fork.ok_or(Error::NotFound)?))
}

/// The object to read for a file, or a package's manifest, and its item.
/// `version` is for an old one.
pub fn contents(db: &Connection, access: &Access, id: &str, version: Option<&str>) -> Result<(Item, String, u64)> {
    let item = item(db, access, id)?;
    if !matches!(item.kind, Kind::File | Kind::Package) {
        return Err(Error::Invalid("Only a file has contents.".into()));
    }
    if !item.past && version.is_some() {
        let current = db.query_row("SELECT version FROM nodes WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0))?;
        if current.as_deref() != version {
            with_past(db, access, id)?;
        }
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
        "INSERT INTO nodes (id, space, zone, parent, name, name_key, kind, seq, created_at, modified_at)
         VALUES (?1, ?1, ?1, NULL, ?2, ?3, 'folder', ?4, ?5, ?5)",
        (&id, &name, name_key(&name), next_seq(db)?, now),
    )?;
    Ok(id)
}

pub fn rename_space(db: &Connection, id: &str, name: &str) -> Result<()> {
    let name = clean_name(name)?;
    let changed = db.execute(
        "UPDATE nodes SET name = ?2, name_key = ?3, meta_rev = ?4, seq = ?4 WHERE id = ?1 AND parent IS NULL",
        (id, &name, name_key(&name), next_seq(db)?),
    )?;
    if changed == 0 { Err(Error::NotFound) } else { Ok(()) }
}

pub fn delete_space(db: &Connection, id: &str) -> Result<()> {
    let owner: Option<String> = db.query_row("SELECT owner FROM spaces WHERE id = ?1", [id], |r| r.get(0))?;
    if owner.is_some() {
        return Err(Error::Forbidden("A personal space goes with its owner."));
    }
    delete_tree(db, id)?;
    db.execute("DELETE FROM spaces WHERE id = ?1", [id])?;
    Ok(())
}

// MARK: - Housekeeping

/// Deletes what has been in the trash since before `before`.
pub fn empty_old_trash(db: &Connection, before: i64) -> Result<usize> {
    let mut query = db.prepare("SELECT id FROM nodes WHERE trashed_at < ?1")?;
    let old: Vec<String> = query.query_map([before], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    for id in &old {
        // One may have been inside another, and gone with it.
        if db.prepare_cached("SELECT 1 FROM nodes WHERE id = ?1")?.exists([id])? {
            log_deletion(db, &By::server(), id)?.because("trash_days").save(db)?;
            links::end_in(db, &By::server(), id)?;
        }
        delete_tree(db, id)?;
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
        db.execute("DELETE FROM keeps WHERE keep IS NULL AND seq <= ?1", [from])?;
        db::set_meta(db, "tombstones_from", &from.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    pub struct World {
        _dir: tempfile::TempDir, // goes with it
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
                            "INSERT INTO users VALUES (?1, ?1, ?2, '', '[\"team\"]', 0, 0, 0)",
                            (&user.id, &user.name),
                        )?;
                    }
                    let own = create_space(tx, "Ann", Some("ann"), None)?;
                    create_space(tx, "Bob", Some("bob"), None)?;
                    let team = create_space(tx, "Team", None, Some(1000))?;
                    tx.execute("INSERT INTO grants VALUES (?1, 'group', 'team', 'editor', 0, NULL)", [&team])?;
                    Ok((own, team))
                })
                .unwrap();
            Self { _dir: dir, db, ann, bob, own, team }
        }

        pub fn as_user<T>(&self, user: &User, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.db.run_blocking(|tx| work(tx, &Access::of(tx, user)?))
        }

        pub fn ann<T>(&self, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.as_user(&self.ann, work)
        }

        pub fn bob<T>(&self, work: impl FnOnce(&Connection, &Access) -> Result<T>) -> Result<T> {
            self.as_user(&self.bob, work)
        }

        pub fn put(&self, user: &User, size: u64, to: Commit) -> Result<Committed> {
            self.put_as(user, &new_id(), &format!("{size}"), size, to)
        }

        /// `what` it holds, for telling it from others.
        pub fn put_as(&self, user: &User, key: &str, what: &str, size: u64, to: Commit) -> Result<Committed> {
            let new = NewObject { id: new_id(), size, hash: Some(content_hash([what.as_bytes()])) };
            self.as_user(user, |db, a| {
                if let Some(done) = answered(db, a, key)? {
                    return Ok(done);
                }
                uploaded(db, user, &new)?;
                commit(db, a, user, key, &Contents::of_file(new), &to, 3)
            })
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

    /// As when all of it has arrived.
    pub fn uploaded(db: &Connection, user: &User, new: &NewObject) -> Result<()> {
        let sql = "INSERT INTO uploads (id, user, size, created_at, hash, state) VALUES (?1, ?2, ?3, 0, ?4, 1)";
        db.execute(sql, (&new.id, &user.id, new.size, &new.hash))?;
        Ok(())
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
        assert!(matches!(w.bob(|db, a| delete(db, a, &file.id, None, None, true)), Err(Error::NotFound)));
        assert!(matches!(w.put(&w.bob, 1, at(&w.own, "x")), Err(Error::NotFound)));
        assert!(matches!(w.put(&w.bob, 1, over(&file, file.content_rev)), Err(Error::NotFound)));
        assert!(w.bob(|db, a| search(db, a, "diary", 9)).unwrap().is_empty());
        assert_eq!(w.ann(|db, a| search(db, a, "DIA txt", 9)).unwrap().len(), 1);
        // Nor can a move carry something of his into it, or hers out to him.
        let shared = w.file(&w.team, "plan");
        assert!(matches!(w.bob(|db, a| update(db, a, &shared.id, &into(&w.own))), Err(Error::NotFound)));
    }

    #[test]
    fn viewers_see_what_is_there_now() {
        let w = World::new();
        let set = |sql: &str| _ = w.db.run_blocking(|tx| Ok(tx.execute(sql, ())?)).unwrap();
        let let_them = |yes: bool| w.db.run_blocking(|tx| let_viewers_see_past(tx, yes)).unwrap();
        fn no<T>(answer: Result<T>) -> bool {
            matches!(answer, Err(Error::Forbidden(_)))
        }
        fn gone<T>(answer: Result<T>) -> bool {
            matches!(answer, Err(Error::NotFound))
        }
        let (folder, file) = (w.folder(&w.team, "d"), w.file(&w.team, "plan"));
        let (inside, anns, bobs) = (w.file(&folder.id, "in"), w.file(&w.team, "anns"), w.file(&w.team, "bobs"));
        let file = w.put(&w.ann, 11, over(&file, file.content_rev)).unwrap().item;
        let [now, old] = &w.ann(|db, a| versions(db, a, &file.id)).unwrap()[..] else { panic!() };
        w.ann(|db, a| update(db, a, &anns.id, &trashed(true))).unwrap();
        w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        w.bob(|db, a| update(db, a, &bobs.id, &trashed(true))).unwrap();
        assert_eq!(w.bob(all_trash).unwrap().len(), 3);
        let editor = w.bob(cursor).unwrap();

        set("UPDATE grants SET role = 'viewer'");
        assert!(!w.bob(|db, a| item(db, a, &file.id)).unwrap().past && w.ann(|db, a| item(db, a, &w.own)).unwrap().past);
        assert!(no(w.bob(|db, a| versions(db, a, &file.id))));
        assert!(no(w.bob(|db, a| timeline::timeline(db, a, &file.id, None, 9, true))));
        assert!(no(w.bob(|db, a| history::moments(db, a, &file.id))) && no(w.bob(|db, a| history::moments(db, a, &w.team))));
        assert!(no(w.bob(|db, a| history::moment(db, a, &w.team, crate::db::now()))));
        assert!(no(w.bob(|db, a| contents(db, a, &file.id, Some(&old.id)))) && no(w.bob(|db, a| picture(db, a, &file.id, Some(&old.id)))));
        // The one of now can be asked for by name, too.
        for version in [None, Some(&*now.id)] {
            assert_eq!(w.bob(|db, a| contents(db, a, &file.id, version)).unwrap().2, 11);
        }
        // Nothing of the trash, not even by its ID, and nothing in it.
        assert!(w.bob(all_trash).unwrap().is_empty() && w.bob(trash).unwrap().is_empty());
        for id in [&anns.id, &bobs.id, &folder.id, &inside.id] {
            assert!(gone(w.bob(|db, a| item(db, a, id))));
        }
        assert!(gone(w.bob(|db, a| contents(db, a, &inside.id, None))) && gone(w.bob(|db, a| children(db, a, &folder.id, None, 9))));
        assert_eq!(w.bob(|db, a| deletions(db, a, 0)).unwrap().files, 0);
        assert_eq!(w.bob(|db, a| undo_deletions(db, a, 0, None)).unwrap(), 0);
        // His Mac takes what he threw away out of its Trash, and gets it back.
        for limit in [1, 2, 100] {
            let (changed, deleted) = follow(&w, &w.bob, editor.clone(), limit);
            assert!(deleted.contains(&bobs.id) && changed.contains(&file.id) && !changed.contains(&bobs.id));
        }
        let viewer = w.bob(cursor).unwrap();
        set("UPDATE grants SET role = 'editor'");
        assert!(follow(&w, &w.bob, viewer.clone(), 100).0.contains(&bobs.id));
        assert_eq!(w.bob(trash).unwrap().len(), 1);

        // The setting changes it for all who view, and their Macs hear of it.
        set("UPDATE grants SET role = 'viewer'");
        let_them(true);
        assert!(follow(&w, &w.bob, viewer, 100).0.contains(&file.id));
        assert!(w.bob(|db, a| item(db, a, &file.id)).unwrap().past);
        assert_eq!(w.bob(|db, a| versions(db, a, &file.id)).unwrap().len(), 2);
        assert_eq!(w.bob(all_trash).unwrap().len(), 3);
        assert!(!w.bob(|db, a| history::moments(db, a, &w.team)).unwrap().is_empty());
        let_them(false);
        assert!(no(w.bob(|db, a| versions(db, a, &file.id))));
    }

    #[test]
    fn who_views_a_folder_sees_the_past_of_one_inside_that_they_change() {
        let w = World::new();
        let (outer, was_mine) = (w.folder(&w.own, "outer"), w.file(&w.team, "moved"));
        let inner = w.folder(&outer.id, "inner");
        let bob = |role| (sharing::Principal { kind: "user".into(), principal: "bob".into() }, Some(role));
        for (folder, (to, role)) in [(&outer, bob(Role::Viewer)), (&inner, bob(Role::Editor))] {
            w.ann(|db, a| sharing::share(db, a, &folder.id, &to, role)).unwrap();
        }
        let gone = w.file(&inner.id, "x");
        w.ann(|db, a| update(db, a, &gone.id, &trashed(true))).unwrap();
        assert_eq!(w.bob(all_trash).unwrap().len(), 1);
        assert!(w.bob(|db, a| history::moments(db, a, &inner.id)).is_ok());
        assert!(matches!(w.bob(|db, a| history::moments(db, a, &outer.id)), Err(Error::Forbidden(_))));
        // The past of a folder he changes, with something that is now where he
        // may only view: he isn't told that it was deleted there.
        let then = crate::db::now();
        std::thread::sleep(std::time::Duration::from_millis(5));
        w.ann(|db, a| update(db, a, &was_mine.id, &into(&outer.id))).unwrap();
        let listed = || w.bob(|db, a| history::moment(db, a, &w.team, then)).unwrap().items.len();
        assert_eq!(listed(), 1);
        w.ann(|db, a| update(db, a, &was_mine.id, &trashed(true))).unwrap();
        assert_eq!(listed(), 0);
    }

    #[test]
    fn viewers_only_view() {
        let w = World::new();
        let file = w.file(&w.team, "plan");
        w.db.run_blocking(|tx| Ok(tx.execute("UPDATE grants SET role = 'viewer'", ())?)).unwrap();
        assert_eq!(w.bob(|db, a| item(db, a, &file.id)).unwrap().role, Role::Viewer);
        assert!(matches!(w.bob(|db, a| update(db, a, &file.id, &trashed(true))), Err(Error::Forbidden(_))));
        assert!(matches!(w.bob(|db, a| delete(db, a, &file.id, None, None, true)), Err(Error::Forbidden(_))));
        assert!(matches!(w.put(&w.bob, 1, over(&file, file.content_rev)), Err(Error::Forbidden(_))));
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
        // As APFS does, and as `to_lowercase` alone wouldn't.
        for (one, two) in [("Straße", "STRASSE"), ("ΟΔΟΣ", "οδος"), ("ſ", "s"), ("ﬁ", "FI"), ("ᲀ", "в")] {
            assert_eq!(name_key(one), name_key(two), "{one} {two}");
        }
        assert_ne!(name_key("ı"), name_key("i"));
        // The limit is in units of UTF-16.
        w.file(&w.own, &"é".repeat(255));
        let long = Commit { on_conflict: OnConflict::Rename, ..at(&w.own, &"é".repeat(255)) };
        assert_eq!(w.put(&w.ann, 1, long).unwrap().item.name, format!("{} 2", "é".repeat(253)));
        for bad in ["", ".", "..", "a/b", "a\0b", &"x".repeat(256), &"😀".repeat(128)] {
            assert!(matches!(w.put(&w.ann, 1, at(&w.own, bad)), Err(Error::Invalid(_))), "{bad:?}");
        }
    }

    #[test]
    fn a_stale_save_keeps_both_versions() {
        let w = World::new();
        let file = w.file(&w.team, "notes.txt");
        let look = Patch { executable: Some(true), details: Details { created: Some(7), modified: None, attributes: Some("tags".into()), label: None }, ..Patch::default() };
        w.ann(|db, a| update(db, a, &file.id, &look)).unwrap();
        let first = w.put(&w.ann, 20, over(&file, file.content_rev)).unwrap();
        assert!(first.item.content_rev > file.content_rev && first.item.size == 20);
        // He also meant to rename it: his own, that is.
        let stale = Commit { name: Some("ideas.txt".into()), ..over(&file, file.content_rev) };
        let key = new_id();
        let second = w.put_as(&w.bob, &key, "30", 30, stale).unwrap();
        assert_eq!((second.item.content_rev, second.item.size), (first.item.content_rev, 20), "Ann's stays");
        assert_eq!(second.item.name, "notes.txt");
        let copy = second.conflict_copy.unwrap();
        assert!(copy.name.starts_with("ideas (Bob’s conflicted copy ") && copy.name.ends_with(").txt"), "{}", copy.name);
        assert_eq!((copy.size, copy.executable, copy.created, copy.attributes.as_deref()), (30, true, 7, Some("tags")));
        // He didn't hear that, and asks again.
        let again = w.put_as(&w.bob, &key, "30", 30, over(&file, file.content_rev)).unwrap();
        assert_eq!((again.item.id, again.conflict_copy.unwrap().id), (file.id.clone(), copy.id));
        assert_eq!(w.names(&w.team).len(), 2);
        // Saving what is there already is no conflict.
        let same = w.put(&w.bob, 20, over(&file, file.content_rev)).unwrap();
        assert!(same.conflict_copy.is_none() && same.item.content_rev == first.item.content_rev);
        assert_eq!(w.ann(|db, a| versions(db, a, &file.id)).unwrap().len(), 2);
    }

    #[test]
    fn a_restore_leaves_the_revisions_of_what_is_in_the_backup() {
        let w = World::new();
        let file = w.file(&w.own, "notes");
        let seen = |f: &Item| w.ann(|db, a| item(db, a, &f.id)).map(|i| (i.content_rev, i.meta_rev)).unwrap();
        w.db.run_blocking(|db| Ok(db::restored(db)?)).unwrap();
        assert_eq!(seen(&file), (file.content_rev, file.meta_rev));
        let edit = w.put(&w.ann, 11, over(&file, file.content_rev)).unwrap();
        assert!(edit.conflict_copy.is_none(), "nobody else changed it");
        assert!(edit.item.content_rev > 1 << 52);
        // A backup of the restored database is restored in turn.
        let later = w.file(&w.own, "later");
        w.db.run_blocking(|db| Ok(db::restored(db)?)).unwrap();
        assert_eq!(seen(&edit.item), (edit.item.content_rev, edit.item.meta_rev));
        assert_eq!(seen(&later), (later.content_rev, later.meta_rev));
    }

    #[test]
    fn offline_write_from_another_restore_becomes_a_conflict() {
        let w = World::new();
        let file = w.file(&w.own, "notes");
        // Run the same first operation twice from an identical snapshot.
        let first = w.db.run_blocking(|db| {
            db.execute_batch("SAVEPOINT branch")?;
            db::restored(db)?;
            let a = Access::of(db, &w.ann)?;
            let new = NewObject { id: new_id(), size: 12, hash: None };
            uploaded(db, &w.ann, &new)?;
            let base = item(db, &a, &file.id)?.content_rev;
            let saved = commit(db, &a, &w.ann, &new_id(), &Contents::of_file(new), &over(&file, base), 3)?;
            db.execute_batch("ROLLBACK TO branch; RELEASE branch")?;
            db::restored(db)?;
            Ok(saved.item.content_rev)
        }).unwrap();
        let base = w.ann(|db, a| item(db, a, &file.id)).unwrap().content_rev;
        let second = w.put(&w.ann, 13, over(&file, base)).unwrap().item;
        assert_ne!(first, second.content_rev);
        let offline = w.put(&w.ann, 14, over(&file, first)).unwrap();
        assert_eq!(offline.item.content_rev, second.content_rev);
        assert_eq!(offline.conflict_copy.unwrap().size, 14);
    }

    #[test]
    fn versions_are_kept_restored_and_pruned() {
        let w = World::new();
        let file = w.file(&w.own, "f");
        for size in 11..16 {
            let now = w.ann(|db, a| item(db, a, &file.id)).unwrap();
            w.put(&w.ann, size, over(&file, now.content_rev)).unwrap();
            let tag = Patch { executable: Some(size == 13), details: Details { attributes: Some(format!("{size}")), ..Details::default() }, ..Patch::default() };
            w.ann(|db, a| update(db, a, &file.id, &tag)).unwrap();
        }
        let sizes = |v: Vec<Version>| v.iter().map(|v| v.size).collect::<Vec<_>>();
        let list = w.ann(|db, a| versions(db, a, &file.id)).unwrap();
        let oldest = list.last().unwrap().id.clone();
        assert_eq!(sizes(list), [15, 14, 13]);
        assert_eq!(w.db.run_blocking(|tx| dropped_objects(tx, i64::MAX)).unwrap().len(), 3);
        let restored = w.ann(|db, a| restore_version(db, a, &w.ann, &file.id, &oldest, 3)).unwrap();
        assert_eq!((restored.size, restored.executable, restored.attributes.as_deref()), (13, true, Some("13")));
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
    fn trash_in_a_shared_space_shows_to_all_on_the_web() {
        let w = World::new();
        let file = w.file(&w.team, "f");
        let since = w.bob(cursor).unwrap();
        w.ann(|db, a| update(db, a, &file.id, &trashed(true))).unwrap();
        assert_eq!(w.ann(trash).unwrap().len(), 1);
        assert!(w.bob(trash).unwrap().is_empty());
        assert_eq!(w.bob(|db, a| changes(db, a, &since, 9)).unwrap().deleted, std::slice::from_ref(&file.id));
        let seen = w.bob(all_trash).unwrap();
        assert_eq!((seen.len(), seen[0].by.as_deref(), seen[0].mine), (1, Some("Ann"), false));
        assert!(w.ann(all_trash).unwrap()[0].mine);
        // He can put it back, but not end it.
        assert!(matches!(w.bob(|db, a| delete(db, a, &file.id, None, None, true)), Err(Error::Forbidden(_))));
        w.bob(|db, a| update(db, a, &file.id, &trashed(false))).unwrap();
        assert_eq!(w.bob(|db, a| changes(db, a, &since, 9)).unwrap().changed.len(), 1);
    }

    #[test]
    fn replace_checks_the_item_name_and_both_revisions() {
        let w = World::new();
        let a = w.file(&w.team, "notes");
        let replace = |seen: &Item| Commit {
            on_conflict: OnConflict::Replace,
            replacing: Some(seen.id.clone()),
            base: Some(seen.content_rev),
            seen: Some(seen.meta_rev),
            ..at(&w.team, "notes")
        };
        let newer = w.put(&w.bob, 20, over(&a, a.content_rev)).unwrap().item;
        assert!(matches!(w.put(&w.ann, 1, replace(&a)), Err(Error::NameTaken(_))));
        let rename = |name: &str| w.bob(|db, x| update(db, x, &a.id, &Patch { name: Some(name.into()), ..Patch::default() })).unwrap();
        rename("Notes");
        assert!(matches!(w.put(&w.ann, 1, replace(&newer)), Err(Error::NameTaken(_))));
        rename("moved");
        assert!(matches!(w.put(&w.ann, 1, replace(&newer)), Err(Error::Changed)));
        let other = w.file(&w.team, "notes");
        assert!(matches!(w.put(&w.ann, 1, replace(&newer)), Err(Error::NameTaken(_))));
        assert_eq!(w.ann(|db, x| item(db, x, &other.id)).unwrap().content_rev, other.content_rev);
        let done = w.put(&w.ann, 1, replace(&other)).unwrap().item;
        assert_eq!((done.id, done.size), (other.id, 1));
    }

    #[test]
    fn patches_cannot_trash_a_new_save_or_overwrite_another_link_target() {
        let w = World::new();
        let file = w.file(&w.team, "notes");
        let observed = |i: &Item| Patch { base: Some(i.content_rev), seen: Some(i.meta_rev), ..Patch::default() };
        w.put(&w.bob, 20, over(&file, file.content_rev)).unwrap();
        let trash = Patch { trashed: Some(true), ..observed(&file) };
        assert!(matches!(w.ann(|db, x| update(db, x, &file.id, &trash)), Err(Error::Changed)));
        let link = w.ann(|db, x| create_link(db, x, &w.team, "link", "a", &Details::default())).unwrap();
        let retarget = |to: &str| Patch { target: Some(to.into()), ..observed(&link) };
        w.bob(|db, x| update(db, x, &link.id, &retarget("b"))).unwrap();
        assert!(matches!(w.ann(|db, x| update(db, x, &link.id, &retarget("c"))), Err(Error::Changed)));
        assert_eq!(w.ann(|db, x| item(db, x, &link.id)).unwrap().target.as_deref(), Some("b"));
        assert_eq!(w.names(&w.team).len(), 2);
    }

    #[test]
    fn stale_child_delete_should_be_recoverable() {
        let w = World::new();
        let folder = w.folder(&w.own, "Reports");
        let file = w.file(&folder.id, "notes");
        let change = |yes| w.ann(|db, a| update(db, a, &folder.id, &trashed(yes))).unwrap();
        let first = change(true);
        let remove = |i: &Item, seen| w.ann(|db, a| delete(db, a, &i.id, Some(i.content_rev), seen, false)).unwrap().1;
        for _ in 0..2 {
            assert_eq!(remove(&file, Some(file.meta_rev)), Deleted::Before);
        }
        change(false);
        assert_eq!(w.names(&folder.id), ["notes"]);
        let second = change(true);
        assert_eq!(remove(&first, None), Deleted::Before);
        assert_eq!(remove(&first, Some(first.meta_rev)), Deleted::Before);
        assert_eq!(remove(&second, Some(second.meta_rev)), Deleted::ForGood);
    }

    #[test]
    fn replay_should_identify_committed_revision() {
        let w = World::new();
        let file = w.file(&w.team, "notes");
        let saved = w.put_as(&w.ann, "retry", "first", 5, over(&file, file.content_rev)).unwrap().item;
        let replay = || w.ann(|db, a| answered(db, a, "retry")).unwrap().unwrap();
        w.bob(|db, a| update(db, a, &file.id, &Patch { name: Some("next".into()), ..Patch::default() })).unwrap();
        assert!(!replay().refresh);
        assert_eq!(replay().item.name, "next");
        let later = w.put(&w.bob, 6, over(&saved, saved.content_rev)).unwrap().item;
        let receipt = replay();
        assert!(receipt.refresh);
        assert_eq!(receipt.item.content_rev, saved.content_rev);
        assert_eq!((receipt.item.hash, receipt.item.size), (saved.hash, 5));
        let next = w.put(&w.ann, 7, over(&file, receipt.item.content_rev)).unwrap();
        assert!(next.conflict_copy.is_some());
        assert_eq!(next.item.content_rev, later.content_rev);
        w.ann(|db, a| update(db, a, &file.id, &trashed(true))).unwrap();
        assert!(replay().item.trashed.is_some());
        w.ann(|db, a| delete(db, a, &file.id, None, None, true)).unwrap();
        assert!(matches!(w.ann(|db, a| answered(db, a, "retry")), Err(Error::NotFound)));
    }

    #[test]
    fn deleting_at_once_leaves_a_way_back() {
        let w = World::new();
        let long_ago = || _ = w.db.run_blocking(|tx| Ok(tx.execute("UPDATE places SET since = 1", ())?)).unwrap();
        let folder = w.folder(&w.team, "d");
        let (old, passing) = (w.file(&folder.id, "old"), w.file(&w.team, "passing"));
        let since = w.ann(cursor).unwrap();
        let gone = |item: &Item| w.ann(|db, a| delete(db, a, &item.id, None, None, false)).unwrap().1;
        assert_eq!(gone(&passing), Deleted::Quietly);
        // Bob adds to the folder, which Ann's Mac hasn't heard of.
        let new = w.put(&w.bob, 1, at(&folder.id, "new")).unwrap().item;
        assert_eq!(gone(&folder), Deleted::Quietly);
        assert_eq!(gone(&folder), Deleted::Before, "asked again");
        assert_eq!(gone(&new), Deleted::Before);
        assert!(w.names(&w.team).is_empty() && w.ann(trash).unwrap().is_empty());
        let mut deleted = w.ann(|db, a| changes(db, a, &since, 9)).unwrap().deleted;
        deleted.sort();
        let mut expected = [&passing, &folder, &old, &new].map(|item| item.id.clone());
        expected.sort();
        assert_eq!(deleted, expected);
        assert!(w.ann(|db, a| item(db, a, &folder.id)).unwrap().hidden);
        assert_eq!(w.bob(all_trash).unwrap().len(), 2);
        w.bob(|db, a| update(db, a, &folder.id, &trashed(false))).unwrap();
        assert_eq!(w.names(&folder.id), ["new", "old"]);
        // One file of some age, and one with other contents by now.
        long_ago();
        w.put(&w.bob, 2, over(&new, new.content_rev)).unwrap();
        let stale = w.ann(|db, a| delete(db, a, &new.id, Some(new.content_rev), None, false));
        assert!(matches!(stale, Err(Error::Changed)));
        assert_eq!(gone(&old), Deleted::Quietly);
        // Already in the trash, but this Mac doesn't know: Bob did it, or Ann
        // on another Mac.
        let theirs = w.file(&w.team, "theirs");
        w.bob(|db, a| update(db, a, &theirs.id, &trashed(true))).unwrap();
        assert_eq!(gone(&theirs), Deleted::Before);
        let known = w.ann(|db, a| item(db, a, &new.id)).unwrap();
        let binned = w.ann(|db, a| update(db, a, &new.id, &trashed(true))).unwrap();
        let seen = |item: &Item| w.ann(|db, a| delete(db, a, &item.id, None, Some(item.meta_rev), false)).unwrap().1;
        assert_eq!(seen(&known), Deleted::Before);
        // What Ann threw away earlier stays hers when Bob deletes the folder.
        let (outer, inner) = (w.folder(&w.team, "outer"), w.file(&w.team, "inner"));
        w.ann(|db, a| update(db, a, &inner.id, &into(&outer.id))).unwrap();
        w.ann(|db, a| update(db, a, &inner.id, &trashed(true))).unwrap();
        w.bob(|db, a| update(db, a, &outer.id, &trashed(true))).unwrap();
        w.bob(|db, a| delete(db, a, &outer.id, None, None, true)).unwrap();
        let back = w.ann(|db, a| update(db, a, &inner.id, &trashed(false))).unwrap();
        assert_eq!(back.parent.as_deref(), Some(&*w.team));
        // From the trash, it is for good.
        assert_eq!(seen(&binned), Deleted::ForGood);
    }

    #[test]
    fn saving_to_something_in_the_trash_brings_it_back() {
        let w = World::new();
        let folder = w.folder(&w.team, "d");
        let (a, b) = (w.file(&folder.id, "a"), w.file(&w.team, "b"));
        w.ann(|db, x| update(db, x, &folder.id, &trashed(true))).unwrap();
        w.ann(|db, x| update(db, x, &b.id, &trashed(true))).unwrap();
        w.file(&w.team, "b");
        for (file, name) in [(&a, "a"), (&b, "b 2")] {
            let saved = w.put(&w.bob, 20, over(file, file.content_rev)).unwrap().item;
            assert_eq!((saved.parent.as_deref(), saved.name.as_str(), saved.trashed), (Some(&*w.team), name, None));
        }
        // Unless it is there on that Mac too.
        w.ann(|db, x| update(db, x, &a.id, &trashed(true))).unwrap();
        let saved = w.put(&w.ann, 30, Commit { trashed: true, ..over(&a, w.ann(|db, x| item(db, x, &a.id)).unwrap().content_rev) }).unwrap();
        assert!(saved.item.trashed.is_some() && saved.item.size == 30);
    }

    #[test]
    fn immediate_deletes_are_recoverable_across_the_alert_threshold() {
        let w = World::new();
        let folder = w.folder(&w.own, "fresh");
        let files: Vec<_> = (1..=501).map(|i| w.file(&folder.id, &i.to_string())).collect();
        w.ann(|db, a| {
            for (i, file) in files.iter().enumerate() {
                assert_eq!(delete(db, a, &file.id, Some(file.content_rev), Some(file.meta_rev), false)?.1, Deleted::Quietly);
                if i >= 498 {
                    assert_eq!(deletions(db, a, 0)?.files, i + 1);
                }
            }
            assert_eq!(undo_deletions(db, a, 0, None)?, 501);
            db.execute("UPDATE places SET since = 1", ())?;
            assert_eq!(delete(db, a, &folder.id, None, None, false)?.1, Deleted::Quietly);
            assert_eq!(deletions(db, a, 0)?.files, 501);
            assert_eq!(undo_deletions(db, a, 0, None)?, 1);
            Ok(())
        }).unwrap();
        assert_eq!(w.ann(|db, a| children(db, a, &folder.id, None, 502)).unwrap().items.len(), 501);
    }

    #[test]
    fn many_deletions_can_be_taken_back() {
        let w = World::new();
        let folder = w.folder(&w.own, "d");
        let inner = w.folder(&folder.id, "e");
        for name in ["1", "2", "3"] {
            w.file(&inner.id, name);
        }
        let (alone, others) = (w.file(&w.own, "alone"), w.file(&w.team, "others"));
        let since = now() - 1;
        w.bob(|db, a| update(db, a, &others.id, &trashed(true))).unwrap();
        w.ann(|db, a| update(db, a, &alone.id, &trashed(true))).unwrap();
        w.ann(|db, a| delete(db, a, &folder.id, None, None, false)).unwrap();
        assert_eq!(w.ann(|db, a| deletions(db, a, since)).unwrap().files, 4);
        assert_eq!(w.ann(|db, a| deletions(db, a, now())).unwrap().files, 0);
        assert_eq!(w.ann(|db, a| undo_deletions(db, a, since, Some(since))).unwrap(), 0, "all went later");
        assert_eq!(w.ann(|db, a| undo_deletions(db, a, since, None)).unwrap(), 2);
        assert_eq!((w.names(&w.own), w.names(&inner.id).len()), (vec!["alone".to_owned(), "d".to_owned()], 3));
        assert!(w.names(&w.team).is_empty());
    }

    #[test]
    fn a_link_is_kept_as_text() {
        let w = World::new();
        let make = |name: &str, target: &str| w.ann(|db, a| create_link(db, a, &w.own, name, target, &Details::default()));
        let link = make("l", "../../etc/passwd").unwrap();
        assert_eq!((link.kind, link.target.as_deref()), (Kind::Link, Some("../../etc/passwd")));
        assert!(matches!(make("L", "x"), Err(Error::NameTaken(_))));
        assert!(matches!(make("m", ""), Err(Error::Invalid(_))));
        assert!(matches!(w.ann(|db, a| contents(db, a, &link.id, None)), Err(Error::Invalid(_))));
        let turned = Patch { target: Some("there".into()), ..Patch::default() };
        let turned = w.ann(|db, a| update(db, a, &link.id, &turned)).unwrap();
        assert!(turned.target.as_deref() == Some("there") && turned.content_rev > link.content_rev);
        assert!(matches!(w.ann(|db, a| children(db, a, &link.id, None, 9)), Err(Error::Invalid(_))));
    }

    #[test]
    fn a_resource_fork_is_part_of_the_contents() {
        let w = World::new();
        let save = |what: &str, fork: Option<&str>, to: Commit| {
            let new = |what: &str| NewObject { id: new_id(), size: 10, hash: Some(content_hash([what.as_bytes()])) };
            let contents = Contents::of_file(new(what)).with_fork(fork.map(new));
            w.ann(|db, a| {
                contents.new.iter().try_for_each(|new| uploaded(db, &w.ann, new))?;
                commit(db, a, &w.ann, &new_id(), &contents, &to, 2)
            })
            .unwrap()
            .item
        };
        let with = save("x", Some("fork"), at(&w.team, "f"));
        assert!(with.size == 10 && with.fork.is_some() && w.ann(|db, a| fork(db, a, &with.id)).is_ok());
        let without = save("x", None, over(&with, with.content_rev));
        assert!(without.content_rev > with.content_rev && without.fork.is_none());
        let first = w.ann(|db, a| versions(db, a, &with.id)).unwrap()[1].id.clone();
        let back = w.ann(|db, a| restore_version(db, a, &w.ann, &with.id, &first, 2)).unwrap();
        assert_eq!(back.fork, with.fork);
    }

    #[test]
    fn a_version_keeps_what_its_file_was_like() {
        let w = World::new();
        let like = |executable: bool, tags: &str, to: Commit| {
            let details = Details { attributes: Some(tags.into()), ..Details::default() };
            Commit { executable: Some(executable), details, ..to }
        };
        let one = w.put(&w.ann, 1, like(false, "a", at(&w.own, "f"))).unwrap().item;
        w.put(&w.ann, 2, like(true, "b", over(&one, one.content_rev))).unwrap();
        let first = w.ann(|db, a| versions(db, a, &one.id)).unwrap()[1].id.clone();
        let back = w.ann(|db, a| restore_version(db, a, &w.ann, &one.id, &first, 9)).unwrap();
        assert_eq!((back.executable, back.attributes.as_deref()), (false, Some("a")));
    }

    #[test]
    fn what_is_being_removed_cannot_be_saved() {
        let w = World::new();
        let new = NewObject { id: new_id(), size: 1, hash: None };
        let saved = w.ann(|db, a| {
            uploaded(db, &w.ann, &new)?;
            db.execute("UPDATE uploads SET state = 2", ())?;
            commit(db, a, &w.ann, &new_id(), &Contents::of_file(new.clone()), &at(&w.own, "f"), 2)
        });
        assert!(matches!(saved, Err(Error::Unavailable(_))));
    }

    #[test]
    fn a_folder_cannot_go_inside_itself() {
        let w = World::new();
        let a = w.folder(&w.own, "a");
        let b = w.folder(&a.id, "b");
        assert!(matches!(w.ann(|db, x| update(db, x, &a.id, &into(&b.id))), Err(Error::Cycle)));
        assert!(matches!(w.ann(|db, x| update(db, x, &a.id, &into(&a.id))), Err(Error::Cycle)));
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
        let small = w.file(&w.own, "small");
        let grown = Commit { parent: Some(w.team.clone()), ..over(&small, small.content_rev) };
        assert!(matches!(w.put(&w.ann, 1001, grown), Err(Error::OverQuota)), "saved and moved at once");
    }

    /// Follows the feed in pages of `limit`, as a client does.
    pub fn follow(w: &World, user: &User, mut since: String, limit: usize) -> (Vec<String>, Vec<String>) {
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
        w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        w.ann(|db, a| delete(db, a, &folder.id, None, None, true)).unwrap();
        let (_, mut deleted) = follow(&w, &w.bob, since, 4);
        deleted.sort();
        assert_eq!(deleted, ids);
    }

    #[test]
    fn a_deleted_folder_names_all_that_was_in_it() {
        let w = World::new();
        let folder = w.folder(&w.team, "Old");
        let inner = w.folder(&folder.id, "in");
        let (file, binned) = (w.file(&inner.id, "a"), w.file(&folder.id, "b"));
        w.bob(|db, a| update(db, a, &binned.id, &trashed(true))).unwrap();
        let (for_ann, for_bob) = (w.ann(cursor).unwrap(), w.bob(cursor).unwrap());
        w.ann(|db, a| update(db, a, &folder.id, &trashed(true))).unwrap();
        // Ann still sees it, whole, in her trash.
        assert_eq!(follow(&w, &w.ann, for_ann.clone(), 9), (vec![folder.id.clone()], vec![]));
        let mut all = vec![folder.id.clone(), inner.id.clone(), file.id.clone()];
        all.sort();
        for limit in [1, 9] {
            let (changed, mut deleted) = follow(&w, &w.bob, for_bob.clone(), limit);
            assert_eq!(deleted.last(), Some(&folder.id), "after what was in it");
            deleted.sort();
            assert_eq!((changed, &deleted), (vec![], &all), "what Bob had in his trash stays there");
        }
        // Something in it changes: no Mac may get that without its folder.
        let since = w.bob(cursor).unwrap();
        w.ann(|db, a| update(db, a, &file.id, &Patch { executable: Some(true), ..Patch::default() })).unwrap();
        assert_eq!(follow(&w, &w.bob, since, 9), (vec![], vec![file.id.clone()]));
        // Back again: the folder comes, and Macs list what is in it.
        let since = w.bob(cursor).unwrap();
        w.ann(|db, a| update(db, a, &folder.id, &trashed(false))).unwrap();
        assert_eq!(follow(&w, &w.bob, since, 9), (vec![folder.id.clone()], vec![]));
        // With `rm`, it isn't in anyone's trash on a Mac.
        let since = w.ann(cursor).unwrap();
        w.ann(|db, a| delete(db, a, &folder.id, None, None, false)).unwrap();
        assert!([&folder.id, &inner.id, &file.id].iter().all(|id| follow(&w, &w.ann, since.clone(), 9).1.contains(id)));
    }

    #[test]
    fn a_cursor_expires_when_it_can_no_longer_be_answered() {
        let w = World::new();
        let since = w.ann(cursor).unwrap();
        for i in 0..5 {
            let file = w.file(&w.own, &format!("{i}"));
            w.ann(|db, a| delete(db, a, &file.id, None, None, true)).unwrap();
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
            set("DELETE FROM grants");
            let bobs: String = w.bob(|_, a| Ok(a.zones.keys().next().unwrap().clone())).unwrap();
            let other = w.as_user(&w.bob, |db, a| create_folder(db, a, &bobs, &format!("{limit}"), &Details::default())).unwrap();
            let (changed, mut deleted) = follow(&w, &w.bob, start, limit);
            let mut all: Vec<_> = files.iter().chain([&w.team]).cloned().collect();
            assert_eq!(deleted.last(), Some(&w.team));
            (deleted.sort(), all.sort());
            assert_eq!((changed, deleted), (vec![other.id], all));
            // Gained: only the space itself, as nobody has looked inside.
            let without = w.bob(cursor).unwrap();
            set(&format!("INSERT INTO grants VALUES ('{}', 'group', 'team', 'viewer', 0, NULL)", w.team));
            assert_eq!(follow(&w, &w.bob, without, limit), (vec![w.team.clone()], vec![]));
            // Another role: everything in it.
            let viewer = w.bob(cursor).unwrap();
            set("UPDATE grants SET role = 'editor'");
            let (mut changed, deleted) = follow(&w, &w.bob, viewer.clone(), limit);
            let mut all: Vec<_> = files.iter().chain([&w.team]).cloned().collect();
            (changed.sort(), all.sort());
            assert_eq!((changed, deleted), (all, vec![]));
            // There and back between two questions is no change.
            set("UPDATE grants SET role = 'viewer'");
            assert_eq!(follow(&w, &w.bob, viewer, limit), (vec![], vec![]));
            set("UPDATE grants SET role = 'editor'");
        }
        // What Bob threw away there leaves his trash too.
        let binned = w.file(&w.team, "binned").id;
        w.bob(|db, a| update(db, a, &binned, &trashed(true))).unwrap();
        let before = w.bob(cursor).unwrap();
        set("DELETE FROM grants");
        let deleted = follow(&w, &w.bob, before, 9).1;
        assert!(deleted.contains(&w.team) && deleted.contains(&binned));
        set(&format!("INSERT INTO grants VALUES ('{}', 'group', 'team', 'viewer', 0, NULL)", w.team));
        // Lost again halfway through hearing about it.
        set("UPDATE grants SET role = 'viewer'");
        let viewer = w.bob(cursor).unwrap();
        set("UPDATE grants SET role = 'editor'");
        let half = w.bob(|db, a| changes(db, a, &viewer, 3)).unwrap();
        assert!(half.more && half.changed.len() == 3);
        set("DELETE FROM grants");
        let mut all: Vec<_> = files.iter().chain([&w.team, &binned]).cloned().collect();
        all.sort();
        let (changed, mut deleted) = follow(&w, &w.bob, half.cursor, 3);
        deleted.sort();
        assert_eq!((changed, deleted), (vec![], all));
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

    #[test]
    fn a_search_finds_what_is_there_whatever_is_in_the_trash() {
        let w = World::new();
        let names = |user: &User, text: &str, limit: usize| -> Vec<String> {
            w.as_user(user, |db, a| search(db, a, text, limit)).unwrap().into_iter().map(|f| f.item.name).collect()
        };
        let dated = |parent: &str, name: &str, day: i64| {
            let details = Details { modified: Some(day), ..Details::default() };
            w.put(&w.ann, 1, Commit { details, ..at(parent, name) }).unwrap().item
        };
        let (old, kept) = (w.folder(&w.team, "Old"), w.folder(&w.team, "Kept"));
        let below = w.folder(&old.id, "Below");
        for (name, day) in [("Plan A", 1), ("plan b", 3), ("Plån c", 2)] {
            dated(&kept.id, name, day);
        }
        (0..40).for_each(|n| drop(dated(&below.id, &format!("Plan {n}"), 10 + n)));
        assert_eq!(names(&w.bob, "plan", 2), ["Plan 39", "Plan 38"], "the last changed first");
        w.ann(|db, a| update(db, a, &old.id, &trashed(true))).unwrap();
        // What is in the trash doesn't crowd out the rest.
        assert_eq!(names(&w.bob, "plan", 2), ["plan b", "Plan A"]);
        assert_eq!(names(&w.bob, "PLA", 9), ["plan b", "Plån c", "Plan A"]);
        assert_eq!(names(&w.bob, "a\u{30a} c", 9), ["Plån c"], "however the letter is written");
        assert!(names(&w.bob, "below", 9).is_empty() && names(&w.bob, "old", 9).is_empty() && names(&w.bob, " ", 9).is_empty());
        assert!(names(&w.bob, "team", 9).is_empty(), "a space is no result");
        assert!(names(&w.bob, "%", 9).is_empty() && names(&w.bob, "p_an", 9).is_empty());
        w.ann(|db, a| update(db, a, &old.id, &trashed(false))).unwrap();
        assert_eq!(names(&w.bob, "plan", 99).len(), 42);
        // Once the share ends, so does this.
        w.db.run_blocking(|tx| Ok(tx.execute("DELETE FROM grants", ())?)).unwrap();
        assert!(names(&w.bob, "plan", 9).is_empty());
    }

    /// Not a test: how long a search takes among many names. Run it with
    /// `cargo test --release many_names -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn search_among_many_names() {
        const WORDS: &str = "annual assembly bearing board budget calibration cell circuit coil contract customer design draft \
            drawing filter final förslag housing image invoice laser letter magnet meeting minutes notes offer optics order \
            photo plan plate pressure probe project proposal quote report review sample sensor shield sketch spectrum summary \
            supplier test torque vacuum valve vapor vendor wafer wiring";
        let words: Vec<&str> = WORDS.split_whitespace().collect();
        let attributes = "x".repeat(200);
        for many in [100_000, 500_000] {
            let w = World::new();
            // The same names each time.
            let mut state = 7u64;
            let mut some = |n: usize| {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (state >> 33) as usize % n
            };
            let cache = |kib: i64| w.db.run_blocking(|tx| Ok(tx.pragma_update(None, "cache_size", -kib)?)).unwrap();
            cache(1 << 20);
            w.db.run_blocking(|tx| {
                let mut folders = vec![w.own.clone(), w.team.clone()];
                for n in 0..many {
                    let parent = folders[some(folders.len())].clone();
                    let (id, version) = (new_id(), new_id());
                    let name = format!("{} {} {:05}", words[some(words.len())], words[some(words.len())], some(100_000));
                    let is_folder = n % 12 == 0;
                    let name = if is_folder { name } else { name + [".pdf", ".docx", ".jpg", ".txt"][some(4)] };
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO nodes (id, space, zone, parent, name, name_key, kind, version, seq, created_at,
                             modified_at, attributes)
                         SELECT ?1, space, zone, id, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?9 FROM nodes WHERE id = ?2",
                    )?
                    .execute(params![id, parent, name, name_key(&name), if is_folder { "folder" } else { "file" },
                        (!is_folder).then_some(&version), n as i64, some(1 << 30) as i64, attributes])?;
                    if is_folder {
                        folders.push(id);
                    } else {
                        tx.prepare_cached("INSERT INTO objects (id, size, created_at) VALUES (?1, 1, 0)")?.execute([&version])?;
                        tx.prepare_cached("INSERT INTO versions (id, node, object, created_at, created_by) VALUES (?1, ?2, ?1, 0, 'ann')")?
                            .execute([&version, &id])?;
                    }
                }
                Ok(())
            })
            .unwrap();
            cache(2000); // SQLite's own choice
            for user in [&w.ann, &w.bob] {
                for text in ["a", "an", "annual", "annual report", "annual report pdf 77", "77123", "förslag", "nowhere"] {
                    let mut took: Vec<_> = (0..5)
                        .map(|_| {
                            let since = std::time::Instant::now();
                            let found = w.as_user(user, |db, a| search(db, a, text, 100)).unwrap().len();
                            (since.elapsed(), found)
                        })
                        .collect();
                    took.sort();
                    println!("{many} names, {}, “{text}”: {} found in {:.1?}", user.name, took[2].1, took[2].0);
                }
            }
        }
    }
}
