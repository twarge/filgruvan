//! Folders, files and their contents.

use super::with_access;
use crate::{
    app::App,
    auth::{Client, Session},
    crypto::new_id,
    db::{self, now},
    error::{Error, Result},
    model::{self, Commit, Committed, Details, Found, Item, Kind, Patch, Step, Version, history},
    store::{CHUNK, chunk_len, chunks},
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ops::Range;

pub fn routes() -> Router<App> {
    let parts = put(put_part).layer(DefaultBodyLimit::max(CHUNK as usize));
    Router::new()
        .route("/api/spaces", get(spaces))
        .route("/api/items/{id}", get(item).patch(update).delete(delete))
        .route("/api/items/{id}/children", get(children))
        .route("/api/items/{id}/content", get(content))
        .route("/api/items/{id}/versions", get(versions))
        .route("/api/items/{id}/versions/{version}/restore", post(restore_version))
        .route("/api/folders", post(create_folder))
        .route("/api/trash", get(trash).delete(empty_trash))
        .route("/api/search", get(search))
        .route("/api/changes", get(changes))
        .route("/api/history/{id}", get(moment))
        .route("/api/history/{id}/moments", get(moments))
        .route("/api/history/{id}/restore", post(restore_past))
        .route("/api/uploads", post(create_upload))
        .route("/api/uploads/{id}", get(upload).delete(cancel_upload))
        .route("/api/uploads/{id}/parts/{part}", parts)
        .route("/api/uploads/{id}/commit", post(commit))
}

async fn spaces(State(app): State<App>, session: Session) -> Result<Json<Value>> {
    let work = |db: &_, a: &_| Ok(json!({ "items": model::spaces(db, a)?, "cursor": model::cursor(db, a)? }));
    with_access(&app, &session, work).await.map(Json)
}

#[derive(Serialize)]
struct ItemAndPath {
    #[serde(flatten)]
    item: Item,
    path: Vec<Step>,
}

async fn item(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<ItemAndPath>> {
    with_access(&app, &session, move |db, a| {
        Ok(ItemAndPath { item: model::item(db, a, &id)?, path: model::path(db, &id)? })
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct ChildrenQuery {
    after: Option<String>,
    limit: Option<usize>,
}

async fn children(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<ChildrenQuery>,
) -> Result<Json<model::Page>> {
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    with_access(&app, &session, move |db, a| model::children(db, a, &id, q.after.as_deref(), limit)).await.map(Json)
}

#[derive(Deserialize)]
struct NewFolder {
    parent: String,
    name: String,
    #[serde(flatten)]
    details: Details,
}

async fn create_folder(State(app): State<App>, session: Session, Json(q): Json<NewFolder>) -> Result<Json<Item>> {
    with_access(&app, &session, move |db, a| model::create_folder(db, a, &q.parent, &q.name, &q.details)).await.map(Json)
}

async fn update(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>, Json(patch): Json<Patch>,
) -> Result<Json<Item>> {
    let user = session.user.id.clone();
    with_access(&app, &session, move |db, a| {
        let item = model::update(db, a, &id, &patch)?;
        if let Some(trashed) = patch.trashed {
            db::audit(db, Some(&user), if trashed { "trash" } else { "restore" }, &item.name, &client.0)?;
        }
        Ok(item)
    })
    .await
    .map(Json)
}

async fn delete(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>,
) -> Result<Json<Value>> {
    let user = session.user.id.clone();
    with_access(&app, &session, move |db, a| {
        let item = model::delete(db, a, &id)?;
        db::audit(db, Some(&user), "delete", &item.name, &client.0)
    })
    .await?;
    Ok(Json(json!({})))
}

async fn trash(State(app): State<App>, session: Session) -> Result<Json<Vec<Item>>> {
    with_access(&app, &session, model::trash).await.map(Json)
}

async fn empty_trash(State(app): State<App>, session: Session, client: Client) -> Result<Json<Value>> {
    let user = session.user.id.clone();
    let count = with_access(&app, &session, move |db, a| {
        let mut count = 0;
        for item in model::trash(db, a)? {
            // One may have been inside another, or in a space only viewed.
            match model::delete(db, a, &item.id) {
                Ok(_) => count += 1,
                Err(Error::NotFound | Error::Forbidden(_)) => {}
                Err(e) => return Err(e),
            }
        }
        db::audit(db, Some(&user), "empty_trash", &format!("{count} items"), &client.0)?;
        Ok(count)
    })
    .await?;
    Ok(Json(json!({ "deleted": count })))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

async fn search(State(app): State<App>, session: Session, Query(q): Query<SearchQuery>) -> Result<Json<Vec<Found>>> {
    with_access(&app, &session, move |db, a| model::search(db, a, &q.q, 100)).await.map(Json)
}

#[derive(Deserialize)]
struct ChangesQuery {
    since: Option<String>,
}

/// Without `since`, the present cursor and nothing else.
async fn changes(State(app): State<App>, session: Session, Query(q): Query<ChangesQuery>) -> Result<Json<model::Changes>> {
    with_access(&app, &session, move |db, a| match q.since {
        Some(since) => model::changes(db, a, &since, 500),
        None => Ok(model::Changes { changed: vec![], deleted: vec![], cursor: model::cursor(db, a)?, more: false }),
    })
    .await
    .map(Json)
}

// MARK: - Versions

async fn versions(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Vec<Version>>> {
    with_access(&app, &session, move |db, a| model::versions(db, a, &id)).await.map(Json)
}

async fn restore_version(
    State(app): State<App>, session: Session, client: Client, Path((id, version)): Path<(String, String)>,
) -> Result<Json<Item>> {
    let (user, keep) = (session.user.clone(), app.config.retention.versions);
    with_access(&app, &session, move |db, a| {
        let item = model::restore_version(db, a, &user, &id, &version, keep)?;
        db::audit(db, Some(&user.id), "restore_version", &item.name, &client.0)?;
        Ok(item)
    })
    .await
    .map(Json)
}

// MARK: - The past

#[derive(Deserialize)]
struct MomentQuery {
    at: i64,
}

async fn moment(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<MomentQuery>,
) -> Result<Json<history::Moment>> {
    with_access(&app, &session, move |db, a| history::moment(db, a, &id, q.at)).await.map(Json)
}

async fn moments(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Vec<i64>>> {
    with_access(&app, &session, move |db, a| history::moments(db, a, &id)).await.map(Json)
}

#[derive(Deserialize)]
struct FromThePast {
    at: i64,
    items: Vec<String>,
}

async fn restore_past(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>, Json(q): Json<FromThePast>,
) -> Result<Json<history::Restored>> {
    let (user, keep) = (session.user.clone(), app.config.retention.versions);
    with_access(&app, &session, move |db, a| {
        let done = history::restore(db, a, &user, &id, &q.items, q.at, keep)?;
        let names: Vec<&str> = done.items.iter().map(|i| i.name.as_str()).collect();
        db::audit(db, Some(&user.id), "restore_past", &names.join(", "), &client.0)?;
        Ok(done)
    })
    .await
    .map(Json)
}

// MARK: - Uploads
//
// A file arrives in parts of `CHUNK` bytes, in any order and several at once.
// It becomes visible all at once when committed, or not at all.

#[derive(Deserialize)]
struct NewUpload {
    size: u64,
}

async fn create_upload(State(app): State<App>, session: Session, Json(q): Json<NewUpload>) -> Result<Json<Value>> {
    if q.size > 1 << 42 {
        return Err(Error::Invalid("That file is too large.".into()));
    }
    let (id, size) = (new_id(), q.size);
    let object = id.clone();
    app.io(move |store| {
        // Leave the NAS room to breathe, and backups room to be written.
        if store.space()?.free < size.saturating_add(1 << 30) {
            return Err(crate::store::StoreError::Full);
        }
        store.create(&object, size).map(drop)
    })
    .await?;
    let row = (id.clone(), session.user.id, size, now());
    app.db.run(move |tx| Ok(tx.execute("INSERT INTO uploads VALUES (?1, ?2, ?3, ?4)", row)?)).await?;
    Ok(Json(json!({ "id": id, "part_size": CHUNK, "parts": chunks(size) })))
}

/// The size of someone's own upload.
async fn upload_size(app: &App, session: &Session, id: &str) -> Result<u64> {
    let (id, user) = (id.to_owned(), session.user.id.clone());
    app.db
        .run(move |tx| {
            Ok(tx.query_row("SELECT size FROM uploads WHERE id = ?1 AND user = ?2", (id, user), |r| r.get(0))?)
        })
        .await
}

/// Which parts have arrived, for a client that lost its connection.
async fn upload(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    let size = upload_size(&app, &session, &id).await?;
    let received = app
        .db
        .run(move |tx| {
            let mut parts = tx.prepare("SELECT part FROM upload_parts WHERE upload = ?1 ORDER BY part")?;
            let parts = parts.query_map([id], |r| r.get(0))?;
            Ok(parts.collect::<rusqlite::Result<Vec<u64>>>()?)
        })
        .await?;
    Ok(Json(json!({ "size": size, "part_size": CHUNK, "parts": chunks(size), "received": received })))
}

async fn put_part(
    State(app): State<App>, session: Session, Path((id, part)): Path<(String, u64)>, body: Bytes,
) -> Result<Json<Value>> {
    let lock = app.upload_lock(&id);
    let _writing = lock.read().await;
    let size = upload_size(&app, &session, &id).await?;
    if part >= chunks(size) || body.len() != chunk_len(size, part) {
        return Err(Error::Invalid("That part doesn’t fit the upload.".into()));
    }
    let object = id.clone();
    app.io(move |store| store.resume(&object)?.write_chunk(part, &body)).await?;
    app.db.run(move |tx| Ok(tx.execute("INSERT OR IGNORE INTO upload_parts VALUES (?1, ?2)", (id, part))?)).await?;
    Ok(Json(json!({})))
}

async fn commit(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(commit): Json<Commit>,
) -> Result<Json<Committed>> {
    let lock = app.upload_lock(&id);
    let _alone = lock.write().await;
    let (user, object) = (session.user.clone(), id.clone());
    if let Some(done) = with_access(&app, &session, move |db, a| model::committed(db, a, &user, &object)).await? {
        app.forget_upload_lock(&id);
        return Ok(Json(done));
    }
    let size = upload_size(&app, &session, &id).await?;
    let upload = id.clone();
    let commit = with_access(&app, &session, move |db, a| {
        let received: u64 =
            db.query_row("SELECT count(*) FROM upload_parts WHERE upload = ?1", [upload], |r| r.get(0))?;
        if received != chunks(size) {
            return Err(Error::Invalid("Some of the file hasn’t arrived yet.".into()));
        }
        model::check_commit(db, a, &commit, size)?;
        Ok(commit)
    })
    .await?;
    let object = id.clone();
    app.io(move |store| {
        // A commit that was cut off after this step is being repeated.
        if store.is_committed(&object) { Ok(()) } else { store.commit(store.resume(&object)?, &object) }
    })
    .await?;
    let (user, keep, object) = (session.user.clone(), app.config.retention.versions, id.clone());
    let committed = with_access(&app, &session, move |db, a| {
        let committed = model::commit(db, a, &user, &object, size, &commit, keep)?;
        db.execute("DELETE FROM uploads WHERE id = ?1", [object])?;
        Ok(committed)
    })
    .await?;
    app.forget_upload_lock(&id);
    Ok(Json(committed))
}

async fn cancel_upload(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    let lock = app.upload_lock(&id);
    let _alone = lock.write().await;
    upload_size(&app, &session, &id).await?;
    let object = id.clone();
    app.io(move |store| store.remove(&object)).await?;
    app.forget_upload_lock(&id);
    app.db.run(move |tx| Ok(tx.execute("DELETE FROM uploads WHERE id = ?1", [id])?)).await?;
    Ok(Json(json!({})))
}

// MARK: - Downloads

#[derive(Deserialize)]
struct ContentQuery {
    version: Option<String>,
    /// Show it in the browser, if it is of a kind that is safe to.
    inline: Option<String>,
}

async fn content(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>, Query(q): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    let version = q.version.clone();
    let user = session.user.id.clone();
    let ranged = headers.contains_key(header::RANGE);
    let (item, object, size) = with_access(&app, &session, move |db, a| {
        let found = model::contents(db, a, &id, version.as_deref())?;
        if !ranged {
            db::audit(db, Some(&user), "download", &found.0.name, &client.0)?;
        }
        Ok(found)
    })
    .await?;
    debug_assert_eq!(item.kind, Kind::File);

    // An object never changes, so its name says everything about its contents.
    let tag = format!("\"{object}\"");
    let mut response = HeaderMap::new();
    let mut set = |name, value: &str| response.insert(name, HeaderValue::from_str(value).unwrap());
    set(header::ETAG, &tag);
    if q.version.is_none() {
        set(header::HeaderName::from_static("x-filgruvan-revision"), &item.content_rev.to_string());
    }
    set(header::CACHE_CONTROL, "private, no-cache");
    set(header::ACCEPT_RANGES, "bytes");
    let shown = q.inline.and_then(|_| inline_type(&item.name));
    set(header::CONTENT_TYPE, shown.unwrap_or("application/octet-stream"));
    let name = percent_encoding::utf8_percent_encode(&item.name, percent_encoding::NON_ALPHANUMERIC);
    let how = if shown.is_some() { "inline" } else { "attachment" };
    set(header::CONTENT_DISPOSITION, &format!("{how}; filename*=UTF-8''{name}"));
    // What people store must never run as a page of this server.
    let policy = match shown {
        Some("application/pdf") => "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'self'",
        _ => "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'",
    };
    set(header::CONTENT_SECURITY_POLICY, policy);

    if headers.get(header::IF_NONE_MATCH).is_some_and(|v| v == tag.as_str()) {
        return Ok((StatusCode::NOT_MODIFIED, response).into_response());
    }
    let fresh = headers.get(header::IF_RANGE).is_none_or(|v| v == tag.as_str());
    let range = headers.get(header::RANGE).filter(|_| fresh).and_then(|v| v.to_str().ok());
    let (status, range) = match range.map(|r| parse_range(r, size)) {
        None | Some(Asked::Everything) => (StatusCode::OK, 0..size),
        Some(Asked::Part(range)) => (StatusCode::PARTIAL_CONTENT, range),
        Some(Asked::Nothing) => {
            let unsatisfied = [(header::CONTENT_RANGE, format!("bytes */{size}"))];
            return Ok((StatusCode::RANGE_NOT_SATISFIABLE, unsatisfied).into_response());
        }
    };
    let mut set = |name, value: String| response.insert(name, HeaderValue::from_str(&value).unwrap());
    if status == StatusCode::PARTIAL_CONTENT {
        set(header::CONTENT_RANGE, format!("bytes {}-{}/{size}", range.start, range.end - 1));
    }
    set(header::CONTENT_LENGTH, (range.end - range.start).to_string());
    Ok((status, response, stream(app, object, size, range).await?).into_response())
}

/// Decrypts and sends chunk by chunk. The first is read before the answer
/// begins, so that a missing NAS is an error and not an empty file.
async fn stream(app: App, object: String, size: u64, range: Range<u64>) -> Result<Body> {
    let object = std::sync::Arc::new(app.io(move |store| store.open(&object)).await?);
    if object.size != size {
        return Err(Error::Internal("an object’s length is not what the database says".into()));
    }
    let read = move |at: u64| {
        let (app, object, end) = (app.clone(), object.clone(), range.end);
        async move {
            let index = at / CHUNK;
            let chunk = Bytes::from(app.io(move |_| object.read_chunk(index)).await?);
            let start = index * CHUNK;
            let until = end.min(start + chunk.len() as u64);
            Ok::<_, Error>((chunk.slice((at - start) as usize..(until - start) as usize), until))
        }
    };
    if range.is_empty() {
        return Ok(Body::empty());
    }
    let (first, next) = read(range.start).await?;
    let rest = futures_util::stream::try_unfold(next, move |at| {
        let read = (at < range.end).then(|| read(at));
        async move {
            match read {
                Some(read) => read.await.map(Some).map_err(|e| std::io::Error::other(format!("{e:?}"))),
                None => Ok(None),
            }
        }
    });
    let first = futures_util::stream::iter([Ok(first)]);
    Ok(Body::from_stream(futures_util::StreamExt::chain(first, rest)))
}

#[derive(Debug, PartialEq)]
enum Asked {
    Everything,
    Part(Range<u64>),
    Nothing,
}

/// One range, as every client here sends. Several, or something unreadable,
/// get the whole file, as HTTP allows.
fn parse_range(text: &str, size: u64) -> Asked {
    let Some((from, to)) = text.strip_prefix("bytes=").and_then(|r| r.split_once('-')) else { return Asked::Everything };
    let range = match (from.trim().parse::<u64>(), to.trim().parse::<u64>()) {
        (Ok(from), Ok(to)) if from <= to => from..size.min(to.saturating_add(1)),
        (Ok(from), Err(_)) if to.trim().is_empty() => from..size,
        (Err(_), Ok(last)) if from.trim().is_empty() => size.saturating_sub(last)..size,
        _ => return Asked::Everything,
    };
    if range.is_empty() { Asked::Nothing } else { Asked::Part(range) }
}

/// Kinds a browser can show without running anything. SVG and HTML are left
/// out on purpose.
fn inline_type(name: &str) -> Option<&'static str> {
    let extension = name.rsplit_once('.')?.1.to_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "pdf" => "application/pdf",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "txt" | "md" | "log" | "csv" | "json" | "toml" | "yaml" | "yml" | "xml" | "swift" | "rs" | "py" | "c" | "h"
        | "js" | "css" | "sh" => "text/plain; charset=utf-8",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(parse_range("bytes=0-9", 100), Asked::Part(0..10));
        assert_eq!(parse_range("bytes=90-", 100), Asked::Part(90..100));
        assert_eq!(parse_range("bytes=-10", 100), Asked::Part(90..100));
        assert_eq!(parse_range("bytes=-1000", 100), Asked::Part(0..100));
        assert_eq!(parse_range("bytes=0-18446744073709551615", 100), Asked::Part(0..100));
        assert_eq!(parse_range("bytes=100-", 100), Asked::Nothing);
        assert_eq!(parse_range("bytes=0-0", 0), Asked::Nothing);
        for whole in ["bytes=9-0", "bytes=1-2,4-5", "bytes=-", "lines=1-2", "bytes=x-y"] {
            assert_eq!(parse_range(whole, 100), Asked::Everything, "{whole}");
        }
    }
}
