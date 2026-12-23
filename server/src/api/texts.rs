//! Search by what is in files, and the texts that Macs take out for it.

use super::{files::store_small, who, with_access};
use crate::{
    app::App,
    auth::Session,
    error::{Error, Result},
    model::{Found, Item, texts},
    words::{self, LONGEST_TEXT, Wanted},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    routing::{get, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/search/text", get(search))
        .route("/api/texts/missing", get(missing))
        .route("/api/items/{id}/text", put(put_text).layer(DefaultBodyLimit::max(LONGEST_TEXT)))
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

/// Some documents that wait for a Mac to take their text out.
async fn missing(State(app): State<App>, session: Session) -> Result<Json<Vec<Item>>> {
    let who = who(&session);
    app.words.run(move |db| texts::missing_texts(db, &who(db)?, 20)).await.map(Json)
}

#[derive(Deserialize)]
struct NewText {
    /// The contents that say it.
    revision: i64,
}

async fn put_text(
    State(app): State<App>, session: Session, Path(id): Path<String>, Query(q): Query<NewText>, body: Bytes,
) -> Result<Json<Value>> {
    if std::str::from_utf8(&body).is_err() {
        return Err(Error::Invalid("A text has to be in UTF-8.".into()));
    }
    let item = id.clone();
    if with_access(&app, &session, move |db, a| texts::wants_text(db, a, &item, q.revision)).await? {
        let new = store_small(&app, &session, body).await?;
        with_access(&app, &session, move |db, a| texts::add_text(db, a, &id, q.revision, &new)).await?;
        app.words.text_added();
    }
    Ok(Json(json!({})))
}
