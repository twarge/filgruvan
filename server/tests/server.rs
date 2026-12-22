//! The whole server, over real connections.

#[path = "support/idp.rs"]
mod idp;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use bytes::Bytes;
use filgruvan::{
    app::{self, App, Lock},
    auth,
    config::Config,
    crypto::{new_secret, sha256},
    db::Db,
    keys::MasterKeys,
    serve,
    store::{CHUNK, Store},
};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request};
use idp::Idp;
use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, sync::Arc};

struct World {
    dir: tempfile::TempDir,
    base: String,
    idp: Arc<Idp>,
    app: App,
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_else(|_| panic!("{}: {:?}", self.status, self.body))
    }
    fn ok(self) -> Value {
        assert_eq!(self.status, 200, "{:?}", self.body);
        self.json()
    }
    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap().to_owned()
    }
    fn location(&self) -> String {
        assert_eq!(self.status, 303, "{:?}", self.body);
        self.headers["location"].to_str().unwrap().to_owned()
    }
    fn cookie(&self, name: &str) -> Option<String> {
        let all = self.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap());
        all.filter_map(|c| c.split(';').next()).find(|c| c.starts_with(name)).map(str::to_owned)
    }
}

async fn send(method: &str, url: &str, headers: &[(&str, &str)], body: impl Into<Bytes>) -> Answer {
    let url = url::Url::parse(url).unwrap();
    let stream = tokio::net::TcpStream::connect((url.host_str().unwrap(), url.port().unwrap())).await.unwrap();
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await.unwrap();
    tokio::spawn(connection);
    let mut request = Request::builder().method(method).uri(&url[url::Position::BeforePath..]).header("host", "test");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = sender.send_request(request.body(Full::new(body.into())).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    let body = body.collect().await.map(|b| b.to_bytes()).unwrap_or_default();
    Answer { status: parts.status.as_u16(), headers: parts.headers, body }
}

fn private(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// The parts of a server on disk, not yet started.
fn prepare(dir: &Path, issuer: &str, extra: &str) -> Config {
    let port = free_port();
    fs::create_dir_all(dir.join("nas")).unwrap();
    private(&dir.join("secret"), idp::SECRET);
    let scheme = if extra.contains("[tls]") { "https" } else { "http" };
    fs::write(
        dir.join("filgruvan.toml"),
        format!(
            r#"
            public_url = "{scheme}://localhost:{port}"
            listen = "127.0.0.1:{port}"
            data = "data"
            storage = "nas"
            master_key = "master.key"
            require_fips = false
            [sign_in]
            issuer = "{issuer}"
            client_id = "{}"
            client_secret_file = "secret"
            user_group = "users"
            admin_group = "admins"
            {extra}
            "#,
            idp::CLIENT
        ),
    )
    .unwrap();
    let config = Config::load(&dir.join("filgruvan.toml")).unwrap();
    let _lock = Lock::take(&config).unwrap();
    MasterKeys::generate().save(&config.master_key, false).unwrap();
    let store = Store::init(&config.storage).unwrap();
    Db::open(&config.database(), Some(&store)).unwrap();
    config
}

impl World {
    async fn new() -> Self {
        let people: &[(&str, &[&str])] =
            &[("Ann", &["users", "admins"]), ("Bob", &["users"]), ("Eve", &["strangers"])];
        let idp = Idp::start(0, people).await;
        let dir = tempfile::tempdir().unwrap();
        let config = prepare(dir.path(), &idp.issuer, "");
        let lock = Lock::take(&config).unwrap();
        let base = format!("http://{}", config.listen);
        let app = app::start(config, lock).unwrap();
        let running = app.clone();
        tokio::spawn(async { serve::serve(running, std::future::pending()).await.unwrap() });
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(app.config.listen).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Self { dir, base, idp, app }
    }

    /// Goes to Pocket ID as `who` and back, up to our callback.
    async fn visit(&self, start: &str, who: &str) -> Answer {
        let begun = send("GET", &format!("{}{start}", self.base), &[], "").await;
        let flow = begun.cookie("filgruvan-flow").unwrap();
        let back = send("GET", &format!("{}&as={who}", begun.location()), &[], "").await.location();
        let back = back.replace("localhost", "127.0.0.1");
        send("GET", &back, &[("cookie", &flow)], "").await
    }

    async fn browser(&self, who: &str) -> Person<'_> {
        let answer = self.visit("/auth/login?return_to=/files", who).await;
        assert_eq!(answer.location(), "/files");
        Person { world: self, credential: ("cookie", answer.cookie("filgruvan-session").unwrap()) }
    }

    async fn mac(&self, who: &str) -> Person<'_> {
        let verifier = new_secret();
        let challenge = B64.encode(sha256(verifier.as_bytes()));
        let start = format!("/auth/device?name=Test%20Mac&state=s1&challenge={challenge}");
        let url = url::Url::parse(&self.visit(&start, who).await.location()).unwrap();
        assert_eq!((url.scheme(), url.host_str()), ("filgruvan", Some("signed-in")));
        let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
        assert_eq!(query["state"], "s1");
        let collect = json!({ "code": query["code"], "verifier": verifier });
        let token = self.post("/auth/device/token", &collect).await.ok()["token"].as_str().unwrap().to_owned();
        assert_eq!(self.post("/auth/device/token", &collect).await.status, 401, "a code works once");
        Person { world: self, credential: ("authorization", format!("Bearer {token}")) }
    }

    async fn post(&self, path: &str, body: &Value) -> Answer {
        let headers = [("content-type", "application/json")];
        send("POST", &format!("{}{path}", self.base), &headers, body.to_string()).await
    }

    async fn logout_everywhere(&self, token: &str) -> u16 {
        let headers = [("content-type", "application/x-www-form-urlencoded")];
        let url = format!("{}/auth/backchannel-logout", self.base);
        send("POST", &url, &headers, format!("logout_token={token}")).await.status
    }

    /// Makes every session due for a check with the provider, and checks.
    async fn an_hour_later(&self) {
        let hour = 3_600_001;
        self.app.db.run(move |tx| Ok(tx.execute("UPDATE sessions SET checked_at = checked_at - ?1", [hour])?)).await.unwrap();
        auth::recheck_due(&self.app).await;
    }
}

struct Person<'a> {
    world: &'a World,
    credential: (&'static str, String),
}

impl Person<'_> {
    async fn raw(&self, method: &str, path: &str, more: &[(&str, &str)], body: impl Into<Bytes>) -> Answer {
        let mut headers = vec![(self.credential.0, self.credential.1.as_str()), ("x-filgruvan", "1")];
        headers.extend(more);
        send(method, &format!("{}{path}", self.world.base), &headers, body).await
    }
    async fn get(&self, path: &str) -> Answer {
        self.raw("GET", path, &[], "").await
    }
    async fn call(&self, method: &str, path: &str, body: Value) -> Answer {
        self.raw(method, path, &[("content-type", "application/json")], body.to_string()).await
    }
    async fn space(&self, name: &str) -> String {
        let spaces = self.get("/api/spaces").await.ok();
        let found = spaces["items"].as_array().unwrap().iter().find(|s| s["name"] == name).expect("the space");
        found["id"].as_str().unwrap().to_owned()
    }
    async fn upload(&self, data: &[u8], commit: Value) -> Answer {
        let upload = self.call("POST", "/api/uploads", json!({ "size": data.len() })).await.ok();
        let id = upload["id"].as_str().unwrap();
        // Last first, as nothing should depend on their order.
        for (i, part) in data.chunks(CHUNK as usize).enumerate().rev() {
            self.raw("PUT", &format!("/api/uploads/{id}/parts/{i}"), &[], part.to_vec()).await.ok();
        }
        self.call("POST", &format!("/api/uploads/{id}/commit"), commit).await
    }
    async fn put(&self, parent: &str, name: &str, data: &[u8]) -> String {
        let done = self.upload(data, json!({ "parent": parent, "name": name })).await.ok();
        done["item"]["id"].as_str().unwrap().to_owned()
    }
}

fn sample(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 253) as u8).collect()
}

/// Pocket ID lets one choose, for each client, what signs its tokens.
#[tokio::test(flavor = "multi_thread")]
async fn the_provider_may_sign_with_any_of_these() {
    let w = World::new().await;
    for alg in ["RS256", "ES256", "ES384"] {
        *w.idp.alg.lock().unwrap() = alg;
        let bob = w.browser("bob").await;
        assert_eq!(bob.get("/api/me").await.status, 200, "{alg}");
        assert_eq!(w.logout_everywhere(&w.idp.logout_token(json!({ "sub": "bob" }))).await, 200, "{alg}");
        assert_eq!(bob.get("/api/me").await.status, 401, "{alg}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_is_only_through_the_provider() {
    let w = World::new().await;
    for path in ["/api/me", "/api/spaces", "/api/trash", "/api/events", "/api/admin/overview", "/api/changes"] {
        let answer = send("GET", &format!("{}{path}", w.base), &[], "").await;
        assert_eq!((answer.status, answer.code()), (401, "signed_out".into()), "{path}");
    }
    let ann = w.browser("ann").await;
    let me = ann.get("/api/me").await.ok();
    assert_eq!((&me["user"]["name"], &me["user"]["is_admin"]), (&json!("Ann"), &json!(true)));
    assert_eq!(w.mac("bob").await.get("/api/me").await.ok()["user"]["name"], "Bob");

    // Known to Pocket ID, but in none of our groups.
    let refused = w.visit("/auth/login", "eve").await;
    assert_eq!(refused.location(), "/?sign-in=no-access");
    assert!(refused.cookie("filgruvan-session").is_none());

    // A stolen callback address is no use in another browser.
    let begun = send("GET", &format!("{}/auth/login", w.base), &[], "").await;
    let back = send("GET", &format!("{}&as=ann", begun.location()), &[], "").await.location();
    let stolen = send("GET", &back.replace("localhost", "127.0.0.1"), &[], "").await;
    assert!(stolen.location().contains("failed") && stolen.cookie("filgruvan-session").is_none());

    // Never sends anyone to another site.
    for elsewhere in ["https://evil.example", "//evil.example", "/\\evil.example"] {
        let start = format!("/auth/login?return_to={}", url::form_urlencoded::byte_serialize(elsewhere.as_bytes()).collect::<String>());
        assert_eq!(w.visit(&start, "ann").await.location(), "/");
    }
    ann.call("POST", "/auth/logout", json!({})).await.ok();
    assert_eq!(ann.get("/api/me").await.status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_caught_by_another_app_is_worthless() {
    let w = World::new().await;
    let challenge = B64.encode(sha256(b"the app's own verifier"));
    let start = format!("/auth/device?name=Mac&state=s&challenge={challenge}");
    let url = url::Url::parse(&w.visit(&start, "ann").await.location()).unwrap();
    let code = url.query_pairs().find(|(k, _)| k == "code").unwrap().1.into_owned();
    assert_eq!(w.post("/auth/device/token", &json!({ "code": code, "verifier": "a guess" })).await.status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_site_cannot_use_a_browsers_cookie() {
    let w = World::new().await;
    let ann = w.browser("ann").await;
    let own = ann.space("My Files").await;
    let body = json!({ "parent": own, "name": "x" }).to_string();
    let headers = [("cookie", ann.credential.1.as_str()), ("content-type", "application/json")];
    let forged = send("POST", &format!("{}/api/folders", w.base), &headers, body).await;
    assert_eq!((forged.status, forged.code()), (403, "forbidden".into()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_provider_has_the_last_word() {
    let w = World::new().await;
    let (web, mac) = (w.browser("bob").await, w.mac("bob").await);
    for _ in 0..3 {
        // Each check spends the refresh token, so this proves rotation too.
        w.an_hour_later().await;
        assert_eq!((web.get("/api/me").await.status, mac.get("/api/me").await.status), (200, 200));
    }
    // A new group shows without signing in again.
    w.idp.people.lock().unwrap().get_mut("bob").unwrap().groups.push("admins".into());
    w.an_hour_later().await;
    assert_eq!(mac.get("/api/me").await.ok()["user"]["is_admin"], true);

    // Signing out of Pocket ID ends the browser's session, not the Mac's.
    let token = w.idp.logout_token(json!({ "sid": "sid-bob", "sub": "bob" }));
    assert_eq!(w.logout_everywhere(&token).await, 200);
    assert_eq!(web.get("/api/me").await.status, 401);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(mac.get("/api/me").await.status, 200);

    // Being disabled ends both, at once.
    w.idp.people.lock().unwrap().get_mut("bob").unwrap().disabled = true;
    assert_eq!(w.logout_everywhere(&w.idp.logout_token(json!({ "sub": "bob" }))).await, 200);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(mac.get("/api/me").await.status, 401);

    // As does leaving the group, at the next check.
    let ann = w.mac("ann").await;
    w.idp.people.lock().unwrap().get_mut("ann").unwrap().groups.clear();
    w.an_hour_later().await;
    assert_eq!(ann.get("/api/me").await.status, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn forged_tokens_are_refused() {
    let w = World::new().await;
    let web = w.browser("bob").await;
    let other = Idp::start(0, &[("Bob", &["users"])]).await;
    let who = json!({ "sub": "bob" });
    let good = w.idp.logout_token(who.clone());
    let (body, _) = good.rsplit_once('.').unwrap();
    let unsigned = format!("{}.{}.", B64.encode(r#"{"alg":"none"}"#), body.split_once('.').unwrap().1);
    let bad = [
        other.sign(&w.idp.claims("bob", json!({ "events": { "http://schemas.openid.net/event/backchannel-logout": {} } }))),
        unsigned,
        w.idp.logout_token(json!({ "sub": "bob", "aud": "another-client" })),
        w.idp.logout_token(json!({ "sub": "bob", "aud": ["filgruvan", "another"], "azp": "another" })),
        w.idp.logout_token(json!({ "sub": "bob", "iss": "https://elsewhere.example" })),
        w.idp.logout_token(json!({ "sub": "bob", "iat": 1, "exp": 2 })),
        w.idp.logout_token(json!({ "sub": "bob", "nonce": "so an ID token" })),
        w.idp.sign(&w.idp.claims("bob", json!({}))),
        "nonsense".into(),
    ];
    for (i, token) in bad.iter().enumerate() {
        assert_eq!(w.logout_everywhere(token).await, 400, "token {i}");
    }
    assert_eq!(web.get("/api/me").await.status, 200);
    assert_eq!(w.logout_everywhere(&good).await, 200);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_go_up_and_come_down_whole() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let own = ann.space("My Files").await;
    let data = sample(2 * CHUNK as usize + 1234);
    let id = ann.put(&own, "Résumé (final).bin", &data).await;
    let whole = ann.get(&format!("/api/items/{id}/content")).await;
    assert!(whole.status == 200 && whole.body == data);
    assert!(whole.headers["content-disposition"].to_str().unwrap().starts_with("attachment; filename*=UTF-8''R%C3%A9sum"));
    // Ranges inside a chunk, over a boundary, and at the end.
    let chunk = CHUNK as usize;
    for (from, to) in [(0, 0), (10, 99), (chunk - 5, chunk + 5), (chunk, 2 * chunk), (data.len() - 3, data.len() - 1)] {
        let range = format!("bytes={from}-{to}");
        let part = ann.raw("GET", &format!("/api/items/{id}/content"), &[("range", &range)], "").await;
        assert!(part.status == 206 && part.body == data[from..=to], "{range}");
        assert_eq!(part.headers["content-range"], format!("bytes {from}-{to}/{}", data.len()));
    }
    let tag = whole.headers["etag"].to_str().unwrap();
    assert_eq!(ann.raw("GET", &format!("/api/items/{id}/content"), &[("if-none-match", tag)], "").await.status, 304);
    let empty = ann.put(&own, "empty", b"").await;
    let empty = ann.get(&format!("/api/items/{empty}/content")).await;
    assert!(empty.status == 200 && empty.body.is_empty());

    // Someone else sees none of it.
    let bob = w.mac("bob").await;
    assert_eq!(bob.get(&format!("/api/items/{id}/content")).await.status, 404);
    // And a page someone uploads can't run here.
    let page = ann.put(&own, "page.html", b"<script>alert(1)</script>").await;
    let page = ann.get(&format!("/api/items/{page}/content?inline=1")).await;
    assert_eq!(page.headers["content-type"], "application/octet-stream");
    assert!(page.headers["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_package_goes_up_and_comes_down_whole() {
    let w = World::new().await;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let own = ann.space("My Files").await;
    let big = sample(CHUNK as usize + 9);
    let small = async |data: &[u8]| ann.raw("POST", "/api/uploads/small", &[], data.to_vec()).await.ok();
    let (text, empty) = (small(b"text").await, small(b"").await);
    let upload = ann.call("POST", "/api/uploads", json!({ "size": big.len() })).await.ok()["id"].as_str().unwrap().to_owned();
    ann.raw("PUT", &format!("/api/uploads/{upload}/parts/0"), &[], big[..CHUNK as usize].to_vec()).await.ok();
    let finish = format!("/api/uploads/{upload}/finish");
    assert_eq!(ann.call("POST", &finish, json!({})).await.status, 400, "incomplete");
    ann.raw("PUT", &format!("/api/uploads/{upload}/parts/1"), &[], big[CHUNK as usize..].to_vec()).await.ok();
    let hash = ann.call("POST", &finish, json!({})).await.ok()["hash"].clone();
    assert_eq!(ann.call("POST", &finish, json!({})).await.ok()["hash"], hash, "twice is fine");
    let found = ann.call("POST", "/api/uploads/known", json!({ "hashes": [hash, "0"] })).await.ok();
    assert_eq!(found, json!({ hash.as_str().unwrap(): upload }));
    assert_eq!(bob.call("POST", "/api/uploads/known", json!({ "hashes": [hash] })).await.ok(), json!({}));

    let mut save = json!({ "key": "k".repeat(32), "parent": own, "name": "Å.rtfd", "entries": [
        { "path": "Data", "kind": "folder" },
        { "path": "Data/big", "kind": "file", "object": upload, "modified": 1_700_000_000_000i64 },
        { "path": "Data/run", "kind": "file", "object": text["id"], "executable": true },
        { "path": "empty", "kind": "file", "object": empty["id"] },
        { "path": "Current", "kind": "link", "target": "Data/run" },
    ] });
    assert!(bob.call("POST", "/api/packages", save.clone()).await.status >= 400);
    let done = ann.call("POST", "/api/packages", save.clone()).await.ok();
    let item = &done["item"];
    assert_eq!((&item["kind"], &item["size"]), (&json!("package"), &json!(big.len() + 4)));
    assert_eq!(ann.call("POST", "/api/packages", save.clone()).await.ok()["item"]["id"], item["id"], "asking again changes nothing");
    let id = item["id"].as_str().unwrap();
    let list = ann.get(&format!("/api/items/{id}/manifest")).await.ok();
    assert_eq!((&list["entries"][1]["hash"], &list["entries"][4]["target"]), (&hash, &json!("Data/run")));
    let known = json!({ "hashes": [hash], "item": id });
    assert_eq!(ann.call("POST", "/api/uploads/known", known.clone()).await.ok(), found, "the package has it now");
    assert_eq!(bob.call("POST", "/api/uploads/known", known).await.status, 404);
    let part = format!("/api/items/{id}/parts/{upload}");
    assert!(ann.get(&part).await.body == big && bob.get(&part).await.status == 404);
    assert_eq!(ann.get(&format!("/api/items/{id}/parts/{}", "0".repeat(32))).await.status, 404);
    assert_eq!(ann.get(&format!("/api/items/{own}/children?name=%C3%A5.RTFD")).await.ok()["items"][0]["id"], id);

    // A browser gets a file that a Mac can open.
    let zip = ann.get(&format!("/api/items/{id}/content")).await;
    assert_eq!(zip.headers["content-length"], zip.body.len().to_string());
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.zip"), &zip.body).unwrap();
    let run = |command: &str, arguments: &[&str]| {
        let done = std::process::Command::new(command).args(arguments).current_dir(dir.path()).output().unwrap();
        assert!(done.status.success(), "{command}: {}", String::from_utf8_lossy(&[done.stdout, done.stderr].concat()));
    };
    let checkers: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("ditto", &["-xk", "a.zip", "out"]), ("unzip", &["-tq", "a.zip"])]
    } else {
        &[("unzip", &["-q", "a.zip", "-d", "out"])]
    };
    checkers.iter().for_each(|(command, arguments)| run(command, arguments));
    let out = dir.path().join("out/Å.rtfd");
    assert!(fs::read(out.join("Data/big")).unwrap() == big && fs::read(out.join("empty")).unwrap().is_empty());
    assert_eq!(fs::read_link(out.join("Current")).unwrap(), Path::new("Data/run"));
    assert_eq!(fs::metadata(out.join("Data/run")).unwrap().permissions().mode() & 0o111, 0o111);

    // Nothing that reaches outside is ever accepted.
    save["key"] = json!("l".repeat(32));
    save["entries"][3]["path"] = json!("../empty");
    assert_eq!(ann.call("POST", "/api/packages", save).await.status, 400);
    w.app.tidy().await.unwrap();
    assert!(ann.get(&part).await.body == big, "tidying leaves it alone");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_serves_one_package_only() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let own = ann.space("My Files").await;
    let small = async || ann.raw("POST", "/api/uploads/small", &[], "same").await.ok();
    let save = |key: &str, object: &Value| {
        let entries = json!([{ "path": "same", "kind": "file", "object": object["id"] }]);
        json!({ "key": key.repeat(32), "parent": own, "name": format!("{key}.rtfd"), "entries": entries })
    };
    let first = small().await;
    ann.call("POST", "/api/packages", save("a", &first)).await.ok();
    // Not that something is broken, and to wait: that it has to be sent again.
    let late = ann.call("POST", "/api/packages", save("b", &first)).await;
    assert_eq!((late.status, late.code().as_str()), (410, "upload_gone"));
    assert_eq!(ann.call("POST", "/api/packages", save("b", &small().await)).await.ok()["item"]["name"], "b.rtfd");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resource_fork_comes_along() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let own = ann.space("My Files").await;
    let fork = ann.raw("POST", "/api/uploads/small", &[], "icon").await.ok();
    let done = ann.upload(b"", json!({ "parent": own, "name": "Icon", "fork": fork["id"] })).await.ok();
    assert_eq!(done["item"]["fork"], fork["hash"]);
    let id = done["item"]["id"].as_str().unwrap();
    assert_eq!(ann.get(&format!("/api/items/{id}/fork")).await.body, "icon");
    let plain = ann.put(&own, "plain", b"x").await;
    assert_eq!(ann.get(&format!("/api/items/{plain}/fork")).await.status, 404);
}

/// Whatever else wants an upload gone at the same moment, what was said to be
/// saved is.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_saved_is_never_cleaned_up() {
    let w = World::new().await;
    let (ann, other) = (w.mac("ann").await, w.mac("ann").await);
    let own = ann.space("My Files").await;
    let (mut saved, mut refused) = (0, 0);
    for n in 0..60 {
        let small = ann.raw("POST", "/api/uploads/small", &[], format!("{n}")).await.ok()["id"].as_str().unwrap().to_owned();
        let large = ann.call("POST", "/api/uploads", json!({ "size": 1 })).await.ok()["id"].as_str().unwrap().to_owned();
        ann.raw("PUT", &format!("/api/uploads/{large}/parts/0"), &[], "x").await.ok();
        let package = json!({ "key": format!("{n:032}"), "parent": own, "name": format!("p{n}"),
            "entries": [{ "path": "a", "kind": "file", "object": small }] });
        let file = json!({ "parent": own, "name": format!("f{n}") });
        let commit = format!("/api/uploads/{large}/commit");
        let cancel = format!("/api/uploads/{small}");
        // Every other time by the housekeeping, as if they were days old, and at
        // different moments of the save.
        let remove = async {
            if n % 2 == 0 {
                w.app.db.run(|tx| Ok(tx.execute("UPDATE uploads SET created_at = 0", ())?)).await.unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_micros(n * 100)).await;
            if n % 2 == 0 { w.app.tidy().await.unwrap() } else { _ = other.raw("DELETE", &cancel, &[], "").await }
        };
        let (package, file, ()) = tokio::join!(ann.call("POST", "/api/packages", package), ann.call("POST", &commit, file), remove);
        for (done, path) in [(package, format!("/parts/{small}")), (file, "/content".into())] {
            if done.status != 200 {
                assert!([410, 503].contains(&done.status), "{} {}", done.status, done.json());
                refused += 1;
                continue;
            }
            saved += 1;
            let id = done.json()["item"]["id"].as_str().unwrap().to_owned();
            assert_eq!(ann.get(&format!("/api/items/{id}{path}")).await.status, 200, "saved, but gone");
        }
    }
    assert!(saved > 0 && refused > 0, "{saved} saved, {refused} refused: no race");
}

#[tokio::test(flavor = "multi_thread")]
async fn uploads_are_checked_and_can_be_resumed() {
    let w = World::new().await;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let own = ann.space("My Files").await;
    let data = sample(CHUNK as usize + 10);
    let upload = ann.call("POST", "/api/uploads", json!({ "size": data.len() })).await.ok();
    let id = upload["id"].as_str().unwrap().to_owned();
    let part = |n: u64| format!("/api/uploads/{id}/parts/{n}");
    let commit = || ann.call("POST", format!("/api/uploads/{id}/commit").leak(), json!({ "parent": own, "name": "f" }));
    ann.raw("PUT", &part(0), &[], data[..CHUNK as usize].to_vec()).await.ok();
    assert_eq!(ann.raw("PUT", &part(1), &[], vec![0; 11]).await.status, 400, "too long");
    assert_eq!(ann.raw("PUT", &part(2), &[], vec![0; 1]).await.status, 400, "past the end");
    assert_eq!(bob.raw("PUT", &part(1), &[], vec![0; 10]).await.status, 410, "someone else's");
    assert_eq!(commit().await.status, 400, "incomplete");
    assert_eq!(ann.get(&format!("/api/uploads/{id}")).await.ok()["received"], json!([0]));
    ann.raw("PUT", &part(1), &[], data[CHUNK as usize..].to_vec()).await.ok();
    let item = commit().await.ok();
    assert_eq!(commit().await.ok()["item"]["id"], item["item"]["id"], "asking again changes nothing");
    let id = item["item"]["id"].as_str().unwrap();
    assert!(ann.get(&format!("/api/items/{id}/content")).await.body == data);
    let taken = ann.upload(b"x", json!({ "parent": own, "name": "F" })).await;
    assert_eq!((taken.status, taken.code()), (409, "name_taken".into()));
    assert_eq!(taken.json()["item"]["id"], id);
}

#[tokio::test(flavor = "multi_thread")]
async fn sharing_reaches_group_members_and_ends_when_taken_away() {
    let w = World::new().await;
    let (ann, bob) = (w.browser("ann").await, w.mac("bob").await);
    let start = bob.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    let members = json!([
        { "kind": "group", "principal": "users", "role": "viewer" },
        { "kind": "group", "principal": "admins", "role": "editor" },
    ]);
    let made = ann.call("POST", "/api/admin/spaces", json!({ "name": "Team", "members": members })).await.ok();
    let team = made["id"].as_str().unwrap();
    let gained = bob.get(&format!("/api/changes?since={start}")).await.ok();
    assert_eq!(gained["changed"][0]["id"], team);
    let nonsense = bob.get("/api/changes?since=nonsense-1").await;
    assert_eq!((nonsense.status, nonsense.code()), (410, "cursor_expired".into()));
    let file = ann.put(team, "plan.txt", b"plan").await;
    assert_eq!(bob.get(&format!("/api/items/{file}")).await.ok()["role"], "viewer");
    assert_eq!(bob.call("DELETE", &format!("/api/items/{file}"), json!({})).await.status, 403);
    assert_eq!(bob.call("PUT", &format!("/api/admin/spaces/{team}/members"), json!([])).await.status, 403);
    ann.call("PUT", &format!("/api/admin/spaces/{team}/members"), json!([])).await.ok();
    assert_eq!(bob.get(&format!("/api/items/{file}")).await.status, 404);
    let lost = bob.get(&format!("/api/changes?since={}", gained["cursor"].as_str().unwrap())).await.ok();
    assert_eq!(lost["deleted"], json!([file, team]), "what was in it, and then the space");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_administrator_manages_without_reading() {
    let w = World::new().await;
    let (ann, bob) = (w.browser("ann").await, w.mac("bob").await);
    let own = bob.space("My Files").await;
    let secret = bob.put(&own, "secret.txt", b"private").await;
    assert_eq!(ann.get(&format!("/api/items/{secret}")).await.status, 404);
    assert_eq!(ann.get(&format!("/api/items/{secret}/content")).await.status, 404);

    ann.call("PATCH", &format!("/api/admin/spaces/{own}"), json!({ "quota": 10 })).await.ok();
    let over = bob.upload(b"four", json!({ "parent": own, "name": "x" })).await;
    assert_eq!((over.status, over.code()), (507, "over_quota".into()));
    let users = ann.get("/api/admin/users").await.ok();
    let row = users.as_array().unwrap().iter().find(|u| u["name"] == "Bob").unwrap().clone();
    assert_eq!((&row["used"], &row["quota"]), (&json!(7), &json!(10)));

    // Removing Bob takes his files and his Mac's access, and nothing else.
    bob.call("POST", "/api/uploads", json!({ "size": 5 })).await.ok();
    ann.call("DELETE", &format!("/api/admin/users/{}", row["id"].as_str().unwrap()), json!({})).await.ok();
    assert_eq!(bob.get("/api/me").await.status, 401);
    assert_eq!(fs::read_dir(w.dir.path().join("nas/incoming")).unwrap().count(), 0);
    let overview = ann.get("/api/admin/overview").await.ok();
    assert_eq!((&overview["counts"]["users"], &overview["counts"]["files"]), (&json!(1), &json!(0)));
    assert_eq!(overview["storage"]["ok"], true);
    let log = ann.get("/api/admin/audit").await.ok();
    assert_eq!((&log[0]["action"], &log[0]["detail"]), (&json!("delete_user"), &json!("Bob")));
}

/// The NAS goes away while the server runs, and comes back.
#[tokio::test(flavor = "multi_thread")]
async fn the_past_can_be_seen_and_brought_back() {
    let w = World::new().await;
    let ann = w.browser("ann").await;
    let own = ann.space("My Files").await;
    let folder = ann.call("POST", "/api/folders", json!({ "parent": own, "name": "d" })).await.ok();
    let folder = folder["id"].as_str().unwrap();
    let file = ann.put(folder, "a.txt", b"first").await;
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(5));
    pause().await;
    let then = filgruvan::db::now();
    pause().await;
    ann.upload(b"second!", json!({ "item": file })).await.ok();
    ann.call("PATCH", &format!("/api/items/{folder}"), json!({ "trashed": true })).await.ok();

    let stops = ann.get(&format!("/api/history/{own}/moments")).await.ok();
    assert!(!stops.as_array().unwrap().is_empty());
    let top = ann.get(&format!("/api/history/{own}?at={then}")).await.ok();
    assert_eq!((&top["items"][0]["name"], &top["items"][0]["now"]), (&json!("d"), &json!("deleted")));
    let inside = ann.get(&format!("/api/history/{folder}?at={then}")).await.ok();
    let version = inside["items"][0]["version"].as_str().unwrap();
    let old = ann.get(&format!("/api/items/{file}/content?version={version}")).await;
    assert_eq!(&old.body[..], b"first");

    let ask = json!({ "at": then, "items": [folder] });
    let done = ann.call("POST", &format!("/api/history/{own}/restore"), ask.clone()).await.ok();
    assert_eq!((&done["restored"], &done["missing"]), (&json!(2), &json!(0)));
    assert_eq!(&ann.get(&format!("/api/items/{file}/content")).await.body[..], b"first");
    let bob = w.browser("bob").await;
    assert_eq!(bob.get(&format!("/api/history/{own}?at={then}")).await.status, 404);
    assert_eq!(bob.get(&format!("/api/history/{own}/moments")).await.status, 404);
    assert_eq!(bob.call("POST", &format!("/api/history/{own}/restore"), ask).await.status, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_nas_is_a_pause_not_a_loss() {
    let w = World::new().await;
    let ann = w.browser("ann").await;
    let own = ann.space("My Files").await;
    let id = ann.put(&own, "f", b"here").await;
    let (nas, away) = (w.dir.path().join("nas"), w.dir.path().join("away"));
    fs::rename(&nas, &away).unwrap();
    fs::create_dir(&nas).unwrap();
    for answer in [
        ann.get(&format!("/api/items/{id}/content")).await,
        ann.call("POST", "/api/uploads", json!({ "size": 1 })).await,
        ann.call("POST", "/api/admin/backup", json!({})).await,
    ] {
        assert_eq!((answer.status, answer.code()), (503, "unavailable".into()));
    }
    assert_eq!(ann.get("/api/admin/overview").await.ok()["storage"]["ok"], false);
    assert_eq!(ann.get(&format!("/api/items/{own}/children")).await.ok()["items"][0]["name"], "f", "browsing still works");
    assert_eq!(fs::read_dir(&nas).unwrap().count(), 0, "nothing was written to the empty folder");
    fs::remove_dir(&nas).unwrap();
    fs::rename(&away, &nas).unwrap();
    assert_eq!(ann.get(&format!("/api/items/{id}/content")).await.body, "here");
}

/// The server's own disk is lost: the NAS and the master key bring it back.
#[tokio::test(flavor = "multi_thread")]
async fn a_backup_and_the_key_are_enough_to_start_again() {
    let w = World::new().await;
    let ann = w.browser("ann").await;
    let own = ann.space("My Files").await;
    let id = ann.put(&own, "kept.txt", b"kept").await;
    let cursor = ann.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    let name = ann.call("POST", "/api/admin/backup", json!({})).await.ok()["name"].as_str().unwrap().to_owned();
    let raw = fs::read(w.dir.path().join("nas/backups").join(&name)).unwrap();
    assert!(!raw.windows(8).any(|w| w == b"kept.txt" || w == b"SQLite f"), "backups are encrypted");
    // Deleted after the backup, so its object must outlive it.
    ann.call("DELETE", &format!("/api/items/{id}?for_good=true"), json!({})).await.ok();
    w.app.tidy().await.unwrap();

    let new = tempfile::tempdir().unwrap();
    for file in ["filgruvan.toml", "master.key", "secret"] {
        fs::copy(w.dir.path().join(file), new.path().join(file)).unwrap();
    }
    fs::rename(w.dir.path().join("nas"), new.path().join("nas")).unwrap();
    let command = |arguments: &[&str]| {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_filgruvan"));
        let output = command.arg("--config").arg(new.path().join("filgruvan.toml")).args(arguments).output().unwrap();
        (output.status.success(), String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned())
    };
    let (ok, text) = command(&["restore"]);
    assert!(ok && text.contains(&name), "{text}");
    assert!(!command(&["restore"]).0, "never over a database that is there");
    let (ok, text) = command(&["verify"]);
    assert!(ok && text.contains("1 of 1"), "{text}");
    let (ok, text) = command(&["rotate-key"]);
    assert!(ok && text.contains("new master key"), "{text}");
    let (ok, text) = command(&["verify"]);
    assert!(ok && text.contains("1 of 1"), "after rotating: {text}");
    let (ok, text) = command(&["check"]);
    assert!(ok, "{text}");

    let config = Config::load(&new.path().join("filgruvan.toml")).unwrap();
    let (db, _) = app::open(&config).unwrap();
    let relist = db.run_blocking(|tx| {
        let user = filgruvan::model::User {
            id: tx.query_row("SELECT id FROM users", (), |r| r.get(0))?,
            name: String::new(), email: String::new(), groups: vec![], is_admin: false,
        };
        let access = filgruvan::model::Access::of(tx, &user)?;
        Ok(filgruvan::model::changes(tx, &access, &cursor, 9).is_err())
    });
    assert!(relist.unwrap(), "clients must list everything again");
    let _lock = Lock::take(&config).unwrap();
    assert!(!command(&["rotate-key"]).0, "not while the server runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn events_arrive_when_something_visible_changes() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let w = World::new().await;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let (own, his) = (ann.space("My Files").await, bob.space("My Files").await);
    let mut stream = tokio::net::TcpStream::connect(w.app.config.listen).await.unwrap();
    let request = format!("GET /api/events HTTP/1.1\r\nhost: x\r\nauthorization: {}\r\n\r\n", ann.credential.1);
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut seen = String::new();
    let mut read = async |until: &str, seconds: u64| {
        let work = async {
            while !seen.contains(until) {
                let mut buffer = [0; 4096];
                let n = stream.read(&mut buffer).await.unwrap();
                seen += &String::from_utf8_lossy(&buffer[..n]);
            }
            seen.clear();
        };
        tokio::time::timeout(std::time::Duration::from_secs(seconds), work).await.is_ok()
    };
    assert!(read("event: ready", 5).await);
    bob.put(&his, "his", b"x").await;
    assert!(!read("event: changed", 1).await, "Bob's files are no news to Ann");
    ann.put(&own, "hers", b"x").await;
    assert!(read("event: changed", 5).await);
}

/// TLS with an ordinary client, and with ones that insist on the unapproved.
#[tokio::test(flavor = "multi_thread")]
async fn tls_offers_only_approved_algorithms() {
    use openssl::{asn1::Asn1Time, ec::EcGroup, ec::EcKey, hash::MessageDigest, nid::Nid, pkey::PKey, rsa::Rsa, ssl::*, x509::*};
    let curve = |nid| PKey::from_ec_key(EcKey::generate(&EcGroup::from_curve_name(nid).unwrap()).unwrap()).unwrap();
    let keys = [
        curve(Nid::X9_62_PRIME256V1),
        curve(Nid::SECP384R1),
        PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap(),
    ];
    for (n, key) in keys.into_iter().enumerate() {
        let dir = tempfile::tempdir().unwrap();
        let mut name = X509Name::builder().unwrap();
        name.append_entry_by_text("CN", "localhost").unwrap();
        let name = name.build();
        let mut certificate = X509::builder().unwrap();
        certificate.set_version(2).unwrap();
        certificate.set_subject_name(&name).unwrap();
        certificate.set_issuer_name(&name).unwrap();
        certificate.set_pubkey(&key).unwrap();
        certificate.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
        certificate.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
        certificate.sign(&key, MessageDigest::sha256()).unwrap();
        fs::write(dir.path().join("cert.pem"), certificate.build().to_pem().unwrap()).unwrap();
        fs::write(dir.path().join("key.pem"), key.private_key_to_pem_pkcs8().unwrap()).unwrap();
        let config = prepare(dir.path(), "http://localhost:1", "[tls]\ncertificate = \"cert.pem\"\nkey = \"key.pem\"");
        let (address, lock) = (config.listen, Lock::take(&config).unwrap());
        let app = app::start(config, lock).unwrap();
        tokio::spawn(async { serve::serve(app, std::future::pending()).await.unwrap() });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        let connect = async |set: fn(&mut SslConnectorBuilder)| {
            tokio::task::spawn_blocking(move || {
                let mut tls = SslConnector::builder(SslMethod::tls_client()).unwrap();
                tls.set_verify(SslVerifyMode::NONE);
                tls.set_alpn_protos(b"\x02h2\x08http/1.1").unwrap();
                set(&mut tls);
                let stream = std::net::TcpStream::connect(address).unwrap();
                let mut stream = tls.build().connect("localhost", stream).map_err(|e| e.to_string())?;
                let ssl = stream.ssl();
                let made = (
                    ssl.version_str().to_owned(),
                    ssl.current_cipher().unwrap().name().to_owned(),
                    ssl.selected_alpn_protocol().map(|p| String::from_utf8_lossy(p).into_owned()),
                );
                // Something must really be readable, as TLS 1.3 fails late.
                use std::io::{Read, Write};
                stream.write_all(b"GET /healthz HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").map_err(|e| e.to_string())?;
                let mut text = String::new();
                if made.2.as_deref() != Some("h2") {
                    stream.read_to_string(&mut text).map_err(|e| e.to_string())?;
                    assert!(text.ends_with("ok") && text.to_lowercase().contains("strict-transport-security"), "{text}");
                }
                Ok::<_, String>(made)
            })
            .await
            .unwrap()
        };
        let (version, cipher, protocol) = connect(|_| {}).await.unwrap_or_else(|e| panic!("key {n}: {e}"));
        assert_eq!((&*version, &*cipher, protocol.as_deref()), ("TLSv1.3", "TLS_AES_256_GCM_SHA384", Some("h2")));
        connect(|c| c.set_alpn_protos(b"\x08http/1.1").unwrap()).await.unwrap();
        let small = connect(|c| {
            c.set_ciphersuites("TLS_AES_128_GCM_SHA256").unwrap();
            c.set_groups_list("P-384").unwrap();
            c.set_alpn_protos(b"\x08http/1.1").unwrap();
        });
        assert_eq!(small.await.unwrap().1, "TLS_AES_128_GCM_SHA256");
        assert!(connect(|c| c.set_groups_list("X25519").unwrap()).await.is_err(), "X25519");
        assert!(connect(|c| c.set_ciphersuites("TLS_CHACHA20_POLY1305_SHA256").unwrap()).await.is_err(), "ChaCha20");
        assert!(connect(|c| c.set_max_proto_version(Some(SslVersion::TLS1_2)).unwrap()).await.is_err(), "TLS 1.2");
    }
}
