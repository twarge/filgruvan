//! A stand-in for Pocket ID, following its documented behaviour: codes with
//! PKCE, refresh tokens that work once, groups as an array of names, and
//! back-channel logout. For tests and development only: it lets anyone in.

use axum::{
    Form, Json, Router,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_STANDARD, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use filgruvan::crypto::{new_secret, sha256};
use openssl::{
    bn::{BigNum, BigNumContext},
    ec::{EcGroup, EcKey},
    ecdsa::EcdsaSig,
    hash::MessageDigest,
    nid::Nid,
    pkey::{PKey, Private},
    rsa::Rsa,
    sign::Signer,
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub const CLIENT: &str = "filgruvan";
pub const SECRET: &str = "a client secret+with/odd=characters";

#[derive(Clone)]
pub struct Person {
    pub name: String,
    pub groups: Vec<String>,
    pub disabled: bool,
}

pub struct Idp {
    pub issuer: String,
    /// What it signs tokens with: RS256, ES256 or ES384.
    pub alg: Mutex<&'static str>,
    rsa: PKey<Private>,
    p256: PKey<Private>,
    p384: PKey<Private>,
    pub people: Mutex<HashMap<String, Person>>,
    /// How many seconds ago someone who is asked for their passkey used it. None
    /// if it doesn't say, as a provider that doesn't know the question.
    pub passkey: Mutex<Option<i64>>,
    codes: Mutex<HashMap<String, (HashMap<String, String>, String)>>,
    refresh: Mutex<HashMap<String, (String, String)>>,
    access: Mutex<HashMap<String, String>>,
}

impl Idp {
    /// Starts one on `port`, or any free one for 0.
    pub async fn start(port: u16, people: &[(&str, &[&str])]) -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let people = people.iter().map(|(name, groups)| {
            let groups = groups.iter().map(|g| g.to_string()).collect();
            (name.to_lowercase(), Person { name: name.to_string(), groups, disabled: false })
        });
        let ec = |curve| PKey::from_ec_key(EcKey::generate(&EcGroup::from_curve_name(curve).unwrap()).unwrap()).unwrap();
        let idp = Arc::new(Self {
            issuer: format!("http://{}", listener.local_addr().unwrap()),
            alg: Mutex::new("RS256"),
            rsa: PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap(),
            p256: ec(Nid::X9_62_PRIME256V1),
            p384: ec(Nid::SECP384R1),
            people: Mutex::new(people.collect()),
            passkey: Mutex::new(Some(0)),
            codes: Mutex::default(),
            refresh: Mutex::default(),
            access: Mutex::default(),
        });
        let router = Router::new()
            .route("/.well-known/openid-configuration", get(discovery))
            .route("/.well-known/jwks.json", get(jwks))
            .route("/authorize", get(authorize))
            .route("/api/oidc/token", post(token))
            .route("/api/oidc/userinfo", get(userinfo))
            .with_state(idp.clone());
        tokio::spawn(async { axum::serve(listener, router).await });
        idp
    }

    pub fn sign(&self, claims: &Value) -> String {
        let part = |v: &Value| B64.encode(v.to_string());
        let alg = *self.alg.lock().unwrap();
        let signed = format!("{}.{}", part(&json!({ "alg": alg, "typ": "JWT", "kid": alg })), part(claims));
        let (key, hash, half) = match alg {
            "ES256" => (&self.p256, MessageDigest::sha256(), 32),
            "ES384" => (&self.p384, MessageDigest::sha384(), 48),
            _ => (&self.rsa, MessageDigest::sha256(), 0),
        };
        let mut signature = Signer::new(hash, key).unwrap().sign_oneshot_to_vec(signed.as_bytes()).unwrap();
        if half > 0 {
            // A token has the two numbers one after the other, not in DER.
            let sig = EcdsaSig::from_der(&signature).unwrap();
            signature = [sig.r().to_vec_padded(half).unwrap(), sig.s().to_vec_padded(half).unwrap()].concat();
        }
        format!("{signed}.{}", B64.encode(signature))
    }

    pub fn claims(&self, who: &str, more: Value) -> Value {
        let person = self.people.lock().unwrap()[who].clone();
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": self.issuer, "aud": CLIENT, "iat": now, "exp": now + 3600, "sub": who, "sid": format!("sid-{who}"),
            "name": person.name, "email": format!("{}@example.com", who.replace(' ', ".")), "groups": person.groups,
        });
        claims.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        claims
    }

    pub fn logout_token(&self, more: Value) -> String {
        let now = jiff::Timestamp::now().as_second();
        let mut claims = json!({
            "iss": self.issuer, "aud": CLIENT, "iat": now, "exp": now + 120, "jti": new_secret(),
            "events": { "http://schemas.openid.net/event/backchannel-logout": {} },
        });
        claims.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.sign(&claims)
    }

    fn issue(&self, who: &str, more: Value) -> Json<Value> {
        let (access, refresh) = (new_secret(), new_secret());
        self.access.lock().unwrap().insert(access.clone(), who.into());
        self.refresh.lock().unwrap().insert(refresh.clone(), (who.into(), String::new()));
        let id_token = self.sign(&self.claims(who, more));
        Json(json!({ "access_token": access, "token_type": "Bearer", "expires_in": 3600, "id_token": id_token, "refresh_token": refresh }))
    }
}

type Idps = State<Arc<Idp>>;

async fn discovery(State(idp): Idps) -> Json<Value> {
    let at = |path: &str| format!("{}{path}", idp.issuer);
    Json(json!({
        "issuer": idp.issuer, "authorization_endpoint": at("/authorize"), "token_endpoint": at("/api/oidc/token"),
        "userinfo_endpoint": at("/api/oidc/userinfo"), "jwks_uri": at("/.well-known/jwks.json"),
        "end_session_endpoint": at("/api/oidc/end-session"),
    }))
}

async fn jwks(State(idp): Idps) -> Json<Value> {
    let rsa = idp.rsa.rsa().unwrap();
    let ec = |key: &PKey<Private>, alg: &str, curve: &str, half: i32| {
        let key = key.ec_key().unwrap();
        let (mut x, mut y) = (BigNum::new().unwrap(), BigNum::new().unwrap());
        let mut context = BigNumContext::new().unwrap();
        key.public_key().affine_coordinates(key.group(), &mut x, &mut y, &mut context).unwrap();
        let part = |n: &BigNum| B64.encode(n.to_vec_padded(half).unwrap());
        json!({ "kty": "EC", "kid": alg, "use": "sig", "alg": alg, "crv": curve, "x": part(&x), "y": part(&y) })
    };
    Json(json!({ "keys": [
        { "kty": "AKP", "kid": "other", "alg": "ML-DSA-65", "pub": "AAAA" },
        { "kty": "RSA", "kid": "RS256", "use": "sig", "alg": "RS256", "n": B64.encode(rsa.n().to_vec()), "e": B64.encode(rsa.e().to_vec()) },
        ec(&idp.p256, "ES256", "P-256", 32),
        ec(&idp.p384, "ES384", "P-384", 48),
    ] }))
}

/// With `as`, signs that person in. Without, asks who you are.
async fn authorize(State(idp): Idps, Query(mut q): Query<HashMap<String, String>>, uri: axum::http::Uri) -> Response {
    let Some(who) = q.remove("as") else {
        let mut people: Vec<_> = idp.people.lock().unwrap().iter().map(|(id, p)| (id.clone(), p.clone())).collect();
        people.sort_by(|a, b| a.0.cmp(&b.0));
        let links: String = people
            .iter()
            .map(|(id, p)| format!("<p><a href=\"{uri}&amp;as={id}\">{}</a> ({})</p>", p.name, p.groups.join(", ")))
            .collect();
        return Html(format!("<title>Stand-in for Pocket ID</title><h1>Sign in as…</h1>{links}")).into_response();
    };
    let code = new_secret();
    let to = format!("{}?code={code}&state={}", q["redirect_uri"], q["state"]);
    idp.codes.lock().unwrap().insert(code, (q, who));
    Redirect::to(&to).into_response()
}

async fn token(State(idp): Idps, headers: HeaderMap, Form(q): Form<HashMap<String, String>>) -> Response {
    let encode = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let expected = format!("Basic {}", BASE64_STANDARD.encode(format!("{}:{}", encode(CLIENT), encode(SECRET))));
    let refuse = |status, error| (status, Json(json!({ "error": error }))).into_response();
    if headers.get(header::AUTHORIZATION).is_none_or(|v| v != expected.as_str()) {
        return refuse(StatusCode::UNAUTHORIZED, "invalid_client");
    }
    let (who, more) = match q["grant_type"].as_str() {
        "authorization_code" => {
            let Some((asked, who)) = idp.codes.lock().unwrap().remove(&q["code"]) else {
                return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
            };
            let challenge = B64.encode(sha256(q["code_verifier"].as_bytes()));
            if asked["code_challenge"] != challenge || asked["redirect_uri"] != q["redirect_uri"] {
                return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
            }
            // Otherwise it is enough that they are signed in here.
            let ago = if asked.get("prompt").is_some_and(|p| p == "login") { *idp.passkey.lock().unwrap() } else { Some(3 * 3600) };
            let mut more = json!({ "nonce": asked["nonce"] });
            if let Some(ago) = ago {
                more["auth_time"] = json!(jiff::Timestamp::now().as_second() - ago);
            }
            (who, more)
        }
        // Works once.
        _ => match idp.refresh.lock().unwrap().remove(&q["refresh_token"]) {
            Some((who, _)) => (who, json!({})),
            None => return refuse(StatusCode::BAD_REQUEST, "invalid_grant"),
        },
    };
    if idp.people.lock().unwrap()[&who].disabled {
        return refuse(StatusCode::BAD_REQUEST, "invalid_grant");
    }
    idp.issue(&who, more).into_response()
}

async fn userinfo(State(idp): Idps, headers: HeaderMap) -> Response {
    let token = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()?.strip_prefix("Bearer "));
    let who = token.and_then(|t| idp.access.lock().unwrap().get(t).cloned());
    match who {
        Some(who) => Json(idp.claims(&who, json!({}))).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}
