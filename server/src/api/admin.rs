//! Managing the server. An administrator decides who shares what and how much
//! room they get, but sees nobody's files here.

use super::{Admin, list_sessions};
use crate::{
    app::App,
    auth::{Client, Session},
    db,
    error::{Error, Result},
    model::{
        self, Role,
        sharing::{self, Grant, Principal},
    },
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
        .route("/api/admin/shares", get(shares))
        .route("/api/admin/shares/{folder}", axum::routing::delete(end_share))
        .route("/api/admin/groups", get(groups).post(create_group))
        .route("/api/admin/groups/{id}", put(update_group).delete(delete_group))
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
        "texts": app.words.counts().await?,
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
            sharing::end_all(tx, &Principal { kind: "user".into(), principal: id.clone() })?;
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

#[derive(Deserialize)]
struct Member {
    #[serde(flatten)]
    to: Principal,
    role: Role,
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
                    "used": model::usage(tx, &id)?, "members": sharing::grants(tx, &id)?,
                }));
            }
            // The groups people have, to choose from when sharing.
            Ok(json!({ "spaces": spaces, "groups": sharing::provider_groups(tx)?, "teams": sharing::teams(tx)? }))
        })
        .await
        .map(Json)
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
            Session::admin(tx, &session.id)?;
            let id = model::create_space(tx, &q.name, None, q.quota)?;
            save_members(tx, &id, &q.members, &session.user.id)?;
            db::audit(tx, Some(&session.user.id), "create_space", &q.name, &client.0)?;
            Ok(id)
        })
        .await?;
    Ok(Json(json!({ "id": id })))
}

fn save_members(db: &Connection, space: &str, members: &[Member], by: &str) -> Result<()> {
    for Grant { to, .. } in sharing::grants(db, space)? {
        if !members.iter().any(|member| member.to == to) {
            sharing::end(db, space, &to)?;
        }
    }
    members.iter().try_for_each(|member| sharing::grant(db, space, &member.to, member.role, by))
}

async fn set_members(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>, Json(new): Json<Vec<Member>>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            let query = "SELECT n.name FROM spaces s JOIN nodes n ON n.id = s.id WHERE s.id = ?1 AND s.owner IS NULL";
            let name: String = tx.query_row(query, [&id], |r| r.get(0))?;
            save_members(tx, &id, &new, &session.user.id)?;
            let list: Vec<String> =
                sharing::grants(tx, &id)?.iter().map(|m| format!("{} ({:?})", m.name, m.role).to_lowercase()).collect();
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
            Session::admin(tx, &session.id)?;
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

/// Which folders are shared, and with whom. Not what is in them.
async fn shares(State(app): State<App>, _: Admin) -> Result<Json<Vec<sharing::Share>>> {
    app.db.run(|tx| sharing::all(tx)).await.map(Json)
}

async fn end_share(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(folder): Path<String>, Query(to): Query<Principal>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            // The members of a space are changed with `set_members`.
            tx.query_row("SELECT 1 FROM nodes WHERE id = ?1 AND parent IS NOT NULL", [&folder], |_| Ok(()))?;
            let what = sharing::end(tx, &folder, &to)?;
            db::audit(tx, Some(&session.user.id), "unshare", &what, &client.0)
        })
        .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct NewGroup {
    name: String,
    /// Users' ids.
    members: Vec<String>,
}

/// Those made here, and the names of those from Pocket ID.
async fn groups(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    let list = |tx: &_| Ok(json!({ "local": sharing::teams(tx)?, "provider": sharing::provider_groups(tx)? }));
    app.db.run(move |tx| list(tx)).await.map(Json)
}

async fn create_group(
    State(app): State<App>, Admin(session): Admin, client: Client, Json(new): Json<NewGroup>,
) -> Result<Json<Value>> {
    save_group(app, session, client, None, new).await
}

async fn update_group(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>, Json(new): Json<NewGroup>,
) -> Result<Json<Value>> {
    save_group(app, session, client, Some(id), new).await
}

async fn save_group(app: App, by: Session, client: Client, id: Option<String>, new: NewGroup) -> Result<Json<Value>> {
    let save = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &by.id)?;
        let saved = sharing::save_team(tx, id.as_deref(), &new.name, &new.members)?;
        // With the names, as an administrator can let themselves in this way.
        let mut query = tx.prepare(
            "SELECT u.name FROM team_members m JOIN users u ON u.id = m.user WHERE m.team = ?1 ORDER BY u.name",
        )?;
        let members = query.query_map([&saved], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        let detail = format!("{}: {}", new.name.trim(), if members.is_empty() { "nobody".into() } else { members.join(", ") });
        db::audit(tx, Some(&by.user.id), if id.is_some() { "change_group" } else { "create_group" }, &detail, &client.0)?;
        Ok(json!({ "id": saved }))
    };
    app.db.run(save).await.map(Json)
}

async fn delete_group(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(id): Path<String>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let name = sharing::delete_team(tx, &id)?;
            db::audit(tx, Some(&session.user.id), "delete_group", &name, &client.0)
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
