//! Managing the server. An administrator decides who shares what and how much
//! room they get, but sees nobody's files here.

use super::{Admin, list_sessions};
use crate::{
    app::App,
    auth::Client,
    db,
    error::{Error, Result},
    model::{self, Role},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post, put},
};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/admin/overview", get(overview))
        .route("/api/admin/backup", post(back_up))
        .route("/api/admin/users", get(users))
        .route("/api/admin/users/{id}", axum::routing::delete(delete_user))
        .route("/api/admin/spaces", get(spaces).post(create_space))
        .route("/api/admin/spaces/{id}", axum::routing::patch(update_space).delete(delete_space))
        .route("/api/admin/spaces/{id}/members", put(set_members))
        .route("/api/admin/sessions", get(sessions))
        .route("/api/admin/audit", get(audit))
}

async fn overview(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    let storage = app
        .io(|store| {
            store.check()?;
            let backups = store.backups()?;
            Ok((store.space()?, backups.len(), backups.into_iter().next_back()))
        })
        .await;
    let storage = match storage {
        Ok((space, backups, _)) => {
            json!({ "ok": true, "total": space.total, "free": space.free, "backups": backups })
        }
        Err(Error::Unavailable(why)) => json!({ "ok": false, "problem": why }),
        Err(e) => json!({ "ok": false, "problem": format!("{e:?}") }),
    };
    let provider = app.provider.check().await;
    let counts = app
        .db
        .run(|tx| {
            let one = |sql: &str| tx.query_row(sql, (), |r| r.get::<_, i64>(0));
            Ok(json!({
                "users": one("SELECT count(*) FROM users")?,
                "files": one("SELECT count(*) FROM nodes WHERE kind != 'folder'")?,
                "stored": one("SELECT coalesce(sum(size), 0) FROM objects")?,
                "macs": one("SELECT count(*) FROM sessions WHERE kind = 'device'")?,
                "backed_up": db::meta(tx, "backed_up_at")?.and_then(|t| t.parse::<i64>().ok()),
            }))
        })
        .await?;
    Ok(Json(json!({
        "server": env!("CARGO_PKG_VERSION"),
        "started": app.started,
        "counts": counts,
        "crypto": app.crypto,
        "storage": storage,
        "storage_path": app.config.storage,
        "key_created": app.store.keys().created(),
        "sign_in": {
            "issuer": app.config.sign_in.issuer,
            "user_group": app.config.sign_in.user_group,
            "admin_group": app.config.sign_in.admin_group,
            "problem": provider.err(),
        },
        "retention": {
            "versions": app.config.retention.versions,
            "trash_days": app.config.retention.trash_days,
        },
    })))
}

async fn back_up(State(app): State<App>, Admin(session): Admin, client: Client) -> Result<Json<Value>> {
    let name = app.back_up().await?;
    let detail = name.clone();
    app.db.run(move |tx| db::audit(tx, Some(&session.user.id), "back_up", &detail, &client.0)).await?;
    Ok(Json(json!({ "name": name })))
}

#[derive(Serialize)]
struct UserRow {
    id: String,
    name: String,
    email: String,
    groups: Value,
    is_admin: bool,
    seen: i64,
    space: Option<String>,
    quota: Option<u64>,
    used: u64,
}

async fn users(State(app): State<App>, _: Admin) -> Result<Json<Vec<UserRow>>> {
    app.db
        .run(|tx| {
            let mut query = tx.prepare(
                "SELECT u.id, u.name, u.email, u.groups, u.is_admin,
                     max(u.seen_at, coalesce((SELECT max(used_at) FROM sessions WHERE user = u.id), 0)), s.id, s.quota
                 FROM users u LEFT JOIN spaces s ON s.owner = u.id ORDER BY u.name COLLATE NOCASE",
            )?;
            let rows = query.query_map((), |r| {
                Ok(UserRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    email: r.get(2)?,
                    groups: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                    is_admin: r.get(4)?,
                    seen: r.get(5)?,
                    space: r.get(6)?,
                    quota: r.get(7)?,
                    used: 0,
                })
            })?;
            let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
            for row in &mut rows {
                row.used = row.space.as_deref().map_or(Ok(0), |space| model::usage(tx, space))?;
            }
            Ok(rows)
        })
        .await
        .map(Json)
}

/// Removes someone and everything in their own space. What they made in
/// shared spaces stays. Whether they can sign in again is up to Pocket ID.
async fn delete_user(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>,
) -> Result<Json<Value>> {
    if id == session.user.id {
        return Err(Error::Invalid("You can’t remove yourself.".into()));
    }
    // Their unfinished uploads go first, while there is a record of them.
    let user = id.clone();
    let uploads = app.db.run(move |tx| {
        tx.execute("DELETE FROM sessions WHERE user = ?1", [&user])?;
        let mut uploads = tx.prepare("SELECT id FROM uploads WHERE user = ?1")?;
        let ids = uploads.query_map([user], |r| r.get::<_, String>(0))?;
        Ok(ids.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    for upload in uploads.await? {
        app.io(move |store| store.remove(&upload)).await?;
    }
    app.db
        .run(move |tx| {
            let name: String = tx.query_row("SELECT name FROM users WHERE id = ?1", [&id], |r| r.get(0))?;
            tx.execute("DELETE FROM uploads WHERE user = ?1", [&id])?;
            tx.execute("DELETE FROM members WHERE kind = 'user' AND principal = ?1", [&id])?;
            let space: Option<String> =
                tx.query_row("SELECT id FROM spaces WHERE owner = ?1", [&id], |r| r.get(0)).optional()?;
            if let Some(space) = space {
                tx.execute("UPDATE spaces SET owner = NULL WHERE id = ?1", [&space])?;
                model::delete_space(tx, &space)?;
            }
            tx.execute("DELETE FROM users WHERE id = ?1", [&id])?;
            db::audit(tx, Some(&session.user.id), "delete_user", &name, &client.0)
        })
        .await?;
    Ok(Json(json!({})))
}

#[derive(Serialize, Deserialize)]
struct Member {
    kind: String,
    principal: String,
    role: Role,
    /// Filled in when listing.
    #[serde(skip_deserializing)]
    name: String,
}

async fn spaces(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    app.db
        .run(|tx| {
            let mut query = tx.prepare(
                "SELECT s.id, n.name, s.quota, s.created_at FROM spaces s JOIN nodes n ON n.id = s.id
                 WHERE s.owner IS NULL ORDER BY n.name_key",
            )?;
            let rows: Vec<(String, String, Option<u64>, i64)> = query
                .query_map((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut spaces = vec![];
            for (id, name, quota, created) in rows {
                spaces.push(json!({
                    "id": id, "name": name, "quota": quota, "created": created,
                    "used": model::usage(tx, &id)?, "members": members(tx, &id)?,
                }));
            }
            // The groups people have, to choose from when sharing.
            let mut groups = tx.prepare("SELECT DISTINCT value FROM users, json_each(users.groups) ORDER BY value")?;
            let groups: Vec<String> = groups.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            Ok(json!({ "spaces": spaces, "groups": groups }))
        })
        .await
        .map(Json)
}

fn members(db: &Connection, space: &str) -> Result<Vec<Member>> {
    let mut query = db.prepare_cached(
        "SELECT m.kind, m.principal, m.role = 'editor', coalesce(u.name, m.principal) FROM members m
         LEFT JOIN users u ON m.kind = 'user' AND u.id = m.principal WHERE m.space = ?1 ORDER BY m.kind, 4",
    )?;
    let rows = query.query_map([space], |r| {
        let role = if r.get(2)? { Role::Editor } else { Role::Viewer };
        Ok(Member { kind: r.get(0)?, principal: r.get(1)?, role, name: r.get(3)? })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[derive(Deserialize)]
struct NewSpace {
    name: String,
    quota: Option<u64>,
    #[serde(default)]
    members: Vec<Member>,
}

async fn create_space(
    State(app): State<App>, Admin(session): Admin, client: Client, Json(q): Json<NewSpace>,
) -> Result<Json<Value>> {
    let id = app
        .db
        .run(move |tx| {
            let id = model::create_space(tx, &q.name, None, q.quota)?;
            save_members(tx, &id, &q.members)?;
            db::audit(tx, Some(&session.user.id), "create_space", &q.name, &client.0)?;
            Ok(id)
        })
        .await?;
    Ok(Json(json!({ "id": id })))
}

fn save_members(db: &Connection, space: &str, members: &[Member]) -> Result<()> {
    db.execute("DELETE FROM members WHERE space = ?1", [space])?;
    for member in members {
        let known = match member.kind.as_str() {
            "group" => !member.principal.trim().is_empty(),
            "user" => db.query_row("SELECT EXISTS (SELECT 1 FROM users WHERE id = ?1)", [&member.principal], |r| r.get(0))?,
            _ => false,
        };
        if !known {
            return Err(Error::Invalid("That person or group isn’t known here.".into()));
        }
        let role = if member.role == Role::Editor { "editor" } else { "viewer" };
        db.execute("INSERT OR REPLACE INTO members VALUES (?1, ?2, ?3, ?4)", (space, &member.kind, &member.principal, role))?;
    }
    // Everyone's view of their spaces may have changed.
    db::next_seq(db)?;
    Ok(())
}

async fn set_members(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>, Json(new): Json<Vec<Member>>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let query = "SELECT n.name FROM spaces s JOIN nodes n ON n.id = s.id WHERE s.id = ?1 AND s.owner IS NULL";
            let name: String = tx.query_row(query, [&id], |r| r.get(0))?;
            save_members(tx, &id, &new)?;
            let list: Vec<String> =
                members(tx, &id)?.iter().map(|m| format!("{} ({:?})", m.name, m.role).to_lowercase()).collect();
            let detail = format!("{name}: {}", if list.is_empty() { "nobody".into() } else { list.join(", ") });
            db::audit(tx, Some(&session.user.id), "share_space", &detail, &client.0)
        })
        .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct SpacePatch {
    name: Option<String>,
    /// Null for no limit; absent to leave it.
    #[serde(default, deserialize_with = "present")]
    quota: Option<Option<u64>>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<u64>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// Also sets the limit of a personal space, but never renames one.
async fn update_space(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>, Json(q): Json<SpacePatch>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let query = "SELECT s.owner, coalesce(u.name, n.name) FROM spaces s JOIN nodes n ON n.id = s.id
                         LEFT JOIN users u ON u.id = s.owner WHERE s.id = ?1";
            let (owner, name): (Option<String>, String) =
                tx.query_row(query, [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if let Some(new) = &q.name {
                if owner.is_some() {
                    return Err(Error::Invalid("A personal space can’t be renamed.".into()));
                }
                model::rename_space(tx, &id, new)?;
                db::audit(tx, Some(&session.user.id), "rename_space", &format!("{name} to {new}"), &client.0)?;
            }
            if let Some(quota) = q.quota {
                tx.execute("UPDATE spaces SET quota = ?2 WHERE id = ?1", (&id, quota))?;
                let limit = quota.map_or("no limit".into(), |q| format!("{q} bytes"));
                db::audit(tx, Some(&session.user.id), "set_quota", &format!("{name}: {limit}"), &client.0)?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({})))
}

async fn delete_space(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let name: String =
                tx.query_row("SELECT name FROM nodes WHERE id = ?1 AND parent IS NULL", [&id], |r| r.get(0))?;
            model::delete_space(tx, &id)?;
            db::audit(tx, Some(&session.user.id), "delete_space", &name, &client.0)
        })
        .await?;
    Ok(Json(json!({})))
}

async fn sessions(State(app): State<App>, _: Admin) -> Result<Json<Vec<super::SessionRow>>> {
    app.db.run(|tx| list_sessions(tx, None)).await.map(Json)
}

#[derive(Deserialize)]
struct AuditQuery {
    before: Option<i64>,
}

async fn audit(State(app): State<App>, _: Admin, Query(q): Query<AuditQuery>) -> Result<Json<Vec<Value>>> {
    app.db
        .run(move |tx| {
            let mut query = tx.prepare(
                "SELECT a.id, a.at, coalesce(u.name, a.user), a.action, a.detail, a.address FROM audit a
                 LEFT JOIN users u ON u.id = a.user WHERE a.id < ?1 ORDER BY a.id DESC LIMIT 200",
            )?;
            let rows = query.query_map([q.before.unwrap_or(i64::MAX)], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "at": r.get::<_, i64>(1)?, "user": r.get::<_, Option<String>>(2)?,
                    "action": r.get::<_, String>(3)?, "detail": r.get::<_, String>(4)?, "address": r.get::<_, String>(5)?,
                }))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
        .map(Json)
}
