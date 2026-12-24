//! Public links: making them, and opening them without being signed in. What
//! may be seen through one is in `model::links`, how much in `visitors`.

use super::{Admin, files, with_access};
use crate::{
    app::App,
    audit::{By, Entry as Record, Event, Origin, repeated_among},
    auth::{self, Client, Session},
    error::{Error, Result},
    model::{
        Kind,
        links::{self, Change, Crumb, New, Opened, Password, Rules, Shown, Shut},
        package::Entry,
    },
    visitors::{Place, WHOLE_FOLDER},
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderName, HeaderValue, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, patch, post, put},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub fn routes() -> Router<App> {
    let public = Router::new()
        .route("/s/{token}", get(page))
        .route("/api/public/{token}", get(top))
        .route("/api/public/{token}/password", post(unlock))
        .route("/api/public/{token}/items/{id}", get(folder))
        .route("/api/public/{token}/items/{id}/content", get(content))
        .route("/api/public/{token}/items/{id}/zip", get(zip))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn(unlisted));
    Router::new()
        .route("/api/items/{id}/public-links", get(of_item).post(create))
        .route("/api/public-links", get(mine))
        .route("/api/public-links/{id}", patch(change).delete(end))
        .route("/api/admin/public-links", get(all))
        .route("/api/admin/public-links/rules", put(set_rules))
        .route("/api/admin/public-links/{id}", delete(end_any))
        .merge(public)
}

// MARK: - Making them

#[derive(Deserialize)]
struct Wanted {
    #[serde(default)]
    label: String,
    password: Option<String>,
    /// Milliseconds since 1970.
    expires: Option<i64>,
}

/// Tells a value that is null from one that isn't there.
fn given<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(value: D) -> std::result::Result<Option<Option<T>>, D::Error> {
    Option::deserialize(value).map(Some)
}

#[derive(Deserialize)]
struct Changed {
    label: Option<String>,
    #[serde(default, deserialize_with = "given")]
    password: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    expires: Option<Option<i64>>,
    #[serde(default)]
    renew: bool,
}

/// Works on a password where that holds up nobody.
async fn slowly<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work).await.map_err(|e| Error::Internal(format!("checking a password failed: {e}")))
}

async fn hashed(password: Option<String>) -> Result<Option<Password>> {
    match password {
        Some(password) => slowly(move || Password::new(&password)).await?.map(Some),
        None => Ok(None),
    }
}

fn address(app: &App, token: &str) -> String {
    format!("{}s/{token}", app.config.public_url)
}

async fn of_item(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    let find = move |db: &Connection, a: &_| Ok(json!({ "links": links::of_item(db, a, &id)?, "rules": links::rules(db)? }));
    with_access(&app, &session, find).await.map(Json)
}

async fn mine(State(app): State<App>, session: Session) -> Result<Json<Value>> {
    with_access(&app, &session, |db, a| Ok(json!({ "links": links::made_by(db, a)?, "rules": links::rules(db)? }))).await.map(Json)
}

/// The only answer with the address in it, besides that of a new address.
async fn create(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(new): Json<Wanted>,
) -> Result<Json<Value>> {
    let new = New { label: new.label, password: hashed(new.password).await?, expires: new.expires };
    let (link, token) = with_access(&app, &session, move |db, a| links::create(db, a, &id, new)).await?;
    Ok(Json(json!({ "link": link, "address": address(&app, &token) })))
}

async fn change(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(new): Json<Changed>,
) -> Result<Json<Value>> {
    let password = match new.password {
        Some(password) => Some(hashed(password).await?),
        None => None,
    };
    let change = Change { label: new.label, password, expires: new.expires, renew: new.renew };
    let token = with_access(&app, &session, move |db, a| links::change(db, a, &id, change)).await?;
    Ok(Json(json!({ "address": token.map(|token| address(&app, &token)) })))
}

async fn end(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    with_access(&app, &session, move |db, a| links::end(db, a, &id)).await?;
    Ok(Json(json!({})))
}

async fn all(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    app.db.run(|tx| Ok(json!({ "links": links::all(tx)?, "rules": links::rules(tx)? }))).await.map(Json)
}

async fn end_any(State(app): State<App>, Admin(session): Admin, Path(id): Path<String>) -> Result<Json<Value>> {
    let end = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        links::end_any(tx, &session.by(), &id)
    };
    app.db.run(end).await?;
    Ok(Json(json!({})))
}

async fn set_rules(State(app): State<App>, Admin(session): Admin, Json(rules): Json<Rules>) -> Result<Json<Rules>> {
    let config = app.config.clone();
    let set = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        if rules.loosen(&links::rules(tx)?) {
            auth::confirm(tx, &config, &session, "set_public_links")?;
        }
        links::set_rules(tx, &session.by(), &rules)?;
        links::rules(tx)
    };
    app.db.run(set).await.map(Json)
}

// MARK: - Opening them
//
// Nobody here is signed in. If a browser sends its session along, nothing looks
// at it: whoever opens a link sees what everyone does.

/// Search engines are to leave these alone.
async fn unlisted(request: axum::extract::Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    let robots = HeaderValue::from_static("noindex, nofollow, noarchive");
    response.headers_mut().insert(HeaderName::from_static("x-robots-tag"), robots);
    response
}

/// The same for every link, whether it works or not.
async fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../../web/public.html")).into_response()
}

const TICKET: &str = "filgruvan-link";

/// Someone who came with a link.
struct Visitor {
    app: App,
    token: String,
    address: String,
    ticket: Option<Vec<u8>>,
}

impl Visitor {
    fn new(app: &App, client: Client, token: String, headers: &HeaderMap) -> Self {
        let cookies = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split("; "));
        let ticket = cookies.filter_map(|pair| pair.strip_prefix(&Self::cookie(app))?.strip_prefix('=')).find_map(|text| B64.decode(text).ok());
        Self { app: app.clone(), token, address: client.0, ticket }
    }

    /// With https, the browser insists that only https sets it.
    fn cookie(app: &App) -> String {
        format!("{}{TICKET}", if app.config.is_https() { "__Secure-" } else { "" })
    }

    fn by(&self) -> By {
        By::unknown(Origin { via: Some("link".into()), ..Origin::at(&self.address) })
    }

    /// Does something with the link, if it works. Whatever is wrong with it,
    /// the answer is the same; only the log knows more.
    async fn with_link<T: Send + 'static>(
        &self, cost: u32, work: impl FnOnce(&Connection, &Opened) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.app.visitors.ask(&self.address, cost)?;
        let token = self.token.clone();
        let found = {
            let _turn = self.app.visitors.desk().await?;
            let work = move |tx: &rusqlite::Transaction| match links::open(tx, &token)? {
                Ok(opened) => work(tx, &opened).map(Ok),
                Err(shut) => Ok(Err(shut)),
            };
            self.app.db.run(work).await?
        };
        match found {
            Ok(done) => Ok(done),
            Err(Shut { why, link }) => {
                self.refuse(why, link).await;
                Err(Error::NoLink)
            }
        }
    }

    /// The same, for what only those see who know the password.
    async fn inside<T: Send + 'static>(
        &self, cost: u32, work: impl FnOnce(&Connection, &Opened) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let (app, ticket) = (self.app.clone(), self.ticket.clone());
        self.with_link(cost, move |db, opened| {
            if opened.is_locked(&app.token_key, ticket.as_deref()) { Err(Error::LinkLocked) } else { work(db, opened) }
        })
        .await
    }

    async fn refuse(&self, why: &str, link: Option<(String, String)>) {
        let key = format!("{} {why} {}", self.address, link.as_ref().map_or("", |(link, _)| link));
        let mut entry = Record::new(Event::PublicLinkRefused, &self.by()).refused(why);
        let mut item = None;
        if let Some((link, of)) = link {
            entry = entry.with("link", link);
            item = Some(of);
        } else {
            entry = entry.saying("An address that is no link");
        }
        repeated_among(&self.app, &self.app.visitors.refused, key, entry, item).await;
    }

    /// Something this visitor did, to be recorded with what they get for it.
    fn note(&self, event: Event, what: &str) -> Note {
        Note { app: self.app.clone(), by: self.by(), event, key: format!("{} {what}", self.address), took: !what.is_empty() }
    }
}

/// An entry in the log. More of the same within an hour are counted there, and
/// count as one for the link.
struct Note {
    app: App,
    by: By,
    event: Event,
    key: String,
    took: bool,
}

/// Visitors and what each did that are told apart in an hour.
const TOLD_APART: usize = 5000;

impl Note {
    fn save(self, db: &Connection, opened: &Opened, item: &str, size: Option<u64>) -> Result<()> {
        let seen = &self.app.visitors.seen;
        let key = format!("{} {} {}", opened.link.id, self.event.name(), self.key);
        if seen.again(&key) {
            return Ok(());
        }
        let mut entry = Record::new(self.event, &self.by).item(db, item)?.with("link", &opened.link.id);
        if !opened.link.label.is_empty() {
            entry = entry.with("label", &opened.link.label);
        }
        if let Some(size) = size {
            entry = entry.with("size", size);
        }
        entry.save(db)?;
        opened.count(db, self.took)?;
        seen.crowded(TOLD_APART).iter().try_for_each(|entry| entry.save(db))?;
        seen.begin(key, entry);
        Ok(())
    }
}

#[derive(Serialize)]
struct Folder {
    item: Shown,
    /// From what is shared down to it.
    path: Vec<Crumb>,
    items: Vec<Shown>,
    next: Option<String>,
}

const PAGE: usize = 500;

#[derive(Deserialize)]
struct After {
    after: Option<String>,
}

fn look_into(db: &Connection, opened: &Opened, id: &str, after: Option<&str>) -> Result<Folder> {
    let (item, path) = opened.item(db, id)?;
    let (items, next) = match item.kind {
        Kind::Folder => opened.children(db, id, after, PAGE)?,
        _ => (vec![], None),
    };
    Ok(Folder { item: Shown::from(&item), path, items, next })
}

/// What the link is to: a file, or a folder with what is in it.
async fn top(
    State(app): State<App>, client: Client, Path(token): Path<String>, headers: HeaderMap,
) -> Result<Json<Folder>> {
    let visitor = Visitor::new(&app, client, token, &headers);
    let note = visitor.note(Event::OpenPublicLink, "");
    let look = move |db: &Connection, opened: &Opened| {
        let folder = look_into(db, opened, &opened.top.id, None)?;
        note.save(db, opened, &opened.top.id, None)?;
        Ok(folder)
    };
    visitor.inside(1, look).await.map(Json)
}

/// Something in it.
async fn folder(
    State(app): State<App>, client: Client, Path((token, id)): Path<(String, String)>, Query(q): Query<After>, headers: HeaderMap,
) -> Result<Json<Folder>> {
    let visitor = Visitor::new(&app, client, token, &headers);
    let note = visitor.note(Event::OpenPublicLink, "");
    let look = move |db: &Connection, opened: &Opened| {
        let folder = look_into(db, opened, &id, q.after.as_deref())?;
        // Someone may come straight here, from an address they kept.
        note.save(db, opened, &opened.top.id, None)?;
        Ok(folder)
    };
    visitor.inside(1, look).await.map(Json)
}

#[derive(Deserialize)]
struct Tried {
    password: String,
}

/// Takes a password, and gives a ticket for it: a cookie that only goes to this
/// link, and says nothing to anything else here.
async fn unlock(
    State(app): State<App>, client: Client, Path(token): Path<String>, headers: HeaderMap, Json(tried): Json<Tried>,
) -> Result<Response> {
    let visitor = Visitor::new(&app, client, token, &headers);
    let find = |_: &Connection, opened: &Opened| Ok((opened.link.id.clone(), opened.link.item.clone(), opened.password()));
    let (link, item, password) = visitor.with_link(1, find).await?;
    let Some(password) = password else { return Ok(Json(json!({})).into_response()) };
    let (known, right) = {
        let turn = app.visitors.check(&link, &visitor.address).await;
        if turn.is_err() {
            visitor.refuse("too_many_passwords", Some((link.clone(), item.clone()))).await;
        }
        let _turn = turn?;
        slowly(move || {
            let right = password.is(&tried.password);
            (password, right)
        })
        .await?
    };
    if !right {
        visitor.refuse("wrong_password", Some((link, item))).await;
        return Err(Error::WrongPassword);
    }
    app.visitors.knew(&link, &visitor.address);
    let (name, secure) = (Visitor::cookie(&app), if app.config.is_https() { "; Secure" } else { "" });
    let (ticket, seconds) = (B64.encode(known.ticket(&link, &app.token_key)), links::TICKET / 1000);
    let path = format!("/api/public/{}", visitor.token);
    let cookie = format!("{name}={ticket}; Path={path}; HttpOnly; SameSite=Strict; Max-Age={seconds}{secure}");
    Ok(([(header::SET_COOKIE, cookie)], Json(json!({}))).into_response())
}

#[derive(Deserialize)]
struct Showing {
    /// Show it in the browser, if it is of a kind that is safe to.
    inline: Option<String>,
}

/// A file as it is now, or a package as an archive.
async fn content(
    State(app): State<App>, client: Client, Path((token, id)): Path<(String, String)>, Query(q): Query<Showing>, headers: HeaderMap,
) -> Result<Response> {
    let visitor = Visitor::new(&app, client, token, &headers);
    let inline = q.inline.is_some();
    let known = headers.get(header::IF_NONE_MATCH).cloned();
    // Before the place, so that those who may not have it take up none.
    let wanted = id.clone();
    visitor.inside(1, move |db, opened| opened.contents(db, &wanted).map(drop)).await?;
    let place = app.visitors.place(&visitor.address).await?;
    let notes = [Event::Preview, Event::Download].map(|event| visitor.note(event, &id));
    let find = move |db: &Connection, opened: &Opened| {
        let (item, object, size) = opened.contents(db, &id)?;
        if item.kind == Kind::Package || known.is_none_or(|known| known != format!("\"{object}\"").as_str()) {
            let [preview, download] = notes;
            let shown = inline && item.kind == Kind::File && files::inline_type(&item.name).is_some();
            (if shown { preview } else { download }).save(db, opened, &item.id, Some(item.size))?;
        }
        Ok((item, object, size))
    };
    let (item, object, size) = visitor.inside(0, find).await?;
    let response = if item.kind == Kind::Package {
        let entries = files::read_short_manifest(&app, object, LONGEST_LIST).await?.entries;
        files::send_zip(app.clone(), &item.name, entries)
    } else {
        files::as_file(files::send(&app, object, size, &headers).await?, &item.name, inline)
    };
    Ok(watched(app, response, place, visitor.token))
}

/// Files and folders in one archive for a visitor. The server has all their
/// names in memory while it is sent.
const MOST_IN_ZIP: usize = 20_000;
/// The list of what is in a package, in bytes.
const LONGEST_LIST: u64 = 16 << 20;

/// A whole folder as an archive.
async fn zip(
    State(app): State<App>, client: Client, Path((token, id)): Path<(String, String)>, headers: HeaderMap,
) -> Result<Response> {
    let visitor = Visitor::new(&app, client, token, &headers);
    visitor.inside(WHOLE_FOLDER, |_, _| Ok(())).await?;
    let place = app.visitors.place(&visitor.address).await?;
    let note = visitor.note(Event::Download, &id);
    let find = move |db: &Connection, opened: &Opened| {
        let (item, _) = opened.item(db, &id)?;
        if item.kind != Kind::Folder {
            return Err(Error::Invalid("Only a folder can be downloaded so.".into()));
        }
        let entries = opened.everything(db, &id, MOST_IN_ZIP)?.ok_or_else(too_much)?;
        note.save(db, opened, &id, Some(entries.iter().map(|e| e.size).sum()))?;
        Ok((item.name, entries))
    };
    let (name, found) = visitor.inside(0, find).await?;
    // A package is a folder there, with its own list of what is in it.
    let mut entries: Vec<Entry> = vec![];
    for entry in found {
        let (Kind::Package, Some(object)) = (entry.kind, &entry.object) else {
            entries.push(entry);
            continue;
        };
        let inside = files::read_short_manifest(&app, object.clone(), LONGEST_LIST).await?.entries;
        if entries.len() + inside.len() > MOST_IN_ZIP {
            return Err(too_much());
        }
        let top = entry.path.clone();
        entries.push(Entry { kind: Kind::Folder, object: None, size: 0, ..entry });
        entries.extend(inside.into_iter().map(|part| Entry { path: format!("{top}/{}", part.path), ..part }));
    }
    Ok(watched(app.clone(), files::send_zip(app, &name, entries), place, visitor.token))
}

fn too_much() -> Error {
    Error::Invalid("There is too much in that folder for one download. Take the folders in it one by one.".into())
}

/// How long a visitor may take for 4 MB. Whoever takes none of it for so long
/// gives their place to someone else.
const STALLED: Duration = Duration::from_secs(300);
/// How often a long download looks whether the link still works.
const LOOK_AGAIN: Duration = Duration::from_secs(30);

/// Sends an answer for as long as the link works and someone takes it. The
/// place is given back when it ends, however that comes.
fn watched(app: App, response: Response, place: Place, token: String) -> Response {
    let (parts, body) = response.into_parts();
    let (sender, receiver) = tokio::sync::mpsc::channel::<std::result::Result<Bytes, axum::Error>>(1);
    tokio::spawn(async move {
        let _place = place;
        let mut looked = Instant::now();
        let mut body = body.into_data_stream();
        while let Some(chunk) = futures_util::StreamExt::next(&mut body).await {
            if looked.elapsed() > LOOK_AGAIN {
                looked = Instant::now();
                let token = token.clone();
                if !app.db.run(move |tx| links::still_works(tx, &token)).await.unwrap_or(false) {
                    _ = sender.send(Err(axum::Error::new("the link was turned off"))).await;
                    return;
                }
            }
            let failed = chunk.is_err();
            if !matches!(tokio::time::timeout(STALLED, sender.send(chunk)).await, Ok(Ok(()))) || failed {
                return;
            }
        }
    });
    Response::from_parts(parts, Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver)))
}
