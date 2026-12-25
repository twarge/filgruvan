//! Folders, files and their contents.

use super::with_access;
use crate::{
    app::App,
    audit::{Entry as Record, Event, TOGETHER},
    auth::Session,
    blocks,
    crypto::{new_id, sha256},
    db::now,
    error::{Error, Result},
    model::{
        self, Commit, Committed, Contents, Details, Found, Item, Kind, NewObject, Patch, Step, Version, history,
        package::{self, Entry, Manifest},
        timeline::{self, Timeline},
    },
    store::{CHUNK, chunk_len, chunks},
    zip,
};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::ops::Range;

pub fn routes() -> Router<App> {
    let parts = put(put_part).layer(DefaultBodyLimit::max(CHUNK as usize));
    let small = post(upload_small).layer(DefaultBodyLimit::max(CHUNK as usize));
    let known = post(known_contents).layer(DefaultBodyLimit::max(32 << 20));
    let pictures = get(picture).put(put_picture).layer(DefaultBodyLimit::max(model::LARGEST_PICTURE as usize));
    let packages = post(commit_package).layer(DefaultBodyLimit::max(256 << 20));
    Router::new()
        .route("/api/spaces", get(spaces))
        .route("/api/items/{id}", get(item).patch(update).delete(delete))
        .route("/api/items/{id}/children", get(children))
        .route("/api/items/{id}/content", get(content))
        .route("/api/items/{id}/blocks", get(blocks))
        .route("/api/items/{id}/fork", get(fork))
        .route("/api/items/{id}/picture", pictures)
        .route("/api/items/{id}/manifest", get(manifest))
        .route("/api/items/{id}/parts/{object}", get(part))
        .route("/api/items/{id}/timeline", get(timeline))
        .route("/api/items/{id}/versions", get(versions))
        .route("/api/items/{id}/versions/{version}/restore", post(restore_version))
        .route("/api/folders", post(create_folder))
        .route("/api/links", post(create_link))
        .route("/api/packages", packages)
        .route("/api/trash", get(trash).delete(empty_trash))
        .route("/api/deletions", get(deletions).delete(undo_deletions))
        .route("/api/search", get(search))
        .route("/api/changes", get(changes))
        .route("/api/history/{id}", get(moment))
        .route("/api/history/{id}/moments", get(moments))
        .route("/api/history/{id}/restore", post(restore_past))
        .route("/api/uploads", post(create_upload))
        .route("/api/uploads/small", small)
        .route("/api/uploads/known", known)
        .route("/api/uploads/{id}", get(upload).delete(cancel_upload))
        .route("/api/uploads/{id}/parts/{part}", parts)
        .route("/api/uploads/{id}/finish", post(finish_upload))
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
    /// In a folder in the trash that this person's Mac doesn't show. It has
    /// heard of the deletion of all that is in it, and may ask if that is so.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    gone: bool,
}

async fn item(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<ItemAndPath>> {
    with_access(&app, &session, move |db, a| {
        let item = model::item(db, a, &id)?;
        Ok(ItemAndPath { gone: model::in_gone_folder(db, a, &item)?, path: model::path(db, a, &id)?, item })
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct ChildrenQuery {
    /// Only the one of this name, if there is one.
    name: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

async fn children(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<ChildrenQuery>,
) -> Result<Json<model::Page>> {
    let limit = q.limit.unwrap_or(500).clamp(1, 2000);
    with_access(&app, &session, move |db, a| match q.name {
        Some(name) => model::child(db, a, &id, &name),
        None => model::children(db, a, &id, q.after.as_deref(), limit),
    })
    .await
    .map(Json)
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

#[derive(Deserialize)]
struct NewLink {
    parent: String,
    name: String,
    target: String,
    #[serde(flatten)]
    details: Details,
}

async fn create_link(State(app): State<App>, session: Session, Json(q): Json<NewLink>) -> Result<Json<Item>> {
    with_access(&app, &session, move |db, a| model::create_link(db, a, &q.parent, &q.name, &q.target, &q.details))
        .await
        .map(Json)
}

async fn update(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(patch): Json<Patch>,
) -> Result<Json<Item>> {
    if (patch.trashed == Some(true) || patch.target.is_some()) && (patch.base.is_none() || patch.seen.is_none()) {
        return Err(Error::Invalid("Update your client to send the item’s revisions before trashing it or changing a link.".into()));
    }
    with_access(&app, &session, move |db, a| model::update(db, a, &id, &patch)).await.map(Json)
}

#[derive(Deserialize)]
struct DeleteQuery {
    /// Only if it still has the contents of this revision.
    base: Option<i64>,
    /// The `meta_rev` it had when the client last looked.
    seen: Option<i64>,
    /// Even if it wasn't in the trash.
    #[serde(default)]
    for_good: bool,
}

async fn delete(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<DeleteQuery>,
) -> Result<Json<Value>> {
    with_access(&app, &session, move |db, a| model::delete(db, a, &id, q.base, q.seen, q.for_good).map(drop)).await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct TrashQuery {
    /// Also what others threw away, and what never stopped in a Mac's Trash.
    #[serde(default)]
    all: bool,
}

async fn trash(State(app): State<App>, session: Session, Query(q): Query<TrashQuery>) -> Result<Json<Value>> {
    let list = with_access(&app, &session, move |db, a| {
        let list = if q.all { serde_json::to_value(model::all_trash(db, a)?) } else { serde_json::to_value(model::trash(db, a)?) };
        Ok(list.unwrap())
    });
    list.await.map(Json)
}

async fn empty_trash(State(app): State<App>, session: Session) -> Result<Json<Value>> {
    let count = with_access(&app, &session, move |db, a| {
        let mut count = 0;
        for trashed in model::all_trash(db, a)?.into_iter().filter(|t| t.mine) {
            // One may have been inside another, or have someone else's around it.
            match model::delete(db, a, &trashed.item.id, None, None, true) {
                Ok(_) => count += 1,
                Err(Error::NotFound | Error::Forbidden(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Record::new(Event::EmptyTrash, a.by()).with("items", count).saying(format!("{count} items")).save(db)?;
        Ok(count)
    })
    .await?;
    Ok(Json(json!({ "deleted": count })))
}

#[derive(Deserialize)]
struct SinceQuery {
    since: i64,
    /// What was deleted later stays so.
    until: Option<i64>,
}

/// How much someone has deleted lately, for a Mac to ask whether they meant to.
async fn deletions(
    State(app): State<App>, session: Session, Query(q): Query<SinceQuery>,
) -> Result<Json<model::Deletions>> {
    with_access(&app, &session, move |db, a| model::deletions(db, a, q.since)).await.map(Json)
}

async fn undo_deletions(
    State(app): State<App>, session: Session, Query(q): Query<SinceQuery>,
) -> Result<Json<Value>> {
    let count = with_access(&app, &session, move |db, a| {
        let count = model::undo_deletions(db, a, q.since, q.until)?;
        Record::new(Event::UndoDeletions, a.by()).with("items", count).saying(format!("{count} items")).save(db)?;
        Ok(count)
    });
    Ok(Json(json!({ "restored": count.await? })))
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

#[derive(Deserialize)]
struct TimelineQuery {
    before: Option<i64>,
}

async fn timeline(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<TimelineQuery>,
) -> Result<Json<Timeline>> {
    let full = app.config.full_timelines;
    with_access(&app, &session, move |db, a| timeline::timeline(db, a, &id, q.before, 200, full)).await.map(Json)
}

async fn versions(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Vec<Version>>> {
    with_access(&app, &session, move |db, a| model::versions(db, a, &id)).await.map(Json)
}

async fn restore_version(
    State(app): State<App>, session: Session, Path((id, version)): Path<(String, String)>,
) -> Result<Json<Item>> {
    let (user, keep) = (session.user.clone(), app.config.retention.versions);
    with_access(&app, &session, move |db, a| model::restore_version(db, a, &user, &id, &version, keep)).await.map(Json)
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
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(q): Json<FromThePast>,
) -> Result<Json<history::Restored>> {
    let (user, keep) = (session.user.clone(), app.config.retention.versions);
    with_access(&app, &session, move |db, a| {
        let done = history::restore(db, a, &user, &id, &q.items, q.at, keep)?;
        let names: Vec<&str> = done.items.iter().map(|i| i.name.as_str()).collect();
        let entry = Record::new(Event::RestorePast, a.by()).item(db, &id)?.with("at", q.at);
        let entry = entry.with("restored", done.restored).with("missing", done.missing);
        entry.with("items", done.items.iter().map(|i| &i.id).collect::<Vec<_>>()).saying(names.join(", ")).save(db)?;
        Ok(done)
    })
    .await
    .map(Json)
}

// MARK: - Uploads
//
// A file arrives in parts of `CHUNK` bytes, in any order and several at once.
// It becomes visible all at once when committed, or not at all.
//
// What goes into something larger, a package or a file with a resource fork,
// is finished first: complete, and in its place on the NAS, but not visible
// either. Committing the larger thing then takes all of it together.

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
    app.db.run(move |tx| Ok(tx.execute("INSERT INTO uploads (id, user, size, created_at) VALUES (?1, ?2, ?3, ?4)", row)?)).await?;
    Ok(Json(json!({ "id": id, "part_size": CHUNK, "parts": chunks(size) })))
}

/// The size of someone's own upload.
async fn upload_size(app: &App, session: &Session, id: &str) -> Result<u64> {
    let (id, user) = (id.to_owned(), session.user.id.clone());
    let query = "SELECT size FROM uploads WHERE id = ?1 AND user = ?2 AND state < 2";
    app.db.run(move |tx| tx.query_row(query, (id, user), |r| r.get(0)).optional()?.ok_or(Error::UploadGone)).await
}

/// Puts a complete upload in its place on the NAS. Doing so twice is fine.
async fn finish(app: &App, session: &Session, id: &str) -> Result<NewObject> {
    let size = upload_size(app, session, id).await?;
    let upload = id.to_owned();
    let (hash, finished, parts) = app
        .db
        .run(move |tx| {
            let mut parts = tx.prepare("SELECT hash FROM upload_parts WHERE upload = ?1 ORDER BY part")?;
            let parts = parts.query_map([&upload], |r| r.get(0))?.collect::<rusqlite::Result<Vec<Option<Vec<u8>>>>>()?;
            if parts.len() as u64 != chunks(size) {
                return Err(Error::Invalid("Some of the file hasn’t arrived yet.".into()));
            }
            let hash = parts.iter().map(Option::as_deref).collect::<Option<Vec<_>>>().map(model::content_hash);
            let state: i64 = tx.query_row("SELECT state FROM uploads WHERE id = ?1", [upload], |r| r.get(0))?;
            Ok((hash, state == 1, parts))
        })
        .await?;
    if !finished {
        // A previous attempt may have renamed the file just before a
        // restart. Verify both paths. Each read has its own NAS timeout. Only
        // what came before a restart is still to be read: that can take
        // minutes for a large file.
        let name = id.to_owned();
        let (mut object, published) = app.io(move |store| {
            if store.is_committed(&name) {
                Ok((store.open(&name)?, true))
            } else {
                Ok((store.resume(&name)?, false))
            }
        }).await?;
        if object.size != size {
            return Err(Error::UploadGone);
        }
        for (index, expected) in parts.into_iter().enumerate() {
            let index = index as u64;
            // Read back when it came, or by an earlier try: a client waits
            // only so long, and each of its tries has to get further.
            if app.is_checked(id, index) {
                continue;
            }
            let (file, valid) = app.io(move |_| {
                let valid = object.matches_part(index, expected.as_deref().unwrap_or_default())?;
                Ok((object, valid))
            }).await?;
            if !valid {
                // Let a resumable client resend the failed part. A file
                // already renamed into the store must never be rewritten.
                let upload = id.to_owned();
                if published {
                    app.db.run(move |tx| Ok(tx.execute("UPDATE uploads SET state = 2 WHERE id = ?1 AND state = 0", [upload])?)).await?;
                    return Err(Error::UploadGone);
                }
                app.db.run(move |tx| Ok(tx.execute("DELETE FROM upload_parts WHERE upload = ?1 AND part = ?2", (upload, index))?)).await?;
                return Err(Error::PartDamaged(index));
            }
            app.note_checked(id, index);
            object = file;
        }
        if !published {
            let name = id.to_owned();
            app.io(move |store| store.commit(object, &name)).await?;
        }
        let row = (id.to_owned(), hash.clone(), now());
        let sql = "UPDATE uploads SET state = 1, hash = ?2, created_at = ?3 WHERE id = ?1 AND state < 2";
        // It may have become too old just now, and is about to be removed.
        if app.db.run(move |tx| Ok(tx.execute(sql, row)?)).await? == 0 {
            return Err(Error::UploadGone);
        }
    }
    Ok(NewObject { id: id.to_owned(), size, hash })
}

async fn finish_upload(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    let lock = app.upload_lock(&id);
    let _alone = lock.write().await;
    let done = finish(&app, &session, &id).await?;
    app.forget_upload_lock(&id);
    Ok(Json(json!({ "id": id, "hash": done.hash })))
}

/// All of a small file in one request. A package can have thousands.
async fn upload_small(State(app): State<App>, session: Session, body: Bytes) -> Result<Json<Value>> {
    let done = store_small(&app, &session, body).await?;
    Ok(Json(json!({ "id": done.id, "hash": done.hash })))
}

async fn store_small(app: &App, session: &Session, body: Bytes) -> Result<NewObject> {
    let (id, size) = (new_id(), body.len() as u64);
    let hash = model::content_hash((size > 0).then(|| sha256(&body)).as_ref().map(|h| &h[..]));
    // Known to the database first, so that nothing stays behind unnoticed.
    let row = (id.clone(), session.user.id.clone(), size, now(), hash.clone());
    let sql = "INSERT INTO uploads (id, user, size, created_at, hash) VALUES (?1, ?2, ?3, ?4, ?5)";
    app.db.run(move |tx| Ok(tx.execute(sql, row)?)).await?;
    let object = id.clone();
    app.io(move |store| store.write_whole(&object, &body)).await?;
    let done = id.clone();
    app.db.run(move |tx| Ok(tx.execute("UPDATE uploads SET state = 1 WHERE id = ?1", [done])?)).await?;
    Ok(NewObject { id, size, hash: Some(hash) })
}

#[derive(Deserialize)]
struct Hashes {
    hashes: Vec<String>,
    /// The package they are for.
    item: Option<String>,
}

/// Which of these contents needn't be sent: a package has or had them, or
/// someone has uploaded them before without using them, in a large save that
/// was cut off.
async fn known_contents(State(app): State<App>, session: Session, Json(q): Json<Hashes>) -> Result<Json<Value>> {
    let user = session.user.id.clone();
    let found = with_access(&app, &session, move |db, a| {
        if let Some(item) = &q.item {
            model::item(db, a, item)?;
        }
        let mut query = db.prepare(
            "WITH asked(hash) AS (SELECT value FROM json_each(?2))
             SELECT hash, id FROM uploads WHERE user = ?1 AND state = 1 AND hash IN asked
             UNION ALL SELECT o.hash, o.id FROM uses u JOIN objects o ON o.id = u.object WHERE u.node = ?3 AND o.hash IN asked",
        )?;
        let asked = (user, serde_json::to_string(&q.hashes).unwrap(), q.item);
        let found = query.query_map(asked, |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(found.collect::<rusqlite::Result<std::collections::BTreeMap<String, String>>>()?)
    });
    Ok(Json(json!(found.await?)))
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
    use std::hash::{DefaultHasher, Hash, Hasher};
    // Bound the lock table while allowing independent parts in parallel.
    static WRITERS: [tokio::sync::Mutex<()>; 256] = [const { tokio::sync::Mutex::const_new(()) }; 256];
    let mut key = DefaultHasher::new();
    (&id, part).hash(&mut key);
    let reading = app.upload_lock(&id).read_owned().await;
    let writing = WRITERS[key.finish() as u8 as usize].lock().await;
    let size = upload_size(&app, &session, &id).await?;
    if part >= chunks(size) || body.len() != chunk_len(size, part) {
        return Err(Error::Invalid("That part doesn’t fit the upload.".into()));
    }
    let hash = sha256(&body);
    let upload = id.clone();
    let received = app.db.run(move |tx| {
        let sql = "SELECT hash FROM upload_parts WHERE upload = ?1 AND part = ?2";
        Ok(tx.query_row(sql, (upload, part), |r| r.get::<_, Option<Vec<u8>>>(0)).optional()?)
    }).await?;
    if let Some(previous) = received {
        if previous.as_deref() != Some(hash.as_slice()) {
            return Err(Error::Changed);
        }
        return Ok(Json(json!({})));
    }
    // A timed-out request can outlive the handler on a blocking thread.
    // Keep both locks until the actual write and receipt have finished.
    let object = id.clone();
    let sent = hash.clone();
    let (valid, guards) = app.io(move |store| {
        let file = store.resume(&object)?;
        file.write_part(part, &body)?;
        // Read back now, and not all of a large file at the end.
        Ok((file.matches_part(part, &sent)?, (reading, writing)))
    }).await?;
    if !valid {
        return Err(Error::Unavailable(format!("part {part} of upload {id} was not stored as it was sent")));
    }
    let upload = id.clone();
    // The locks last until the note, too: a commit in between would forget
    // the upload, and the note would stay for good.
    let _guards = app.db.run(move |tx| {
        tx.execute("INSERT INTO upload_parts VALUES (?1, ?2, ?3)", (upload, part, hash))?;
        Ok(guards)
    }).await?;
    app.note_checked(&id, part);
    Ok(Json(json!({})))
}

async fn commit(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(commit): Json<Commit>,
) -> Result<Json<Committed>> {
    let lock = app.upload_lock(&id);
    let _alone = lock.write().await;
    let key = id.clone();
    if let Some(done) = with_access(&app, &session, move |db, a| model::answered(db, a, &key)).await? {
        app.forget_upload_lock(&id);
        return Ok(Json(done));
    }
    let size = upload_size(&app, &session, &id).await?;
    let commit = with_access(&app, &session, move |db, a| {
        model::check_commit(db, a, &commit, Kind::File, size)?;
        Ok(commit)
    })
    .await?;
    let new = finish(&app, &session, &id).await?;
    let (user, keep, key) = (session.user.clone(), app.config.retention.versions, id.clone());
    let committed = with_access(&app, &session, move |db, a| {
        let fork = commit.fork.as_ref().map(|fork| model::finished_upload(db, a, fork)).transpose()?;
        model::commit(db, a, &user, &key, &Contents::of_file(new).with_fork(fork), &commit, keep)
    })
    .await?;
    app.forget_upload_lock(&id);
    Ok(Json(committed))
}

#[derive(Deserialize)]
struct PackageCommit {
    /// Made up by the client for this save, to ask about it again.
    key: String,
    entries: Vec<Entry>,
    #[serde(flatten)]
    commit: Commit,
}

/// Saves a package, whole. The files in it have been uploaded, or were in it.
async fn commit_package(State(app): State<App>, session: Session, Json(q): Json<PackageCommit>) -> Result<Json<Committed>> {
    let PackageCommit { key, mut entries, commit } = q;
    if key.len() != 32 {
        return Err(Error::Invalid("A save needs a key of 32 characters.".into()));
    }
    let lock = app.upload_lock(&key);
    let _alone = lock.write().await;
    let (asked, manifest, user) = (key.clone(), new_id(), session.user.id.clone());
    let object = manifest.clone();
    let checked = with_access(&app, &session, move |db, a| {
        if let Some(done) = model::answered(db, a, &asked)? {
            return Ok(Err(done));
        }
        package::check(&entries)?;
        let contents = package::gather(db, a, commit.item.as_deref(), &mut entries)?;
        model::check_commit(db, a, &commit, Kind::Package, contents.new.iter().map(|o| o.size).sum())?;
        let row = (object, user, now());
        db.execute("INSERT INTO uploads (id, user, size, created_at) VALUES (?1, ?2, 0, ?3)", row)?;
        Ok(Ok((entries, commit)))
    });
    let (mut entries, commit) = match checked.await? {
        Ok(checked) => checked,
        Err(done) => return Ok(Json(done)),
    };
    let hash = package::hash(&entries);
    let list = Manifest { entries: entries.clone() };
    let object = manifest.clone();
    let size = app
        .io(move |store| {
            let list = serde_json::to_vec(&list).unwrap();
            store.write_whole(&object, &list).map(|()| list.len() as u64)
        })
        .await?;
    let (user, keep, save) = (session.user.clone(), app.config.retention.versions, key.clone());
    let committed = with_access(&app, &session, move |db, a| {
        let mut contents = package::gather(db, a, commit.item.as_deref(), &mut entries)?;
        contents.object = manifest.clone();
        contents.new.push(NewObject { id: manifest, size, hash });
        model::commit(db, a, &user, &save, &contents, &commit, keep)
    })
    .await?;
    app.forget_upload_lock(&key);
    Ok(Json(committed))
}

async fn cancel_upload(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Value>> {
    let lock = app.upload_lock(&id);
    let _alone = lock.write().await;
    // First of all no save may take it any more. If this is cut off after
    // that, `tidy` finishes it.
    let row = (id.clone(), session.user.id.clone());
    let sql = "UPDATE uploads SET state = 2 WHERE id = ?1 AND user = ?2 AND state < 2";
    if app.db.run(move |tx| Ok(tx.execute(sql, row)?)).await? == 0 {
        return Err(Error::UploadGone);
    }
    app.remove_upload(&id).await?;
    Ok(Json(json!({})))
}

// MARK: - Downloads

#[derive(Deserialize)]
struct ContentQuery {
    version: Option<String>,
    /// Show it in the browser, if it is of a kind that is safe to.
    inline: Option<String>,
}

/// Records that someone was given the contents of something. It comes before
/// they are sent: not all of them may arrive, but none go unrecorded. What is
/// fetched in pieces, `in_part`, is recorded again only after an hour.
#[derive(Clone)]
pub(super) struct Reading {
    app: App,
    session: String,
    in_part: bool,
    noted: std::sync::Arc<Noted>,
}

/// What is taken for recorded already, so that another piece asked for at the
/// same time isn't as well. If it then wasn't, that is taken back.
struct Noted(App, std::sync::Mutex<Vec<String>>);

impl Drop for Noted {
    fn drop(&mut self) {
        self.1.get_mut().unwrap().drain(..).for_each(|key| self.0.recent.forget(&key));
    }
}

impl Reading {
    pub fn new(app: &App, session: &Session, in_part: bool) -> Self {
        let noted = std::sync::Arc::new(Noted(app.clone(), std::sync::Mutex::default()));
        Self { app: app.clone(), session: session.id.clone(), in_part, noted }
    }
    /// A version's object, or for what comes with the contents nothing.
    fn key(&self, item: &str, object: &str) -> String {
        format!("{} {item} {object}", self.session)
    }
    pub fn record(&self, db: &rusqlite::Connection, item: &Item, object: &str, entry: Record) -> Result<()> {
        let key = self.key(&item.id, object);
        if self.in_part && self.app.recent.has(&key, TOGETHER) {
            return Ok(());
        }
        entry.item(db, &item.id)?.with("size", item.size).save(db)?;
        if self.in_part {
            self.app.recent.note(key.clone());
            self.noted.1.lock().unwrap().push(key);
        }
        Ok(())
    }
    /// Once that is certain.
    pub fn done(&self, item: &str, objects: &[&str]) {
        self.noted.1.lock().unwrap().clear();
        objects.iter().for_each(|object| self.app.recent.note(self.key(item, object)));
    }
}

async fn content(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<ContentQuery>,
    headers: HeaderMap,
) -> Result<Response> {
    let version = q.version.clone();
    let reading = Reading::new(&app, &session, headers.contains_key(header::RANGE));
    let (known, inline) = (headers.get(header::IF_NONE_MATCH).cloned(), q.inline.is_some());
    let read = reading.clone();
    let (item, object, size) = with_access(&app, &session, move |db, a| {
        let (item, object, size) = model::contents(db, a, &id, version.as_deref())?;
        // Who has them already is sent nothing. A package always goes whole.
        if item.kind == Kind::Package || known.is_none_or(|known| known != format!("\"{object}\"").as_str()) {
            let shown = inline && inline_type(&item.name).is_some();
            let mut entry = Record::new(if shown { Event::Preview } else { Event::Download }, a.by());
            if let Some(version) = version {
                entry = entry.with("version", version);
            }
            if read.in_part {
                entry = entry.with("part", "bytes");
            }
            read.record(db, &item, &object, entry)?;
        }
        Ok((item, object, size))
    })
    .await?;
    reading.done(&item.id, &[&object, ""]);
    if item.kind == Kind::Package {
        return zipped(app, &item, object).await;
    }
    let mut response = send(&app, object, size, &headers).await?;
    if q.version.is_none() {
        response.headers_mut().insert("x-filgruvan-revision", item.content_rev.into());
    }
    Ok(as_file(response, &item.name, q.inline.is_some()))
}

/// Says what a file is, and that it is to be shown if a browser can do that
/// safely. Otherwise it is only to be kept.
pub(super) fn as_file(mut response: Response, name: &str, inline: bool) -> Response {
    let mut set = |name, value: &str| response.headers_mut().insert(name, HeaderValue::from_str(value).unwrap());
    let shown = if inline { inline_type(name) } else { None };
    set(header::CONTENT_TYPE, shown.unwrap_or("application/octet-stream"));
    set(header::CONTENT_DISPOSITION, &disposition(if shown.is_some() { "inline" } else { "attachment" }, name));
    // What people store must never run as a page of this server.
    let policy = match shown {
        Some("application/pdf") => "default-src 'none'; style-src 'unsafe-inline'; frame-ancestors 'self'",
        _ => "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'; frame-ancestors 'self'",
    };
    set(header::CONTENT_SECURITY_POLICY, policy);
    response
}

pub(super) fn disposition(how: &str, name: &str) -> String {
    let name = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC);
    format!("{how}; filename*=UTF-8''{name}")
}

/// Contents that no browser is to make anything of.
fn as_data(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'"));
    response
}

// MARK: - Small pictures
//
// A Mac makes them, as it can show far more kinds of files than this server
// should ever try to read.

#[derive(Deserialize)]
struct PictureQuery {
    version: Option<String>,
}

/// Has no body if there is none.
async fn picture(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<PictureQuery>, headers: HeaderMap,
) -> Result<Response> {
    let found = with_access(&app, &session, move |db, a| model::picture(db, a, &id, q.version.as_deref())).await?;
    let Some((object, _)) = found else { return Ok(StatusCode::NO_CONTENT.into_response()) };
    let tag = format!("\"{object}\"");
    let known = headers.get(header::IF_NONE_MATCH).is_some_and(|v| v == tag.as_str());
    let caching = [(header::ETAG, tag), (header::CACHE_CONTROL, "private, no-cache".to_owned())];
    if known {
        return Ok((StatusCode::NOT_MODIFIED, caching).into_response());
    }
    let data = app.io(move |store| store.open(&object)?.read_chunk(0)).await?;
    let kind = picture_type(&data).ok_or_else(|| Error::Internal("a picture is of no known kind".into()))?;
    let policy = "sandbox; default-src 'none'";
    let kind = [(header::CONTENT_TYPE, kind), (header::CONTENT_SECURITY_POLICY, policy), (header::CONTENT_DISPOSITION, "inline")];
    Ok((caching, kind, data).into_response())
}

/// The kinds that every browser and Mac can show.
fn picture_type(data: &[u8]) -> Option<&'static str> {
    match data {
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        _ => None,
    }
}

#[derive(Deserialize)]
struct NewPicture {
    /// The contents that it shows.
    revision: i64,
}

/// Adds the picture of a file that came without one, as from a browser.
async fn put_picture(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<NewPicture>, body: Bytes,
) -> Result<Json<Value>> {
    if picture_type(&body).is_none() {
        return Err(Error::Invalid("A picture has to be a JPEG or a PNG.".into()));
    }
    let item = id.clone();
    if with_access(&app, &session, move |db, a| model::wants_picture(db, a, &item, q.revision)).await? {
        let new = store_small(&app, &session, body).await?;
        with_access(&app, &session, move |db, a| {
            if model::wants_picture(db, a, &id, q.revision)? {
                Record::new(Event::AddPicture, a.by()).item(db, &id)?.save(db)?;
            }
            model::add_picture(db, a, &id, q.revision, &new)
        })
        .await?;
    }
    Ok(Json(json!({})))
}

/// The resource fork of a file.
async fn fork(
    State(app): State<App>, session: Session, Path(id): Path<String>, headers: HeaderMap,
) -> Result<Response> {
    let reading = Reading::new(&app, &session, true);
    let read = reading.clone();
    let (item, object, size) = with_access(&app, &session, move |db, a| {
        let (item, object) = model::fork(db, a, &id)?;
        let size = model::part(db, a, &id, &object)?;
        read.record(db, &item, "", Record::new(Event::Download, a.by()).with("part", "resource fork"))?;
        Ok((item, object, size))
    })
    .await?;
    reading.done(&item.id, &[""]);
    let mut response = as_data(send(&app, object, size, &headers).await?);
    response.headers_mut().insert("x-filgruvan-revision", item.content_rev.into());
    Ok(response)
}

/// A file in a package.
async fn part(
    State(app): State<App>, session: Session, Path((id, object)): Path<(String, String)>, headers: HeaderMap,
) -> Result<Response> {
    let asked = object.clone();
    let reading = Reading::new(&app, &session, true);
    let (read, item) = (reading.clone(), id.clone());
    let size = with_access(&app, &session, move |db, a| {
        let size = model::part(db, a, &id, &asked)?;
        let item = model::item(db, a, &id)?;
        read.record(db, &item, "", Record::new(Event::Download, a.by()).with("part", "file in it"))?;
        Ok(size)
    })
    .await?;
    reading.done(&item, &[""]);
    Ok(as_data(send(&app, object, size, &headers).await?))
}

#[derive(Clone, Deserialize)]
pub(super) struct Which {
    /// A file in a package. Otherwise it is the item's own contents.
    object: Option<String>,
}

impl Which {
    pub fn is_whole(&self) -> bool {
        self.object.is_none()
    }
    pub fn find(&self, db: &rusqlite::Connection, a: &model::Access, id: &str) -> Result<(Item, String, u64)> {
        if let Some(object) = &self.object {
            let size = model::part(db, a, id, object)?;
            return Ok((model::item(db, a, id)?, object.clone(), size));
        }
        let found = model::contents(db, a, id, None)?;
        if found.0.kind == Kind::File { Ok(found) } else { Err(Error::Invalid("Name a file in the package.".into())) }
    }
}

/// What contents are made of, for a device that has an older copy, see
/// `blocks`. No list for small ones, and 202 if it is still being made.
async fn blocks(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<Which>, headers: HeaderMap,
) -> Result<Response> {
    // The pieces that are fetched next belong to this.
    let reading = Reading::new(&app, &session, true);
    let (read, whole) = (reading.clone(), q.is_whole());
    let (item, object, size) = with_access(&app, &session, move |db, a| {
        let (item, object, size) = q.find(db, a, &id)?;
        if size >= blocks::SMALLEST {
            let key = if whole { &object } else { "" };
            read.record(db, &item, key, Record::new(Event::Download, a.by()).with("part", "changes"))?;
        }
        Ok((item, object, size))
    })
    .await?;
    if size < blocks::SMALLEST {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    reading.done(&item.id, &[if whole { &object } else { "" }, ""]);
    let Some((list, length)) = blocks::list(&app, &object).await? else { return Ok(StatusCode::ACCEPTED.into_response()) };
    let mut response = as_data(send(&app, list, length, &headers).await?);
    response.headers_mut().insert("x-filgruvan-revision", item.content_rev.into());
    response.headers_mut().insert("x-filgruvan-object", HeaderValue::from_str(&object).unwrap());
    Ok(response)
}

async fn read_manifest(app: &App, object: String) -> Result<Manifest> {
    read_short_manifest(app, object, u64::MAX).await
}

/// The same, unless it is longer than that.
pub(super) async fn read_short_manifest(app: &App, object: String, longest: u64) -> Result<Manifest> {
    let list = app
        .io(move |store| {
            let object = store.open(&object)?;
            if object.size > longest {
                return Ok(vec![]);
            }
            (0..chunks(object.size)).map(|i| object.read_chunk(i)).collect::<std::result::Result<Vec<_>, _>>()
        })
        .await?;
    if list.is_empty() {
        return Err(Error::Invalid("There is too much in that for one download.".into()));
    }
    serde_json::from_slice(&list.concat()).map_err(|e| Error::Internal(format!("a package’s list is unreadable: {e}")))
}

#[derive(Deserialize)]
struct ManifestQuery {
    version: Option<String>,
}

/// What is in a package.
async fn manifest(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<ManifestQuery>,
) -> Result<Json<Value>> {
    let reading = Reading::new(&app, &session, false);
    let read = reading.clone();
    let (item, object, _) = with_access(&app, &session, move |db, a| {
        let found = model::contents(db, a, &id, q.version.as_deref())?;
        if found.0.kind != Kind::Package {
            return Err(Error::Invalid("That isn’t a package.".into()));
        }
        let mut entry = Record::new(Event::Download, a.by());
        if let Some(version) = q.version {
            entry = entry.with("version", version);
        }
        read.record(db, &found.0, &found.1, entry)?;
        Ok(found)
    })
    .await?;
    reading.done(&item.id, &[""]);
    let entries = read_manifest(&app, object).await?.entries;
    Ok(Json(json!({ "item": item, "entries": entries })))
}

/// A whole package for a browser, which has no other way to take one.
pub(super) async fn zipped(app: App, item: &Item, manifest: String) -> Result<Response> {
    let entries = read_manifest(&app, manifest).await?.entries;
    Ok(send_zip(app, &item.name, entries))
}

/// Files and folders in one archive, in a folder with that name.
pub(super) fn send_zip(app: App, name: &str, entries: Vec<Entry>) -> Response {
    let (members, length) = zip::plan(name, &entries);
    let (sender, receiver) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(2);
    tokio::spawn(async move {
        if let Err(e) = write_zip(&app, &entries, &members, &sender).await {
            _ = sender.send(Err(std::io::Error::other(format!("{e:?}")))).await;
        }
    });
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_owned()),
        (header::CONTENT_LENGTH, length.to_string()),
        (header::CACHE_CONTROL, "private, no-cache".to_owned()),
        (header::CONTENT_DISPOSITION, disposition("attachment", &format!("{name}.zip"))),
        (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'".to_owned()),
    ];
    (headers, Body::from_stream(tokio_stream::wrappers::ReceiverStream::new(receiver))).into_response()
}

async fn write_zip(
    app: &App, entries: &[Entry], members: &[zip::Member], out: &tokio::sync::mpsc::Sender<std::io::Result<Bytes>>,
) -> Result<()> {
    // Sending fails when the browser has gone away. Then there is no one to tell.
    let mut crcs = vec![];
    let above = members.iter().zip(std::iter::once(None).chain(entries.iter().map(Some)));
    for (member, entry) in above {
        let mut crc = zip::Crc::default();
        let mut small = vec![];
        let mut large = None;
        if let Some(target) = entry.and_then(|e| e.target.as_ref()) {
            small = target.as_bytes().to_vec();
            crc.add(&small);
        } else if let Some(object) = entry.and_then(|e| e.object.clone()) {
            let object = std::sync::Arc::new(app.io(move |store| store.open(&object)).await?);
            if object.size != member.size {
                return Err(Error::Internal("an object’s length is not what the package says".into()));
            }
            // The checksum comes first, so what doesn't fit in memory is read twice.
            for index in 0..chunks(object.size) {
                let object = object.clone();
                let chunk = app.io(move |_| object.read_chunk(index)).await?;
                crc.add(&chunk);
                small = chunk;
            }
            large = (object.size > CHUNK).then_some(object);
        }
        crcs.push(crc.value());
        if out.send(Ok(zip::header(member, crc.value()).into())).await.is_err() {
            return Ok(());
        }
        let Some(object) = large else {
            if out.send(Ok(small.into())).await.is_err() {
                return Ok(());
            }
            continue;
        };
        for index in 0..chunks(object.size) {
            let object = object.clone();
            let chunk = app.io(move |_| object.read_chunk(index)).await?;
            if out.send(Ok(chunk.into())).await.is_err() {
                return Ok(());
            }
        }
    }
    _ = out.send(Ok(zip::directory(members, &crcs).into())).await;
    Ok(())
}

/// An object, or the part of it that was asked for.
pub(super) async fn send(app: &App, object: String, size: u64, headers: &HeaderMap) -> Result<Response> {
    // An object never changes, so its name says everything about its contents.
    let tag = format!("\"{object}\"");
    let mut response = HeaderMap::new();
    let mut set = |name, value: &str| response.insert(name, HeaderValue::from_str(value).unwrap());
    set(header::ETAG, &tag);
    set(header::CACHE_CONTROL, "private, no-cache");
    set(header::ACCEPT_RANGES, "bytes");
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
    Ok((status, response, stream(app.clone(), object, size, range).await?).into_response())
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
pub(super) fn inline_type(name: &str) -> Option<&'static str> {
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
