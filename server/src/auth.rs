//! Pocket ID handles all sign-ins over OpenID Connect.
//!
//! The browser or Mac app returns from Pocket ID with an authorisation code.
//! Filgruvan issues its own session and stores the provider's refresh token
//! with it. Each hourly refresh applies group changes or ends the session
//! if Pocket ID no longer authorises the user. There is no password fallback.

mod administration;
pub mod agents;

pub use administration::{SPOKEN_FOR, confirm, forget_old, vouched};

use crate::{
    api::scim,
    app::{App, Inner},
    audit::{self, By, Entry, Event, Origin, Trail},
    config::{Config, SignIn},
    crypto::{fetch, new_id, new_secret, random, sha256, verify_es256, verify_es384, verify_rs256},
    db::now,
    error::{Error, Result},
    model::{self, User},
};
use axum::{
    Form, Json, Router,
    extract::{FromRequestParts, OptionalFromRequestParts, Query, State},
    http::{HeaderMap, Method, StatusCode, header, request::Parts},
    response::{IntoResponse, Redirect, Response},
    routing::{any, get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64, prelude::BASE64_STANDARD};
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use url::{Url, form_urlencoded};

const MINUTE: i64 = 60_000;
/// With the identity provider.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(15);
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// How often the provider is asked whether a session may go on…
const RECHECK: i64 = HOUR;
/// …and how long one lasts when the provider can't be reached.
const GRACE: i64 = DAY;
const WEB_SESSION: i64 = 12 * HOUR;
/// A Mac that hasn't connected for this long must sign in again.
const DEVICE_SESSION: i64 = 90 * DAY;
/// Where the Mac app is waiting for its code.
const APP_CALLBACK: &str = "filgruvan://signed-in";

pub fn routes() -> Router<App> {
    Router::new()
        .route("/auth/login", get(login))
        .route("/auth/device", get(device))
        .route("/auth/callback", get(callback))
        .route("/auth/device/token", post(device_token))
        .route("/auth/admin", get(administration::open))
        .route("/auth/logout", post(logout))
        .route("/auth/backchannel-logout", post(backchannel_logout))
        .route("/.well-known/oauth-protected-resource", get(agents::resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(agents::resource))
        .route("/.well-known/oauth-authorization-server", get(agents::server))
        .route("/.well-known/{*unknown}", any(async || Error::NotFound))
        .route("/oauth/authorize", get(agents::authorize))
        .route("/oauth/consent", get(agents::asked).post(agents::allow).delete(agents::decline))
        .route("/oauth/consent/folders/{id}", get(agents::folders))
        .route("/oauth/token", post(agents::token))
        .route("/connect", get(agents::page))
}

// MARK: - The provider

pub struct Provider {
    settings: SignIn,
    secret: String,
    redirect: String,
    known: Mutex<Option<(i64, Arc<Known>)>>,
    flows: Mutex<HashMap<String, (i64, Flow)>>,
    codes: Mutex<HashMap<[u8; 32], (i64, Pending)>>,
    agents: agents::Waiting,
}

struct Known {
    metadata: Metadata,
    keys: Vec<Jwk>,
}

#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    userinfo_endpoint: String,
    jwks_uri: String,
    end_session_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Jwk {
    kty: String,
    kid: Option<String>,
    #[serde(rename = "use")]
    usage: Option<String>,
    n: Option<String>,
    e: Option<String>,
    crv: Option<String>,
    x: Option<String>,
    y: Option<String>,
}

/// A trip to the provider in progress.
struct Flow {
    nonce: String,
    verifier: String,
    purpose: Purpose,
}

#[derive(Clone)]
enum Purpose {
    Web { return_to: String },
    /// With `show`, someone types the code in, as that computer has no browser.
    Device { name: String, challenge: String, state: String, show: bool },
    /// Someone signed in, who opens administration in their browser.
    Administer(administration::Opening),
    /// An agent that is to read for them.
    Agent(agents::Asked),
}

/// A Mac's sign-in, done but not yet collected by the app.
struct Pending {
    challenge: String,
    name: String,
    grant: Grant,
    user: User,
}

#[derive(Clone)]
struct Grant {
    refresh_token: Option<String>,
    provider_session: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    name: Option<String>,
    preferred_username: Option<String>,
    email: Option<String>,
    #[serde(default)]
    groups: Vec<String>,
}

#[derive(Deserialize)]
struct Token {
    iss: String,
    aud: OneOrMany,
    azp: Option<String>,
    exp: i64,
    iat: i64,
    nonce: Option<String>,
    sid: Option<String>,
    sub: Option<String>,
    events: Option<serde_json::Map<String, serde_json::Value>>,
    /// When the person last proved who they are, in seconds.
    auth_time: Option<i64>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    id_token: Option<String>,
    refresh_token: Option<String>,
}

enum Refusal {
    /// The provider said no.
    Refused(String),
    /// The provider could not be asked.
    Away(String),
}

impl From<Refusal> for Error {
    fn from(r: Refusal) -> Self {
        match r {
            Refusal::Refused(why) => {
                tracing::warn!("sign-in refused: {why}");
                Error::SignedOut
            }
            Refusal::Away(why) => Error::Unavailable(format!("the identity provider: {why}")),
        }
    }
}

type Answer<T> = std::result::Result<T, Refusal>;

impl Provider {
    pub fn new(config: &Config) -> std::result::Result<Self, String> {
        use std::os::unix::fs::PermissionsExt;
        let path = &config.sign_in.client_secret_file;
        let at = |e: &dyn std::fmt::Display| format!("the client secret {}: {e}", path.display());
        let mode = std::fs::metadata(path).map_err(|e| at(&e))?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(at(&"other users can read it. Run “chmod 600” on it"));
        }
        Ok(Self {
            settings: config.sign_in.clone(),
            secret: std::fs::read_to_string(path).map_err(|e| at(&e))?.trim().to_owned(),
            redirect: config.url("/auth/callback"),
            known: Mutex::default(),
            flows: Mutex::default(),
            codes: Mutex::default(),
            agents: Default::default(),
        })
    }

    /// The provider's metadata and keys, fetched again when they are old.
    async fn known(&self, at_most: i64) -> Answer<Arc<Known>> {
        if let Some((at, known)) = &*self.known.lock().unwrap()
            && now() - at < at_most
        {
            return Ok(known.clone());
        }
        let issuer = self.settings.issuer.trim_end_matches('/');
        let metadata: Metadata = get_json(&format!("{issuer}/.well-known/openid-configuration"), None).await?;
        if metadata.issuer != self.settings.issuer {
            return Err(Refusal::Away(format!(
                "it calls itself {}, but sign_in.issuer is {}",
                metadata.issuer, self.settings.issuer
            )));
        }
        #[derive(Deserialize)]
        struct Set {
            // One key of a kind this server doesn't know mustn't spoil the rest.
            keys: Vec<serde_json::Value>,
        }
        let set: Set = get_json(&metadata.jwks_uri, None).await?;
        let keys = set.keys.into_iter().filter_map(|k| serde_json::from_value(k).ok()).collect();
        let known = Arc::new(Known { metadata, keys });
        *self.known.lock().unwrap() = Some((now(), known.clone()));
        Ok(known)
    }

    /// Whether the provider answers, for the status page and `filgruvan check`.
    pub async fn check(&self) -> std::result::Result<(), String> {
        self.known(5 * MINUTE).await.map(drop).map_err(|r| match r {
            Refusal::Refused(why) | Refusal::Away(why) => why,
        })
    }

    async fn begin(&self, purpose: Purpose) -> Result<(String, String)> {
        let known = self.known(HOUR).await?;
        let (state, nonce, verifier) = (new_secret(), new_secret(), new_secret());
        let mut scope = "openid profile email groups".to_owned();
        if matches!(purpose, Purpose::Device { .. } | Purpose::Agent(_)) {
            // A Mac stays signed in after the browser signs out of Pocket ID.
            scope += " offline_access";
        }
        let mut url = Url::parse(&known.metadata.authorization_endpoint)
            .map_err(|e| Error::Unavailable(format!("the provider's address: {e}")))?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.settings.client_id)
            .append_pair("redirect_uri", &self.redirect)
            .append_pair("scope", &scope)
            .append_pair("state", &state)
            .append_pair("nonce", &nonce)
            .append_pair("code_challenge", &B64.encode(sha256(verifier.as_bytes())))
            .append_pair("code_challenge_method", "S256");
        if matches!(purpose, Purpose::Administer(_)) {
            // Being signed in there isn't enough. The answer has to say when.
            url.query_pairs_mut().append_pair("prompt", "login").append_pair("max_age", "0");
        }
        remember(&self.flows, state.clone(), Flow { nonce, verifier, purpose });
        Ok((state, url.into()))
    }

    async fn token(&self, fields: &[(&str, &str)]) -> Answer<Tokens> {
        let known = self.known(HOUR).await?;
        let encode = |s: &str| form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        let basic = BASE64_STANDARD.encode(format!("{}:{}", encode(&self.settings.client_id), encode(&self.secret)));
        let body = form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let headers = [
            ("authorization", format!("Basic {basic}")),
            ("content-type", "application/x-www-form-urlencoded".into()),
            ("accept", "application/json".into()),
        ];
        let answer = fetch("POST", &known.metadata.token_endpoint, &headers, body.into_bytes(), PATIENCE).await;
        match answer.map_err(Refusal::Away)? {
            r if r.status == 200 => {
                serde_json::from_slice(&r.body).map_err(|e| Refusal::Away(format!("its tokens: {e}")))
            }
            // Only this means the person is refused. A wrong client secret is
            // the server's own trouble, and must not sign everyone out.
            r if r.status == 400 && String::from_utf8_lossy(&r.body).contains("invalid_grant") => {
                Err(Refusal::Refused("invalid_grant".into()))
            }
            r => Err(Refusal::Away(format!("status {}: {}", r.status, String::from_utf8_lossy(&r.body)))),
        }
    }

    /// Checks a token's signature, its issuer, its audience and its dates.
    async fn verify(&self, jwt: &str) -> Answer<(Token, Vec<u8>)> {
        #[derive(Deserialize)]
        struct Header {
            alg: String,
            kid: Option<String>,
        }
        let refused = |why: &str| Refusal::Refused(format!("a token {why}"));
        let part = |s: &str| B64.decode(s).map_err(|_| refused("that isn’t one"));
        let (signed, signature) = jwt.rsplit_once('.').ok_or_else(|| refused("that isn’t one"))?;
        let (header, claims) = signed.split_once('.').ok_or_else(|| refused("that isn’t one"))?;
        let (claims, signature) = (part(claims)?, part(signature)?);
        let header: Header = serde_json::from_slice(&part(header)?).map_err(|_| refused("that isn’t one"))?;
        let find = |known: &Known| {
            known.keys.iter().any(|key| {
                (header.kid.is_none() || key.kid == header.kid)
                    && key.usage.as_deref().is_none_or(|usage| usage == "sig")
                    && key.verifies(&header.alg, signed.as_bytes(), &signature)
            })
        };
        // The provider may have changed its keys since they were fetched.
        if !find(&*self.known(HOUR).await?) && !find(&*self.known(MINUTE).await?) {
            return Err(refused("with a bad signature"));
        }
        let token: Token = serde_json::from_slice(&claims).map_err(|_| refused("without the needed claims"))?;
        let ours = &self.settings.client_id;
        let audience = match &token.aud {
            OneOrMany::One(aud) => aud == ours,
            OneOrMany::Many(all) => all.contains(ours) && (all.len() == 1 || token.azp.as_ref() == Some(ours)),
        };
        let (seconds, leeway) = (now() / 1000, 60);
        if token.iss != self.settings.issuer || !audience {
            return Err(refused("for someone else"));
        }
        if token.exp + leeway < seconds || token.iat - leeway > seconds {
            return Err(refused("from another time"));
        }
        Ok((token, claims))
    }

    fn admits(&self, claims: &Claims) -> bool {
        self.settings.admits(&claims.groups)
    }

    fn is_admin(&self, claims: &Claims) -> bool {
        self.settings.is_admin(&claims.groups)
    }
}

impl Jwk {
    fn verifies(&self, alg: &str, message: &[u8], signature: &[u8]) -> bool {
        let field = |f: &Option<String>| f.as_ref().and_then(|v| B64.decode(v).ok());
        match (alg, self.kty.as_str(), self.crv.as_deref()) {
            ("RS256", "RSA", _) => match (field(&self.n), field(&self.e)) {
                (Some(n), Some(e)) => verify_rs256(&n, &e, message, signature),
                _ => false,
            },
            ("ES256", "EC", Some("P-256")) => match (field(&self.x), field(&self.y), signature.try_into()) {
                (Some(x), Some(y), Ok(signature)) => <[u8; 64]>::try_from([x, y].concat())
                    .is_ok_and(|point| verify_es256(&point, message, signature)),
                _ => false,
            },
            ("ES384", "EC", Some("P-384")) => match (field(&self.x), field(&self.y), signature.try_into()) {
                (Some(x), Some(y), Ok(signature)) => <[u8; 96]>::try_from([x, y].concat())
                    .is_ok_and(|point| verify_es384(&point, message, signature)),
                _ => false,
            },
            _ => false,
        }
    }
}

async fn get_json<T: DeserializeOwned>(url: &str, bearer: Option<&str>) -> Answer<T> {
    let mut headers = vec![("accept", "application/json".to_owned())];
    headers.extend(bearer.map(|token| ("authorization", format!("Bearer {token}"))));
    let answer = fetch("GET", url, &headers, vec![], PATIENCE).await.map_err(Refusal::Away)?;
    if answer.status != 200 {
        return Err(Refusal::Away(format!("status {} from {url}", answer.status)));
    }
    serde_json::from_slice(&answer.body).map_err(|e| Refusal::Away(format!("{url}: {e}")))
}

/// Keeps something for ten minutes, and not very many of them: anyone can
/// start signing in.
pub fn remember<K: std::hash::Hash + Eq + Clone, V>(map: &Mutex<HashMap<K, (i64, V)>>, key: K, value: V) {
    let mut map = map.lock().unwrap();
    map.retain(|_, (at, _)| now() - *at < 10 * MINUTE);
    if map.len() >= 10_000
        && let Some(oldest) = map.iter().min_by_key(|(_, (at, _))| *at).map(|(key, _)| key.clone())
    {
        map.remove(&oldest);
    }
    map.insert(key, (now(), value));
}

fn recall<K: std::hash::Hash + Eq, V>(map: &Mutex<HashMap<K, (i64, V)>>, key: &K) -> Option<V> {
    map.lock().unwrap().remove(key).filter(|(at, _)| now() - at < 10 * MINUTE).map(|(_, value)| value)
}

// MARK: - Signing in and out

fn cookie(app: &Inner, name: &str, value: &str, seconds: i64) -> String {
    let (name, secure) = cookie_name(app, name);
    format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={seconds}{secure}")
}

/// `__Host-` has the browser insist that the cookie is this host's and https.
fn cookie_name(app: &Inner, name: &str) -> (String, &'static str) {
    if app.config.is_https() { (format!("__Host-{name}"), "; Secure") } else { (name.to_owned(), "") }
}

fn read_cookie<'a>(app: &Inner, headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let (name, _) = cookie_name(app, name);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split("; "))
        .find_map(|pair| pair.strip_prefix(name.as_str())?.strip_prefix('='))
}

#[derive(Deserialize)]
struct LoginQuery {
    #[serde(default)]
    return_to: String,
}

async fn login(State(app): State<App>, Query(q): Query<LoginQuery>) -> Result<Response> {
    let return_to = if is_local(&q.return_to) { q.return_to } else { "/".into() };
    match go(&app, Purpose::Web { return_to }).await {
        // The website comes here by itself, so someone is looking at this.
        Err(e @ Error::Unavailable(_)) => {
            _ = e.into_response(); // Logs it.
            Ok(Redirect::to("/?sign-in=unavailable").into_response())
        }
        answer => answer,
    }
}

/// Whether it is a page of this server's own.
fn is_local(page: &str) -> bool {
    page.starts_with('/') && !page.starts_with("//") && !page.contains(['\\', '\n', '\r'])
}

#[derive(Deserialize)]
struct DeviceQuery {
    name: String,
    challenge: String,
    state: String,
    #[serde(default)]
    show: Option<u8>,
}

async fn device(State(app): State<App>, Query(q): Query<DeviceQuery>) -> Result<Response> {
    if q.challenge.len() != 43 || q.state.len() > 128 {
        return Err(Error::Invalid("The app sent an incomplete request.".into()));
    }
    let name = q.name.chars().filter(|c| !c.is_control()).take(80).collect();
    go(&app, Purpose::Device { name, challenge: q.challenge, state: q.state, show: q.show == Some(1) }).await
}

async fn go(app: &App, purpose: Purpose) -> Result<Response> {
    let (state, url) = app.provider.begin(purpose).await?;
    Ok(([(header::SET_COOKIE, cookie(app, "filgruvan-flow", &state, 600))], Redirect::to(&url)).into_response())
}

#[derive(Deserialize)]
struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Back from the provider.
async fn callback(State(app): State<App>, client: Client, headers: HeaderMap, Query(q): Query<CallbackQuery>) -> Response {
    let (mut stage, mut back) = ("not_begun_here", None);
    match finish(&app, &client, &headers, q, &mut stage, &mut back).await {
        Ok(response) => response,
        // This is a page someone is looking at, not an answer to a script.
        Err(e) => {
            let reason = match &e {
                Error::Forbidden(_) => "no-access",
                Error::Unavailable(_) => "unavailable",
                _ if stage == "someone_else" => "someone-else",
                _ if stage == "no_fresh_passkey" => "no-passkey",
                _ => "failed",
            };
            // Whoever is in no group has an entry with their name already.
            if !matches!(e, Error::Forbidden(_)) {
                let why = match e {
                    Error::Unavailable(_) => "provider_unavailable",
                    Error::Internal(_) => "server_error",
                    _ => stage,
                };
                sign_in_failed(&app, &client.0, why, None).await;
            }
            _ = e.into_response(); // Logs it.
            match back {
                Some(page) => administration::not_opened(&page, reason),
                None => Redirect::to(&format!("/?sign-in={reason}")).into_response(),
            }
        }
    }
}

/// Anyone can cause these, so many of a kind are one.
async fn sign_in_failed(app: &App, address: &str, why: &'static str, user: Option<&User>) {
    let mut entry = Entry::new(Event::SignInFailed, &By::unknown(Origin::at(address))).failed(why).saying(why.replace('_', " "));
    if let Some(user) = user {
        entry = entry.about("user", &user.id, &user.name);
    }
    audit::repeated(app, format!("{address} sign-in {why}"), entry, None).await;
}

/// `stage` tells how far it got, in words for the audit log, and `back` which
/// page someone came from who is signed in already.
async fn finish(
    app: &App, client: &Client, headers: &HeaderMap, q: CallbackQuery, stage: &mut &'static str, back: &mut Option<String>,
) -> Result<Response> {
    let state = q.state.ok_or(Error::SignedOut)?;
    // The same browser that set out: nobody can hand someone else's sign-in
    // to a victim as a link.
    if read_cookie(app, headers, "filgruvan-flow") != Some(&state) {
        return Err(Error::SignedOut);
    }
    let flow = recall(&app.provider.flows, &state).ok_or(Error::SignedOut)?;
    match &flow.purpose {
        Purpose::Administer(opening) => *back = Some(opening.return_to.clone()),
        Purpose::Agent(_) => *back = Some("/connect".into()),
        _ => {}
    }
    *stage = "refused_by_provider";
    if let Some(error) = q.error {
        return Err(Refusal::Refused(format!("the provider says {error}")).into());
    }
    let code = q.code.ok_or(Error::SignedOut)?;
    let tokens = app
        .provider
        .token(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &app.provider.redirect),
            ("code_verifier", &flow.verifier),
        ])
        .await?;
    *stage = "bad_token";
    let id_token = tokens.id_token.ok_or(Error::SignedOut)?;
    let (token, claims) = app.provider.verify(&id_token).await?;
    if token.nonce.as_ref() != Some(&flow.nonce) {
        return Err(Refusal::Refused("a token from another sign-in".into()).into());
    }
    let claims: Claims = serde_json::from_slice(&claims).map_err(|_| Error::SignedOut)?;
    let address = client.0.clone();
    if !app.provider.admits(&claims) {
        let subject = claims.sub.clone();
        let who = claims.email.or(claims.preferred_username).unwrap_or(claims.sub);
        let refused = Entry::new(Event::SignInRefused, &By::unknown(Origin::at(&address)));
        let refused = refused.refused("not_in_group").with("who", &who).saying(who);
        let refuse = move |tx: &rusqlite::Transaction| {
            refused.save(tx)?;
            administration::refuse(tx, "not_in_group", "subject = ?1", [&subject])?;
            let known = tx.query_row("SELECT id FROM users WHERE subject = ?1", [subject], |r| r.get::<_, String>(0));
            // Nor does what they made public go on without them.
            known.optional()?.map_or(Ok(()), |id| model::links::end_of(tx, &By::server(), &id, "not_in_group"))
        };
        app.db.run(refuse).await?;
        return Err(Error::Forbidden("You’re not in a group that may use Filgruvan."));
    }
    if let Purpose::Administer(opening) = &flow.purpose {
        administration::check(app, headers, opening, &claims, token.auth_time, stage).await?;
    }
    let is_admin = app.provider.is_admin(&claims);
    let from = Origin::at(&address);
    let origin = from.clone();
    let user = app.db.run(move |tx| save_user(tx, claims, is_admin, Some(&origin))).await?;
    let grant = Grant { refresh_token: tokens.refresh_token, provider_session: token.sid };
    let clear = cookie(app, "filgruvan-flow", "", 0);
    match flow.purpose {
        Purpose::Web { return_to } => {
            let secret = create_session(app, &user, "web", &client.browser(headers), grant, from).await?;
            let session = cookie(app, "filgruvan-session", &secret, WEB_SESSION / 1000);
            let cookies = axum::response::AppendHeaders([(header::SET_COOKIE, clear), (header::SET_COOKIE, session)]);
            Ok((cookies, Redirect::to(&return_to)).into_response())
        }
        Purpose::Administer(opening) => {
            let return_to = opening.return_to.clone();
            administration::opened(app, opening, user, from, client.browser(headers)).await?;
            Ok(([(header::SET_COOKIE, clear)], Redirect::to(&return_to)).into_response())
        }
        Purpose::Agent(asked) => Ok(agents::ask(app, asked, user, grant, address, clear)),
        Purpose::Device { name, challenge, show: true, .. } => {
            let code = short_code();
            let page = code_page(&name, &code);
            remember(&app.provider.codes, sha256(code.as_bytes()), Pending { challenge, name, grant, user });
            let kind = (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned());
            Ok(([(header::SET_COOKIE, clear), kind], page).into_response())
        }
        Purpose::Device { name, challenge, state, .. } => {
            let code = new_secret();
            remember(&app.provider.codes, sha256(code.as_bytes()), Pending { challenge, name, grant, user });
            let mut url = Url::parse(APP_CALLBACK).unwrap();
            url.query_pairs_mut().append_pair("code", &code).append_pair("state", &state);
            Ok(([(header::SET_COOKIE, clear)], Redirect::to(url.as_str())).into_response())
        }
    }
}

/// A code to read from one screen and type in at another: 60 bits, without
/// letters that look like others. Guessing one is worth nothing, as only the
/// computer that asked can use it.
fn short_code() -> String {
    const LETTERS: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
    random::<12>().iter().map(|byte| char::from(LETTERS[usize::from(byte % 32)])).collect()
}

fn code_page(name: &str, code: &str) -> String {
    let name = name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let code = format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]);
    // The name last: it could hold what looks like a place for the code.
    include_str!("../web/code.html").replace("{code}", &code).replace("{name}", &name)
}

/// Records what the provider says about someone. A first sign-in also makes
/// their own space. `from` is where they are signing in, if they are.
fn save_user(db: &Connection, claims: Claims, is_admin: bool, from: Option<&Origin>) -> Result<User> {
    let name = [claims.name, claims.preferred_username, claims.email.clone()]
        .into_iter()
        .flatten()
        .find(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Someone".into());
    let email = claims.email.unwrap_or_default();
    let groups = serde_json::to_string(&claims.groups).unwrap();
    let about = |name: &str, email: &str, mut groups: Vec<String>, is_admin: bool| {
        groups.sort(); // They come in any order.
        [("name", json!(name)), ("email", json!(email)), ("groups", json!(groups)), ("is_admin", json!(is_admin))]
    };
    let query = "SELECT name, email, groups, is_admin FROM users WHERE subject = ?1";
    let was = db.query_row(query, [&claims.sub], |r| {
        let groups = serde_json::from_str(&r.get::<_, String>(2)?).unwrap_or_default();
        Ok(about(&r.get::<_, String>(0)?, &r.get::<_, String>(1)?, groups, r.get(3)?))
    });
    let (was, is) = (was.optional()?, about(&name, &email, claims.groups.clone(), is_admin));
    let id: String = db.query_row(
        "INSERT INTO users VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (subject) DO UPDATE SET name = ?3, email = ?4, groups = ?5, is_admin = ?6, seen_at = ?7
         RETURNING id",
        (new_id(), &claims.sub, &name, &email, groups, is_admin, now()),
        |r| r.get(0),
    )?;
    // Pocket ID vouches for them, whatever it said over SCIM before.
    db.execute("UPDATE scim_people SET away = 0 WHERE subject = ?1 AND away", [&claims.sub])?;
    db.execute("DELETE FROM refused WHERE user = ?1", [&id])?;
    scim::link_up(db)?;
    let has_space: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM spaces WHERE owner = ?1)", [&id], |r| r.get(0))?;
    if !has_space {
        model::create_space(db, "My Files", Some(&id), None)?;
    }
    let by = from.map_or_else(By::server, |from| By::user(&id, &name, from.clone()));
    let entry = |event| Entry::new(event, &by).about("user", &id, &name).saying(&name);
    match was {
        None => is.into_iter().fold(entry(Event::AddUser), |entry, (key, now)| entry.with(key, now)).save(db)?,
        Some(was) if was != is => {
            let changed = was.into_iter().zip(is).filter(|(was, is)| was != is);
            changed.fold(entry(Event::ChangeUser), |entry, ((key, was), (_, now))| entry.with(key, json!({ "was": was, "now": now }))).save(db)?;
        }
        Some(_) => {}
    }
    Ok(User { id, name, email, groups: claims.groups, is_admin })
}

async fn create_session(
    app: &App, user: &User, kind: &'static str, name: &str, grant: Grant, from: Origin,
) -> Result<String> {
    let secret = new_secret();
    let (id, name, token) = (new_id(), name.to_owned(), sha256(secret.as_bytes()));
    let from = Origin { via: Some(kind.into()), client: Some(name.clone()), session: Some(id.clone()), ..from };
    let entry = Entry::new(Event::SignIn, &By::user(&user.id, &user.name, from)).saying(&name);
    let user = user.id.clone();
    let sealed = grant.refresh_token.map(|t| app.token_key.seal(id.as_bytes(), t.as_bytes()));
    let lasts = if kind == "web" { WEB_SESSION } else { DEVICE_SESSION };
    app.db
        .run(move |tx| {
            tx.execute(
                "INSERT INTO sessions VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8, ?9, ?6)",
                (&id, token, &user, kind, &name, now(), now() + lasts, grant.provider_session, sealed),
            )?;
            entry.save(tx)
        })
        .await?;
    Ok(secret)
}

/// Ends the sessions and agents that `which` names, with a line in the audit
/// log for each.
pub fn end_sessions(
    db: &Connection, by: &By, event: Event, why: Option<&str>, which: &str, values: impl rusqlite::Params + Clone,
) -> Result<Vec<String>> {
    let mut ended: Vec<(String, String, String, String, String)> = vec![];
    for table in ["sessions", "agents"] {
        let query = format!(
            "DELETE FROM {table} WHERE {which}
             RETURNING id, kind, name, user, (SELECT name FROM users WHERE id = user)"
        );
        let mut query = db.prepare_cached(&query)?;
        let rows = query.query_map(values.clone(), |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get::<_, Option<String>>(4)?.unwrap_or_default()))
        })?;
        ended.extend(rows.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    let mut names = vec![];
    for (id, kind, name, user, user_name) in ended {
        let entry = Entry::new(event, by).about("user", &user, &user_name).saying(&name);
        let entry = entry.with("session", &id).with("via", kind).with("client", &name);
        if let Some(why) = why { entry.because(why).save(db)? } else { entry.save(db)? }
        names.push(name);
    }
    Ok(names)
}

#[derive(Deserialize)]
struct DeviceToken {
    code: String,
    verifier: String,
}

/// The app collects its session, proving that it is the one that asked: the
/// code alone, caught by another app claiming our URL scheme, is worthless.
async fn device_token(State(app): State<App>, client: Client, Json(q): Json<DeviceToken>) -> Result<Response> {
    let Some(pending) = recall(&app.provider.codes, &sha256(q.code.as_bytes())) else {
        sign_in_failed(&app, &client.0, "unknown_code", None).await;
        return Err(Error::SignedOut);
    };
    if B64.encode(sha256(q.verifier.as_bytes())) != pending.challenge {
        sign_in_failed(&app, &client.0, "code_of_another_device", Some(&pending.user)).await;
        return Err(Error::SignedOut);
    }
    let from = Origin::at(&client.0);
    let token = create_session(&app, &pending.user, "device", &pending.name, pending.grant, from).await?;
    Ok(Json(serde_json::json!({ "token": token, "user": pending.user })).into_response())
}

async fn logout(State(app): State<App>, session: Session) -> Result<Response> {
    let provider = app.provider.known(DAY).await.ok().and_then(|k| k.metadata.end_session_endpoint.clone());
    app.db
        .run(move |tx| {
            end_sessions(tx, &session.by(), Event::SignOut, None, "id = ?1", [&session.id]).map(drop)
        })
        .await?;
    let clear = [(header::SET_COOKIE, cookie(&app, "filgruvan-session", "", 0))];
    Ok((clear, Json(serde_json::json!({ "provider": provider }))).into_response())
}

#[derive(Deserialize)]
struct LogoutForm {
    logout_token: String,
}

/// Pocket ID calls this when someone signs out of it, or is disabled. Their
/// browsers are signed out at once. Their Macs are checked at once: signing
/// out of a browser shouldn't take a Mac's files away, but being disabled must.
/// Only then does it name no session. What they made rests from there on, until
/// one of the Macs hears that they are still welcome, or they sign in.
async fn backchannel_logout(State(app): State<App>, client: Client, Form(form): Form<LogoutForm>) -> StatusCode {
    const EVENT: &str = "http://schemas.openid.net/event/backchannel-logout";
    let meant = |token: &Token| {
        token.events.as_ref().is_some_and(|e| e.contains_key(EVENT)) && token.nonce.is_none()
            && (token.sub.is_some() || token.sid.is_some())
    };
    let token = match app.provider.verify(&form.logout_token).await {
        Ok((token, _)) if meant(&token) => token,
        _ => {
            let asked = "POST /auth/backchannel-logout";
            let entry = Entry::new(Event::AccessRefused, &By::unknown(Origin::at(&client.0)));
            let entry = entry.refused("bad_logout_token").with("asked", asked).saying(asked);
            audit::repeated(&app, format!("{} {asked}", client.0), entry, None).await;
            return StatusCode::BAD_REQUEST;
        }
    };
    let by = By { from: Origin::at(&client.0), ..By::server() };
    let done = app
        .db
        .run(move |tx| {
            let affected = "((?1 IS NOT NULL AND provider_session = ?1)
                OR (?1 IS NULL AND user = (SELECT id FROM users WHERE subject = ?2)))";
            let which = format!("kind = 'web' AND {affected}");
            end_sessions(tx, &by, Event::SessionEnded, Some("signed_out_of_provider"), &which, (&token.sid, &token.sub))?;
            if token.sid.is_none() {
                administration::refuse(tx, "signed_out_of_provider", "subject = ?1", [&token.sub])?;
            }
            let mut devices = tx.prepare(
                "SELECT s.id FROM (SELECT id, user, provider_session FROM sessions WHERE kind = 'device'
                     UNION ALL SELECT id, user, provider_session FROM agents) s JOIN users u ON u.id = s.user
                 WHERE s.provider_session = ?1 OR u.subject = ?2",
            )?;
            let ids = devices.query_map((&token.sid, &token.sub), |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<Vec<String>>>()?)
        })
        .await;
    match done {
        Ok(devices) => {
            tokio::spawn(async move {
                for id in devices {
                    recheck(&app, &id).await;
                }
            });
            StatusCode::OK
        }
        Err(e) => e.into_response().status(),
    }
}

// MARK: - Asking the provider again

pub async fn recheck_due(app: &App) {
    let due = app.db.run(|tx| {
        let mut due = tx.prepare(
            "SELECT id FROM sessions WHERE refresh_token IS NOT NULL AND checked_at < ?1
             UNION ALL SELECT id FROM agents WHERE refresh_token IS NOT NULL AND checked_at < ?1",
        )?;
        let ids = due.query_map([now() - RECHECK], |r| r.get(0))?;
        Ok(ids.collect::<rusqlite::Result<Vec<String>>>()?)
    });
    match due.await {
        Ok(ids) => {
            for id in ids {
                recheck(app, &id).await;
            }
        }
        Err(e) => tracing::warn!("rechecking sessions: {e:?}"),
    }
}

/// Checks the devices of these people now, by their subjects. For when Pocket
/// ID says that something changed.
pub fn recheck_people(app: &App, subjects: Vec<String>) {
    if subjects.is_empty() {
        return;
    }
    let app = app.clone();
    tokio::spawn(async move {
        let devices = app.db.run(move |tx| {
            let mut query = tx.prepare(
                "SELECT s.id FROM (SELECT id, user, refresh_token FROM sessions UNION ALL SELECT id, user, refresh_token FROM agents) s
                     JOIN users u ON u.id = s.user
                 WHERE s.refresh_token IS NOT NULL AND u.subject IN (SELECT value FROM json_each(?1))",
            )?;
            let ids = query.query_map([json!(subjects).to_string()], |r| r.get(0))?;
            Ok(ids.collect::<rusqlite::Result<Vec<String>>>()?)
        });
        match devices.await {
            Ok(devices) => {
                for id in devices {
                    recheck(&app, &id).await;
                }
            }
            Err(e) => tracing::warn!("rechecking devices: {e:?}"),
        }
    });
}

/// A refresh token works once, so two checks of one session must not overlap.
static RECHECKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn recheck(app: &App, session: &str) {
    let _one_at_a_time = RECHECKING.lock().await;
    if let Err(e) = try_recheck(app, session).await {
        tracing::warn!("could not recheck a session: {e:?}");
    }
}

async fn try_recheck(app: &App, session: &str) -> Result<()> {
    let id = session.to_owned();
    let row = app.db.run(move |tx| {
        // An agent's grant is as lasting as a device's, and says as much when it ends.
        let query = "SELECT s.refresh_token, u.subject, u.id, s.kind <> 'web'
             FROM (SELECT id, user, kind, refresh_token FROM sessions UNION ALL SELECT id, user, kind, refresh_token FROM agents) s
                 JOIN users u ON u.id = s.user WHERE s.id = ?1";
        Ok(tx.query_row(query, [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).optional()?)
    });
    let Some((Some(sealed), subject, user, is_device)): Option<(Option<Vec<u8>>, String, String, bool)> = row.await? else {
        return Ok(());
    };
    let token = app.token_key.open(session.as_bytes(), &sealed).map_err(|e| Error::Internal(e.to_string()))?;
    let token = String::from_utf8(token).map_err(|e| Error::Internal(e.to_string()))?;
    let end = |reason: &'static str, whole_user: bool| {
        let (session, user) = (session.to_owned(), user.clone());
        app.db.run(move |tx| {
            let which = "id = ?1 OR (?2 AND user = ?3)";
            end_sessions(tx, &By::server(), Event::SessionEnded, Some(reason), which, (session, whole_user, &user))?;
            // A browser's grant also ends when they sign out at the provider. A
            // device's only does if the provider turns them, or it, away.
            if whole_user || (is_device && reason == "refused_by_provider") {
                administration::refuse(tx, reason, "id = ?1", [&user])?;
            }
            if whole_user { model::links::end_of(tx, &By::server(), &user, reason) } else { Ok(()) }
        })
    };
    let tokens = match app.provider.token(&[("grant_type", "refresh_token"), ("refresh_token", &token)]).await {
        Ok(tokens) => tokens,
        Err(Refusal::Refused(_)) => {
            end("refused_by_provider", false).await?;
            if is_device {
                // If it was only about this one, the others say so at once.
                recheck_people(app, vec![subject]);
            }
            return Ok(());
        }
        Err(away) => return Err(away.into()),
    };
    // The old token is spent: keep the new one before anything can go wrong.
    if let Some(new) = &tokens.refresh_token {
        let (id, sealed) = (session.to_owned(), app.token_key.seal(session.as_bytes(), new.as_bytes()));
        app.db
            .run(move |tx| {
                for table in ["sessions", "agents"] {
                    tx.execute(&format!("UPDATE {table} SET refresh_token = ?2 WHERE id = ?1"), (&id, &sealed))?;
                }
                Ok(())
            })
            .await?;
    }
    let known = app.provider.known(HOUR).await?;
    let claims: Claims = get_json(&known.metadata.userinfo_endpoint, Some(&tokens.access_token)).await?;
    if claims.sub != subject {
        return end("provider_answered_for_someone_else", false).await;
    }
    if !app.provider.admits(&claims) {
        return end("not_in_group", true).await;
    }
    let (id, is_admin) = (session.to_owned(), app.provider.is_admin(&claims));
    app.db
        .run(move |tx| {
            save_user(tx, claims, is_admin, None)?;
            for table in ["sessions", "agents"] {
                tx.execute(&format!("UPDATE {table} SET checked_at = ?2 WHERE id = ?1"), (&id, now()))?;
            }
            Ok(())
        })
        .await
}

// MARK: - Who is asking

/// A signed-in request.
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub id: String,
    pub kind: String,
    pub user: User,
    /// Whether this request is from a Mac that has its own choice of what to keep
    /// downloaded, and so isn't to hear of the one that others share.
    #[serde(skip)]
    pub keeps_apart: bool,
    /// Until when administration is open here, if it is.
    #[serde(skip)]
    pub admin_until: Option<i64>,
    #[serde(skip)]
    pub from: Origin,
    #[serde(skip)]
    pub trail: Trail,
}

impl Session {
    pub async fn find(app: &App, secret: &str) -> Result<Self> {
        let token = sha256(secret.as_bytes());
        app.db
            .run(move |tx| {
                let found = tx
                    .prepare_cached(
                        "SELECT s.id, s.kind, s.used_at, u.id, u.name, u.email, u.groups, u.is_admin, s.name
                         FROM sessions s JOIN users u ON u.id = s.user
                         WHERE s.token = ?1 AND s.expires_at > ?2 AND s.checked_at > ?3",
                    )?
                    .query_row((token, now(), now() - GRACE), |r| {
                        let user = User {
                            id: r.get(3)?,
                            name: r.get(4)?,
                            email: r.get(5)?,
                            groups: serde_json::from_str(&r.get::<_, String>(6)?).unwrap_or_default(),
                            is_admin: r.get(7)?,
                        };
                        let (id, kind): (String, String) = (r.get(0)?, r.get(1)?);
                        let from = Origin { via: Some(kind.clone()), client: r.get(8)?, session: Some(id.clone()), ..Origin::default() };
                        let session = Session { id, kind, user, keeps_apart: false, admin_until: None, from, trail: Trail::default() };
                        Ok((session, r.get::<_, i64>(2)?))
                    })
                    .optional()?;
                let Some((mut session, used)) = found else {
                    let query = "SELECT EXISTS (SELECT 1 FROM before_restore WHERE token = ?1)";
                    let was_restored = tx.prepare_cached(query)?.query_row([token], |r| r.get(0))?;
                    return Err(if was_restored { Error::SignInAgain } else { Error::SignedOut });
                };
                session.admin_until = administration::open_until(tx, &session.id)?;
                if now() - used > 5 * MINUTE {
                    tx.execute(
                        "UPDATE sessions SET used_at = ?2, expires_at = iif(kind = 'device', ?3, expires_at) WHERE id = ?1",
                        (&session.id, now(), now() + DEVICE_SESSION),
                    )?;
                }
                Ok(session)
            })
            .await
    }

    /// For the audit log.
    pub fn by(&self) -> By {
        By::user(&self.user.id, &self.user.name, self.from.clone())
    }

    /// The same, with where this request came from.
    async fn found(app: &App, secret: &str, parts: &Parts) -> Result<Self> {
        let trail = parts.extensions.get::<Trail>().cloned().unwrap_or_default();
        trail.has_credential();
        let session = Self::find(app, secret).await?;
        let Origin { via, client, session: id, .. } = session.from.clone();
        let from = Origin { via, client, session: id, ..Origin::at(&audit::address(&parts.extensions)) };
        let session = Self { from, trail: trail.clone(), ..session };
        trail.is_by(session.by());
        Ok(session)
    }

    /// Who this is by now, if they are still signed in. A request can take long
    /// to arrive, and what they may do can change meanwhile.
    pub fn user(db: &Connection, id: &str) -> Result<User> {
        let mut query = db.prepare_cached(
            "SELECT u.id, u.name, u.email, u.groups, u.is_admin FROM sessions s JOIN users u ON u.id = s.user
             WHERE s.id = ?1 AND s.expires_at > ?2 AND s.checked_at > ?3",
        )?;
        let user = query.query_row((id, now(), now() - GRACE), |r| {
            Ok(User {
                id: r.get(0)?,
                name: r.get(1)?,
                email: r.get(2)?,
                groups: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default(),
                is_admin: r.get(4)?,
            })
        });
        user.optional()?.ok_or(Error::SignedOut)
    }

    /// Whether an administrator may go on, as of now. See `Admin`.
    pub fn admin(db: &Connection, id: &str) -> Result<()> {
        if !Self::user(db, id)?.is_admin {
            return Err(Error::Forbidden(ADMINS));
        }
        administration::open_until(db, id)?.map(drop).ok_or(Error::AdminClosed)
    }

    /// For someone who may administer, or read the audit log: whether they can
    /// do so here and now.
    pub fn is_open(&self) -> Result<()> {
        if self.kind != "web" {
            return Err(Error::Forbidden(administration::ONLY_BROWSERS));
        }
        self.admin_until.map(drop).ok_or(Error::AdminClosed)
    }
}

impl FromRequestParts<App> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let bearer = parts.headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        if let Some(token) = bearer.and_then(|v| v.strip_prefix("Bearer ")) {
            let session = Self::found(app, token, parts).await?;
            let keeps_apart = parts.headers.contains_key("x-filgruvan-keeps-apart");
            return Ok(Self { keeps_apart, ..session });
        }
        let token = read_cookie(app, &parts.headers, "filgruvan-session").ok_or(Error::SignedOut)?;
        // A page elsewhere can make a browser send the cookie, but not this.
        let changes = !matches!(parts.method, Method::GET | Method::HEAD);
        if changes && !parts.headers.contains_key("x-filgruvan") {
            return Err(Error::Forbidden("That request didn’t come from Filgruvan."));
        }
        Self::found(app, token, parts).await
    }
}

impl OptionalFromRequestParts<App> for Session {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Option<Self>> {
        match <Self as FromRequestParts<App>>::from_request_parts(parts, app).await {
            Err(Error::SignedOut | Error::SignInAgain) => Ok(None),
            other => other.map(Some),
        }
    }
}

const ADMINS: &str = "That’s for administrators.";

/// An administrator's request, from a browser where they showed their passkey
/// a few minutes ago.
pub struct Admin(pub Session);

impl FromRequestParts<App> for Admin {
    type Rejection = Error;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self> {
        let session = <Session as FromRequestParts<App>>::from_request_parts(parts, app).await?;
        if !session.user.is_admin {
            return Err(Error::Forbidden(ADMINS));
        }
        session.is_open()?;
        Ok(Self(session))
    }
}

/// The address a request came from.
pub struct Client(pub String);

impl Client {
    /// A browser's name and system, for the list of sessions.
    fn browser(&self, headers: &HeaderMap) -> String {
        let agent = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or("");
        let first = |names: &[(&str, &'static str)], other| {
            names.iter().find(|(mark, _)| agent.contains(mark)).map_or(other, |(_, name)| *name)
        };
        let browser = first(
            &[("Edg/", "Edge"), ("Firefox/", "Firefox"), ("Chrome/", "Chrome"), ("Safari/", "Safari")],
            "A browser",
        );
        let system = first(
            &[("iPhone", "iPhone"), ("iPad", "iPad"), ("Android", "Android"), ("Mac OS", "Mac"), ("Windows", "Windows"), ("Linux", "Linux")],
            "",
        );
        if system.is_empty() { browser.into() } else { format!("{browser} on {system}") }
    }
}

impl FromRequestParts<App> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &App) -> std::result::Result<Self, Self::Rejection> {
        Ok(Self(audit::address(&parts.extensions)))
    }
}
