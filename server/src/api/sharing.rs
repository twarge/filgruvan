//! Sharing a folder with people and groups.

use super::with_access;
use crate::{
    app::App,
    auth::{Client, Session},
    db,
    error::Result,
    model::{
        Role,
        sharing::{self, Candidate, Principal, Sharing},
    },
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use serde::Deserialize;

pub fn routes() -> Router<App> {
    Router::new().route("/api/items/{id}/sharing", get(show).put(share)).route("/api/people", get(people))
}

async fn show(State(app): State<App>, session: Session, Path(id): Path<String>) -> Result<Json<Sharing>> {
    with_access(&app, &session, move |db, a| sharing::sharing(db, a, &id)).await.map(Json)
}

#[derive(Deserialize)]
struct Change {
    #[serde(flatten)]
    to: Principal,
    /// Null ends it.
    role: Option<Role>,
}

/// Answers with what then is. That is nothing for someone who left.
async fn share(
    State(app): State<App>, session: Session, client: Client, Path(id): Path<String>, Json(q): Json<Change>,
) -> Result<Json<Option<Sharing>>> {
    let user = session.user.id.clone();
    let changed = id.clone();
    with_access(&app, &session, move |db, a| {
        let what = sharing::share(db, a, &changed, &q.to, q.role)?;
        db::audit(db, Some(&user), if q.role.is_some() { "share" } else { "unshare" }, &what, &client.0)
    })
    .await?;
    // Their access may be another now.
    let now = with_access(&app, &session, move |db, a| sharing::sharing(db, a, &id)).await;
    match now {
        Err(crate::error::Error::NotFound) => Ok(Json(None)),
        now => now.map(Some).map(Json),
    }
}

#[derive(Deserialize)]
struct PeopleQuery {
    #[serde(default)]
    q: String,
}

/// Whom something can be shared with. Everyone who is signed in may look.
async fn people(State(app): State<App>, _: Session, Query(q): Query<PeopleQuery>) -> Result<Json<Vec<Candidate>>> {
    app.db.run(move |tx| sharing::candidates(tx, &q.q, 20)).await.map(Json)
}
