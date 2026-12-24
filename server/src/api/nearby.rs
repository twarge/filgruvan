//! Lets devices get large files from a cache in their own office, see
//! `crate::cache`. The server still decides who gets what, and records it.
//!
//! A cache holds the encrypted files of the store as they are, and never has a
//! key. A device is told the key of the one object it asked for, which it could
//! as well be sent decrypted, and a ticket. The cache shows the ticket here,
//! once, and hears which object it is for.

use super::{
    caches::{self, Cache},
    files::{Reading, Which},
};
use crate::{
    app::App,
    audit::{Entry, Event},
    auth::{Client, Session, remember},
    crypto::{new_secret, sha256},
    db::now,
    error::{Error, Result},
    model::Access,
    store::chunks,
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Mutex};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/items/{id}/nearby", get(nearby))
        .route("/api/nearby/tickets", post(redeem))
        .route("/api/nearby/objects/{object}/parts/{part}", get(part))
}

/// What was promised, until the cache asks for it.
#[derive(Default)]
pub struct Tickets {
    given: Mutex<HashMap<[u8; 32], (i64, Ticket)>>,
    /// What a cache may fetch, and since when: only what devices asked it for.
    lent: Mutex<HashMap<(String, String), i64>>,
}

struct Ticket {
    cache: String,
    session: String,
    item: String,
    which: Which,
    object: String,
}

/// How long after the last time a cache may go on fetching something.
const LENT: i64 = 3_600_000;

/// Where a device finds a cache for a file, and what it needs to read it from
/// there. No body if there is none near it.
async fn nearby(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>, Query(which): Query<Which>,
) -> Result<Response> {
    let reading = Reading::new(&app, &session, false);
    let (read, asked, item) = (reading.clone(), which.clone(), id.clone());
    let found = super::with_access(&app, &session, move |db, a| {
        let (item, object, size) = asked.find(db, a, &item)?;
        let Some(cache) = caches::near(db, &client.0)? else { return Ok(None) };
        read.record(db, &item, &object, Entry::new(Event::Download, a.by()).with("through", &cache.name))?;
        Ok(Some((item, object, size, cache)))
    })
    .await?;
    let Some((item, object, size, cache)) = found else { return Ok(StatusCode::NO_CONTENT.into_response()) };
    reading.done(&item.id, &[if which.is_whole() { &object } else { "" }, ""]);
    let name = object.clone();
    let key = app.io(move |store| Ok(store.open(&name)?.key().clone())).await?;
    let ticket = new_secret();
    let given = Ticket { cache: cache.id, session: session.id.clone(), item: id, which, object: object.clone() };
    remember(&app.tickets.given, sha256(ticket.as_bytes()), given);
    Ok(Json(json!({
        "address": cache.address,
        "certificate": cache.certificate,
        "ticket": ticket,
        "object": object,
        "size": size,
        "key": BASE64_STANDARD.encode(key.as_bytes()),
    }))
    .into_response())
}

#[derive(Deserialize)]
struct Shown {
    ticket: String,
}

async fn redeem(State(app): State<App>, cache: Cache, Json(q): Json<Shown>) -> Result<Json<Value>> {
    let ticket = app.tickets.given.lock().unwrap().remove(&sha256(q.ticket.as_bytes()));
    let (_, ticket) = ticket.filter(|(_, ticket)| ticket.cache == cache.id).ok_or(Error::NotFound)?;
    // They may have lost access since, or someone saved something else.
    let (object, size) = app
        .db
        .run(move |tx| {
            let access = Access::of(tx, &Session::user(tx, &ticket.session)?)?;
            let (_, object, size) = ticket.which.find(tx, &access, &ticket.item)?;
            if object == ticket.object { Ok((object, size)) } else { Err(Error::NotFound) }
        })
        .await
        .map_err(|e| if matches!(e, Error::SignedOut) { Error::NotFound } else { e })?;
    let mut lent = app.tickets.lent.lock().unwrap();
    lent.retain(|_, at| now() - *at < LENT);
    lent.insert((cache.id, object.clone()), now());
    Ok(Json(json!({ "object": object, "size": size })))
}

/// A part of an object as it is in the store, which only its key opens.
async fn part(State(app): State<App>, cache: Cache, Path((object, index)): Path<(String, u64)>) -> Result<Vec<u8>> {
    let is_lent = {
        let mut lent = app.tickets.lent.lock().unwrap();
        let at = lent.get_mut(&(cache.id, object.clone())).filter(|at| now() - **at < LENT);
        at.map(|at| *at = now()).is_some()
    };
    if !is_lent {
        return Err(Error::NotFound);
    }
    let asked = object.clone();
    let size: u64 = app.db.run(move |tx| Ok(tx.query_row("SELECT size FROM objects WHERE id = ?1", [asked], |r| r.get(0))?)).await?;
    if index >= chunks(size) {
        return Err(Error::NotFound);
    }
    app.io(move |store| crate::store::sealed_chunk(store.root(), &object, size, index)).await
}
