//! What Pocket ID says of people and groups by itself, over SCIM 2.0 (RFC 7643
//! and 7644). See docs/sharing.md.
//!
//! Signing in decides who someone is and what they may do. This adds what a
//! sign-in doesn't tell: what groups are called for people to read, and that
//! someone left one or was disabled, within minutes. So whoever gets hold of
//! the token can take access away, but can't give any.

use crate::{
    app::App,
    audit::{self, By, Entry, Event, Origin, Trail, Who},
    auth::{self, Admin, Session, end_sessions},
    config::SignIn,
    crypto::{new_id, new_secret, sha256},
    db::{next_seq, now},
    error::{Error, Result},
    model::{self, name_key, sharing},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State},
    http::{HeaderValue, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use rusqlite::{Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// What a token begins with, as with the keys for the audit log.
const TOKEN: &str = "filgruvan-scim-";
const BASE: &str = "/scim/v2";
/// As many as Pocket ID asks for at once, and takes.
const PAGE: usize = 1000;

pub fn routes() -> Router<App> {
    let pushed = Router::new()
        .route("/scim/v2/Users", get(people).post(add_person))
        .route("/scim/v2/Users/{id}", get(person).put(change_person).delete(remove_person))
        .route("/scim/v2/Groups", get(groups).post(add_group))
        .route("/scim/v2/Groups/{id}", get(group).put(change_group).delete(remove_group))
        .route("/scim/v2/{*unknown}", any(async || Refused(Error::NotFound)))
        // A group comes with all its members.
        .layer(DefaultBodyLimit::max(8 << 20));
    Router::new()
        .merge(pushed)
        .route("/api/admin/scim", post(turn_on).delete(turn_off))
        .route("/api/admin/scim/groups/{id}", put(name_group))
}

// MARK: - Who may, and answers

/// The identity provider, with the token an administrator gave it. The token
/// opens nothing else.
struct Pusher(By);

impl FromRequestParts<App> for Pusher {
    type Rejection = Refused;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> std::result::Result<Self, Refused> {
        let bearer = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        let token = bearer.and_then(|v| v.strip_prefix("Bearer ")).ok_or(Error::SignedOut)?;
        let trail = parts.extensions.get::<Trail>().cloned().unwrap_or_default();
        trail.has_credential();
        let token = sha256(token.trim().as_bytes());
        app.db
            .run(move |tx| {
                let used = tx.query_row("SELECT used_at FROM scim WHERE token = ?1", [token], |r| r.get::<_, Option<i64>>(0));
                let used = used.optional()?.ok_or(Error::SignedOut)?;
                if used.is_none_or(|used| now() - used > 60_000) {
                    tx.execute("UPDATE scim SET used_at = ?1", [now()])?;
                }
                Ok(())
            })
            .await?;
        let from = Origin { via: Some("scim".into()), ..Origin::at(&audit::address(&parts.extensions)) };
        let by = By { who: Who::Program { id: "scim".into(), name: "Pocket ID".into() }, from };
        trail.is_by(by.clone());
        Ok(Self(by))
    }
}

/// An error in the words of SCIM.
struct Refused(Error);

impl From<Error> for Refused {
    fn from(e: Error) -> Self {
        Self(e)
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let said = self.0.to_string();
        // With its status, and what the audit log needs to know.
        let mut response = self.0.into_response();
        let body = json!({
            "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
            "status": response.status().as_u16().to_string(), "detail": said,
        });
        *response.body_mut() = body.to_string().into();
        response.headers_mut().remove(header::CONTENT_LENGTH);
        response.headers_mut().insert(header::CONTENT_TYPE, KIND);
        response
    }
}

const KIND: HeaderValue = HeaderValue::from_static("application/scim+json");

type Answer = std::result::Result<Response, Refused>;

fn answer(status: StatusCode, body: &Value) -> Answer {
    Ok((status, [(header::CONTENT_TYPE, KIND)], body.to_string()).into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asked {
    start_index: Option<i64>,
    count: Option<i64>,
    filter: Option<String>,
}

impl Asked {
    /// How many to leave out, and how many to list then.
    fn page(&self) -> Result<(usize, usize)> {
        // Leaving a filter aside would answer with more than was asked for.
        if self.filter.is_some() {
            return Err(Error::Invalid("Filters aren’t supported here. List them all.".into()));
        }
        let skip = usize::try_from(self.start_index.unwrap_or(1) - 1).unwrap_or(0);
        Ok((skip, usize::try_from(self.count.unwrap_or(PAGE as i64)).unwrap_or(0).min(PAGE)))
    }
}

fn listed(all: i64, skip: usize, page: Vec<Value>) -> Value {
    json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
        "totalResults": all, "startIndex": skip + 1, "itemsPerPage": page.len(), "Resources": page,
    })
}

fn about(kind: &str, id: &str, created: i64, changed: i64) -> Value {
    let time = |ms| jiff::Timestamp::from_millisecond(ms).unwrap_or_default().to_string();
    json!({
        "resourceType": kind, "created": time(created), "lastModified": time(changed),
        "location": format!("{BASE}/{kind}s/{id}"),
    })
}

// MARK: - People

/// What is kept of a person: as much as Pocket ID needs to see that nothing
/// changed. It makes nobody an account.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewPerson {
    /// Their id there, which is what a sign-in calls the subject.
    external_id: String,
    user_name: String,
    name: Option<PersonName>,
    display_name: Option<String>,
    #[serde(default = "yes")]
    active: bool,
    #[serde(default)]
    emails: Vec<Email>,
}

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersonName {
    #[serde(skip_serializing_if = "Option::is_none")]
    given_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    family_name: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Email {
    value: String,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default)]
    primary: bool,
}

const PERSON: &str = "SELECT id, subject, said, active, created_at, changed_at FROM scim_people WHERE listed";

fn person_json(r: &Row) -> rusqlite::Result<Value> {
    let (id, said): (String, String) = (r.get(0)?, r.get(2)?);
    let mut person: Value = serde_json::from_str(&said).unwrap_or_default();
    person["schemas"] = json!(["urn:ietf:params:scim:schemas:core:2.0:User"]);
    person["externalId"] = json!(r.get::<_, String>(1)?);
    person["active"] = json!(r.get::<_, bool>(3)?);
    person["meta"] = about("User", &id, r.get(4)?, r.get(5)?);
    person["id"] = json!(id);
    Ok(person)
}

fn one_person(db: &Connection, id: &str) -> Result<Value> {
    Ok(db.query_row(&format!("{PERSON} AND id = ?1"), [id], person_json)?)
}

async fn people(State(app): State<App>, _: Pusher, Query(asked): Query<Asked>) -> Answer {
    let (skip, count) = asked.page()?;
    let found = app.db.run(move |tx| {
        let all = tx.query_row("SELECT count(*) FROM scim_people WHERE listed", (), |r| r.get(0))?;
        let mut query = tx.prepare_cached(&format!("{PERSON} ORDER BY rowid LIMIT ?1 OFFSET ?2"))?;
        let page = query.query_map((count as i64, skip as i64), person_json)?.collect::<rusqlite::Result<_>>()?;
        Ok(listed(all, skip, page))
    });
    answer(StatusCode::OK, &found.await?)
}

async fn person(State(app): State<App>, _: Pusher, Path(id): Path<String>) -> Answer {
    answer(StatusCode::OK, &app.db.run(move |tx| one_person(tx, &id)).await?)
}

async fn add_person(State(app): State<App>, Pusher(by): Pusher, Json(new): Json<NewPerson>) -> Answer {
    keep_person(app, by, None, new).await
}

async fn change_person(
    State(app): State<App>, Pusher(by): Pusher, Path(id): Path<String>, Json(new): Json<NewPerson>,
) -> Answer {
    keep_person(app, by, Some(id), new).await
}

async fn keep_person(app: App, by: By, id: Option<String>, new: NewPerson) -> Answer {
    let status = if id.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    let (person, check) = app
        .db
        .run(move |tx| {
            let (id, check) = save_person(tx, &by, id.as_deref(), &new)?;
            Ok((one_person(tx, &id)?, check))
        })
        .await?;
    auth::recheck_people(&app, check.into_iter().collect());
    answer(status, &person)
}

/// Adds someone, or changes them. One who was here before is the same again,
/// also after an answer that got lost. Says whom to ask Pocket ID about.
fn save_person(db: &Connection, by: &By, id: Option<&str>, new: &NewPerson) -> Result<(String, Option<String>)> {
    let subject = new.external_id.trim();
    if subject.is_empty() || new.user_name.trim().is_empty() {
        return Err(Error::Invalid("A person needs an externalId and a userName.".into()));
    }
    let known = match id {
        Some(_) => "SELECT id, subject, said, active, listed FROM scim_people WHERE id = ?1 AND listed",
        None => "SELECT id, subject, said, active, listed FROM scim_people WHERE subject = ?1",
    };
    let known = db.query_row(known, [id.unwrap_or(subject)], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, bool>(3)?, r.get::<_, bool>(4)?))
    });
    let known = known.optional()?;
    if id.is_some() && known.as_ref().ok_or(Error::NotFound)?.1 != subject {
        return Err(Error::Invalid("Another externalId is another person.".into()));
    }
    let mut said = json!({ "userName": new.user_name, "emails": new.emails });
    if let Some(name) = &new.name {
        said["name"] = json!(name);
    }
    if let Some(name) = &new.display_name {
        said["displayName"] = json!(name);
    }
    let said = said.to_string();
    let details = |event: &str| {
        let entry = Entry::new(Event::PushPerson, by).with("change", event).with("active", new.active);
        entry.with("subject", subject).with("user_name", &new.user_name)
    };
    let name = new.display_name.as_deref().filter(|name| !name.trim().is_empty()).unwrap_or(&new.user_name);
    let id = match known {
        Some((id, _, was, active, true)) if was == said && active == new.active => return Ok((id, None)),
        Some((id, _, _, _, there)) => {
            let update = "UPDATE scim_people SET said = ?2, active = ?3, listed = 1, changed_at = ?4 WHERE id = ?1";
            db.execute(update, (&id, &said, new.active, now()))?;
            account(db, details(if there { "changed" } else { "added" }), subject)?.saying(name).save(db)?;
            id
        }
        None => {
            let id = new_id();
            db.execute(
                "INSERT INTO scim_people (id, subject, said, active, created_at, changed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                (&id, subject, &said, new.active, now()),
            )?;
            account(db, details("added"), subject)?.saying(name).save(db)?;
            id
        }
    };
    if new.active {
        return Ok((id, None));
    }
    turn_away(db, by, subject)?;
    Ok((id, Some(subject.to_owned())))
}

/// With who that is here, if they ever signed in.
fn account(db: &Connection, entry: Entry, subject: &str) -> Result<Entry> {
    let found = db.query_row("SELECT id, name FROM users WHERE subject = ?1", [subject], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    });
    Ok(found.optional()?.into_iter().fold(entry, |entry, (id, name)| entry.about("user", &id, &name)))
}

/// Signs someone out of their browsers and lets their public links rest, until
/// they sign in again. Their devices are for `auth::recheck_people`: they lose
/// their files, so that is for Pocket ID to say itself.
fn turn_away(db: &Connection, by: &By, subject: &str) -> Result<()> {
    db.execute("UPDATE scim_people SET away = 1 WHERE subject = ?1", [subject])?;
    let which = "kind = 'web' AND user = (SELECT id FROM users WHERE subject = ?1)";
    end_sessions(db, by, Event::SessionEnded, Some("refused_by_provider"), which, [subject])?;
    next_seq(db)?;
    Ok(())
}

async fn remove_person(State(app): State<App>, Pusher(by): Pusher, Path(id): Path<String>) -> Answer {
    let subject = app.db.run(move |tx| {
        let (subject, said): (String, String) =
            tx.query_row("SELECT subject, said FROM scim_people WHERE id = ?1 AND listed", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        tx.execute("DELETE FROM scim_members WHERE person = ?1", [&id])?;
        let said: Value = serde_json::from_str(&said).unwrap_or_default();
        let entry = Entry::new(Event::PushPerson, &by).with("change", "removed").with("subject", &subject);
        let entry = account(tx, entry.with("user_name", &said["userName"]), &subject)?;
        entry.saying(person_name(&said)).save(tx)?;
        turn_away(tx, &by, &subject)?;
        forget(tx, "id = ?1", [&id])?;
        Ok(subject)
    });
    auth::recheck_people(&app, vec![subject.await?]);
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// Forgets what was said of these. Of those with an account who are turned
/// away, only that stays.
fn forget(db: &Connection, which: &str, values: impl rusqlite::Params + Copy) -> Result<()> {
    let away = "away AND subject IN (SELECT subject FROM users)";
    db.execute(&format!("DELETE FROM scim_people WHERE {which} AND NOT ({away})"), values)?;
    db.execute(&format!("UPDATE scim_people SET listed = 0, active = 0, said = '{{}}' WHERE {which}"), values)?;
    Ok(())
}

fn person_name(said: &Value) -> &str {
    let name = said["displayName"].as_str().filter(|name| !name.trim().is_empty());
    name.or(said["userName"].as_str()).unwrap_or("Someone")
}

// MARK: - Groups

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewGroup {
    external_id: String,
    display_name: String,
    #[serde(default)]
    members: Vec<Member>,
}

#[derive(Deserialize)]
struct Member {
    value: String,
}

const GROUP: &str = "SELECT id, external, display, created_at, changed_at,
    (SELECT json_group_array(json_object('value', person)) FROM scim_members WHERE team = scim_groups.id) FROM scim_groups";

fn group_json(r: &Row) -> rusqlite::Result<Value> {
    let (id, members): (String, String) = (r.get(0)?, r.get(5)?);
    Ok(json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group"],
        "id": id, "externalId": r.get::<_, String>(1)?, "displayName": r.get::<_, String>(2)?,
        "members": serde_json::from_str::<Value>(&members).unwrap_or(json!([])),
        "meta": about("Group", &id, r.get(3)?, r.get(4)?),
    }))
}

fn one_group(db: &Connection, id: &str) -> Result<Value> {
    Ok(db.query_row(&format!("{GROUP} WHERE id = ?1"), [id], group_json)?)
}

async fn groups(State(app): State<App>, _: Pusher, Query(asked): Query<Asked>) -> Answer {
    let (skip, count) = asked.page()?;
    let found = app.db.run(move |tx| {
        let all = tx.query_row("SELECT count(*) FROM scim_groups", (), |r| r.get(0))?;
        let mut query = tx.prepare_cached(&format!("{GROUP} ORDER BY rowid LIMIT ?1 OFFSET ?2"))?;
        let page = query.query_map((count as i64, skip as i64), group_json)?.collect::<rusqlite::Result<_>>()?;
        Ok(listed(all, skip, page))
    });
    answer(StatusCode::OK, &found.await?)
}

async fn group(State(app): State<App>, _: Pusher, Path(id): Path<String>) -> Answer {
    answer(StatusCode::OK, &app.db.run(move |tx| one_group(tx, &id)).await?)
}

async fn add_group(State(app): State<App>, Pusher(by): Pusher, Json(new): Json<NewGroup>) -> Answer {
    keep_group(app, by, None, new).await
}

async fn change_group(
    State(app): State<App>, Pusher(by): Pusher, Path(id): Path<String>, Json(new): Json<NewGroup>,
) -> Answer {
    keep_group(app, by, Some(id), new).await
}

async fn keep_group(app: App, by: By, id: Option<String>, new: NewGroup) -> Answer {
    let status = if id.is_some() { StatusCode::OK } else { StatusCode::CREATED };
    let config = app.config.clone();
    let (group, check) = app
        .db
        .run(move |tx| {
            let (id, check) = save_group(tx, &by, &config.sign_in, id.as_deref(), &new)?;
            Ok((one_group(tx, &id)?, check))
        })
        .await?;
    auth::recheck_people(&app, check);
    answer(status, &group)
}

/// Who is in a group: their ids here, with their subjects and names.
fn members(db: &Connection, group: &str) -> Result<BTreeMap<String, (String, String)>> {
    let mut query = db.prepare_cached(
        "SELECT p.id, p.subject, p.said FROM scim_members m JOIN scim_people p ON p.id = m.person WHERE m.team = ?1",
    )?;
    let rows = query.query_map([group], |r| {
        let said: Value = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
        Ok((r.get(0)?, (r.get(1)?, person_name(&said).to_owned())))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Adds a group, or changes one. Says whom to ask Pocket ID about.
fn save_group(
    db: &Connection, by: &By, sign_in: &SignIn, id: Option<&str>, new: &NewGroup,
) -> Result<(String, Vec<String>)> {
    let (external, display) = (new.external_id.trim(), new.display_name.trim());
    if external.is_empty() || display.is_empty() || model::length(display) > model::LONGEST_NAME {
        return Err(Error::Invalid("A group needs an externalId and a displayName that isn’t too long.".into()));
    }
    let known = match id {
        Some(_) => "SELECT id, external, display FROM scim_groups WHERE id = ?1",
        None => "SELECT id, external, display FROM scim_groups WHERE external = ?1",
    };
    let known = db.query_row(known, [id.unwrap_or(external)], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
    });
    let known = known.optional()?;
    if id.is_some() && known.as_ref().ok_or(Error::NotFound)?.1 != external {
        return Err(Error::Invalid("Another externalId is another group.".into()));
    }
    let was = known.as_ref().map(|(_, _, display)| display.clone());
    let id = known.map_or_else(new_id, |(id, ..)| id);
    let upsert = "INSERT INTO scim_groups (id, external, display, created_at, changed_at) VALUES (?1, ?2, ?3, ?4, ?4)
                  ON CONFLICT (id) DO UPDATE SET display = excluded.display";
    db.execute(upsert, (&id, external, display, now()))?;
    let before = members(db, &id)?;
    db.execute("DELETE FROM scim_members WHERE team = ?1", [&id])?;
    for person in new.members.iter().map(|member| &member.value).collect::<BTreeSet<_>>() {
        // Someone unknown is no reason to keep the others waiting.
        db.execute("INSERT INTO scim_members SELECT ?1, id FROM scim_people WHERE id = ?2 AND listed", (&id, person))?;
    }
    let after = members(db, &id)?;
    link_up(db)?;
    let without = |some: &BTreeMap<String, (String, String)>, others: &BTreeMap<_, _>| -> Vec<(String, String)> {
        some.iter().filter(|(id, _)| !others.contains_key(*id)).map(|(_, person)| person.clone()).collect()
    };
    let (added, removed) = (without(&after, &before), without(&before, &after));
    if was.as_deref() == Some(display) && added.is_empty() && removed.is_empty() {
        return Ok((id, vec![]));
    }
    db.execute("UPDATE scim_groups SET changed_at = ?2 WHERE id = ?1", (&id, now()))?;
    let name: Option<String> = db.query_row("SELECT name FROM scim_groups WHERE id = ?1", [&id], |r| r.get(0))?;
    let mut entry = Entry::new(Event::PushGroup, by).with("change", if was.is_some() { "changed" } else { "added" });
    entry = entry.about("group", name.as_deref().unwrap_or(external), display).saying(display);
    if let Some(was) = was.filter(|was| was != display) {
        entry = entry.with("was", was);
    }
    for (what, people) in [("added", &added), ("removed", &removed)] {
        entry = entry.with(what, people.iter().map(|(_, name)| name).collect::<Vec<_>>());
    }
    entry.save(db)?;
    if let Some(name) = &name {
        removed.iter().try_for_each(|(subject, _)| leave(db, by, sign_in, subject, name))?;
    }
    Ok((id, added.into_iter().chain(removed).map(|(subject, _)| subject).collect()))
}

/// Takes away at once what someone had through a group they left.
fn leave(db: &Connection, by: &By, sign_in: &SignIn, subject: &str, group: &str) -> Result<()> {
    let found = db.query_row("SELECT id, name, groups, is_admin FROM users WHERE subject = ?1", [subject], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, bool>(3)?))
    });
    let Some((id, name, was, was_admin)) = found.optional()? else { return Ok(()) };
    let was: Vec<String> = serde_json::from_str(&was).unwrap_or_default();
    if !was.iter().any(|name| name == group) {
        return Ok(());
    }
    let is: Vec<_> = was.iter().filter(|name| *name != group).cloned().collect();
    let is_admin = was_admin && sign_in.is_admin(&is);
    db.execute("UPDATE users SET groups = ?2, is_admin = ?3 WHERE id = ?1", (&id, json!(is).to_string(), is_admin))?;
    let entry = Entry::new(Event::ChangeUser, by).about("user", &id, &name).saying(&name);
    let entry = entry.with("groups", json!({ "was": was, "now": is }));
    let entry = if was_admin == is_admin { entry } else { entry.with("is_admin", json!({ "was": true, "now": false })) };
    entry.save(db)?;
    if sign_in.admits(&is) { next_seq(db).map(drop).map_err(Error::from) } else { turn_away(db, by, subject) }
}

async fn remove_group(State(app): State<App>, Pusher(by): Pusher, Path(id): Path<String>) -> Answer {
    let people = app.db.run(move |tx| {
        let people = members(tx, &id)?;
        let (display, name, external): (String, Option<String>, String) =
            tx.query_row("DELETE FROM scim_groups WHERE id = ?1 RETURNING display, name, external", [&id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        let entry = Entry::new(Event::PushGroup, &by).with("change", "removed");
        entry.about("group", name.as_deref().unwrap_or(&external), &display).saying(display).save(tx)?;
        // It may only be kept from this server now, so its members don't lose
        // anything until Pocket ID says so of each.
        Ok(people.into_values().map(|(subject, _)| subject).collect())
    });
    auth::recheck_people(&app, people.await?);
    Ok(StatusCode::NO_CONTENT.into_response())
}

// MARK: - Which group is which

/// Over SCIM, Pocket ID calls a group “Filgruvan Users”, and at a sign-in
/// `filgruvan-users`. Never does it say both. It makes the second from the
/// first, so they mostly tell; for others an administrator does. Once known, it
/// stays, whatever either is called later.
pub fn link_up(db: &Connection) -> Result<()> {
    let key = |name: &str| name_key(name).chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let mut query = db.prepare_cached("SELECT id, display FROM scim_groups WHERE name IS NULL")?;
    let waiting: Vec<(String, String)> = query.query_map((), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    if waiting.is_empty() {
        return Ok(());
    }
    let mut query = db.prepare_cached("SELECT name FROM scim_groups WHERE name IS NOT NULL")?;
    let taken: BTreeSet<String> = query.query_map((), |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
    let mut names = sharing::provider_groups(db)?;
    names.retain(|name| !taken.contains(name));
    for (id, display) in &waiting {
        let this = key(display);
        let alike = waiting.iter().filter(|(_, other)| key(other) == this).count();
        let mut fitting = names.iter().filter(|name| key(name) == this);
        if let (false, 1, Some(name), None) = (this.is_empty(), alike, fitting.next(), fitting.next()) {
            db.execute("UPDATE scim_groups SET name = ?2 WHERE id = ?1", (id, name))?;
        }
    }
    Ok(())
}

#[derive(Serialize)]
struct Pushed {
    id: String,
    display: String,
    /// What it is called at a sign-in, once that is known.
    name: Option<String>,
    members: i64,
}

/// For the page with the groups. Null if it isn't set up.
pub fn overview(db: &Connection) -> Result<Value> {
    let query = "SELECT s.created_at, u.name, s.used_at FROM scim s LEFT JOIN users u ON u.id = s.created_by";
    let set_up = db.query_row(query, (), |r| {
        Ok(json!({ "created": r.get::<_, i64>(0)?, "by": r.get::<_, Option<String>>(1)?, "used": r.get::<_, Option<i64>>(2)? }))
    });
    let Some(mut all) = set_up.optional()? else { return Ok(Value::Null) };
    let mut query = db.prepare(
        "SELECT id, display, name, (SELECT count(*) FROM scim_members WHERE team = scim_groups.id) FROM scim_groups
         ORDER BY display COLLATE NOCASE",
    )?;
    let groups = query.query_map((), |r| Ok(Pushed { id: r.get(0)?, display: r.get(1)?, name: r.get(2)?, members: r.get(3)? }))?;
    all["groups"] = json!(groups.collect::<rusqlite::Result<Vec<_>>>()?);
    Ok(all)
}

// MARK: - For administrators

/// Answers with the address and the token, this once. A token from before
/// stops, and what Pocket ID said until now stays.
async fn turn_on(State(app): State<App>, Admin(session): Admin) -> Result<Json<Value>> {
    let config = app.config.clone();
    let token = format!("{TOKEN}{}", new_secret());
    let hash = sha256(token.as_bytes());
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            auth::confirm(tx, &config, &session, "set_up_scim")?;
            tx.execute("DELETE FROM scim", ())?;
            let row = (hash, now(), &session.user.id);
            tx.execute("INSERT INTO scim (token, created_at, created_by) VALUES (?1, ?2, ?3)", row)?;
            Entry::new(Event::SetUpScim, &session.by()).saying("A new token").save(tx)
        })
        .await?;
    Ok(Json(json!({ "address": app.config.url(BASE), "token": token })))
}

/// Groups have their names from signing in again. Those who were turned away
/// stay so until they sign in.
async fn turn_off(State(app): State<App>, Admin(session): Admin) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            if tx.execute("DELETE FROM scim", ())? == 0 {
                return Err(Error::NotFound);
            }
            tx.execute("DELETE FROM scim_groups", ())?;
            forget(tx, "true", ())?;
            Entry::new(Event::EndScim, &session.by()).saying("The token stopped").save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}

#[derive(Deserialize)]
struct Name {
    name: String,
}

/// Says which group that is at a sign-in.
async fn name_group(
    State(app): State<App>, Admin(session): Admin, Path(id): Path<String>, Json(Name { name }): Json<Name>,
) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            Session::admin(tx, &session.id)?;
            if !sharing::provider_groups(tx)?.contains(&name) {
                return Err(Error::Invalid("Nobody here has a group of that name.".into()));
            }
            tx.execute("UPDATE scim_groups SET name = NULL WHERE name = ?1", [&name])?;
            let display: String =
                tx.query_row("UPDATE scim_groups SET name = ?2 WHERE id = ?1 RETURNING display", (&id, &name), |r| r.get(0))?;
            let entry = Entry::new(Event::NameGroup, &session.by()).about("group", &name, &display);
            entry.saying(format!("{name}: {display}")).save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}
