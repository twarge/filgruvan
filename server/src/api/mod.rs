//! What the web interface and the Mac app call. JSON in and out, except for
//! files' contents.

mod admin;
mod agents;
pub mod audit;
mod drive;
mod files;
mod keeping;
mod labels;
mod links;
mod logo;
pub mod mcp;
pub mod caches;
pub mod nearby;
pub mod scim;
mod sharing;
mod texts;

use crate::{
    app::App,
    auth::{self, Admin, Client, Session},
    db,
    error::{Error, Result},
    model::{self, Access},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{any, delete, get},
};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/me", get(me))
        .route("/api/sessions", get(sessions))
        .route("/api/sessions/{id}", delete(end_session))
        .route("/api/events", get(events))
        .merge(files::routes())
        .merge(texts::routes())
        .merge(sharing::routes())
        .merge(keeping::routes())
        .merge(admin::routes())
        .merge(agents::routes())
        .merge(mcp::routes())
        .merge(audit::routes())
        .merge(logo::routes())
        .merge(drive::routes())
        .merge(nearby::routes())
        .merge(caches::routes())
        .merge(links::routes())
        .merge(labels::routes())
        .merge(scim::routes())
        .route("/api/{*unknown}", any(async || Error::NotFound))
}

/// Runs `work` in a transaction, with what this person may see.
async fn with_access<T: Send + 'static>(
    app: &App, session: &Session, work: impl FnOnce(&Connection, &Access) -> Result<T> + Send + 'static,
) -> Result<T> {
    let (who, trail) = (who(session), session.trail.clone());
    app.db
        .run(move |tx| {
            let access = who(tx)?;
            let done = work(tx, &access);
            if matches!(done, Err(Error::NotFound | Error::Forbidden(_))) {
                trail.kept_from(access.kept_from());
            }
            done
        })
        .await
}

/// What this person may see, once there is a connection to ask.
fn who(session: &Session) -> impl FnOnce(&Connection) -> Result<Access> + Send + 'static {
    let (id, apart, from) = (session.id.clone(), session.keeps_apart, session.from.clone());
    move |db| {
        let access = Access::of(db, &Session::user(db, &id)?)?.from(from);
        Ok(if apart { access.keeping(Default::default()) } else { access })
    }
}

async fn me(State(app): State<App>, session: Session, client: Client) -> Result<Json<Value>> {
    let user = session.user.id.clone();
    let url = app.config.public_url.clone();
    let (own, logo, cache, links, labels, drive): (String, _, _, _, _, _) = app
        .db
        .run(move |tx| {
            // Everyone has one, for as long as they can sign in.
            let own = tx.query_row("SELECT id FROM spaces WHERE owner = ?1", [user], |r| r.get(0))?;
            let labels = model::labels::list(tx)?;
            Ok((own, logo::tags(tx)?, caches::near(tx, &client.0)?, model::links::rules(tx)?, labels, drive::name(tx, &url)?))
        })
        .await?;
    Ok(Json(json!({
        "user": session.user,
        "session": session.id,
        "server": env!("CARGO_PKG_VERSION"),
        "part_size": crate::store::CHUNK,
        "trash_days": app.config.retention.trash_days,
        "logo": logo,
        "drive_name": drive,
        "public_links": links,
        "labels": labels,
        // How much longer administration stays open here, in milliseconds.
        "admin_for": session.admin_until.map(|until| until - db::now()),
        "reads_audit": app.config.reads_audit(&session.user),
        "sync_kept_folders": app.config.sync_kept_folders,
        "cache": cache,
        "desktop_and_documents": { "offer": app.config.desktop_and_documents, "folder": own },
    })))
}

#[derive(Serialize)]
struct SessionRow {
    id: String,
    user: String,
    user_name: String,
    kind: String,
    name: String,
    created: i64,
    used: i64,
}

fn list_sessions(db: &Connection, user: Option<&str>) -> Result<Vec<SessionRow>> {
    let mut query = db.prepare_cached(
        "SELECT s.id, u.id, u.name, s.kind, s.name, s.created_at, s.used_at
         FROM (SELECT id, user, kind, name, created_at, used_at, expires_at FROM sessions
             UNION ALL SELECT id, user, kind, name, created_at, used_at, expires_at FROM agents) s JOIN users u ON u.id = s.user
         WHERE s.expires_at > ?1 AND (?2 IS NULL OR u.id = ?2) ORDER BY s.used_at DESC",
    )?;
    let rows = query.query_map((db::now(), user), |r| {
        Ok(SessionRow {
            id: r.get(0)?,
            user: r.get(1)?,
            user_name: r.get(2)?,
            kind: r.get(3)?,
            name: r.get(4)?,
            created: r.get(5)?,
            used: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

async fn sessions(State(app): State<App>, session: Session) -> Result<Json<Vec<SessionRow>>> {
    app.db.run(move |tx| list_sessions(tx, Some(&session.user.id))).await.map(Json)
}

/// One's own session, or anyone's for an administrator who showed their passkey.
async fn end_session(
    State(app): State<App>, session: Session, Path(id): Path<String>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let end = |which| auth::end_sessions(tx, &session.by(), crate::audit::Event::EndSession, None, which, (&id, &session.user.id));
            if !end("id = ?1 AND user = ?2")?.is_empty() {
                return Ok(());
            }
            if !session.user.is_admin {
                return Err(Error::NotFound);
            }
            Session::admin(tx, &session.id)?;
            session.is_open()?;
            if end("id = ?1 AND user <> ?2")?.is_empty() { Err(Error::NotFound) } else { Ok(()) }
        })
        .await?;
    Ok(Json(json!({})))
}

/// Tells a client when something it can see has changed, so that it needn't
/// keep asking. It then asks for the changes themselves.
async fn events(State(app): State<App>, session: Session) -> Result<Response> {
    let user = session.user.clone();
    let start = app.db.run(move |tx| model::cursor(tx, &Access::of(tx, &user)?)).await?;
    let wake = app.db.changes();
    let first = futures_util::stream::iter([Ok::<_, std::convert::Infallible>(Event::default().event("ready").data(&start))]);
    let rest = futures_util::stream::unfold((app, session, wake, start), |(app, session, mut wake, since)| async move {
        loop {
            // A session can end while its stream is open, so look now and then.
            match tokio::time::timeout(Duration::from_secs(30), wake.changed()).await {
                Ok(Err(_)) => return None,
                // Let a burst of changes gather.
                Ok(Ok(())) => tokio::time::sleep(Duration::from_millis(300)).await,
                Err(_) => {}
            }
            wake.mark_unchanged();
            let (id, from) = (session.id.clone(), since.clone());
            let state = app.db.run(move |tx| {
                let access = Access::of(tx, &Session::user(tx, &id)?)?;
                let changed = match model::changes(tx, &access, &from, 1) {
                    Ok(page) => page.more || !page.changed.is_empty() || !page.deleted.is_empty(),
                    Err(Error::CursorExpired) => true,
                    Err(e) => return Err(e),
                };
                Ok((changed, model::cursor(tx, &access)?))
            });
            match state.await {
                Err(_) => return None,
                Ok((false, _)) => {}
                Ok((true, cursor)) => {
                    let event = Event::default().event("changed").data(&cursor);
                    return Some((Ok(event), (app, session, wake, cursor)));
                }
            }
        }
    });
    let stream = futures_util::StreamExt::chain(first, rest);
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20))).into_response())
}
