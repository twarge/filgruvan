//! What someone wants downloaded on their Macs.

use super::with_access;
use crate::{
    app::App,
    auth::Session,
    error::Result,
    model::{
        Item,
        keeping::{self, Kept},
    },
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, put},
};
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new().route("/api/keeps", get(kept)).route("/api/items/{id}/keep", put(choose))
}

async fn kept(State(app): State<App>, session: Session) -> Result<Json<Vec<Kept>>> {
    with_access(&app, &session, keeping::kept).await.map(Json)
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
    with_access(&app, &session, move |db, a| keeping::choose(db, a, &id, q.keep)).await.map(Json)
}
