//! Search by what is in files.

use super::who;
use crate::{
    app::App,
    auth::Session,
    error::Result,
    model::{Found, texts},
    words::{self, Wanted},
};
use axum::{
    Json, Router,
    extract::{Query, State},
    routing::get,
};
use serde::{Deserialize, Serialize};

pub fn routes() -> Router<App> {
    Router::new().route("/api/search/text", get(search))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
    /// Finder has no place for a line of the text, and reading it takes time.
    #[serde(default)]
    lines: bool,
}

#[derive(Serialize)]
struct Said {
    #[serde(flatten)]
    found: Found,
    /// Every other piece is a word that was looked for, from the second on.
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<Vec<String>>,
}

#[derive(Serialize)]
struct Answer {
    found: Vec<Said>,
    /// Not while the server is still reading all texts, after it started.
    complete: bool,
}

async fn search(State(app): State<App>, session: Session, Query(q): Query<SearchQuery>) -> Result<Json<Answer>> {
    let complete = app.words.is_ready();
    let Some(wanted) = Wanted::new(&q.q) else { return Ok(Json(Answer { found: vec![], complete })) };
    let most = if q.lines { 50 } else { 100 };
    let who = who(&session);
    let (found, wanted) = app
        .words
        .run(move |db| {
            let found = texts::search(db, &who(db)?, &wanted, most)?;
            // Only of what they see.
            let found = found.into_iter().map(|f| Ok((texts::text(db, &f.item.id)?, f))).collect::<Result<Vec<_>>>()?;
            Ok((found, std::sync::Arc::new(wanted)))
        })
        .await?;
    let found = found.into_iter().map(async |(object, found)| {
        if !q.lines {
            return Said { found, line: None };
        }
        let wanted = wanted.clone();
        let line = app.io(move |store| Ok(words::read(store, &object)?.and_then(|text| wanted.line(&text)))).await;
        // Without it, it is still found.
        Said { found, line: line.unwrap_or_default() }
    });
    Ok(Json(Answer { found: futures_util::future::join_all(found).await, complete }))
}
