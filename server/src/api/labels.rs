//! Labels, such as CUI. What they do is in `model::labels`.

use super::{Admin, with_access};
use crate::{
    app::App,
    auth::{self, Session},
    error::Result,
    model::{Found, Item, labels},
};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{delete, get, put},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/items/{id}/label", put(set))
        .route("/api/labelled", get(found))
        .route("/api/admin/labels", get(all).put(set_list))
        .route("/api/admin/labels/{id}", delete(remove))
}

#[derive(Deserialize)]
struct Wanted {
    /// None takes it away.
    label: Option<String>,
}

async fn set(
    State(app): State<App>, session: Session, Path(id): Path<String>, Json(wanted): Json<Wanted>,
) -> Result<Json<Item>> {
    with_access(&app, &session, move |db, a| labels::set(db, a, &id, wanted.label.as_deref())).await.map(Json)
}

/// All that someone can see that has a label.
async fn found(State(app): State<App>, session: Session) -> Result<Json<Vec<Found>>> {
    with_access(&app, &session, labels::found).await.map(Json)
}

async fn all(State(app): State<App>, _: Admin) -> Result<Json<Value>> {
    app.db.run(|tx| Ok(json!({ "labels": labels::list(tx)?, "items": labels::all(tx)? }))).await.map(Json)
}

#[derive(Deserialize)]
struct List {
    labels: Vec<String>,
}

async fn set_list(State(app): State<App>, Admin(session): Admin, Json(list): Json<List>) -> Result<Json<Vec<String>>> {
    let set = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        labels::set_list(tx, &session.by(), &list.labels)
    };
    app.db.run(set).await.map(Json)
}

/// Takes the label away from an item, whoever it belongs to.
async fn remove(State(app): State<App>, Admin(session): Admin, Path(id): Path<String>) -> Result<Json<Value>> {
    let config = app.config.clone();
    let remove = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        tx.query_row("SELECT 1 FROM nodes WHERE id = ?1", [&id], |_| Ok(()))?;
        auth::confirm(tx, &config, &session, &format!("unlabel:{id}"))?;
        labels::remove(tx, &session.by(), &id)
    };
    app.db.run(remove).await?;
    Ok(Json(json!({})))
}
