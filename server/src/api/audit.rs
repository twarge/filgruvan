//! Reading the audit log, for auditors and their programs. Nothing here
//! changes it. See docs/audit.md.

use crate::{
    app::App,
    audit::{self, By, Entry, Event, Filter, Origin, Page, Trail, Who},
    auth::{self, Session, vouched},
    crypto::{new_id, new_secret, sha256},
    db::{self, now},
    error::{Error, Result},
};
use axum::{
    Json, Router,
    extract::{FromRequestParts, Path, Query, State},
    http::{header, request::Parts},
    routing::{delete, get},
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const DAY: i64 = 86_400_000;
/// What a key begins with, so that it can be told from others, also by tools
/// that look for keys where they shouldn't be.
const KEY: &str = "filgruvan-audit-";
const LONGEST: i64 = 365;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/audit/events", get(events))
        .route("/api/audit/types", get(types))
        .route("/api/audit/keys", get(keys).post(create_key))
        .route("/api/audit/keys/{id}", delete(delete_key))
}

const AUDITORS: &str = "That’s for administrators and auditors.";

/// Someone who may read the log, in a browser where they showed their passkey
/// a few minutes ago.
struct Auditor(Session);

impl FromRequestParts<App> for Auditor {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let session = <Session as FromRequestParts<App>>::from_request_parts(parts, app).await?;
        if !app.config.reads_audit(&session.user) {
            return Err(Error::Forbidden(AUDITORS));
        }
        session.is_open()?;
        Ok(Self(session))
    }
}

/// The same, or a program with a key. The key opens nothing else.
struct Reader;

impl FromRequestParts<App> for Reader {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let bearer = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        let key = bearer.and_then(|v| v.strip_prefix("Bearer ")).filter(|key| key.starts_with(KEY));
        let by = match key {
            Some(key) => {
                let trail = parts.extensions.get::<Trail>().cloned().unwrap_or_default();
                trail.has_credential();
                let by = with_key(app, key, audit::address(&parts.extensions)).await?;
                trail.is_by(by.clone());
                by
            }
            None => Auditor::from_request_parts(parts, app).await?.0.by(),
        };
        note_reader(app, &by).await?;
        Ok(Self)
    }
}

/// A key is worth what whoever made it may do now, and nothing once the
/// provider refuses them.
async fn with_key(app: &App, key: &str, address: String) -> Result<By> {
    let (token, config) = (sha256(key.as_bytes()), app.config.clone());
    app.db
        .run(move |tx| {
            let query = "SELECT k.id, k.name, k.used_at, u.is_admin, u.groups, u.id FROM audit_keys k JOIN users u ON u.id = k.created_by
                         WHERE k.token = ?1 AND k.expires_at > ?2";
            let found = tx.query_row(query, (token, now()), |r| {
                let groups: Vec<String> = serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default();
                let may = config.may_audit(r.get(3)?, &groups);
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, Option<i64>>(2)?, may, r.get::<_, String>(5)?))
            });
            let (id, name, used, may, maker) = found.optional()?.ok_or(Error::SignedOut)?;
            if !may || !vouched(tx, &maker)? {
                return Err(Error::SignedOut);
            }
            if used.is_none_or(|used| now() - used > 5 * 60_000) {
                tx.execute("UPDATE audit_keys SET used_at = ?2 WHERE id = ?1", (&id, now()))?;
            }
            let from = Origin { via: Some("key".into()), ..Origin::at(&address) };
            Ok(By { who: Who::Program { id, name }, from })
        })
        .await
}

/// That the log is read belongs in it too. But a program that asks for news
/// each minute mustn't be the only news there is.
async fn note_reader(app: &App, by: &By) -> Result<()> {
    let who = match &by.who {
        Who::User { id, .. } | Who::Program { id, .. } => id,
        _ => return Ok(()),
    };
    let key = format!("{who} reads from {}", by.from.address);
    if app.recent.has(&key, DAY) {
        return Ok(());
    }
    let entry = Entry::new(Event::ReadLog, by);
    app.db.run(move |tx| entry.save(tx)).await?;
    app.recent.note(key);
    Ok(())
}

/// A filter that isn't known is an error: an auditor would take what comes
/// back for less than it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    /// From an earlier page, or `now`.
    cursor: Option<String>,
    limit: Option<usize>,
    since: Option<String>,
    until: Option<String>,
    user: Option<String>,
    item: Option<String>,
    #[serde(rename = "type")]
    types: Option<String>,
    category: Option<String>,
    result: Option<String>,
    #[serde(default)]
    newest_first: bool,
}

/// Milliseconds since 1970 as everywhere here, or a date and time as in RFC 3339.
fn time(text: Option<String>) -> Result<Option<i64>> {
    let read = |text: String| {
        let time = text.parse().ok().or_else(|| text.parse::<jiff::Timestamp>().ok().map(|time| time.as_millisecond()));
        time.ok_or_else(|| Error::Invalid(format!("“{text}” isn’t a time. Use 2026-12-31T00:00:00Z or milliseconds since 1970.")))
    };
    text.map(read).transpose()
}

impl Asked {
    fn filter(&self) -> Result<Filter> {
        let mut events = vec![];
        for name in self.types.iter().flat_map(|names| names.split(',')) {
            events.push(Event::named(name).ok_or_else(|| Error::Invalid(format!("There is no type “{name}”. See /api/audit/types.")))?);
        }
        if let Some(category) = &self.category {
            if !events.is_empty() {
                return Err(Error::Invalid("Ask for types or for a category, not both.".into()));
            }
            events = Event::ALL.iter().copied().filter(|event| event.category() == category).collect();
            if events.is_empty() {
                return Err(Error::Invalid(format!("There is no category “{category}”. See /api/audit/types.")));
            }
        }
        if let Some(result) = self.result.as_deref().filter(|result| !["done", "refused", "failed"].contains(result)) {
            return Err(Error::Invalid(format!("A result is done, refused or failed, not “{result}”.")));
        }
        Ok(Filter {
            since: time(self.since.clone())?,
            until: time(self.until.clone())?,
            user: self.user.clone(),
            item: self.item.clone(),
            events,
            result: self.result.clone(),
        })
    }
}

async fn events(State(app): State<App>, _: Reader, Query(q): Query<Asked>) -> Result<Json<Page>> {
    let (filter, limit) = (q.filter()?, q.limit.unwrap_or(200).clamp(1, 1000));
    app.db
        .run(move |tx| match q.cursor.as_deref() {
            Some("now") => audit::end(tx),
            cursor => audit::page(tx, &filter, cursor, limit, q.newest_first),
        })
        .await
        .map(Json)
}

/// All that can be recorded.
async fn types(_: Reader) -> Json<Value> {
    let one = |event: &Event| json!({ "type": event.name(), "category": event.category(), "about": event.about() });
    Json(Event::ALL.iter().map(one).collect())
}

// MARK: - Keys

#[derive(Serialize)]
struct Key {
    id: String,
    name: String,
    created: i64,
    /// Whose it is. It stops when they may not read the log any more.
    by: String,
    expires: i64,
    used: Option<i64>,
    /// Whether it works now.
    works: bool,
}

async fn keys(State(app): State<App>, _: Auditor) -> Result<Json<Vec<Key>>> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            let mut query = tx.prepare(
                "SELECT k.id, k.name, k.created_at, u.name, k.expires_at, k.used_at, u.is_admin, u.groups, u.id FROM audit_keys k
                 JOIN users u ON u.id = k.created_by WHERE k.expires_at > ?1 ORDER BY k.created_at DESC",
            )?;
            let rows = query.query_map([now()], |r| {
                let groups: Vec<String> = serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default();
                let works = config.may_audit(r.get(6)?, &groups);
                let key = Key { id: r.get(0)?, name: r.get(1)?, created: r.get(2)?, by: r.get(3)?, expires: r.get(4)?, used: r.get(5)?, works };
                Ok((key, r.get::<_, String>(8)?))
            })?;
            let mut keys = vec![];
            for row in rows {
                let (mut key, maker) = row?;
                key.works = key.works && vouched(tx, &maker)?;
                keys.push(key);
            }
            Ok(keys)
        })
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct NewKey {
    name: String,
    days: Option<i64>,
}

/// Answers with the key itself, this once. Only its hash is kept.
async fn create_key(State(app): State<App>, Auditor(session): Auditor, Json(q): Json<NewKey>) -> Result<Json<Value>> {
    let name = q.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(Error::Invalid("Give the key a name of up to 80 characters.".into()));
    }
    let days = q.days.unwrap_or(LONGEST);
    if !(1..=LONGEST).contains(&days) {
        return Err(Error::Invalid(format!("A key lasts for 1 to {LONGEST} days.")));
    }
    let (id, key) = (new_id(), format!("{KEY}{}", new_secret()));
    let (token, expires, config) = (sha256(key.as_bytes()), now() + days * DAY, app.config.clone());
    let answer = json!({ "id": id, "name": name, "key": key, "expires": expires });
    app.db
        .run(move |tx| {
            if !config.reads_audit(&Session::user(tx, &session.id)?) {
                return Err(Error::Forbidden(AUDITORS));
            }
            auth::confirm(tx, &config, &session, "create_key")?;
            let row = (&id, token, &name, now(), &session.user.id, expires);
            tx.execute("INSERT INTO audit_keys (id, token, name, created_at, created_by, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", row)?;
            Entry::new(Event::CreateKey, &session.by()).with("key", &id).with("expires", expires).saying(name).save(tx)
        })
        .await?;
    Ok(Json(answer))
}

async fn delete_key(State(app): State<App>, Auditor(session): Auditor, Path(id): Path<String>) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let name: String = tx.query_row("DELETE FROM audit_keys WHERE id = ?1 RETURNING name", [&id], |r| r.get(0))?;
            Entry::new(Event::DeleteKey, &session.by()).with("key", id).saying(name).save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}

/// For `App::tidy`: those that expired a while ago.
pub fn forget_old_keys(db: &rusqlite::Connection) -> Result<()> {
    db.execute("DELETE FROM audit_keys WHERE expires_at < ?1", [db::now() - 30 * DAY])?;
    Ok(())
}
