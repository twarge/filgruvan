//! The record of who did what, for administrators and auditors.
//!
//! An entry is written in the transaction of what it is about, by the function
//! that does it: neither is ever there without the other. What was refused
//! changed nothing, so that gets a transaction of its own. Entries are only
//! ever added, and go when they are older than `retention.audit_days`. They
//! name people and items as they were called at the time, and refer to nothing
//! that could take them along when it is deleted. See docs/audit.md.

use crate::{
    app::App,
    crypto::new_id,
    db::{self, now},
    error::{Error, Refusal, Result},
    model::{Kind, sharing},
};
use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    middleware::Next,
    response::Response,
};
use rusqlite::{Connection, OptionalExtension, ToSql, params_from_iter};
use serde::Serialize;
use serde_json::{Map, Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const HOUR: i64 = 3_600_000;

// MARK: - What can happen

macro_rules! events {
    ($($category:literal { $($event:ident $name:literal $about:literal)* })*) => {
        /// Names stay what they are: programs outside depend on them.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Event { $($($event,)*)* }

        impl Event {
            pub const ALL: &[Self] = &[$($(Self::$event,)*)*];

            pub fn name(self) -> &'static str {
                match self { $($(Self::$event => $name,)*)* }
            }
            pub fn category(self) -> &'static str {
                match self { $($(Self::$event => $category,)*)* }
            }
            pub fn about(self) -> &'static str {
                match self { $($(Self::$event => $about,)*)* }
            }
        }
    };
}

events! {
    "sign_ins" {
        SignIn "sign_in" "Someone signed in, with a browser or a device"
        OpenAdministration "open_administration" "An administrator or auditor showed their passkey, which lets them administer for ten minutes, or do the one thing it `confirms`"
        ConnectAgent "connect_agent" "Someone let an agent read for them"
        SignOut "sign_out" "Someone signed out"
        SignInRefused "sign_in_refused" "The identity provider knows them, but they are in no group that may use this server"
        SignInFailed "sign_in_failed" "A sign-in did not come to its end"
        EndSession "end_session" "Someone signed out a device or browser from the list"
        SessionEnded "session_ended" "The server ended a session"
    }
    "access" {
        AccessRefused "access_refused" "A request without a valid sign-in, or for something the person may not see or do"
    }
    "files" {
        Upload "upload" "A new file or package"
        Save "save" "New contents for a file or package"
        ConflictCopy "conflict_copy" "Contents saved beside a file that someone else had changed"
        Copy "copy" "A copy made from the past of a file that is elsewhere now"
        CreateFolder "create_folder" "A new folder"
        CreateLink "create_link" "A new symbolic link"
        ChangeLink "change_link" "A link points somewhere else"
        Rename "rename" "Another name"
        Move "move" "Another folder"
        ChangeDetails "change_details" "Dates, tags or whether it is a program"
        Label "label" "A label such as CUI was put on it and all in it, changed or taken away"
        AddPicture "add_picture" "A small picture for a file that had none"
        Download "download" "Contents were asked for and allowed"
        Preview "preview" "The same, to show in the browser"
        AgentSearch "agent_search" "An agent searched. The files it was shown a line of are named"
        Trash "trash" "Into the trash"
        Restore "restore" "Out of the trash"
        Delete "delete" "Deleted for good, with all that was in it"
        EmptyTrash "empty_trash" "Someone emptied their trash. Each item has its own entry too"
        UndoDeletions "undo_deletions" "Someone took back many deletions. Each item has its own entry too"
        RestoreVersion "restore_version" "An old version is the current one again"
        RestorePast "restore_past" "Items were brought back from a folder's history. Each change has its own entry too"
        Keep "keep" "Someone chose what their Macs keep downloaded"
    }
    "sharing" {
        Share "share" "A folder or space was shared with a person or group"
        ChangeRole "change_role" "A person or group has another role in it"
        Unshare "unshare" "It is no longer shared with them"
        ShareSpace "share_space" "An administrator set the members of a shared space. Each change has its own entry too"
        CreatePublicLink "create_public_link" "A public link to a file or folder"
        ChangePublicLink "change_public_link" "It has another label, password, end or address"
        EndPublicLink "end_public_link" "It was turned off for good, by someone or the server"
        OpenPublicLink "open_public_link" "Someone who isn't signed in opened a public link"
        PublicLinkRefused "public_link_refused" "A public link didn't open: a wrong password, or a link that doesn't work"
    }
    "people" {
        AddUser "add_user" "Someone signed in for the first time"
        ChangeUser "change_user" "The identity provider says something else about them: name, address, groups, administrator"
        DeleteUser "delete_user" "An administrator removed someone and their own files"
        CreateGroup "create_group" "A new group"
        ChangeGroup "change_group" "Another name or other members"
        DeleteGroup "delete_group" "A group was deleted"
        PushPerson "push_person" "The identity provider said over SCIM that someone is new, changed, disabled or gone"
        PushGroup "push_group" "The identity provider said over SCIM that a group is new, changed or gone"
        NameGroup "name_group" "An administrator said which group of a sign-in one from SCIM is"
        SetUpScim "set_up_scim" "An administrator made a token for the identity provider to say such things with"
        EndScim "end_scim" "That token was turned off, and what came with it forgotten"
    }
    "spaces" {
        CreateSpace "create_space" "A new shared space"
        RenameSpace "rename_space" "Another name for a shared space"
        SetQuota "set_quota" "Another storage limit"
        DeleteSpace "delete_space" "A shared space was deleted with all that was in it"
    }
    "server" {
        SetLogo "set_logo" "Another logo"
        RemoveLogo "remove_logo" "The logo was removed"
        NameDrive "name_drive" "An administrator chose what computers call the drive with these files"
        AddCache "add_cache" "An office has a new cache for large files"
        ChangeCache "change_cache" "A cache has another address, certificate or office"
        RemoveCache "remove_cache" "A cache may not get files any more"
        SetLabels "set_labels" "An administrator chose which labels people can put on files"
        SetPublicLinks "set_public_links" "An administrator switched public links on or off, or set what they need"
        SetAgents "set_agents" "An administrator switched agents on or off, or set which there are and what they may read"
        ChangeSettings "change_settings" "The server started with other settings than the last time"
        ServerStart "server_start" "The server started"
        ServerStop "server_stop" "The server was stopped. Without this, the start after it follows a crash"
        BackUp "back_up" "An administrator backed up the database, or a backup failed"
        RestoreBackup "restore_backup" "The database was restored from a backup. What was recorded after that backup is lost"
        RotateKey "rotate_key" "The master key was replaced"
        Erase "erase" "Encrypted contents that nothing uses any more were removed from the storage"
    }
    "log" {
        ReadLog "read_log" "Someone or a program read this log. Once a day for each of them and their address, and again after a restart"
        CreateKey "create_key" "A key for a program that reads this log"
        DeleteKey "delete_key" "Such a key was deleted"
    }
}

impl Event {
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|event| event.name() == name)
    }
}

// MARK: - Who did it

#[derive(Debug, Clone, Default, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Who {
    /// By itself, or on a command at its own machine.
    #[default]
    Server,
    /// Someone who isn't signed in.
    Unknown,
    User { id: String, name: String },
    /// Something that reads the log with a key, or Pocket ID over SCIM.
    Program { id: String, name: String },
}

impl Who {
    fn id(&self) -> Option<&str> {
        match self {
            Self::User { id, .. } | Self::Program { id, .. } => Some(id),
            _ => None,
        }
    }
}

/// Where a request came from.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Origin {
    #[serde(skip)]
    pub address: String,
    /// `web`, `device`, `agent`, `key`, `scim`, `command`, or `link` for a public one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// The name of the browser or device.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// As in the list of devices. It opens nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The same for all that one request did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
}

impl Origin {
    pub fn at(address: &str) -> Self {
        Self { address: address.into(), request: Some(new_id()), ..Self::default() }
    }
}

#[derive(Debug, Clone, Default)]
pub struct By {
    pub who: Who,
    pub from: Origin,
}

impl By {
    pub fn server() -> Self {
        Self::default()
    }
    /// Someone at the server's own machine.
    pub fn command() -> Self {
        Self { from: Origin { via: Some("command".into()), ..Origin::default() }, ..Self::default() }
    }
    pub fn unknown(from: Origin) -> Self {
        Self { who: Who::Unknown, from }
    }
    pub fn user(id: &str, name: &str, from: Origin) -> Self {
        Self { who: Who::User { id: id.into(), name: name.into() }, from }
    }
    /// The person's id, if it is one.
    pub fn person(&self) -> Option<&str> {
        if let Who::User { id, .. } = &self.who { Some(id) } else { None }
    }
}

// MARK: - Entries

/// Someone or a group that something was done to or with.
#[derive(Debug, Clone, Serialize)]
pub struct Participant {
    /// `user`, `group` for one from the identity provider, or `local`.
    pub kind: String,
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
struct Item {
    id: String,
    kind: Kind,
    name: String,
    /// From its space down.
    path: String,
    /// Such as CUI.
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    space: Space,
}

#[derive(Debug, Clone, Serialize)]
struct Space {
    id: String,
    /// Its own, or its owner's.
    name: String,
    /// Null for a shared space.
    owner: Option<String>,
}

/// One thing that happened. Nothing is kept until `save`.
#[derive(Debug, Clone)]
pub struct Entry {
    event: Event,
    by: By,
    item: Option<Item>,
    participants: Vec<Participant>,
    details: Map<String, Value>,
    summary: Option<String>,
    result: &'static str,
    reason: Option<String>,
}

impl Entry {
    pub fn new(event: Event, by: &By) -> Self {
        Self {
            event,
            by: by.clone(),
            item: None,
            participants: vec![],
            details: Map::new(),
            summary: None,
            result: "done",
            reason: None,
        }
    }

    /// The item it is about, as it is right now. What isn't there is left out.
    pub fn item(mut self, db: &Connection, id: &str) -> Result<Self> {
        let query = "SELECT kind, parent IS NULL, space, name, label FROM nodes WHERE id = ?1";
        let found = db.prepare_cached(query)?.query_row([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get(4)?))
        });
        let Some((kind, is_space, space, name, label)) = found.optional()? else { return Ok(self) };
        let kind = match kind.as_str() {
            "folder" if is_space => Kind::Space,
            "folder" => Kind::Folder,
            "link" => Kind::Link,
            "package" => Kind::Package,
            _ => Kind::File,
        };
        let home = sharing::home(db, &space)?;
        let space = Space { id: space, name: home.name, owner: home.owner };
        self.item = Some(Item { id: id.into(), kind, name, path: path(db, id)?, label, space });
        Ok(self)
    }

    pub fn about(mut self, kind: &str, id: &str, name: &str) -> Self {
        self.participants.push(Participant { kind: kind.into(), id: id.into(), name: name.into() });
        self
    }

    pub fn with(mut self, key: &str, value: impl Serialize) -> Self {
        self.details.insert(key.into(), serde_json::to_value(value).unwrap_or_default());
        self
    }

    /// For people to read. It is the item's name if nothing else is said.
    pub fn saying(mut self, text: impl Into<String>) -> Self {
        self.summary = Some(text.into());
        self
    }

    pub fn because(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    pub fn refused(mut self, reason: impl Into<String>) -> Self {
        self.result = "refused";
        self.because(reason)
    }

    pub fn failed(mut self, reason: impl Into<String>) -> Self {
        self.result = "failed";
        self.because(reason)
    }

    pub fn save(&self, db: &Connection) -> Result<()> {
        let mut more = json!({ "actor": self.by.who, "from": self.by.from });
        if let Some(item) = &self.item {
            more["item"] = json!(item);
        }
        if !self.participants.is_empty() {
            more["participants"] = json!(self.participants);
        }
        if !self.details.is_empty() {
            more["details"] = json!(self.details);
        }
        if let Some(reason) = &self.reason {
            more["reason"] = json!(reason);
        }
        let summary = self.summary.as_deref().or(self.item.as_ref().map(|item| item.name.as_str())).unwrap_or_default();
        db.prepare_cached(
            "INSERT INTO audit (at, user, action, detail, address, item, result, more)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute((
            now(),
            self.by.who.id(),
            self.event.name(),
            summary,
            &self.by.from.address,
            self.item.as_ref().map(|item| &item.id),
            self.result,
            more.to_string(),
        ))?;
        Ok(())
    }
}

/// Where something is, whoever may see that, for administrators: from its
/// space down, with the end of it if it is very long.
pub fn path(db: &Connection, id: &str) -> Result<String> {
    const LONGEST: usize = 1000;
    let mut query = db.prepare_cached(
        "WITH RECURSIVE up(id, parent, name, depth) AS (
             SELECT id, parent, name, 0 FROM nodes WHERE id = ?1
             UNION ALL SELECT n.id, n.parent, n.name, depth + 1 FROM nodes n JOIN up ON n.id = up.parent)
         SELECT name FROM up ORDER BY depth DESC",
    )?;
    let names = query.query_map([id], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
    let path = names.join("/");
    let length = path.chars().count();
    Ok(if length > LONGEST { format!("…{}", path.chars().skip(length - LONGEST).collect::<String>()) } else { path })
}

// MARK: - What was refused

/// What is known of a request once it was answered. Handlers have it too.
#[derive(Debug, Clone, Default)]
pub struct Trail(Arc<Mutex<Clues>>);

#[derive(Debug, Default)]
struct Clues {
    /// It came with a cookie or token, good or not.
    credential: bool,
    by: Option<By>,
    /// Something that is there, but not for this person.
    item: Option<String>,
}

impl Trail {
    pub fn has_credential(&self) {
        self.0.lock().unwrap().credential = true;
    }
    pub fn is_by(&self, by: By) {
        self.0.lock().unwrap().by = Some(by);
    }
    pub fn kept_from(&self, item: Option<String>) {
        self.0.lock().unwrap().item = item;
    }
}

/// The address at the other end of a request's connection.
pub fn address(extensions: &axum::http::Extensions) -> String {
    let peer = extensions.get::<ConnectInfo<crate::serve::Peer>>();
    peer.map(|p| p.0.0.ip().to_canonical().to_string()).unwrap_or_default()
}

/// Around every request: notes those that were refused, whoever refused them.
pub async fn watch(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let trail = Trail::default();
    request.extensions_mut().insert(trail.clone());
    let address = address(request.extensions());
    let route = request.extensions().get::<MatchedPath>().map(|route| route.as_str().to_owned());
    let method = request.method().clone();
    // Only of what the route names an item by. The rest of an address isn't kept.
    let named = route.as_deref().filter(|route| route.starts_with("/api/items/{id}") || route.starts_with("/api/history/{id}"));
    let named = named.and_then(|_| request.uri().path().split('/').nth(3)).filter(|id| db::is_id(id)).map(str::to_owned);
    let response = next.run(request).await;
    let (Some(refusal), Some(route)) = (response.extensions().get::<Refusal>(), route) else { return response };
    let clues = std::mem::take(&mut *trail.0.lock().unwrap());
    let item = match refusal {
        // Most of what isn't found was deleted meanwhile, and nobody was refused anything.
        Refusal::NotFound if clues.item.is_none() => return response,
        Refusal::NotFound => clues.item,
        // The website asks this to know whether to go and sign in.
        Refusal::SignedOut if !clues.credential && route == "/api/me" => return response,
        // These say more themselves.
        Refusal::SignedOut if route == "/auth/device/token" => return response,
        Refusal::SignedOut => None,
        Refusal::Forbidden => clues.item.or(named),
    };
    let reason = match refusal {
        Refusal::NotFound => "not_visible",
        Refusal::Forbidden => "forbidden",
        Refusal::SignedOut if clues.credential => "not_signed_in",
        Refusal::SignedOut => "no_credential",
    };
    let by = clues.by.unwrap_or_else(|| By::unknown(Origin::at(&address)));
    let asked = format!("{method} {route}");
    let entry = Entry::new(Event::AccessRefused, &by).refused(reason).with("asked", &asked).saying(&asked);
    let who = by.from.session.as_deref().or(by.who.id()).unwrap_or(&address);
    let key = format!("{who} {asked} {reason} {}", item.as_deref().unwrap_or_default());
    repeated(&app, key, entry, item).await;
    response
}

/// Things that anyone can cause as often as they like: refusals, mostly. The
/// first is recorded at once. More of the same within an hour are counted, and
/// recorded as one when it is over, so that nobody can flood the log.
#[derive(Default)]
pub struct Repeats(Mutex<HashMap<String, Repeated>>);

struct Repeated {
    since: i64,
    more: u64,
    entry: Entry,
}

/// Beyond this many kinds in an hour, all others are one.
const KINDS: usize = 1000;
const OTHERS: &str = "";

impl Repeats {
    /// Whether to record this one now.
    fn is_first(&self, key: &mut String, entry: &mut Entry) -> bool {
        let mut known = self.0.lock().unwrap();
        if known.len() >= KINDS && !known.contains_key(key) {
            *key = OTHERS.into();
            let by = By::unknown(Origin::default());
            *entry = Entry::new(entry.event, &by).refused("many").saying("Many different ones");
        }
        if let Some(repeated) = known.get_mut(key) {
            repeated.more += 1;
            return false;
        }
        known.insert(key.clone(), Repeated { since: now(), more: 0, entry: entry.clone() });
        true
    }

    /// Whether that was there within the hour. If so, it is counted.
    pub fn again(&self, key: &str) -> bool {
        self.0.lock().unwrap().get_mut(key).map(|repeated| repeated.more += 1).is_some()
    }

    /// Counts from now on what was just recorded, each kind by itself.
    pub fn begin(&self, key: String, entry: Entry) {
        self.0.lock().unwrap().insert(key, Repeated { since: now(), more: 0, entry });
    }

    /// If there are very many kinds, all are taken out to make room. What they
    /// counted is to be recorded.
    pub fn crowded(&self, most: usize) -> Vec<Entry> {
        if self.0.lock().unwrap().len() < most { vec![] } else { self.over(true) }
    }

    /// Those whose hour is over, or all. Each says how often it came again.
    fn over(&self, all: bool) -> Vec<Entry> {
        let mut known = self.0.lock().unwrap();
        let is_over = |repeated: &Repeated| all || now() - repeated.since >= HOUR;
        let over: Vec<String> = known.iter().filter(|(_, r)| is_over(r)).map(|(key, _)| key.clone()).collect();
        let over = over.iter().filter_map(|key| known.remove(key)).filter(|r| r.more > 0);
        over.map(|r| r.entry.with("again", r.more).with("since", r.since)).collect()
    }
}

/// Records something of which there may be many, see `Repeats`. The request
/// was answered already, so all that can be done about a failure is to say so.
pub async fn repeated(app: &App, key: String, entry: Entry, item: Option<String>) {
    repeated_among(app, &app.repeats, key, entry, item).await;
}

/// The same, counted among others of its sort.
pub async fn repeated_among(app: &App, repeats: &Repeats, mut key: String, mut entry: Entry, item: Option<String>) {
    if !repeats.is_first(&mut key, &mut entry) {
        return;
    }
    let saved = app.db.run(move |tx| {
        let entry = match &item {
            Some(id) if key != OTHERS => entry.item(tx, id)?,
            _ => entry,
        };
        entry.save(tx)?;
        Ok((key, entry))
    });
    match saved.await {
        // What it is about is to be in the count too.
        Ok((key, entry)) => {
            if let Some(repeated) = repeats.0.lock().unwrap().get_mut(&key) {
                repeated.entry = entry;
            }
        }
        Err(e) => tracing::error!("a refusal could not be recorded: {e:?}"),
    }
}

/// Records how often things came again: those of an hour ago, or all.
pub async fn settle(app: &App, all: bool) {
    let mut over = app.repeats.over(all);
    over.extend(app.visitors.seen.over(all));
    over.extend(app.visitors.refused.over(all));
    if over.is_empty() {
        return;
    }
    if let Err(e) = app.db.run(move |tx| over.iter().try_for_each(|entry| entry.save(tx))).await {
        tracing::error!("repeated refusals could not be recorded: {e:?}");
    }
}

/// What was recorded lately, for things that come in many pieces, such as a
/// film that is played or a package that is fetched file by file.
#[derive(Default)]
pub struct Recent(Mutex<HashMap<String, i64>>);

impl Recent {
    pub fn has(&self, key: &str, within: i64) -> bool {
        self.0.lock().unwrap().get(key).is_some_and(|at| now() - at < within)
    }

    pub fn forget(&self, key: &str) {
        self.0.lock().unwrap().remove(key);
    }

    /// Once it is recorded for certain.
    pub fn note(&self, key: String) {
        const MOST: usize = 50_000;
        let mut known = self.0.lock().unwrap();
        if known.len() >= MOST {
            // To forget one only means to record it again.
            known.clear();
        }
        known.insert(key, now());
    }
}

/// How long the pieces of something count as one.
pub const TOGETHER: i64 = HOUR;

// MARK: - Reading it

/// What to look for. All that is set has to be so.
#[derive(Debug, Default)]
pub struct Filter {
    pub since: Option<i64>,
    pub until: Option<i64>,
    /// Did it, or had it done to them.
    pub user: Option<String>,
    pub item: Option<String>,
    /// Any of these. Empty for all.
    pub events: Vec<Event>,
    pub result: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub events: Vec<Value>,
    /// Where this page ends. It is there even if nothing was found.
    pub cursor: String,
    /// Whether to ask again at once. The next page can still be empty.
    pub more: bool,
}

/// So that a search for something rare doesn't hold up everyone else.
const LOOKED_AT: i64 = 20_000;

/// Which entries each branch of the database wrote: those after the number.
/// A restored backup starts a new branch, which gives out numbers again that
/// an auditor may have seen on something else.
fn branches(db: &Connection) -> Result<Vec<(i64, String)>> {
    let mut query = db.prepare_cached("SELECT after, substr(epoch, 1, 8) FROM audit_branches ORDER BY after")?;
    Ok(query.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?)
}

fn name_of(branches: &[(i64, String)], id: i64) -> String {
    let branch = branches.iter().rev().find(|(after, _)| *after < id).or(branches.first());
    format!("{}-{id}", branch.map_or("", |(_, epoch)| epoch))
}

/// The number that a cursor stands for here.
fn number_of(branches: &[(i64, String)], cursor: &str) -> Result<i64> {
    let (epoch, id) = cursor.split_once('-').ok_or(Error::CursorExpired)?;
    let id: i64 = id.parse().map_err(|_| Error::CursorExpired)?;
    let at = branches.iter().position(|(_, known)| known == epoch).ok_or(Error::CursorExpired)?;
    // What came after the backup is lost. All that is there since then is new.
    Ok(branches.get(at + 1).map_or(id, |(after, _)| id.min(*after)))
}

/// The first and last number there are.
fn ends(db: &Connection) -> Result<(i64, i64)> {
    let query = "SELECT coalesce((SELECT min(id) FROM audit), 1), coalesce((SELECT max(id) FROM audit), 0)";
    Ok(db.query_row(query, (), |r| Ok((r.get(0)?, r.get(1)?)))?)
}

pub fn last(db: &Connection) -> Result<i64> {
    Ok(ends(db)?.1)
}

/// The end of the log as it is now.
pub fn end(db: &Connection) -> Result<Page> {
    // A cursor belongs to the branch that is being written, also before that wrote anything.
    Ok(Page { events: vec![], cursor: position(&branches(db)?, last(db)?), more: false })
}

fn position(branches: &[(i64, String)], id: i64) -> String {
    let branch = branches.iter().rev().find(|(after, _)| *after <= id).or(branches.first());
    format!("{}-{id}", branch.map_or("", |(_, epoch)| epoch))
}

/// The entries after a cursor, or before it if the newest come first.
///
/// SQLite lets one write at a time, and gives an entry its number while it
/// does. So they become visible in the order of their numbers, and nothing can
/// turn up later before a cursor.
pub fn page(db: &Connection, filter: &Filter, cursor: Option<&str>, limit: usize, newest_first: bool) -> Result<Page> {
    let branches = branches(db)?;
    let (first, last) = ends(db)?;
    let edge = |sql: &str, at: i64| Ok::<_, Error>(db.prepare_cached(sql)?.query_row([at], |r| r.get::<_, Option<i64>>(0))?);
    let cursor = cursor.map(|cursor| number_of(&branches, cursor)).transpose()?;
    // From here on, `after` and `through` say which numbers are looked at.
    let (after, through) = if newest_first {
        let through = match (cursor, filter.until) {
            (Some(cursor), _) => cursor - 1,
            (None, Some(until)) => edge("SELECT max(id) FROM audit WHERE at < ?1", until)?.unwrap_or(0),
            (None, None) => last,
        };
        ((through - LOOKED_AT).max(first - 1), through)
    } else {
        let after = match (cursor, filter.since) {
            // Some that it stands before are too old to be here still, or it
            // comes from a database that isn't this one.
            (Some(cursor), _) if cursor + 1 < first || cursor > last => return Err(Error::CursorExpired),
            (Some(cursor), _) => cursor,
            (None, Some(since)) => edge("SELECT min(id) FROM audit WHERE at >= ?1", since)?.map_or(last, |id| id - 1),
            (None, None) => first - 1,
        };
        (after, last.min(after + LOOKED_AT))
    };
    let mut wanted = String::from("a.id > ?1 AND a.id <= ?2");
    let mut values: Vec<Box<dyn ToSql>> = vec![Box::new(after), Box::new(through)];
    let mut add = |sql: &str, value: Box<dyn ToSql>| {
        values.push(value);
        wanted += &format!(" AND {}", sql.replace('?', &format!("?{}", values.len())));
    };
    if let Some(since) = filter.since {
        add("a.at >= ?", Box::new(since));
    }
    if let Some(until) = filter.until {
        add("a.at < ?", Box::new(until));
    }
    if let Some(user) = &filter.user {
        let among = "EXISTS (SELECT 1 FROM json_each(a.more, '$.participants') p WHERE p.value ->> 'id' = ?)";
        add(&format!("(a.user = ? OR {among})"), Box::new(user.clone()));
    }
    if let Some(item) = &filter.item {
        add("a.item = ?", Box::new(item.clone()));
    }
    if !filter.events.is_empty() {
        let names: Vec<_> = filter.events.iter().map(|event| event.name()).collect();
        add("a.action IN (SELECT value FROM json_each(?))", Box::new(json!(names).to_string()));
    }
    if let Some(result) = &filter.result {
        add(&format!("{RESULT} = ?"), Box::new(result.clone()));
    }
    let order = if newest_first { "DESC" } else { "ASC" };
    let mut query = db.prepare_cached(&format!(
        "SELECT a.id, a.at, a.user, a.action, a.detail, a.address, {RESULT}, a.more, coalesce(u.name, f.name)
         FROM audit a LEFT JOIN users u ON u.id = a.user LEFT JOIN former f ON f.id = a.user WHERE {wanted}
         ORDER BY a.id {order} LIMIT {limit}"
    ))?;
    let rows = query.query_map(params_from_iter(values), |r| {
        let id: i64 = r.get(0)?;
        Ok((id, shown(&name_of(&branches, id), r)?))
    })?;
    let rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    // A full page ends at its last entry, any other where the search did.
    let full = rows.len() == limit;
    let (cursor, more) = match rows.last() {
        Some((id, _)) if full => (*id, if newest_first { *id > first } else { *id < last }),
        _ if newest_first => (after + 1, after + 1 > first),
        _ => (through, through < last),
    };
    Ok(Page { events: rows.into_iter().map(|(_, event)| event).collect(), cursor: position(&branches, cursor), more })
}

/// Entries from before there was a column for it.
const RESULT: &str = "coalesce(a.result, iif(a.action = 'sign_in_refused', 'refused', 'done'))";

fn shown(id: &str, r: &rusqlite::Row) -> rusqlite::Result<Value> {
    let (user, action, name): (Option<String>, String, Option<String>) = (r.get(2)?, r.get(3)?, r.get(8)?);
    let more: Option<String> = r.get(7)?;
    let mut more: Value = more.and_then(|more| serde_json::from_str(&more).ok()).unwrap_or_default();
    let mut take = |key: &str| more.get_mut(key).map(Value::take).unwrap_or_default();
    let mut actor = take("actor");
    if actor.is_null() {
        actor = match user {
            Some(id) => json!({ "kind": "user", "id": id, "name": name }),
            None => json!({ "kind": "unknown" }),
        };
    }
    let mut from = take("from");
    if from.is_null() {
        from = json!({});
    }
    from["address"] = match r.get::<_, String>(5)? {
        none if none.is_empty() => Value::Null,
        address => json!(address),
    };
    let or = |value: Value, other: Value| if value.is_null() { other } else { value };
    Ok(json!({
        "id": id,
        "at": r.get::<_, i64>(1)?,
        "type": action,
        "category": Event::named(&action).map(Event::category),
        "result": r.get::<_, String>(6)?,
        "reason": take("reason"),
        "actor": actor,
        "from": from,
        "item": take("item"),
        "participants": or(take("participants"), json!([])),
        "details": or(take("details"), json!({})),
        "summary": r.get::<_, String>(4)?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    fn log() -> (tempfile::TempDir, Db) {
        let folder = tempfile::tempdir().unwrap();
        let db = Db::open(&folder.path().join("db"), Some("store")).unwrap();
        (folder, db)
    }

    fn note(db: &Db, event: Event, text: &str) {
        db.run_blocking(|tx| Entry::new(event, &By::server()).saying(text).save(tx)).unwrap();
    }

    fn read(db: &Db, filter: &Filter, cursor: Option<&str>, limit: usize) -> Result<Page> {
        db.run_blocking(|tx| page(tx, filter, cursor, limit, false))
    }

    fn said(page: &Page) -> Vec<&str> {
        page.events.iter().map(|event| event["summary"].as_str().unwrap()).collect()
    }

    #[test]
    fn names_are_each_used_once_and_explained() {
        let (guide, page) = (include_str!("../../docs/audit.md"), include_str!("../web/admin.js"));
        let mut names = std::collections::BTreeSet::new();
        for event in Event::ALL {
            assert!(names.insert(event.name()), "{} is there twice", event.name());
            assert!(guide.contains(&format!("| `{}` |", event.name())), "docs/audit.md says nothing of {}", event.name());
            assert!(guide.contains(&format!("| `{}` | `{}` |", event.name(), event.category())), "nor that it is one of {}", event.category());
            assert!(page.contains(&format!(" {}: \"", event.name())), "web/admin.js has no words for {}", event.name());
        }
    }

    #[test]
    fn a_page_ends_where_the_next_begins() {
        let (_folder, db) = log();
        for n in 0..7 {
            note(&db, if n % 2 == 0 { Event::Share } else { Event::Move }, &n.to_string());
        }
        let first = read(&db, &Filter::default(), None, 3).unwrap();
        assert!(said(&first) == ["0", "1", "2"] && first.more);
        let moves = Filter { events: vec![Event::Move], ..Filter::default() };
        let second = read(&db, &moves, Some(&first.cursor), 3).unwrap();
        assert!(said(&second) == ["3", "5"] && !second.more, "another filter goes on from there");
        let none = read(&db, &Filter::default(), Some(&second.cursor), 3).unwrap();
        assert!(none.events.is_empty() && !none.more && none.cursor == second.cursor);
        note(&db, Event::Share, "7");
        assert_eq!(said(&read(&db, &Filter::default(), Some(&none.cursor), 3).unwrap()), ["7"]);

        let back = |cursor: Option<&str>| db.run_blocking(|tx| page(tx, &Filter::default(), cursor, 5, true)).unwrap();
        let newest = back(None);
        assert!(said(&newest) == ["7", "6", "5", "4", "3"] && newest.more);
        let oldest = back(Some(&newest.cursor));
        assert!(said(&oldest) == ["2", "1", "0"] && !oldest.more);
        for wrong in ["", "x", "nonsense-1", "-1"] {
            assert!(matches!(read(&db, &Filter::default(), Some(wrong), 3), Err(Error::CursorExpired)), "{wrong}");
        }
    }

    #[test]
    fn a_rare_one_is_found_in_several_steps() {
        let (_folder, db) = log();
        note(&db, Event::Share, "first");
        db.run_blocking(|tx| {
            let many = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
                        INSERT INTO audit (at, action, detail, address) SELECT 0, 'move', '', '' FROM n";
            Ok(tx.execute(many, [LOOKED_AT])?)
        })
        .unwrap();
        note(&db, Event::Share, "last");
        let shares = Filter { events: vec![Event::Share], ..Filter::default() };
        let page = read(&db, &shares, None, 9).unwrap();
        assert!(said(&page) == ["first"] && page.more);
        let page = read(&db, &shares, Some(&page.cursor), 9).unwrap();
        assert!(said(&page) == ["last"] && !page.more);
    }

    #[test]
    fn a_cursor_says_when_it_missed_something() {
        let (_folder, db) = log();
        (0..5).for_each(|n| note(&db, Event::Share, &n.to_string()));
        let cursor = read(&db, &Filter::default(), None, 2).unwrap().cursor;
        let drop = |through: i64| db.run_blocking(|tx| Ok(tx.execute("DELETE FROM audit WHERE id <= ?1", [through])?)).unwrap();
        drop(2);
        assert_eq!(said(&read(&db, &Filter::default(), Some(&cursor), 9).unwrap()), ["2", "3", "4"]);
        drop(3);
        assert!(matches!(read(&db, &Filter::default(), Some(&cursor), 9), Err(Error::CursorExpired)));
        assert_eq!(said(&read(&db, &Filter::default(), None, 9).unwrap()), ["3", "4"]);
    }

    #[test]
    fn a_restored_backup_repeats_no_name_and_hides_nothing() {
        let (folder, db) = log();
        (0..3).for_each(|n| note(&db, Event::Share, &n.to_string()));
        let backup = folder.path().join("backup");
        db.copy_to(&backup).unwrap();
        (3..6).for_each(|n| note(&db, Event::Share, &n.to_string()));
        let before = read(&db, &Filter::default(), None, 9).unwrap();
        let restored = Db::open(&backup, None).unwrap();
        restored.run_blocking(|tx| Ok(db::restored(tx)?)).unwrap();
        ["new", "newer"].iter().for_each(|text| note(&restored, Event::Share, text));
        // It had seen more than the backup has. The numbers are in use again.
        let after = read(&restored, &Filter::default(), Some(&before.cursor), 9).unwrap();
        assert_eq!(said(&after), ["new", "newer"]);
        let ids = |page: &Page| page.events.iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert!(ids(&after).iter().all(|id| !ids(&before).contains(id)), "{:?} {:?}", ids(&before), ids(&after));
        assert_eq!(ids(&read(&restored, &Filter::default(), None, 3).unwrap()), ids(&before)[..3], "what both have is the same");
        let next = read(&restored, &Filter::default(), Some(&after.cursor), 9).unwrap();
        assert!(next.events.is_empty() && !next.more);
        // The lost branch is unknown to a backup from before it.
        assert!(matches!(read(&db, &Filter::default(), Some(&after.cursor), 9), Err(Error::CursorExpired)));
    }

    #[test]
    fn entries_are_not_changed() {
        let (_folder, db) = log();
        note(&db, Event::Share, "as it was");
        assert!(db.run_blocking(|tx| Ok(tx.execute("UPDATE audit SET detail = 'otherwise'", ())?)).is_err());
        assert_eq!(said(&read(&db, &Filter::default(), None, 9).unwrap()), ["as it was"]);
    }

    #[test]
    fn a_log_from_before_all_this_goes_on() {
        let (folder, db) = log();
        db.run_blocking(|tx| {
            // As it was before.
            tx.execute_batch(
                "DROP TRIGGER audit_stays; DROP INDEX audit_by_item; DROP TABLE audit_keys; DROP TABLE audit_branches;
                 ALTER TABLE audit DROP COLUMN item; ALTER TABLE audit DROP COLUMN result; ALTER TABLE audit DROP COLUMN more;
                 INSERT INTO former (id, name) VALUES ('b', 'Bob');
                 INSERT INTO audit (at, user, action, detail, address) VALUES (1, 'b', 'download', 'a.txt', '192.0.2.1'), (2, NULL, 'sign_in_refused', 'Eve', '');",
            )?;
            Ok(())
        })
        .unwrap();
        drop(db);
        let db = Db::open(&folder.path().join("db"), None).unwrap();
        note(&db, Event::Share, "new");
        let page = read(&db, &Filter::default(), None, 9).unwrap();
        assert_eq!(said(&page), ["a.txt", "Eve", "new"]);
        assert_eq!(page.events[0]["actor"], json!({ "kind": "user", "id": "b", "name": "Bob" }), "also when he is gone");
        assert_eq!(page.events[1]["result"], "refused");
        let refused = Filter { result: Some("refused".into()), ..Filter::default() };
        assert_eq!(said(&read(&db, &refused, None, 9).unwrap()), ["Eve"]);
        assert_eq!(said(&read(&db, &Filter::default(), Some(&page.cursor), 9).unwrap()), Vec::<&str>::new());
    }

    #[test]
    fn repeated_ones_are_counted_and_bounded() {
        let repeats = Repeats::default();
        let entry = Entry::new(Event::AccessRefused, &By::unknown(Origin::at("192.0.2.1"))).refused("x");
        let first = |key: &str| repeats.is_first(&mut key.to_owned(), &mut entry.clone());
        assert!(first("a") && !first("a") && !first("a") && first("b"));
        assert!(repeats.over(false).is_empty(), "not before the hour is over");
        let over = repeats.over(true);
        assert_eq!((over.len(), &over[0].details["again"]), (1, &json!(2)));
        assert!(first("a"), "then it starts again");
        let recorded = (0..5 * KINDS).filter(|n| first(&n.to_string())).count();
        assert!(recorded <= KINDS + 1, "{recorded}");
        assert_eq!(repeats.over(true).iter().map(|e| e.details["again"].as_u64().unwrap()).sum::<u64>() as usize, 5 * KINDS - recorded);
    }
}
