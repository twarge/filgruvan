//! Agents, such as Claude, that someone lets read their files here.
//!
//! For them this server is the one to sign in at, with OAuth 2.1. It sends the
//! person on to Pocket ID, and then asks them which folders the agent may read.
//! The agent gets two random tokens: one to read with, which lasts for an hour,
//! and one that works once, to get the next two. Neither opens anything but
//! `/mcp`: they are in a table that nothing else looks into. An agent keeps a
//! grant of Pocket ID as a device does, and ends as one does when it is
//! refused. See docs/agents.md.
//!
//! Only agents on the administrators' list can ask, so this server never asks
//! an address that a stranger chose.

use super::*;
use crate::{
    crypto::{Over, fetch_over, same},
    model::agents::{Client as Known, DOWNLOAD, Folders, MOST_FOLDERS, Reach, Rules, rules},
};
use std::{collections::BTreeSet, time::Duration};

/// What an agent may do. There is nothing else to ask for.
const SCOPE: &str = "files:read";
/// How long an agent that isn't used stays connected.
const AGENT: i64 = 30 * DAY;
const ACCESS: i64 = HOUR;
/// How long a code waits for the agent to collect its tokens.
const COLLECT: i64 = MINUTE;
/// How long a spent token may turn up again, if the answer to it got lost.
const LOST: i64 = MINUTE;
/// What an agent says about itself is asked for again after so long.
const DESCRIBED: i64 = DAY;
const LONGEST_DESCRIPTION: usize = 64 << 10;
/// What a request here counts for, of the 600 that an address has in a minute.
const COST: u32 = 5;

/// What waits for someone, all of it in memory.
#[derive(Default)]
pub(super) struct Waiting {
    /// For the person to say yes or no.
    consents: Mutex<HashMap<[u8; 32], (i64, Consent)>>,
    /// For the agent to collect.
    codes: Mutex<HashMap<[u8; 32], (i64, Allowed)>>,
    /// Codes that were used, and for which agent.
    used: Mutex<HashMap<[u8; 32], (i64, String)>>,
    /// Where agents that describe themselves have people sent back to.
    described: Mutex<HashMap<String, (i64, Vec<String>)>>,
}

/// An agent's request, before anyone has signed in for it.
#[derive(Clone)]
pub(super) struct Asked {
    client: String,
    name: String,
    redirect: String,
    state: Option<String>,
    challenge: String,
}

#[derive(Clone)]
struct Consent {
    asked: Asked,
    user: User,
    grant: Grant,
    /// Of the person's browser.
    address: String,
}

struct Allowed {
    consent: Consent,
    folders: Folders,
}

// MARK: - What agents find out by themselves

fn issuer(config: &Config) -> String {
    config.public_url.origin().ascii_serialization()
}

/// The one thing that tokens are for.
fn endpoint(config: &Config) -> String {
    config.url("/mcp")
}

async fn if_on<T>(app: &App, answer: T) -> Result<Json<T>> {
    if app.db.run(|tx| rules(tx)).await?.on { Ok(Json(answer)) } else { Err(Error::NotFound) }
}

/// RFC 9728.
pub(super) async fn resource(State(app): State<App>) -> Result<Json<serde_json::Value>> {
    let about = json!({
        "resource": endpoint(&app.config), "authorization_servers": [issuer(&app.config)], "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"], "resource_name": "Filgruvan",
    });
    if_on(&app, about).await
}

/// RFC 8414.
pub(super) async fn server(State(app): State<App>) -> Result<Json<serde_json::Value>> {
    let at = |path: &str| app.config.url(path);
    let about = json!({
        "issuer": issuer(&app.config), "authorization_endpoint": at("/oauth/authorize"), "token_endpoint": at("/oauth/token"),
        "scopes_supported": [SCOPE], "response_types_supported": ["code"], "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"], "token_endpoint_auth_methods_supported": ["none"],
        "code_challenge_methods_supported": ["S256"], "client_id_metadata_document_supported": true,
        "authorization_response_iss_parameter_supported": true,
    });
    if_on(&app, about).await
}

/// How a 401 says where to sign in.
pub fn challenge(config: &Config, is_invalid: bool) -> String {
    let error = if is_invalid { "error=\"invalid_token\", " } else { "" };
    let about = config.url("/.well-known/oauth-protected-resource/mcp");
    format!("Bearer {error}resource_metadata=\"{about}\", scope=\"{SCOPE}\"")
}

// MARK: - What agents say about themselves

/// Whether an address may be that of what an agent says about itself.
pub fn describes(address: &str) -> std::result::Result<(), &'static str> {
    let url = Url::parse(address).map_err(|_| "That isn’t an address.")?;
    if url.scheme() != "https" {
        return Err("The address has to begin with https://.");
    }
    if !matches!(url.host(), Some(url::Host::Domain(host)) if host.contains('.')) || url.port().is_some() {
        return Err("The address needs the name of a server on the internet.");
    }
    let is_plain = url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none();
    if !is_plain || url.path() == "/" || url.as_str() != address || address.len() > 500 {
        return Err("That isn’t the address of a document in its plain form.");
    }
    Ok(())
}

fn is_this_computer(url: &Url) -> bool {
    url.scheme() == "http" && crate::config::is_local(url)
}

/// Whether people may be sent back there: over https, or to a program on their
/// own computer.
pub fn is_way_back(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| {
        (url.scheme() == "https" && url.host_str().is_some() || is_this_computer(&url))
            && url.fragment().is_none() && url.username().is_empty() && url.password().is_none()
    }) && address.len() <= 500
}

/// Takes in what an agent says about itself: its name, and where people are
/// sent back to.
pub fn learn(app: &App, id: &str, document: &[u8]) -> std::result::Result<String, String> {
    #[derive(Deserialize)]
    struct Document {
        client_id: String,
        client_name: String,
        redirect_uris: Vec<String>,
        token_endpoint_auth_method: Option<String>,
    }
    if document.len() > LONGEST_DESCRIPTION {
        return Err("it says too much".into());
    }
    let said: Document = serde_json::from_slice(document).map_err(|e| format!("it doesn’t say what it has to: {e}"))?;
    if said.client_id != id {
        return Err("it says that it is another one".into());
    }
    if said.token_endpoint_auth_method.is_some_and(|how| how != "none") {
        return Err("it wants to prove who it is in a way that this server doesn’t know".into());
    }
    if said.redirect_uris.is_empty() || said.redirect_uris.len() > 50 || !said.redirect_uris.iter().all(|to| is_way_back(to)) {
        return Err("it doesn’t say where to send people back to".into());
    }
    let name: String = said.client_name.chars().filter(|c| !c.is_control()).take(80).collect();
    if name.trim().is_empty() {
        return Err("it has no name".into());
    }
    remember_for(&app.provider.agents.described, id.to_owned(), said.redirect_uris, DESCRIBED);
    Ok(name.trim().to_owned())
}

/// As `remember`, but for longer. There are only as many as on the list.
fn remember_for<V>(map: &Mutex<HashMap<String, (i64, V)>>, key: String, value: V, lasts: i64) {
    let mut map = map.lock().unwrap();
    map.retain(|_, (at, _)| now() - *at < lasts);
    map.insert(key, (now(), value));
}

/// Asks an address for what the agent there says about itself. Only for
/// addresses that an administrator wrote down, and even then not within the
/// server's own network.
pub async fn ask_about(app: &App, id: &str) -> std::result::Result<String, String> {
    describes(id)?;
    let headers = [("accept", "application/json".to_owned())];
    let answer = fetch_over(Over::Public, "GET", id, &headers, vec![], Duration::from_secs(5)).await?;
    if answer.status != 200 {
        return Err(format!("status {}", answer.status));
    }
    learn(app, id, &answer.body)
}

async fn ways_back(app: &App, client: &Known) -> std::result::Result<Vec<String>, String> {
    if !client.describes_itself() {
        return Ok(client.redirects.clone());
    }
    let known = || {
        let described = app.provider.agents.described.lock().unwrap();
        described.get(&client.id).filter(|(at, _)| now() - at < DESCRIBED).map(|(_, redirects)| redirects.clone())
    };
    if let Some(redirects) = known() {
        return Ok(redirects);
    }
    ask_about(app, &client.id).await?;
    known().ok_or_else(|| "it was forgotten at once".into())
}

/// Whether an agent may have people sent back there. It has to be exactly what
/// it said, except that a program on their computer can't know its port before.
fn may_return(allowed: &[String], asked: &str) -> bool {
    let without_port = |address: &str| {
        let mut url = Url::parse(address).ok().filter(is_this_computer)?;
        url.set_port(None).ok()?;
        Some(url)
    };
    is_way_back(asked)
        && allowed.iter().any(|one| one == asked || without_port(one).is_some_and(|one| Some(one) == without_port(asked)))
}

// MARK: - Asking the person

#[derive(Deserialize)]
pub(super) struct AuthorizeQuery {
    client_id: Option<String>,
    redirect_uri: Option<String>,
    response_type: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
}

/// Someone's browser, sent here by an agent. As long as it isn't certain which
/// agent and where to, what is wrong is said here, and nobody is sent on.
pub(super) async fn authorize(State(app): State<App>, client: Client, Query(q): Query<AuthorizeQuery>) -> Result<Response> {
    app.visitors.ask(&client.0, COST)?;
    let stay = |problem: &str| Ok(Redirect::to(&format!("/connect?problem={problem}")).into_response());
    let rules = app.db.run(|tx| rules(tx)).await?;
    if !rules.on {
        return stay("off");
    }
    let Some(known) = q.client_id.as_deref().and_then(|id| rules.client(id)) else {
        // An administrator who wants it on the list needs to know what to enter.
        let id: String = q.client_id.unwrap_or_default().chars().take(200).collect();
        tracing::warn!("someone wanted to connect an agent that isn't on the list: {id:?}");
        return stay("unknown");
    };
    let allowed = match ways_back(&app, known).await {
        Ok(allowed) => allowed,
        Err(why) => {
            tracing::warn!("what {} says about itself: {why}", known.id);
            return stay("silent");
        }
    };
    let Some(redirect) = q.redirect_uri.filter(|to| may_return(&allowed, to)) else { return stay("elsewhere") };
    let asked = |challenge| Asked { client: known.id.clone(), name: known.name.clone(), redirect, state: q.state, challenge };
    let refuse = |asked: Asked, error: &str| Ok(Redirect::to(&back(&app, &asked, &[("error", error)])).into_response());
    if q.response_type.as_deref() != Some("code") {
        return refuse(asked(String::new()), "unsupported_response_type");
    }
    let challenge = q.code_challenge.filter(|challenge| challenge.len() == 43 && q.code_challenge_method.as_deref() == Some("S256"));
    let Some(challenge) = challenge else { return refuse(asked(String::new()), "invalid_request") };
    if !is_ours(&app, q.resource.as_deref()) {
        return refuse(asked(challenge), "invalid_target");
    }
    match go(&app, Purpose::Agent(asked(challenge))).await {
        Err(e @ Error::Unavailable(_)) => {
            _ = e.into_response(); // Logs it.
            Ok(administration::not_opened("/connect", "unavailable"))
        }
        done => done,
    }
}

/// Whether tokens are asked for what they are good for, RFC 8707. They are good
/// for nothing else, so an agent that doesn't say gets the same.
fn is_ours(app: &App, resource: Option<&str>) -> bool {
    resource.is_none_or(|resource| resource.trim_end_matches('/') == endpoint(&app.config))
}

/// Where the agent waits, with an answer. `iss` tells it whose that is, RFC 9207.
fn back(app: &App, asked: &Asked, answer: &[(&str, &str)]) -> String {
    let mut url = Url::parse(&asked.redirect).unwrap();
    let mut query = url.query_pairs_mut();
    query.extend_pairs(answer);
    if let Some(state) = &asked.state {
        query.append_pair("state", state);
    }
    query.append_pair("iss", &issuer(&app.config));
    drop(query);
    url.into()
}

/// They are back from Pocket ID: on to the page that asks them.
pub(super) fn ask(app: &App, asked: Asked, user: User, grant: Grant, address: String, clear: String) -> Response {
    let secret = new_secret();
    remember(&app.provider.agents.consents, sha256(secret.as_bytes()), Consent { asked, user, grant, address });
    let cookies = [(header::SET_COOKIE, clear), (header::SET_COOKIE, cookie(app, "filgruvan-agent", &secret, 600))];
    (axum::response::AppendHeaders(cookies), Redirect::to("/connect")).into_response()
}

pub(super) async fn page() -> Response {
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../../web/connect.html")).into_response()
}

const LATE: &str = "This took too long, or was answered already. Start again from the agent.";

fn consent_key(app: &App, headers: &HeaderMap) -> Result<[u8; 32]> {
    let secret = read_cookie(app, headers, "filgruvan-agent").ok_or(Error::Invalid(LATE.into()))?;
    Ok(sha256(secret.as_bytes()))
}

fn consent(app: &App, headers: &HeaderMap) -> Result<Consent> {
    let key = consent_key(app, headers)?;
    let waiting = app.provider.agents.consents.lock().unwrap();
    let found = waiting.get(&key).filter(|(at, _)| now() - at < 10 * MINUTE);
    found.map(|(_, consent)| consent.clone()).ok_or(Error::Invalid(LATE.into()))
}

/// The person's answer, which counts once. A page elsewhere can make a browser
/// send the cookie, but not the header.
fn take_consent(app: &App, headers: &HeaderMap) -> Result<Consent> {
    if !headers.contains_key("x-filgruvan") {
        return Err(Error::Forbidden("That request didn’t come from Filgruvan."));
    }
    recall(&app.provider.agents.consents, &consent_key(app, headers)?).ok_or(Error::Invalid(LATE.into()))
}

/// All that this person could let an agent read.
fn all_of(db: &Connection, user: &User) -> Result<(Rules, Reach)> {
    let rules = rules(db)?;
    let reach = Reach::of(db, user, &rules, None, Origin::default())?;
    Ok((rules, reach))
}

fn as_choices(items: Vec<model::Item>) -> Vec<serde_json::Value> {
    let folders = items.into_iter().filter(|item| item.kind.is_folder());
    folders.map(|item| json!({ "id": item.id, "name": item.name, "shared": item.shared })).collect()
}

/// What the page says and asks.
pub(super) async fn asked(State(app): State<App>, headers: HeaderMap) -> Result<Json<serde_json::Value>> {
    let Consent { asked, user, .. } = consent(&app, &headers)?;
    let to = Url::parse(&asked.redirect).unwrap();
    let person = json!({ "name": user.name, "email": user.email });
    let (rules, top) = app
        .db
        .run(move |tx| {
            let (rules, reach) = all_of(tx, &user)?;
            Ok((rules, as_choices(reach.top(tx)?)))
        })
        .await?;
    let host = |url: &Url| url.host_str().map(str::to_owned);
    Ok(Json(json!({
        "agent": asked.name, "of": Url::parse(&asked.client).ok().as_ref().and_then(host), "returns_to": host(&to),
        "is_local": is_this_computer(&to), "person": person, "words": rules.words, "downloads": rules.has_tool(DOWNLOAD),
        "barred": rules.barred, "folders": top,
    })))
}

/// The folders in one of them.
pub(super) async fn folders(
    State(app): State<App>, headers: HeaderMap, axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<Json<serde_json::Value>> {
    let Consent { user, .. } = consent(&app, &headers)?;
    let found = app.db.run(move |tx| {
        let (_, reach) = all_of(tx, &user)?;
        let (mut folders, mut after) = (vec![], None);
        loop {
            let page = reach.children(tx, &id, after.as_deref(), 1000)?;
            folders.extend(as_choices(page.items));
            after = page.next;
            if after.is_none() || folders.len() >= 1000 {
                return Ok(folders);
            }
        }
    });
    Ok(Json(json!({ "folders": found.await? })))
}

#[derive(Deserialize)]
pub(super) struct Choice {
    /// Said outright, so that a page that forgets to say anything allows nothing.
    #[serde(default)]
    everything: bool,
    #[serde(default)]
    folders: BTreeSet<String>,
}

/// Yes. Says where to go with it.
pub(super) async fn allow(State(app): State<App>, headers: HeaderMap, Json(q): Json<Choice>) -> Result<Json<serde_json::Value>> {
    let refuse = |why: String| Err(Error::Invalid(why));
    if q.everything != q.folders.is_empty() {
        return refuse("Pick the folders that it may read, or everything.".into());
    }
    if q.folders.len() > MOST_FOLDERS {
        return refuse(format!("Pick {MOST_FOLDERS} folders at most."));
    }
    let (user, picked) = (consent(&app, &headers)?.user, q.folders.clone());
    app.db
        .run(move |tx| {
            let (_, reach) = all_of(tx, &user)?;
            for id in &picked {
                if !reach.item(tx, id)?.kind.is_folder() {
                    return Err(Error::Invalid("Only folders can be picked.".into()));
                }
            }
            Ok(())
        })
        .await?;
    // Only now: a wrong choice can be put right.
    let consent = take_consent(&app, &headers)?;
    let code = new_secret();
    let go = back(&app, &consent.asked, &[("code", &code)]);
    let allowed = Allowed { consent, folders: (!q.everything).then_some(q.folders) };
    remember(&app.provider.agents.codes, sha256(code.as_bytes()), allowed);
    Ok(Json(json!({ "go": go })))
}

/// No.
pub(super) async fn decline(State(app): State<App>, headers: HeaderMap) -> Result<Json<serde_json::Value>> {
    let consent = take_consent(&app, &headers)?;
    Ok(Json(json!({ "go": back(&app, &consent.asked, &[("error", "access_denied")]) })))
}

// MARK: - Tokens

#[derive(Deserialize)]
pub(super) struct TokenForm {
    #[serde(default)]
    grant_type: String,
    #[serde(default)]
    client_id: String,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

/// As OAuth has it said, RFC 6749.
fn refuse(status: StatusCode, error: &str, why: &str) -> Response {
    (status, Json(json!({ "error": error, "error_description": why }))).into_response()
}

fn no_grant(why: &str) -> Response {
    refuse(StatusCode::BAD_REQUEST, "invalid_grant", why)
}

struct Pair {
    access: String,
    renew: String,
}

impl Pair {
    fn new() -> Self {
        Self { access: new_secret(), renew: new_secret() }
    }
    fn hashes(&self) -> ([u8; 32], [u8; 32]) {
        (sha256(self.access.as_bytes()), sha256(self.renew.as_bytes()))
    }
    fn answer(self) -> Response {
        let told = json!({
            "access_token": self.access, "token_type": "Bearer", "expires_in": ACCESS / 1000,
            "refresh_token": self.renew, "scope": SCOPE,
        });
        Json(told).into_response()
    }
}

pub(super) async fn token(State(app): State<App>, client: Client, Form(q): Form<TokenForm>) -> Result<Response> {
    if app.visitors.ask(&client.0, COST).is_err() {
        return Ok(refuse(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", "Try again in a minute."));
    }
    let rules = app.db.run(|tx| rules(tx)).await?;
    if !rules.on {
        // What was connected rests, and mustn't be thrown away.
        return Ok(refuse(StatusCode::SERVICE_UNAVAILABLE, "temporarily_unavailable", "Agents are switched off on this server."));
    }
    if rules.client(&q.client_id).is_none() {
        return Ok(refuse(StatusCode::UNAUTHORIZED, "invalid_client", "This agent isn’t one that people can connect here."));
    }
    if !is_ours(&app, q.resource.as_deref()) {
        return Ok(refuse(StatusCode::BAD_REQUEST, "invalid_target", "There is nothing like that here."));
    }
    match q.grant_type.as_str() {
        "authorization_code" => collect(&app, &client.0, q).await,
        "refresh_token" => renew(&app, &client.0, q).await,
        _ => Ok(refuse(StatusCode::BAD_REQUEST, "unsupported_grant_type", "Use a code or a refresh token.")),
    }
}

/// The agent collects its first tokens, proving that it is the one that asked.
async fn collect(app: &App, address: &str, q: TokenForm) -> Result<Response> {
    let (Some(code), Some(verifier)) = (q.code, q.code_verifier) else {
        return Ok(refuse(StatusCode::BAD_REQUEST, "invalid_request", "The code or its verifier is missing."));
    };
    let code = sha256(code.as_bytes());
    let waiting = &app.provider.agents;
    let found = waiting.codes.lock().unwrap().remove(&code);
    let Some((at, Allowed { consent, folders })) = found else {
        // Whoever has it a second time may not be who had it first.
        if let Some(id) = recall(&waiting.used, &code) {
            end_misused(app, address, id).await?;
        }
        sign_in_failed(app, address, "unknown_code", None).await;
        return Ok(no_grant("That code doesn’t work any more."));
    };
    let Consent { asked, user, grant, address: browser } = consent;
    let is_same = asked.client == q.client_id && q.redirect_uri.as_ref() == Some(&asked.redirect);
    if !is_same || !same(B64.encode(sha256(verifier.as_bytes())).as_bytes(), asked.challenge.as_bytes()) {
        sign_in_failed(app, address, "code_of_another_agent", Some(&user)).await;
        return Ok(no_grant("That code is for another agent."));
    }
    if now() - at > COLLECT {
        return Ok(no_grant("That code is too old."));
    }
    let (id, pair) = (new_id(), Pair::new());
    let (access, renew) = pair.hashes();
    let from = Origin { via: Some("agent".into()), client: Some(asked.name.clone()), session: Some(id.clone()), ..Origin::at(&browser) };
    let entry = Entry::new(Event::ConnectAgent, &By::user(&user.id, &user.name, from)).with("agent", &asked.client).saying(&asked.name);
    let sealed = grant.refresh_token.map(|t| app.token_key.seal(id.as_bytes(), t.as_bytes()));
    let agent = id.clone();
    app.db
        .run(move |tx| {
            // By name, as the log says what things were called at the time.
            let named = folders.as_ref().map(|all| all.iter().map(|id| audit::path(tx, id)).collect::<Result<Vec<_>>>()).transpose()?;
            let kept = folders.map(|all| serde_json::to_string(&all).unwrap());
            tx.execute(
                "INSERT INTO agents (id, user, name, created_at, used_at, expires_at, provider_session, refresh_token, checked_at,
                     client, folders, access, access_until, renew, unused)
                 VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?7, ?4, ?8, ?9, ?10, ?11, ?12, 1)",
                rusqlite::params![
                    agent, user.id, asked.name, now(), now() + AGENT, grant.provider_session, sealed, asked.client, kept, access,
                    now() + ACCESS, renew
                ],
            )?;
            entry.with("folders", named).save(tx)
        })
        .await?;
    remember(&waiting.used, code, id);
    Ok(pair.answer())
}

/// Ends an agent, one of whose tokens or codes turned up twice.
async fn end_misused(app: &App, address: &str, id: String) -> Result<()> {
    let by = By { from: Origin::at(address), ..By::server() };
    app.db.run(move |tx| end_sessions(tx, &by, Event::SessionEnded, Some("token_used_twice"), "id = ?1", [id])).await.map(drop)
}

/// The next two tokens for the one that works once.
async fn renew(app: &App, address: &str, q: TokenForm) -> Result<Response> {
    let Some(token) = q.refresh_token else {
        return Ok(refuse(StatusCode::BAD_REQUEST, "invalid_request", "The refresh token is missing."));
    };
    enum Found {
        New(Pair),
        Twice(String),
        Nothing { was_known: bool },
    }
    let (token, client) = (sha256(token.as_bytes()), q.client_id);
    let renewed = app.db.run(move |tx| {
        let query = "SELECT id, renew = ?1, spent_at, unused, client, expires_at > ?2 AND checked_at > ?3 FROM agents WHERE renew = ?1 OR spent = ?1";
        let found = tx.prepare_cached(query)?.query_row((token, now(), now() - GRACE), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, bool>(3)?, r.get::<_, String>(4)?, r.get::<_, bool>(5)?))
        });
        let Some((id, is_next, spent_at, unused, its, lasts)) = found.optional()? else {
            return Ok(Found::Nothing { was_known: false });
        };
        if its != client || !lasts {
            return Ok(Found::Nothing { was_known: true });
        }
        // An answer can get lost. Then nobody has used what was in it.
        if !is_next && !(unused && spent_at.is_some_and(|at| now() - at < LOST)) {
            return Ok(Found::Twice(id));
        }
        let pair = Pair::new();
        let (access, renew) = pair.hashes();
        tx.execute(
            "UPDATE agents SET access = ?2, access_until = ?3, renew = ?4, spent = ?5, spent_at = iif(?6, ?7, spent_at), unused = 1,
                 used_at = ?7, expires_at = ?8 WHERE id = ?1",
            (id, access, now() + ACCESS, renew, token, is_next, now(), now() + AGENT),
        )?;
        Ok(Found::New(pair))
    });
    match renewed.await? {
        Found::New(pair) => Ok(pair.answer()),
        Found::Twice(id) => {
            end_misused(app, address, id).await?;
            Ok(no_grant("That token was used before, so the agent has to be connected again."))
        }
        Found::Nothing { was_known } => {
            if !was_known {
                sign_in_failed(app, address, "unknown_token", None).await;
            }
            Ok(no_grant("That token doesn’t work any more. Connect the agent again."))
        }
    }
}

// MARK: - Which agent is asking

/// An agent's request.
#[derive(Clone)]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub user: User,
    pub rules: Rules,
    pub from: Origin,
}

/// Why there is none.
pub enum NoAgent {
    /// Agents are switched off, or this one is off the list.
    Off,
    /// It has to get new tokens, as it does every hour.
    Late,
    Unknown,
}

const COLUMNS: &str = "a.id, a.name, a.client, a.folders, a.used_at, a.access_until, u.id, u.name, u.email, u.groups, u.is_admin";

struct Row {
    agent: String,
    name: String,
    client: String,
    folders: Folders,
    used: i64,
    until: i64,
    user: User,
}

fn read_row(r: &rusqlite::Row) -> rusqlite::Result<Row> {
    let folders = r.get::<_, Option<String>>(3)?;
    Ok(Row {
        agent: r.get(0)?,
        name: r.get(1)?,
        client: r.get(2)?,
        // What can't be read is no folder at all, and never all of them.
        folders: folders.map(|text| serde_json::from_str(&text).unwrap_or_default()),
        used: r.get(4)?,
        until: r.get(5)?,
        user: User {
            id: r.get(6)?,
            name: r.get(7)?,
            email: r.get(8)?,
            groups: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
            is_admin: r.get(10)?,
        },
    })
}

impl Agent {
    pub async fn find(app: &App, secret: &str, address: &str) -> Result<std::result::Result<Self, NoAgent>> {
        let (token, address) = (sha256(secret.as_bytes()), address.to_owned());
        app.db
            .run(move |tx| {
                let query = format!(
                    "SELECT {COLUMNS} FROM agents a JOIN users u ON u.id = a.user
                     WHERE a.access = ?1 AND a.expires_at > ?2 AND a.checked_at > ?3"
                );
                let found = tx.prepare_cached(&query)?.query_row((token, now(), now() - GRACE), read_row).optional()?;
                let Some(row) = found else { return Ok(Err(NoAgent::Unknown)) };
                let rules = rules(tx)?;
                if !rules.on || rules.client(&row.client).is_none() {
                    return Ok(Err(NoAgent::Off));
                }
                if row.until <= now() {
                    return Ok(Err(NoAgent::Late));
                }
                if now() - row.used > 5 * MINUTE {
                    tx.execute("UPDATE agents SET used_at = ?2, expires_at = ?3 WHERE id = ?1", (&row.agent, now(), now() + AGENT))?;
                }
                tx.prepare_cached("UPDATE agents SET unused = 0 WHERE id = ?1 AND unused")?.execute([&row.agent])?;
                let from = Origin {
                    via: Some("agent".into()), client: Some(row.name.clone()), session: Some(row.agent.clone()), ..Origin::at(&address)
                };
                Ok(Ok(Self { id: row.agent, name: row.name, user: row.user, rules, from }))
            })
            .await
    }

    pub fn by(&self) -> By {
        By::user(&self.user.id, &self.user.name, self.from.clone())
    }

    /// What it may read as of now. An answer can take a while, and what its
    /// person may see, or lets it see, can change meanwhile.
    pub fn reach(&self, db: &Connection) -> Result<Reach> {
        let query = format!(
            "SELECT {COLUMNS} FROM agents a JOIN users u ON u.id = a.user WHERE a.id = ?1 AND a.expires_at > ?2 AND a.checked_at > ?3"
        );
        let found = db.prepare_cached(&query)?.query_row((&self.id, now(), now() - GRACE), read_row).optional()?;
        let row = found.ok_or(Error::SignedOut)?;
        let rules = rules(db)?;
        if !rules.on || rules.client(&row.client).is_none() {
            return Err(Error::Forbidden(OFF));
        }
        Reach::of(db, &row.user, &rules, row.folders, self.from.clone())
    }
}

pub const OFF: &str = "An administrator has switched this off for agents.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_sent_back_only_where_an_agent_said() {
        let said = ["https://a.example/back".to_owned(), "http://localhost/callback".to_owned(), "http://127.0.0.1/callback".to_owned()];
        for good in ["https://a.example/back", "http://localhost/callback", "http://localhost:3118/callback", "http://127.0.0.1:9/callback"] {
            assert!(may_return(&said, good), "{good}");
        }
        for bad in [
            "https://a.example/back/", "https://a.example/back?x=1", "https://a.example:444/back", "http://a.example/back", "https://b.example/back",
            "http://localhost:3118/other", "http://localhost:3118/callback?x", "http://localhost.b.example:3118/callback", "https://localhost/callback",
            "http://x@localhost/callback", "http://localhost/callback#x", "http://[::1]:3118/callback", "javascript:alert(1)", "",
        ] {
            assert!(!may_return(&said, bad), "{bad}");
        }
    }

    #[test]
    fn an_agent_is_described_at_a_plain_public_address() {
        assert!(describes("https://claude.ai/oauth/claude-code-client-metadata").is_ok());
        for bad in [
            "http://claude.ai/a", "https://claude.ai", "https://claude.ai/", "https://10.0.0.1/a", "https://[::1]/a", "https://localhost/a",
            "https://claude.ai:8443/a", "https://u@claude.ai/a", "https://claude.ai/a?b", "https://claude.ai/a#b", "https://claude.ai/a/../b",
            "https://CLAUDE.ai/a", "https://0x7f.1/a", "file:///etc/passwd", "nothing",
        ] {
            assert!(describes(bad).is_err(), "{bad}");
        }
    }
}
