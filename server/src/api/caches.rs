//! Caches in offices, see `crate::cache`: how one is added and removed, and
//! where the server learns which office it is in.
//!
//! An administrator gets a link that works once. The cache joins with it, and
//! from then on says every few minutes that it is there, over IPv4 and IPv6. The
//! address that it comes from is the office's own, which devices in the same office share.

use super::Admin;
use crate::{
    app::App,
    audit::{self, By, Entry, Event, Origin, Who},
    auth::{self, Client},
    config::is_local,
    crypto::{new_id, new_secret, sha256, unhex},
    db::now,
    error::{Error, Result},
};
use axum::{
    Json, Router,
    body::Body,
    extract::{FromRequestParts, Path, State},
    http::{header, request::Parts},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, Ipv6Addr},
    sync::Mutex,
};
use url::Url;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/admin/caches", get(caches).post(add))
        .route("/api/admin/caches/{id}", delete(remove))
        .route("/cache/{code}", get(script))
        .route("/cache/{code}/program", get(program))
        .route("/api/caches/join", post(join))
        .route("/api/caches/here", post(here))
}

const MINUTE: i64 = 60_000;
/// How long a link can be used.
const CODE: i64 = 60 * MINUTE;
/// A cache that wasn't heard of for longer isn't recommended to anyone. It
/// says that it is there every five minutes.
const SILENT: i64 = 15 * MINUTE;
/// An office may have several addresses, and use now one and now another.
const SEEN: i64 = 24 * 60 * MINUTE;

// MARK: - Which one is near

/// Addresses that begin with the same bits, as in `192.0.2.0/24`.
fn contains(network: &str, address: IpAddr) -> bool {
    let Some((start, length)) = network.split_once('/') else { return false };
    let same = match (start.parse(), address) {
        (Ok(IpAddr::V4(a)), IpAddr::V4(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros(),
        (Ok(IpAddr::V6(a)), IpAddr::V6(b)) => (a.to_bits() ^ b.to_bits()).leading_zeros(),
        _ => return false,
    };
    length.parse().is_ok_and(|length: u32| same >= length)
}

/// What else is in the office of someone with this address.
fn office(address: IpAddr) -> String {
    match address {
        // All share one, or the server is in the same private network, where
        // each part of a building may have a range of its own.
        IpAddr::V4(own) if own.is_private() => format!("{}/16", std::net::Ipv4Addr::from_bits(own.to_bits() & !0xffff)),
        IpAddr::V4(own) => format!("{own}/32"),
        // Each device has its own. What a customer gets is seldom smaller.
        IpAddr::V6(own) => format!("{}/56", Ipv6Addr::from_bits(own.to_bits() >> 72 << 72)),
    }
}

/// A cache for whoever asks from this address.
#[derive(Debug, Clone, Serialize)]
pub struct Near {
    #[serde(skip)]
    pub id: String,
    #[serde(skip)]
    pub name: String,
    pub address: String,
    /// The SHA-256 of its certificate. Nothing else has to vouch for it.
    pub certificate: String,
}

pub fn near(db: &Connection, address: &str) -> Result<Option<Near>> {
    let Ok(address) = address.parse() else { return Ok(None) };
    let mut query = db.prepare_cached("SELECT networks, id, name, address, certificate FROM caches WHERE seen_at > ?1 ORDER BY created_at")?;
    let mut rows = query.query([now() - SILENT])?;
    while let Some(r) = rows.next()? {
        if networks(&r.get::<_, String>(0)?).keys().any(|network| contains(network, address)) {
            return Ok(Some(Near { id: r.get(1)?, name: r.get(2)?, address: r.get(3)?, certificate: r.get(4)? }));
        }
    }
    Ok(None)
}

/// Each with the last time that the cache was seen there.
fn networks(stored: &str) -> BTreeMap<String, i64> {
    let mut networks: BTreeMap<String, i64> = serde_json::from_str(stored).unwrap_or_default();
    networks.retain(|_, seen| now() - *seen < SEEN);
    networks
}

// MARK: - For administrators

#[derive(Serialize)]
struct Listed {
    id: String,
    name: String,
    address: String,
    offices: Vec<String>,
    created: i64,
    by: String,
    /// Null until it has started.
    seen: Option<i64>,
    is_there: bool,
    version: String,
    held: i64,
    size: i64,
    sent: i64,
    fetched: i64,
}

async fn caches(State(app): State<App>, _: Admin) -> Result<Json<Vec<Listed>>> {
    app.db
        .run(|tx| {
            let mut query = tx.prepare(
                "SELECT id, name, address, networks, created_at, created_by, seen_at, version, held, size, sent, fetched
                 FROM caches ORDER BY name, created_at",
            )?;
            let rows = query.query_map((), |r| {
                let seen: Option<i64> = r.get(6)?;
                Ok(Listed {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    address: r.get(2)?,
                    offices: networks(&r.get::<_, String>(3)?).into_keys().collect(),
                    created: r.get(4)?,
                    by: r.get(5)?,
                    seen,
                    is_there: seen.is_some_and(|seen| now() - seen < SILENT),
                    version: r.get(7)?,
                    held: r.get(8)?,
                    size: r.get(9)?,
                    sent: r.get(10)?,
                    fetched: r.get(11)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await
        .map(Json)
}

/// Links that were given out, by the hash of their code. A restart ends them.
#[derive(Default)]
pub struct Codes(Mutex<HashMap<[u8; 32], Code>>);

#[derive(Clone)]
struct Code {
    until: i64,
    name: String,
    by: By,
}

impl Codes {
    /// A new code for a cache with this name. It works once, for an hour.
    pub fn make(&self, name: &str, by: By) -> String {
        let code = new_secret();
        let mut codes = self.0.lock().unwrap();
        codes.retain(|_, code| code.until > now());
        codes.insert(sha256(code.as_bytes()), Code { until: now() + CODE, name: name.into(), by });
        code
    }

    fn find(&self, code: &str) -> Option<Code> {
        self.0.lock().unwrap().get(&sha256(code.as_bytes())).filter(|code| code.until > now()).cloned()
    }
}

#[derive(Deserialize)]
struct New {
    name: String,
}

async fn add(State(app): State<App>, Admin(session): Admin, Json(q): Json<New>) -> Result<Json<Value>> {
    let name = q.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 100 || name.chars().any(char::is_control) {
        return Err(Error::Invalid("Give it a name of up to 100 characters.".into()));
    }
    let (config, by) = (app.config.clone(), session.clone());
    app.db.run(move |tx| auth::confirm(tx, &config, &by, "add_cache")).await?;
    let code = app.codes.make(&name, session.by());
    let link = app.config.url(&format!("/cache/{code}"));
    Ok(Json(json!({ "line": format!("curl -fsSL {link} | sh"), "link": link })))
}

async fn remove(State(app): State<App>, Admin(session): Admin, Path(id): Path<String>) -> Result<Json<Value>> {
    app.db
        .run(move |tx| {
            let name: Option<String> = tx.query_row("DELETE FROM caches WHERE id = ?1 RETURNING name", [&id], |r| r.get(0)).optional()?;
            let name = name.ok_or(Error::NotFound)?;
            Entry::new(Event::RemoveCache, &session.by()).with("cache", &id).saying(name).save(tx)
        })
        .await?;
    Ok(Json(json!({})))
}

// MARK: - Setting one up

/// The line to paste runs this. It uses nothing up, so it can be looked at
/// first. The code is only used once the cache joins.
async fn script(State(app): State<App>, Path(code): Path<String>) -> Response {
    let text = if app.codes.find(&code).is_some() {
        include_str!("setup.sh")
            .replace("@LINK@", &app.config.url(&format!("/cache/{code}")))
            .replace("@VERSION@", env!("CARGO_PKG_VERSION"))
            .replace("@SYSTEM@", &format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH))
    } else {
        "echo 'This link was used already, or is older than an hour. Get a new one from an administrator.' >&2\nexit 1\n".into()
    };
    ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
}

/// This very program, for a cache on the same kind of system.
async fn program(State(app): State<App>, Path(code): Path<String>) -> Result<Response> {
    app.codes.find(&code).ok_or(Error::NotFound)?;
    // An update may have replaced the file, but not what this leads to.
    let own = std::path::Path::new("/proc/self/exe");
    let path = if own.exists() { own.to_owned() } else { std::env::current_exe().map_err(|e| Error::Internal(e.to_string()))? };
    let program = tokio::fs::read(path).await.map_err(|e| Error::Internal(e.to_string()))?;
    Ok(([(header::CONTENT_TYPE, "application/octet-stream")], Body::from(program)).into_response())
}

// MARK: - For caches

/// What a cache says of itself.
#[derive(Debug, Deserialize, Serialize)]
pub struct Here {
    /// Only to join.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    /// Where devices in its office reach it.
    pub address: Url,
    pub certificate: String,
    pub version: String,
    pub held: u64,
    pub size: u64,
    pub sent: u64,
    pub fetched: u64,
}

impl Here {
    /// The network that devices near it come from.
    fn check(&self, app: &App, client: &str) -> Result<String> {
        let wrong = |why: &str| Err(Error::Invalid(why.into()));
        if self.address.path() != "/" || self.address.query().is_some() || self.address.host_str().is_none() {
            return wrong("Its address must be a whole host, without a path.");
        }
        let is_https = self.address.scheme() == "https";
        if !is_https && !(self.address.scheme() == "http" && is_local(&self.address)) {
            return wrong("Its address must begin with https.");
        }
        if is_https && unhex::<32>(&self.certificate).is_none() {
            return wrong("Its certificate must be a SHA-256.");
        }
        let from: IpAddr = client.parse().map_err(|_| Error::Invalid("Its address isn’t known.".into()))?;
        if from.is_loopback() && !is_local(&app.config.public_url) {
            return wrong("This server is behind a proxy and can’t tell offices apart. Caches need one that clients reach directly.");
        }
        Ok(office(from))
    }
}

fn key(parts: &Parts) -> Result<[u8; 32]> {
    let bearer = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
    let key = bearer.and_then(|v| v.strip_prefix("Bearer ")).filter(|key| key.len() >= 32).ok_or(Error::SignedOut)?;
    Ok(sha256(key.as_bytes()))
}

/// The key that it shows, known or not.
struct Key([u8; 32]);

impl FromRequestParts<App> for Key {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, _: &App) -> Result<Self> {
        key(parts).map(Self)
    }
}

/// A cache that joined. It proves that with its key.
pub struct Cache {
    pub id: String,
    by: By,
}

impl FromRequestParts<App> for Cache {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let key = key(parts)?;
        let query = "SELECT id, name FROM caches WHERE key = ?1";
        let found = app.db.run(move |tx| Ok(tx.query_row(query, [key], |r| Ok((r.get(0)?, r.get(1)?))).optional()?)).await?;
        let (id, name): (String, String) = found.ok_or(Error::SignedOut)?;
        let from = Origin { via: Some("key".into()), ..Origin::at(&audit::address(&parts.extensions)) };
        Ok(Self { by: By { who: Who::Program { id: id.clone(), name }, from }, id })
    }
}

async fn join(State(app): State<App>, Key(key): Key, client: Client, Json(q): Json<Here>) -> Result<Json<Value>> {
    let code = q.code.clone().unwrap_or_default();
    let known = app.codes.find(&code).ok_or(Error::NotFound)?;
    let networks = BTreeMap::from([(q.check(&app, &client.0)?, now())]);
    // Only one gets it, whoever else has seen the link.
    app.codes.0.lock().unwrap().remove(&sha256(code.as_bytes())).ok_or(Error::NotFound)?;
    let name = known.name.clone();
    app.db
        .run(move |tx| {
            let by = match known.by.person() {
                // They may not be an administrator any more.
                Some(id) => {
                    let query = "SELECT name FROM users WHERE id = ?1 AND is_admin";
                    let name = tx.query_row(query, [id], |r| r.get(0)).optional()?.ok_or(Error::NotFound)?;
                    if auth::vouched(tx, id)? { name } else { return Err(Error::NotFound) }
                }
                None => String::new(),
            };
            // The same machine once more, perhaps with another name.
            tx.execute("DELETE FROM caches WHERE key = ?1", [key])?;
            let id = new_id();
            tx.execute(
                "INSERT INTO caches (id, key, name, address, certificate, networks, created_at, created_by, version, size)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![id, key, known.name, q.address.as_str(), q.certificate, json!(networks).to_string(), now(), by, q.version, q.size as i64],
            )?;
            Entry::new(Event::AddCache, &known.by)
                .with("cache", &id)
                .with("address", q.address.as_str())
                .with("offices", networks.keys().collect::<Vec<_>>())
                .saying(known.name)
                .save(tx)
        })
        .await?;
    Ok(Json(json!({ "name": name })))
}

async fn here(State(app): State<App>, cache: Cache, client: Client, Json(q): Json<Here>) -> Result<Json<Value>> {
    let found = q.check(&app, &client.0)?;
    app.db
        .run(move |tx| {
            let query = "SELECT name, address, certificate, networks FROM caches WHERE id = ?1";
            let was = tx.query_row(query, [&cache.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)));
            let (name, address, certificate, stored): (String, String, String, String) = was?;
            let mut networks = networks(&stored);
            let is_elsewhere = networks.insert(found, now()).is_none();
            if is_elsewhere || address != q.address.as_str() || certificate != q.certificate {
                Entry::new(Event::ChangeCache, &cache.by)
                    .with("cache", &cache.id)
                    .with("address", q.address.as_str())
                    .with("offices", networks.keys().collect::<Vec<_>>())
                    .saying(&name)
                    .save(tx)?;
            }
            tx.execute(
                "UPDATE caches SET address = ?2, certificate = ?3, networks = ?4, seen_at = ?5, version = ?6, held = ?7,
                 size = ?8, sent = ?9, fetched = ?10 WHERE id = ?1",
                params![
                    cache.id, q.address.as_str(), q.certificate, json!(networks).to_string(), now(), q.version, q.held as i64,
                    q.size as i64, q.sent as i64, q.fetched as i64
                ],
            )?;
            Ok(Json(json!({ "name": name })))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_in_the_same_office() {
        for (cache, inside, outside) in [
            ("203.0.113.7", "203.0.113.7", "203.0.113.8"),
            ("10.20.0.5", "10.20.9.1", "10.21.0.5"),
            ("2600:db8:5:12::1", "2600:db8:5:1f::9", "2600:db8:5:112::1"),
        ] {
            let office = office(cache.parse().unwrap());
            assert!(contains(&office, inside.parse().unwrap()) && !contains(&office, outside.parse().unwrap()), "{office}");
        }
        assert!(!contains("::/56", "0.0.0.1".parse().unwrap()) && !contains("x/8", "::1".parse().unwrap()) && !contains("::1", "::1".parse().unwrap()));
    }
}
