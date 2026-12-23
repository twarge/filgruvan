//! What someone wants downloaded on their Macs.

use super::with_access;
use crate::{
    app::App,
    auth::Session,
    error::{Error, Result},
    model::{
        Access, Item,
        keeping::{self, Kept},
    },
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, put},
};
use serde::Deserialize;
use std::collections::BTreeMap;

pub fn routes() -> Router<App> {
    Router::new().route("/api/keeps", get(kept).post(kept_apart).put(merge)).route("/api/items/{id}/keep", put(choose))
}

async fn kept(State(app): State<App>, session: Session) -> Result<Json<Vec<Kept>>> {
    with_access(&app, &shared(session), keeping::kept).await.map(Json)
}

/// These calls are about the choices that someone's Macs share, whichever Mac
/// asks.
fn shared(session: Session) -> Session {
    Session { keeps_apart: false, ..session }
}

/// For each item with a choice of its own, whether it is to be downloaded.
#[derive(Deserialize)]
struct Choices {
    choices: BTreeMap<String, bool>,
}

/// The same for a Mac that doesn't share its choices. They aren't stored.
async fn kept_apart(State(app): State<App>, session: Session, Json(q): Json<Choices>) -> Result<Json<Vec<Kept>>> {
    let id = session.id;
    app.db
        .run(move |tx| keeping::kept(tx, &Access::of(tx, &Session::user(tx, &id)?)?.keeping(q.choices)))
        .await
        .map(Json)
}

/// For a Mac that shares its choices from now on.
async fn merge(State(app): State<App>, session: Session, Json(q): Json<Choices>) -> Result<Json<Vec<Kept>>> {
    may_sync(&app)?;
    with_access(&app, &shared(session), move |db, a| keeping::merge(db, a, &q.choices)).await.map(Json)
}

fn may_sync(app: &App) -> Result<()> {
    if app.config.sync_kept_folders { Ok(()) } else { Err(Error::KeepsNotSynced) }
}

#[derive(Deserialize)]
struct Choice {
    /// Null leaves it to the folder it is in. It has to be said.
    #[serde(deserialize_with = "Option::deserialize")]
    keep: Option<bool>,
}

async fn choose(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(q): Json<Choice>,
) -> Result<Json<Item>> {
    may_sync(&app)?;
    with_access(&app, &shared(session), move |db, a| keeping::choose(db, a, &id, q.keep)).await.map(Json)
}
