//! Managing the server. An administrator decides who shares what and how much
//! room they get, but sees nobody's files here.

use super::{Admin, list_sessions, scim};
use crate::{
    app::App,
    audit::{By, Entry, Event},
    auth::{self, Session, end_sessions},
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

async fn back_up(State(app): State<App>, Admin(session): Admin) -> Result<Json<Value>> {
    let done = app.back_up().await;
    let entry = Entry::new(Event::BackUp, &session.by());
    let entry = match &done {
        Ok(name) => entry.saying(name),
        Err(e) => entry.failed("storage").saying(e.to_string()),
    };
    app.db.run(move |tx| entry.save(tx)).await?;
    let name = done?;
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
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>,
) -> Result<Json<Value>> {
    if id == session.user.id {
        return Err(Error::Invalid("You can’t remove yourself.".into()));
    }
    // Their unfinished uploads go first, while there is a record of them.
    let (user, by, config) = (id.clone(), session.clone(), app.config.clone());
    let uploads = app.db.run(move |tx| {
        auth::confirm(tx, &config, &by, &format!("delete_user:{user}"))?;
        let by = by.by();
        end_sessions(tx, &by, Event::EndSession, Some("person_removed"), "user = ?1", [&user])?;
        let mut uploads = tx.prepare("SELECT id FROM uploads WHERE user = ?1")?;
        let ids = uploads.query_map([user], |r| r.get::<_, String>(0))?;
        Ok(ids.collect::<rusqlite::Result<Vec<_>>>()?)
    });
    for upload in uploads.await? {
        app.io(move |store| store.remove(&upload)).await?;
    }
    app.db
        .run(move |tx| {
            let by = session.by();
            let query = "SELECT name, email, groups, is_admin FROM users WHERE id = ?1";
            let (name, email, groups, is_admin): (String, String, String, bool) =
                tx.query_row(query, [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let groups: Value = serde_json::from_str(&groups).unwrap_or_default();
            let teams: Vec<_> = sharing::teams(tx)?.into_iter().filter(|t| t.members.contains(&id)).map(|t| t.name).collect();
            let entry = Entry::new(Event::DeleteUser, &by).about("user", &id, &name).saying(&name);
            let mut entry = entry.with("email", email).with("groups", groups).with("local_groups", teams).with("is_admin", is_admin);
            tx.execute("DELETE FROM uploads WHERE user = ?1", [&id])?;
            sharing::end_all(tx, &by, &Principal { kind: "user".into(), principal: id.clone() })?;
            model::links::end_of(tx, &by, &id, "person_removed")?;
            let space: Option<String> =
                tx.query_row("SELECT id FROM spaces WHERE owner = ?1", [&id], |r| r.get(0)).optional()?;
            if let Some(space) = space {
                entry = entry.with("space", &space).with("items", items_in(tx, &space)?);
                model::links::end_in(tx, &by, &space)?;
                tx.execute("UPDATE spaces SET owner = NULL WHERE id = ?1", [&space])?;
                model::delete_space(tx, &space)?;
            }
            tx.execute("DELETE FROM users WHERE id = ?1", [&id])?;
            entry.save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}

/// How much goes with a space, in the trash or not.
fn items_in(db: &Connection, space: &str) -> Result<i64> {
    Ok(db.query_row("SELECT count(*) FROM nodes WHERE space = ?1 AND parent IS NOT NULL", [space], |r| r.get(0))?)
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
            Ok(json!({ "spaces": spaces, "groups": sharing::labelled_groups(tx)?, "teams": sharing::teams(tx)? }))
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
    State(app): State<App>, Admin(session): Admin, Json(q): Json<NewSpace>,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    let id = app
        .db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            if !q.members.is_empty() {
                auth::confirm(tx, &config, &session, "create_space")?;
            }
            let id = model::create_space(tx, &q.name, None, q.quota)?;
            Entry::new(Event::CreateSpace, &session.by()).item(tx, &id)?.with("quota", q.quota).save(tx)?;
            save_members(tx, &id, &q.members, &session.by())?;
            Ok(id)
        })
        .await?;
    Ok(Json(json!({ "id": id })))
}

fn save_members(db: &Connection, space: &str, members: &[Member], by: &By) -> Result<()> {
    for Grant { to, .. } in sharing::grants(db, space)? {
        if !members.iter().any(|member| member.to == to) {
            sharing::end(db, by, space, &to)?;
        }
    }
    members.iter().try_for_each(|member| sharing::grant(db, by, space, &member.to, member.role))
}

async fn set_members(
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>, Json(new): Json<Vec<Member>>,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            let query = "SELECT n.name FROM spaces s JOIN nodes n ON n.id = s.id WHERE s.id = ?1 AND s.owner IS NULL";
            let name: String = tx.query_row(query, [&id], |r| r.get(0))?;
            let members = |tx: &_| {
                let grants = sharing::grants(tx, &id)?.into_iter();
                Ok::<_, Error>(grants.map(|m| format!("{} ({})", m.name, format!("{:?}", m.role).to_lowercase())).collect::<Vec<_>>())
            };
            auth::confirm(tx, &config, &session, &format!("share_space:{id}"))?;
            let was = members(tx)?;
            save_members(tx, &id, &new, &session.by())?;
            let list = members(tx)?;
            let detail = format!("{name}: {}", if list.is_empty() { "nobody".into() } else { list.join(", ") });
            let entry = Entry::new(Event::ShareSpace, &session.by()).item(tx, &id)?;
            entry.with("was", was).with("now", list).saying(detail).save(tx)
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
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>, Json(q): Json<SpacePatch>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            let query = "SELECT s.owner, coalesce(u.name, n.name), s.quota FROM spaces s JOIN nodes n ON n.id = s.id
                         LEFT JOIN users u ON u.id = s.owner WHERE s.id = ?1";
            let (owner, name, was): (Option<String>, String, Option<u64>) =
                tx.query_row(query, [&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            if let Some(new) = &q.name {
                if owner.is_some() {
                    return Err(Error::Invalid("A personal space can’t be renamed.".into()));
                }
                model::rename_space(tx, &id, new)?;
                let entry = Entry::new(Event::RenameSpace, &session.by()).item(tx, &id)?;
                entry.with("was", &name).with("name", new).saying(format!("{name} to {new}")).save(tx)?;
            }
            if let Some(quota) = q.quota {
                tx.execute("UPDATE spaces SET quota = ?2 WHERE id = ?1", (&id, quota))?;
                let limit = quota.map_or("no limit".into(), |q| format!("{q} bytes"));
                let entry = Entry::new(Event::SetQuota, &session.by()).item(tx, &id)?;
                entry.with("was", was).with("quota", quota).saying(format!("{name}: {limit}")).save(tx)?;
            }
            Ok(())
        })
        .await?;
    Ok(Json(json!({})))
}

async fn delete_space(
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            tx.query_row("SELECT 1 FROM nodes WHERE id = ?1 AND parent IS NULL", [&id], |_| Ok(()))?;
            auth::confirm(tx, &config, &session, &format!("delete_space:{id}"))?;
            let entry = Entry::new(Event::DeleteSpace, &session.by()).item(tx, &id)?.with("items", items_in(tx, &id)?);
            entry.save(tx)?;
            model::links::end_in(tx, &session.by(), &id)?;
            model::delete_space(tx, &id)
        })
        .await?;
    Ok(Json(json!({})))
}

/// Which folders are shared, and with whom. Not what is in them.
async fn shares(State(app): State<App>, _: Admin) -> Result<Json<Vec<sharing::Share>>> {
    app.db.run(|tx| sharing::all(tx)).await.map(Json)
}

async fn end_share(
    State(app): State<App>, Admin(session): Admin, Path(folder): Path<String>, Query(to): Query<Principal>,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            // The members of a space are changed with `set_members`.
            tx.query_row("SELECT 1 FROM nodes WHERE id = ?1 AND parent IS NOT NULL", [&folder], |_| Ok(()))?;
            auth::confirm(tx, &config, &session, &format!("unshare:{folder}"))?;
            sharing::end(tx, &session.by(), &folder, &to).map(drop)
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

/// Those made here, those from Pocket ID, and what it says over SCIM.
async fn groups(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    let list = |tx: &_| {
        let provider = sharing::labelled_groups(tx)?;
        Ok(json!({ "local": sharing::teams(tx)?, "provider": provider, "scim": scim::overview(tx)? }))
    };
    app.db.run(move |tx| list(tx)).await.map(Json)
}

async fn create_group(
    State(app): State<App>, Admin(session): Admin, Json(new): Json<NewGroup>,
) -> Result<Json<Value>> {
    save_group(app, session, None, new).await
}

async fn update_group(
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>, Json(new): Json<NewGroup>,
) -> Result<Json<Value>> {
    save_group(app, session, Some(id), new).await
}

async fn save_group(app: App, by: Session, id: Option<String>, new: NewGroup) -> Result<Json<Value>> {
    let config = app.config.clone();
    let save = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &by.id)?;
        let was = sharing::teams(tx)?.into_iter().find(|team| Some(&team.id) == id.as_ref());
        // With the names, as an administrator can let themselves in this way.
        let mut query = tx.prepare(
            "SELECT u.id, u.name FROM team_members m JOIN users u ON u.id = m.user WHERE m.team = ?1 ORDER BY u.name",
        )?;
        let mut members = |id: &str| {
            query.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()
        };
        let before = id.as_deref().map(&mut members).transpose()?.unwrap_or_default();
        let saved = sharing::save_team(tx, id.as_deref(), &new.name, &new.members)?;
        let after = members(&saved)?;
        if before != after {
            let action = id.as_ref().map_or("create_group".into(), |id| format!("change_group:{id}"));
            auth::confirm(tx, &config, &by, &action)?;
        }
        let (name, names) = (new.name.trim(), after.iter().map(|(_, name)| name.as_str()).collect::<Vec<_>>());
        let entry = Entry::new(if id.is_some() { Event::ChangeGroup } else { Event::CreateGroup }, &by.by());
        let mut entry = entry.about("local", &saved, name);
        // Only those for whom something changes.
        let without = |some: &[(String, String)], others: &[(String, String)]| {
            some.iter().filter(|one| !others.contains(one)).cloned().collect::<Vec<_>>()
        };
        for (what, people) in [("added", without(&after, &before)), ("removed", without(&before, &after))] {
            entry = people.iter().fold(entry, |entry, (id, name)| entry.about("user", id, name));
            entry = entry.with(what, people.into_iter().map(|(id, _)| id).collect::<Vec<_>>());
        }
        if let Some(was) = was.filter(|was| was.name != name) {
            entry = entry.with("was", was.name);
        }
        entry.saying(format!("{name}: {}", if names.is_empty() { "nobody".into() } else { names.join(", ") })).save(tx)?;
        Ok(json!({ "id": saved }))
    };
    app.db.run(save).await.map(Json)
}

async fn delete_group(
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>,
) -> Result<Json<Value>> {
    let config = app.config.clone();
    app.db
        .run(move |tx| {
            auth::confirm(tx, &config, &session, &format!("delete_group:{id}"))?;
            let by = session.by();
            let members = sharing::teams(tx)?.into_iter().find(|team| team.id == id).map(|team| team.members);
            let name = sharing::delete_team(tx, &by, &id)?;
            let entry = Entry::new(Event::DeleteGroup, &by).about("local", &id, &name).with("members", members);
            entry.saying(name).save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}

async fn sessions(State(app): State<App>, _: Admin) -> Result<Json<Vec<super::SessionRow>>> {
    app.db.run(|tx| list_sessions(tx, None)).await.map(Json)
}
