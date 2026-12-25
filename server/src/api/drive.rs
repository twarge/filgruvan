//! What people's computers call the drive with this server's files, as in
//! *Filer - Example*. It is the same for everyone, so administrators say it
//! and not each person on each computer.

use super::Admin;
use crate::{
    app::App,
    audit::{Entry, Event},
    auth::Session,
    db,
    error::{Error, Result},
};
use axum::{Json, Router, extract::State, routing::put};
use rusqlite::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use unicode_normalization::UnicodeNormalization;
use url::Url;

/// Where it is among the server's own notes. Nothing is there until an
/// administrator chooses one.
const KEY: &str = "drive_name";
/// It is also a folder's name, after “Filer-”.
const LONGEST: usize = 60;
const MOST_BYTES: usize = 200;

pub fn routes() -> Router<App> {
    Router::new().route("/api/admin/drive-name", put(set))
}

/// The one that was chosen, or else what people would call the server.
pub fn name(db: &Connection, server: &Url) -> Result<String> {
    Ok(db::meta(db, KEY)?.unwrap_or_else(|| usual(server)))
}

/// “Example” for files.example.com. The whole host if it has no such word, as
/// with a number or localhost.
fn usual(server: &Url) -> String {
    let host = server.host_str().unwrap_or("Filer").to_lowercase();
    let word = || {
        let mut words: Vec<&str> = host.split('.').collect();
        let end = words.pop().filter(|end| end.chars().any(char::is_alphabetic) && !end.contains(':'))?;
        // As in example.co.uk.
        if end.len() == 2 && words.len() > 1 && words.last()?.len() <= 3 {
            words.pop();
        }
        let word = words.pop().filter(|word| word.len() > 2 && !word.starts_with("xn--"))?;
        let mut letters = word.chars();
        Some(letters.next()?.to_uppercase().chain(letters).take(LONGEST).collect())
    };
    // One in brackets is a number, whose colons no folder can have.
    word().unwrap_or_else(|| host.trim_matches(['[', ']']).replace(':', "-").chars().take(LONGEST).collect())
}

fn clean(name: &str) -> Result<String> {
    let name: String = name.trim().nfc().collect();
    if name.chars().any(|c| c.is_control() || matches!(c, '/' | ':' | '\\' | '\u{2028}' | '\u{2029}')) {
        return Err(Error::Invalid("A drive’s name can’t contain “/”, “\\”, “:” or line breaks.".into()));
    }
    if name.is_empty() || name.chars().count() > LONGEST || name.len() > MOST_BYTES {
        return Err(Error::Invalid(format!("A drive’s name needs between 1 and {LONGEST} characters.")));
    }
    Ok(name)
}

#[derive(Deserialize)]
struct Wanted {
    /// None for the usual one again.
    name: Option<String>,
}

async fn set(State(app): State<App>, Admin(session): Admin, Json(wanted): Json<Wanted>) -> Result<Json<Value>> {
    let new = wanted.name.as_deref().map(clean).transpose()?;
    let server = app.config.public_url.clone();
    let change = move |tx: &rusqlite::Transaction| {
        Session::admin(tx, &session.id)?;
        let was = name(tx, &server)?;
        match &new {
            Some(new) => db::set_meta(tx, KEY, new)?,
            None => drop(tx.execute("DELETE FROM meta WHERE key = ?1", [KEY])?),
        }
        let now = name(tx, &server)?;
        if was != now {
            Entry::new(Event::NameDrive, &session.by()).with("was", &was).with("name", &now).saying(&now).save(tx)?;
        }
        Ok(json!({ "drive_name": now }))
    };
    app.db.run(change).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_has_a_name_from_the_start() {
        for (address, name) in [
            ("https://files.example.com", "Example"),
            ("https://example.com", "Example"),
            ("https://files.example.co.uk", "Example"),
            ("https://FILES.Example.org:8443", "Example"),
            ("https://files.xn--bcher-kva.example", "files.xn--bcher-kva.example"),
            ("https://a.hp.com", "a.hp.com"),
            ("https://10.0.0.1", "10.0.0.1"),
            ("https://[::1]:9000", "--1"),
            ("http://localhost:9000", "localhost"),
        ] {
            assert_eq!(usual(&Url::parse(address).unwrap()), name, "{address}");
        }
    }

    #[test]
    fn a_name_can_be_a_folder() {
        assert_eq!(clean("  Work é😀 \n").unwrap(), "Work é😀");
        assert_eq!(clean(&"x".repeat(60)).unwrap().len(), 60);
        for bad in ["", " \n", "a/b", "a:b", "a\\b", "a\nb", &"x".repeat(61), &"👨‍👩‍👧‍👦".repeat(20)] {
            assert!(clean(bad).is_err(), "{bad}");
        }
    }
}
