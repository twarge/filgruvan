//! An organisation's own logo, in place of Filgruvan's at the top left. One
//! for light screens and one for dark ones; either serves for both.

use super::Admin;
use crate::{
    app::App,
    auth::{Client, Session},
    crypto::{hex, sha256},
    db,
    error::{Error, Result},
};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::header,
    response::{IntoResponse, Response},
    routing::{get, put},
};
use rusqlite::{Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};

const LARGEST: usize = 1 << 20;

pub fn routes() -> Router<App> {
    // Something larger should still hear why it isn't taken.
    let change = put(set).delete(remove).layer(DefaultBodyLimit::max(8 * LARGEST));
    Router::new().route("/api/logo/{theme}", get(show)).route("/api/admin/logo/{theme}", change)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Theme {
    Light,
    Dark,
}

impl Theme {
    fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
    /// Where the picture is among the server's own notes.
    fn key(self) -> String {
        format!("logo_{}", self.name())
    }
    /// Where something is that changes with it.
    fn tag(self) -> String {
        format!("logo_{}_tag", self.name())
    }
}

/// Which logos there are: something that changes with each, or null.
pub fn tags(db: &Connection) -> Result<Value> {
    Ok(json!({ "light": db::meta(db, &Theme::Light.tag())?, "dark": db::meta(db, &Theme::Dark.tag())? }))
}

/// What a picture is, going by what is in it, if browsers can show it.
fn kind(picture: &[u8]) -> Option<&'static str> {
    match picture {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => {
            let text = std::str::from_utf8(picture).ok()?.trim_start_matches('\u{feff}').trim_start();
            (text.starts_with('<') && text.contains("<svg")).then_some("image/svg+xml")
        }
    }
}

async fn show(State(app): State<App>, _: Session, Path(theme): Path<Theme>) -> Result<Response> {
    let find = move |tx: &rusqlite::Transaction| {
        Ok(tx.query_row("SELECT value FROM meta WHERE key = ?1", [theme.key()], |r| r.get::<_, Vec<u8>>(0)).optional()?)
    };
    let picture = app.db.run(find).await?.ok_or(Error::NotFound)?;
    let headers = [
        (header::CONTENT_TYPE, kind(&picture).ok_or(Error::NotFound)?),
        // Pages ask for it with its tag, so a new one has another address.
        (header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
        // An SVG can hold scripts. They don't run in a page's picture, nor by
        // this if someone opens the picture alone.
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; img-src data:; sandbox"),
    ];
    Ok((headers, picture).into_response())
}

async fn set(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(theme): Path<Theme>, picture: Bytes,
) -> Result<Json<Value>> {
    if picture.len() > LARGEST {
        return Err(Error::Invalid("A logo can’t be larger than 1 MB.".into()));
    }
    if kind(&picture).is_none() {
        return Err(Error::Invalid("Choose a PNG, SVG, JPEG or WebP picture.".into()));
    }
    let change = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        tx.execute("INSERT OR REPLACE INTO meta VALUES (?1, ?2)", (theme.key(), &picture[..]))?;
        db::set_meta(tx, &theme.tag(), &hex(&sha256(&picture)[..8]))?;
        db::audit(tx, Some(&session.user.id), "set_logo", theme.name(), &client.0)?;
        tags(tx)
    };
    app.db.run(change).await.map(Json)
}

async fn remove(
    State(app): State<App>, Admin(session): Admin, client: Client, Path(theme): Path<Theme>,
) -> Result<Json<Value>> {
    let change = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        if tx.execute("DELETE FROM meta WHERE key IN (?1, ?2)", (theme.key(), theme.tag()))? > 0 {
            db::audit(tx, Some(&session.user.id), "remove_logo", theme.name(), &client.0)?;
        }
        tags(tx)
    };
    app.db.run(change).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::kind;

    #[test]
    fn a_picture_is_what_is_in_it() {
        assert_eq!(kind(b"\x89PNG\r\n\x1a\n...."), Some("image/png"));
        assert_eq!(kind(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(kind("\u{feff}<?xml version=\"1.0\"?>\n<!-- x --><svg/>".as_bytes()), Some("image/svg+xml"));
        for other in [&b""[..], b"GIF89a", b"<html><p>svg</p></html>", b"text <svg/>", b"\xff\xfe<\0s\0v\0g\0", b"RIFF\0\0\0\0WAVE"] {
            assert_eq!(kind(other), None);
        }
    }
}
