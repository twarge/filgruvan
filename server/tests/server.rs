//! The whole server, over real connections.

#[path = "support/agents.rs"]
mod agents;
#[path = "support/idp.rs"]
mod idp;
#[path = "support/links.rs"]
mod links;
#[path = "support/scim.rs"]
mod scim;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use bytes::Bytes;
use filgruvan::{
    app::{self, App, Lock},
    audit, auth,
    blocks::{BLOCK, ENTRY},
    cache,
    config::Config,
    crypto::{Key, new_secret, sha256, unhex},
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
            document_reader = "reader"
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
        Self::with(|_| {}).await
    }

    async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let people: &[(&str, &[&str])] =
            &[("Ann", &["users", "admins"]), ("Bob", &["users"]), ("Eve", &["strangers"]), ("Cat", &["users", "design"]), ("Dan", &["users"])];
        let idp = Idp::start(0, people).await;
        let dir = tempfile::tempdir().unwrap();
        let mut config = prepare(dir.path(), &idp.issuer, "");
        change(&mut config);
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
        self.visit_with("", start, who).await
    }

    /// The same, in a browser that has this cookie.
    async fn visit_with(&self, cookie: &str, start: &str, who: &str) -> Answer {
        let begun = send("GET", &format!("{}{start}", self.base), &[("cookie", cookie)], "").await;
        let flow = begun.cookie("filgruvan-flow").unwrap();
        let flow = if cookie.is_empty() { flow } else { format!("{flow}; {cookie}") };
        let back = send("GET", &format!("{}&as={who}", begun.location()), &[], "").await.location();
        let back = back.replace("localhost", "127.0.0.1");
        send("GET", &back, &[("cookie", &flow)], "").await
    }

    async fn browser(&self, who: &str) -> Person<'_> {
        let answer = self.visit("/auth/login?return_to=/files", who).await;
        assert_eq!(answer.location(), "/files");
        Person { world: self, credential: ("cookie", answer.cookie("filgruvan-session").unwrap()) }
    }

    /// The same, with administration open.
    async fn administrator(&self, who: &str) -> Person<'_> {
        let person = self.browser(who).await;
        assert_eq!(person.opens("return_to=/admin", who).await, "/admin");
        person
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

    /// Without being signed in.
    async fn raw(&self, method: &str, path: &str) -> u16 {
        let headers = [("content-type", "application/json"), ("x-filgruvan", "1")];
        send(method, &format!("{}{path}", self.base), &headers, "{}").await.status
    }

    async fn post(&self, path: &str, body: &Value) -> Answer {
        let headers = [("content-type", "application/json")];
        send("POST", &format!("{}{path}", self.base), &headers, body.to_string()).await
    }

    /// The code of a link for a new cache.
    async fn cache_code(&self, name: &str) -> String {
        let made = self.administrator("ann").await.call("POST", "/api/admin/caches", json!({ "name": name })).await.ok();
        cache::link(made["link"].as_str().unwrap()).unwrap().1
    }

    async fn as_cache(&self, key: &str, path: &str, body: &Value) -> Answer {
        let headers = [("authorization", &*format!("Bearer {key}")), ("content-type", "application/json")];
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
        let earlier = move |tx: &rusqlite::Transaction| {
            tx.execute("UPDATE agents SET checked_at = checked_at - ?1", [hour])?;
            Ok(tx.execute("UPDATE sessions SET checked_at = checked_at - ?1", [hour])?)
        };
        self.app.db.run(earlier).await.unwrap();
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
    /// Goes for the passkey of `who`. Returns the page it leads back to.
    async fn opens(&self, query: &str, who: &str) -> String {
        self.world.visit_with(&self.credential.1, &format!("/auth/admin?{query}"), who).await.location()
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

/// A running cache with what it needs, and a server that knows it.
struct Office {
    world: World,
    dir: tempfile::TempDir,
    settings: cache::Settings,
    running: tokio::task::JoinHandle<Result<(), String>>,
}

const CACHE_KEY: &str = "filgruvan-the-key-of-a-cache-in-the-office";
/// Of one that has joined, but never started.
const OTHER_KEY: &str = "filgruvan-the-key-of-a-cache-somewhere-else";

impl Office {
    async fn new() -> Self {
        let world = World::new().await;
        let dir = tempfile::tempdir().unwrap();
        private(&dir.path().join("cache.key"), CACHE_KEY);
        let settings = cache::Settings {
            server: world.base.parse().unwrap(),
            listen: ([127, 0, 0, 1], free_port()).into(),
            address: None,
            data: dir.path().join("data"),
            size: 1,
            key_file: dir.path().join("cache.key"),
            store: None,
            tls: None,
            require_fips: false,
        };
        let other = json!({ "code": world.cache_code("Elsewhere").await, "address": "https://192.0.2.1:8444", "certificate": "ab".repeat(32),
            "version": "1", "held": 0, "size": 1, "sent": 0, "fetched": 0 });
        world.as_cache(OTHER_KEY, "/api/caches/join", &other).await.ok();
        assert_eq!(cache::join(&settings, &world.cache_code("Office").await).await.unwrap(), "Office");
        let running = Self::start(&settings).await;
        let office = Self { world, dir, settings, running };
        office.is_known().await;
        office
    }

    /// Waits until the server has heard that it is there.
    async fn is_known(&self) {
        let ann = self.world.administrator("ann").await;
        for _ in 0..200 {
            if !ann.get("/api/me").await.ok()["cache"].is_null() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("it hasn’t checked in");
    }

    async fn start(settings: &cache::Settings) -> tokio::task::JoinHandle<Result<(), String>> {
        let running = tokio::spawn(cache::run(settings.clone(), std::future::pending()));
        while tokio::net::TcpStream::connect(settings.listen).await.is_err() {
            assert!(!running.is_finished());
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        running
    }

    async fn restart(&mut self, change: impl FnOnce(&mut cache::Settings)) {
        self.running.abort();
        _ = (&mut self.running).await;
        while tokio::net::TcpStream::connect(self.settings.listen).await.is_ok() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        change(&mut self.settings);
        self.running = Self::start(&self.settings).await;
    }

    async fn part(&self, ticket: &str, index: u64) -> Answer {
        let url = format!("http://{}/parts/{index}", self.settings.listen);
        send("GET", &url, &[("authorization", &format!("Bearer {ticket}"))], "").await
    }

    /// As a cache asks the server.
    async fn asks(&self, key: &str, method: &str, path: &str, body: Value) -> Answer {
        let headers = [("authorization", &*format!("Bearer {key}")), ("content-type", "application/json")];
        send(method, &format!("{}/api/nearby/{path}", self.world.base), &headers, body.to_string()).await
    }

    /// As a device puts it together.
    async fn read(&self, told: &Value) -> Vec<u8> {
        let size = told["size"].as_u64().unwrap();
        let bytes = base64::prelude::BASE64_STANDARD.decode(told["key"].as_str().unwrap()).unwrap();
        let (key, id) = (Key::from_bytes(bytes.try_into().unwrap()), unhex::<16>(told["object"].as_str().unwrap()).unwrap());
        let mut data = vec![];
        for index in 0..size.div_ceil(CHUNK) {
            let sealed = self.part(told["ticket"].as_str().unwrap(), index).await;
            assert_eq!(sealed.status, 200);
            data.extend(key.open(&[&id[..], &size.to_le_bytes(), &index.to_le_bytes()].concat(), &sealed.body).unwrap());
        }
        data
    }

    fn kept(&self) -> usize {
        fs::read_dir(self.dir.path().join("data/parts")).unwrap().count()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_office_gets_a_file_from_its_cache() {
    let mut office = Office::new().await;
    let data = sample(2 * CHUNK as usize + 99);
    let (id, object) = {
        let (ann, bob) = (office.world.mac("ann").await, office.world.mac("bob").await);
        let own = ann.space("My Files").await;
        let id = ann.put(&own, "plan.bin", &data).await;
        let path = format!("/api/items/{id}/nearby");
        assert_eq!(bob.get(&path).await.status, 404);

        // Many at once, each with a ticket of its own.
        let told = futures_util::future::join_all((0..12).map(async |_| ann.get(&path).await.ok())).await;
        let read = futures_util::future::join_all(told.iter().map(|told| office.read(told))).await;
        assert!(read.iter().all(|read| *read == data));
        assert_eq!(office.kept(), 3);
        assert_eq!(told[0]["address"], format!("http://{}/", office.settings.listen));
        assert_eq!(ann.get("/api/me").await.ok()["cache"]["address"], told[0]["address"]);
        let log = log(&office.world.administrator("ann").await, "type=download").await;
        assert_eq!(log.iter().filter(|e| e["details"]["through"] == "Office").count(), 12, "{log:?}");

        // Nothing without a ticket, or past the end. What is kept is not readable.
        let ticket = told[0]["ticket"].as_str().unwrap();
        for (ticket, index, status) in [("guess", 0, 401), ("", 0, 401), (ticket, 3, 404), (ticket, u64::MAX, 404), (ticket, 2, 200)] {
            assert_eq!(office.part(ticket, index).await.status, status, "{index}");
        }
        for file in fs::read_dir(office.dir.path().join("data/parts")).unwrap() {
            let bytes = fs::read(file.unwrap().path()).unwrap();
            assert!(!data.chunks(64).any(|piece| piece.len() == 64 && bytes.windows(64).step_by(1 << 16).any(|w| w == piece)));
        }
        (id, told[0]["object"].as_str().unwrap().to_owned())
    };

    // It still has them after a restart, and gets again what was damaged.
    let sealed = office.world.app.config.storage.join("objects").join(&object[..2]).join(&object);
    let aside = office.dir.path().join("aside");
    let first = office.dir.path().join(format!("data/parts/{object}-0"));
    fs::write(&first, vec![1; fs::metadata(&first).unwrap().len() as usize]).unwrap();
    office.restart(|_| {}).await;
    let ann = office.world.mac("ann").await;
    let near = async || ann.get(&format!("/api/items/{id}/nearby")).await.ok();
    assert_eq!(office.read(&near().await).await, data);
    let told = near().await;
    fs::rename(&sealed, &aside).unwrap();
    assert_eq!(office.read(&told).await, data, "nothing is left to fetch");
    fs::rename(&aside, &sealed).unwrap();
    drop(ann);

    // With the store in reach it needs no copy.
    let storage = office.world.app.config.storage.clone();
    let empty = office.dir.path().join("empty");
    office.restart(|settings| (settings.store, settings.data) = (Some(storage), empty.clone())).await;
    let ann = office.world.mac("ann").await;
    let told = ann.get(&format!("/api/items/{id}/nearby")).await.ok();
    assert_eq!(office.read(&told).await, data);
    assert_eq!(fs::read_dir(empty.join("parts")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cache_gets_only_what_devices_asked_it_for() {
    let office = Office::new().await;
    let w = &office.world;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let own = ann.space("My Files").await;
    let folder = ann.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    let id = ann.put(&folder, "a.bin", &sample(100)).await;
    let people = ann.get("/api/people").await.ok();
    let to_bob = people.as_array().unwrap().iter().find(|p| p["name"] == "Bob").unwrap()["principal"].clone();
    let sharing = format!("/api/items/{folder}/sharing");
    ann.call("PUT", &sharing, json!({ "kind": "user", "principal": to_bob, "role": "viewer" })).await.ok();
    let near = async |who: &Person<'_>| who.get(&format!("/api/items/{id}/nearby")).await.ok();
    let show = async |key: &str, told: &Value| office.asks(key, "POST", "tickets", json!({ "ticket": told["ticket"] })).await.status;

    // Before anyone asks, it gets nothing. Another cache or a guess never does.
    let told = near(&ann).await;
    let part = format!("objects/{}/parts/0", told["object"].as_str().unwrap());
    assert_eq!(office.asks(CACHE_KEY, "GET", &part, json!({})).await.status, 404);
    assert_eq!(show("guess", &told).await, 401);
    assert_eq!(show(&CACHE_KEY.replace("key", "kez"), &told).await, 401);
    assert_eq!(w.raw("POST", "/api/nearby/tickets").await, 401);
    assert_eq!(w.raw("GET", &format!("/api/nearby/{part}")).await, 401);
    assert_eq!(show(OTHER_KEY, &told).await, 404);
    // That used it up. A ticket works once.
    assert_eq!(show(CACHE_KEY, &told).await, 404);
    let told = near(&ann).await;
    assert_eq!((show(CACHE_KEY, &told).await, show(CACHE_KEY, &told).await), (200, 404));
    assert_eq!(office.asks(CACHE_KEY, "GET", &part, json!({})).await.body.len(), 128);
    assert_eq!(office.asks(OTHER_KEY, "GET", &part, json!({})).await.status, 404);
    assert_eq!(office.asks(CACHE_KEY, "GET", &part.replace("parts/0", "parts/1"), json!({})).await.status, 404);

    // Whoever lost access or signed out since, and contents that were replaced.
    let told = near(&bob).await;
    ann.call("PUT", &sharing, json!({ "kind": "user", "principal": to_bob, "role": null })).await.ok();
    assert_eq!(bob.get(&format!("/api/items/{id}")).await.status, 404);
    assert_eq!(show(CACHE_KEY, &told).await, 404);
    let told = near(&ann).await;
    ann.upload(b"new", json!({ "item": id })).await.ok();
    assert_eq!(show(CACHE_KEY, &told).await, 404);
    let told = near(&ann).await;
    w.app.db.run(|tx| Ok(tx.execute("DELETE FROM sessions WHERE user = (SELECT id FROM users WHERE name = 'Ann')", ())?)).await.unwrap();
    assert_eq!(show(CACHE_KEY, &told).await, 404);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cache_joins_with_a_link_and_can_be_removed() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.browser("bob").await);
    let new = |name: &str| json!({ "name": name });
    assert_eq!(bob.call("POST", "/api/admin/caches", new("Mine")).await.status, 403);
    assert_eq!(bob.get("/api/admin/caches").await.status, 403);
    for name in [" ", "a\nb", &"x".repeat(101)] {
        assert_eq!(ann.call("POST", "/api/admin/caches", new(name)).await.status, 400);
    }

    // The line has a script. To look at it uses nothing up.
    let made = ann.call("POST", "/api/admin/caches", new(" Oslo ")).await.ok();
    let link = made["link"].as_str().unwrap();
    assert_eq!(made["line"], format!("curl -fsSL {link} | sh"));
    let path = link.strip_prefix("http://localhost").unwrap().split_once('/').unwrap().1;
    let code = path.strip_prefix("cache/").unwrap().to_owned();
    for _ in 0..2 {
        let script = send("GET", &format!("{}/{path}", w.base), &[], "").await;
        let text = String::from_utf8(script.body.to_vec()).unwrap();
        assert!(script.status == 200 && text.contains(&format!("link='{link}'")) && !text.contains("='@"), "{text}");
        assert!(script.headers["content-type"].to_str().unwrap().starts_with("text/plain"));
    }
    let program = send("GET", &format!("{}/{path}/program", w.base), &[], "").await;
    assert_eq!(program.body.len() as u64, fs::metadata(std::env::current_exe().unwrap()).unwrap().len());
    let wrong = send("GET", &format!("{}/cache/guess", w.base), &[], "").await;
    assert!(String::from_utf8(wrong.body.to_vec()).unwrap().contains("exit 1"));
    assert_eq!(send("GET", &format!("{}/cache/guess/program", w.base), &[], "").await.status, 404);

    // What makes no sense doesn't use it up either, but joining does.
    let here = |change: &dyn Fn(&mut Value)| {
        let mut here = json!({ "code": code, "address": "https://10.20.0.5:8444", "certificate": "ab".repeat(32),
            "version": "1", "held": 0, "size": 5, "sent": 0, "fetched": 0 });
        change(&mut here);
        here
    };
    let join = "/api/caches/join";
    for (what, value) in [("address", "http://10.20.0.5:8444"), ("address", "https://10.20.0.5/x"), ("certificate", "ab")] {
        assert_eq!(w.as_cache(CACHE_KEY, join, &here(&|here| here[what] = json!(value))).await.status, 400);
    }
    assert_eq!(w.as_cache("short", join, &here(&|_| ())).await.status, 401);
    assert_eq!(w.as_cache(CACHE_KEY, join, &here(&|here| here["code"] = json!("guess"))).await.status, 404);
    assert_eq!(w.as_cache(CACHE_KEY, "/api/caches/here", &here(&|_| ())).await.status, 401, "it hasn’t joined");
    assert_eq!(w.as_cache(CACHE_KEY, join, &here(&|_| ())).await.ok()["name"], "Oslo");
    assert_eq!(w.as_cache(OTHER_KEY, join, &here(&|_| ())).await.status, 404, "a link works once");

    // It is offered once it runs, and for as long as it is heard of.
    let near = async || ann.get("/api/me").await.ok()["cache"].clone();
    let listed = async || ann.get("/api/admin/caches").await.ok()[0].clone();
    assert!(near().await.is_null() && listed().await["seen"].is_null());
    let check_in = async |change: &dyn Fn(&mut Value)| w.as_cache(CACHE_KEY, "/api/caches/here", &here(change)).await.ok();
    check_in(&|here| here["held"] = json!(3)).await;
    assert_eq!(near().await, json!({ "address": "https://10.20.0.5:8444/", "certificate": "ab".repeat(32) }));
    let now = listed().await;
    assert_eq!((&now["name"], &now["is_there"], &now["held"], &now["by"]), (&json!("Oslo"), &json!(true), &json!(3), &json!("Ann")));
    assert_eq!(now["offices"], json!(["127.0.0.1/32"]));
    let later = |ms: i64| {
        let query = "UPDATE caches SET seen_at = seen_at - ?1, networks = replace(networks, '127.0.0.1/32', '192.0.2.1/32')";
        w.app.db.run(move |tx| Ok(tx.execute(query, [ms])?))
    };
    later(0).await.unwrap();
    assert!(near().await.is_null(), "that is another office");
    check_in(&|here| here["address"] = json!("https://10.20.0.6:8444")).await;
    assert_eq!(near().await["address"], "https://10.20.0.6:8444/");
    check_in(&|here| here["address"] = json!("https://10.20.0.6:8444")).await;
    w.app.db.run(|tx| Ok(tx.execute("UPDATE caches SET seen_at = seen_at - 16 * 60000", ())?)).await.unwrap();
    assert!(near().await.is_null() && listed().await["is_there"] == false);

    // The same machine once more is still one cache.
    let again = w.cache_code("Bergen").await;
    w.as_cache(CACHE_KEY, join, &here(&|here| here["code"] = json!(again))).await.ok();
    let all = ann.get("/api/admin/caches").await.ok();
    assert_eq!((all.as_array().unwrap().len(), &all[0]["name"]), (1, &json!("Bergen")));
    check_in(&|_| ()).await;

    // Once removed it gets nothing.
    let one = format!("/api/admin/caches/{}", all[0]["id"].as_str().unwrap());
    assert_eq!(bob.call("DELETE", &one, json!({})).await.status, 403);
    ann.call("DELETE", &one, json!({})).await.ok();
    assert_eq!(ann.call("DELETE", &one, json!({})).await.status, 404);
    assert_eq!(w.as_cache(CACHE_KEY, "/api/caches/here", &here(&|_| ())).await.status, 401);
    assert!(near().await.is_null());

    // An hour is too late, and so is a link from someone who isn't an administrator any more.
    let from_ann = w.cache_code("Late").await;
    w.app.db.run(|tx| Ok(tx.execute("UPDATE users SET is_admin = 0 WHERE name = 'Ann'", ())?)).await.unwrap();
    assert_eq!(w.as_cache(CACHE_KEY, join, &here(&|here| here["code"] = json!(from_ann))).await.status, 404);
    w.app.db.run(|tx| Ok(tx.execute("UPDATE users SET is_admin = 1 WHERE name = 'Ann'", ())?)).await.unwrap();

    let kinds: Vec<_> = log(&ann, "type=add_cache,change_cache,remove_cache").await.iter().map(|e| e["type"].as_str().unwrap().to_owned()).collect();
    assert_eq!(kinds, ["add_cache", "change_cache", "add_cache", "remove_cache"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_says_what_it_is_made_of() {
    let w = World::new().await;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let own = ann.space("My Files").await;
    let data = sample(CHUNK as usize + 3 * BLOCK + 99);
    let id = ann.put(&own, "plan.bin", &data).await;
    let path = format!("/api/items/{id}/blocks");
    // Many at once, and it is made only once.
    let answers = futures_util::future::join_all((0..20).map(|_| ann.get(&path))).await;
    for answer in &answers {
        assert_eq!((answer.status, answer.body.len()), (200, 68 * ENTRY));
        assert!(data.chunks(BLOCK).zip(answer.body.chunks(ENTRY)).all(|(block, entry)| sha256(block) == entry[4..]));
    }
    let count = async |sql: &'static str| w.app.db.run(move |tx| Ok(tx.query_row(sql, (), |r| r.get::<_, i64>(0))?)).await.unwrap();
    assert_eq!((count("SELECT count(*) FROM blocks").await, count("SELECT count(*) FROM objects").await), (1, 2));
    let content = ann.get(&format!("/api/items/{id}/content")).await;
    for (name, of) in [("x-filgruvan-revision", "x-filgruvan-revision"), ("x-filgruvan-object", "etag")] {
        assert_eq!(answers[0].headers[name], content.headers[of].to_str().unwrap().trim_matches('"'));
    }
    assert_eq!(bob.get(&path).await.status, 404);
    // The list and the pieces fetched after it are one entry.
    ann.raw("GET", &format!("/api/items/{id}/content"), &[("range", "bytes=0-9")], "").await;
    let log = log(&w.administrator("ann").await, "type=download").await;
    assert_eq!(log.iter().map(|e| e["details"]["part"].clone()).collect::<Vec<_>>(), [json!("changes"), Value::Null], "{log:?}");

    // Also of a file in a package. The package as such has none.
    let upload = ann.call("POST", "/api/uploads", json!({ "size": data.len() })).await.ok()["id"].as_str().unwrap().to_owned();
    for (i, part) in data.chunks(CHUNK as usize).enumerate() {
        ann.raw("PUT", &format!("/api/uploads/{upload}/parts/{i}"), &[], part.to_vec()).await.ok();
    }
    let object = ann.call("POST", &format!("/api/uploads/{upload}/finish"), json!({})).await.ok()["id"].as_str().unwrap().to_owned();
    let entries = json!([{ "path": "a", "kind": "file", "object": object }]);
    let save = json!({ "key": "k".repeat(32), "parent": own, "name": "c.rtfd", "entries": entries });
    let package = ann.call("POST", "/api/packages", save).await.ok()["item"]["id"].as_str().unwrap().to_owned();
    assert_eq!(ann.get(&format!("/api/items/{package}/blocks")).await.status, 400);
    assert_eq!(ann.get(&format!("/api/items/{package}/blocks?object={object}")).await.body, answers[0].body);
    assert_eq!(ann.get(&format!("/api/items/{id}/blocks?object={object}")).await.status, 404, "it isn’t in this one");

    // They go when the contents do.
    w.app.tidy().await.unwrap();
    assert_eq!(ann.get(&path).await.status, 200);
    for item in [&id, &package] {
        ann.call("DELETE", &format!("/api/items/{item}?for_good=true"), json!({})).await.ok();
    }
    w.app.db.run(|tx| Ok(tx.execute("UPDATE objects SET dropped_at = 1 WHERE dropped_at IS NOT NULL", ())?)).await.unwrap();
    for _ in 0..2 {
        w.app.tidy().await.unwrap();
    }
    assert_eq!(count("SELECT count(*) FROM objects").await, 0, "something was left behind");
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
    let ann = w.administrator("ann").await;
    let me = ann.get("/api/me").await.ok();
    assert_eq!((&me["user"]["name"], &me["user"]["is_admin"]), (&json!("Ann"), &json!(true)));
    let bob = w.mac("bob").await;
    let me = bob.get("/api/me").await.ok();
    assert_eq!(me["user"]["name"], "Bob");
    assert_eq!(me["desktop_and_documents"], json!({ "offer": "off", "folder": bob.space("My Files").await }));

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

/// For a computer without a browser: the code is read on another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_code_can_be_typed_in() {
    let w = World::new().await;
    let challenge = B64.encode(sha256(b"its own verifier"));
    let start = format!("/auth/device?name=%3Cb%3Enas%20%7Bcode%7D&state=s&challenge={challenge}&show=1");
    let page = w.visit(&start, "ann").await;
    assert_eq!(page.status, 200);
    assert!(page.headers["content-type"].to_str().unwrap().starts_with("text/html") && page.headers["cache-control"] == "no-store");
    assert_eq!(page.cookie("filgruvan-session"), None, "the browser itself isn’t signed in");
    let text = String::from_utf8(page.body.to_vec()).unwrap();
    assert!(text.contains("“&lt;b&gt;nas {code}”"), "{text}");
    let code = text.split("class=\"code\">").nth(1).unwrap().split('<').next().unwrap().replace('-', "");
    assert!(code.len() == 12 && code.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()), "{code}");
    let collect = |verifier: &str| json!({ "code": code, "verifier": verifier });
    let done = w.post("/auth/device/token", &collect("its own verifier")).await.ok();
    assert_eq!(done["user"]["name"], "Ann");
    assert_eq!(w.post("/auth/device/token", &collect("its own verifier")).await.status, 401, "it works once");
    // Without it, everything is as it was.
    let answer = w.visit(&start.replace("&show=1", ""), "ann").await;
    assert!(answer.location().starts_with("filgruvan://signed-in?code="));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_site_cannot_use_a_browsers_cookie() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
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
async fn overlapping_part_retries_cannot_replace_the_receipted_bytes() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let upload = ann.call("POST", "/api/uploads", json!({ "size": 3 })).await.ok();
    let id = upload["id"].as_str().unwrap();
    let path = format!("/api/uploads/{id}/parts/0");
    let put = |body: &'static str| ann.raw("PUT", &path, &[], body);
    let (a, b) = tokio::join!(put("one"), put("two"));
    let winner = match (a.status, b.status) {
        (200, 409) => "one",
        (409, 200) => "two",
        other => panic!("expected one accepted part, got {other:?}"),
    };
    let (a, b) = tokio::join!(put(winner), put(winner));
    a.ok();
    b.ok();
    ann.call("POST", &format!("/api/uploads/{id}/finish"), json!({})).await.ok();
    assert_eq!(w.app.store.open(id).unwrap().read_chunk(0).unwrap(), winner.as_bytes());
}

#[tokio::test(flavor = "multi_thread")]
async fn multipart_verification_rejects_damaged_or_mismatched_middle_parts() {
    use std::os::unix::fs::FileExt;
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let upload = ann.call("POST", "/api/uploads", json!({ "size": CHUNK * 2 + 1 })).await.ok();
    let id = upload["id"].as_str().unwrap();
    let url = format!("/api/uploads/{id}");
    let finish = format!("{url}/finish");
    let part = async |i: u64| {
        let bytes = vec![i as u8; if i == 2 { 1 } else { CHUNK as usize }];
        ann.raw("PUT", &format!("{url}/parts/{i}"), &[], bytes).await.ok();
    };
    part(0).await;
    part(1).await;
    part(2).await;
    let file = fs::OpenOptions::new().write(true).open(w.app.store.root().join("incoming").join(id)).unwrap();
    file.write_all_at(&[0; 4096], CHUNK + CHUNK / 2).unwrap();
    drop(file);
    for attempt in 0..2 {
        // What was read back when it came is only in doubt after a restart.
        w.app.forget_checks(id);
        let answer = ann.call("POST", &finish, json!({})).await;
        assert_eq!((answer.status, answer.code()), (409, "part_damaged".into()));
        assert!(!w.app.store.is_committed(id));
        assert_eq!(ann.get(&url).await.ok()["received"], json!([0, 2]));
        part(1).await;
        if attempt == 0 {
            // Valid stored bytes but a different payload than the receipt.
            w.app.store.resume(id).unwrap().write_chunk(1, &vec![7; CHUNK as usize]).unwrap();
        }
    }
    // Simulate interruption between rename and the database update.
    w.app.forget_checks(id);
    w.app.store.commit(w.app.store.resume(id).unwrap(), id).unwrap();
    ann.call("POST", &finish, json!({})).await.ok();
    assert_eq!(w.app.store.open(id).unwrap().read_chunk(1).unwrap(), vec![1; CHUNK as usize]);
}

/// A client gives up on an answer after a minute, and asks again. The check of
/// a large file has to get further each time, not start over.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_goes_on_where_an_earlier_try_ended() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let upload = ann.call("POST", "/api/uploads", json!({ "size": CHUNK * 2 + 1 })).await.ok();
    let id = upload["id"].as_str().unwrap();
    let checked = || (0..3).filter(|part| w.app.is_checked(id, *part)).collect::<Vec<u64>>();
    for i in [2, 0, 1] {
        let bytes = vec![i as u8; if i == 2 { 1 } else { CHUNK as usize }];
        ann.raw("PUT", &format!("/api/uploads/{id}/parts/{i}"), &[], bytes).await.ok();
    }
    assert_eq!(checked(), [0, 1, 2], "each when it came");
    w.app.forget_checks(id);
    w.app.store.resume(id).unwrap().write_chunk(1, &vec![7; CHUNK as usize]).unwrap();
    let finish = format!("/api/uploads/{id}/finish");
    assert_eq!(ann.call("POST", &finish, json!({})).await.code(), "part_damaged");
    assert_eq!(checked(), [0], "up to where it ended");
    // Not read again: this would be found.
    w.app.store.resume(id).unwrap().write_chunk(0, &vec![7; CHUNK as usize]).unwrap();
    ann.raw("PUT", &format!("/api/uploads/{id}/parts/1"), &[], vec![1; CHUNK as usize]).await.ok();
    ann.call("POST", &finish, json!({})).await.ok();
    assert_eq!(checked(), [0; 0], "nothing stays behind");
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
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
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
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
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
    let log = log(&ann, "category=people&newest_first=true").await;
    assert_eq!((&log[0]["type"], &log[0]["summary"]), (&json!("delete_user"), &json!("Bob")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logo_of_ones_own() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let logo = async |who: &Person<'_>| who.get("/api/me").await.ok()["logo"].clone();
    assert_eq!(logo(&bob).await, json!({ "light": null, "dark": null }));
    assert_eq!(bob.get("/api/logo/light").await.status, 404);

    let svg = "<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>";
    let now = ann.raw("PUT", "/api/admin/logo/light", &[], svg).await.ok();
    assert!(now["light"].is_string() && now["dark"].is_null());
    assert_eq!(logo(&bob).await, now);
    let shown = bob.get("/api/logo/light").await;
    assert_eq!((shown.status, &shown.body[..]), (200, svg.as_bytes()));
    assert_eq!(shown.headers["content-type"], "image/svg+xml");
    assert_eq!(shown.headers["x-content-type-options"], "nosniff");
    let policy = shown.headers["content-security-policy"].to_str().unwrap();
    assert!(policy.contains("sandbox") && !policy.contains("script"), "{policy}");
    assert_eq!(w.raw("GET", "/api/logo/light").await, 401);

    // Another one has another tag. What isn't a picture changes nothing.
    let png = [b"\x89PNG\r\n\x1a\n".to_vec(), sample(1000)].concat();
    let next = ann.raw("PUT", "/api/admin/logo/light", &[], png.clone()).await.ok();
    assert_ne!(next["light"], now["light"]);
    ann.raw("PUT", "/api/admin/logo/dark", &[], svg).await.ok();
    let large = [&png[..], &sample(1 << 20)].concat();
    for wrong in [b"<html></html>".to_vec(), vec![], large] {
        let answer = ann.raw("PUT", "/api/admin/logo/light", &[], wrong).await;
        assert_eq!((answer.status, answer.code()), (400, "invalid".into()));
    }
    assert_eq!(ann.raw("PUT", "/api/admin/logo/blue", &[], svg).await.status, 400);
    assert_eq!(bob.get("/api/logo/light").await.body[..], png[..]);

    ann.call("DELETE", "/api/admin/logo/light", json!({})).await.ok();
    assert_eq!(logo(&bob).await, json!({ "light": null, "dark": now["light"] }));
    assert_eq!(bob.get("/api/logo/light").await.status, 404);
    let log = log(&ann, "category=server&newest_first=true").await;
    assert_eq!((&log[0]["type"], &log[0]["summary"]), (&json!("remove_logo"), &json!("light")));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_server_names_its_drive() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let name = async |who: &Person<'_>| who.get("/api/me").await.ok()["drive_name"].clone();
    let usual = name(&bob).await;
    assert!(usual.as_str().is_some_and(|usual| !usual.is_empty()));

    let set = async |who: &Person<'_>, name: Value| who.call("PUT", "/api/admin/drive-name", json!({ "name": name })).await;
    assert_eq!(set(&ann, json!(" Mine ")).await.ok(), json!({ "drive_name": "Mine" }));
    assert_eq!(name(&bob).await, "Mine");
    assert_eq!(set(&bob, json!("Bob’s")).await.status, 403);
    for wrong in ["", "a/b", "a:b", "a\nb"] {
        assert_eq!(set(&ann, json!(wrong)).await.status, 400, "{wrong}");
    }
    // The same again is no change.
    set(&ann, json!("Mine")).await.ok();
    assert_eq!(set(&ann, json!(null)).await.ok()["drive_name"], usual);
    assert_eq!(name(&bob).await, usual);
    let log = log(&ann, "type=name_drive").await;
    let log: Vec<_> = log.iter().map(|e| (&e["details"]["was"], &e["details"]["name"])).collect();
    assert_eq!(log, [(&usual, &json!("Mine")), (&json!("Mine"), &usual)]);
}

/// The paths of all routes in these files.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really";

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_stays_with_its_contents() {
    let w = World::new().await;
    let ann = w.mac("ann").await;
    let own = ann.space("My Files").await;
    let small = async |data: &'static [u8]| ann.raw("POST", "/api/uploads/small", &[], data).await.ok()["id"].as_str().unwrap().to_owned();
    let objects = async || w.app.db.run(|tx| Ok(tx.query_row("SELECT count(*) FROM objects", (), |r| r.get::<_, i64>(0))?)).await.unwrap();
    let id_of = |answer: &Value| answer["item"]["id"].as_str().unwrap().to_owned();
    let jpeg: &[u8] = b"\xff\xd8\xff\xe0 one";

    // With the save.
    let made = ann.upload(b"one", json!({ "parent": own, "name": "a.bin", "picture": small(jpeg).await })).await.ok();
    let file = id_of(&made);
    assert_eq!(made["item"]["picture"], true);
    let path = format!("/api/items/{file}/picture");
    let answer = ann.get(&path).await;
    assert_eq!((answer.status, &answer.body[..]), (200, jpeg));
    assert_eq!(answer.headers["content-type"], "image/jpeg");
    let tag = answer.headers["etag"].to_str().unwrap().to_owned();
    assert_eq!(ann.raw("GET", &path, &[("if-none-match", &tag)], "").await.status, 304);
    // The first one stays.
    let revision = made["item"]["content_rev"].as_i64().unwrap();
    ann.raw("PUT", &format!("{path}?revision={revision}"), &[], PNG).await.ok();
    assert_eq!(&ann.get(&path).await.body[..], jpeg);

    // New contents have none, until someone sends one for just those.
    let saved = ann.upload(b"two", json!({ "item": file, "base": revision })).await.ok();
    assert!(saved["item"].get("picture").is_none());
    assert_eq!(ann.get(&path).await.status, 204);
    ann.raw("PUT", &format!("{path}?revision={revision}"), &[], PNG).await.ok();
    assert_eq!(ann.get(&path).await.status, 204, "it was of the old contents");
    let revision = saved["item"]["content_rev"].as_i64().unwrap();
    ann.raw("PUT", &format!("{path}?revision={revision}"), &[], PNG).await.ok();
    assert_eq!(&ann.get(&path).await.body[..], PNG);
    // The old version still has its own, also when it comes back.
    let versions = ann.get(&format!("/api/items/{file}/versions")).await.ok();
    let old = versions[1]["id"].as_str().unwrap().to_owned();
    assert_eq!(&ann.get(&format!("{path}?version={old}")).await.body[..], jpeg);
    ann.call("POST", &format!("/api/items/{file}/versions/{old}/restore"), json!({})).await.ok();
    assert_eq!(&ann.get(&path).await.body[..], jpeg);

    // A picture that can't be used is no reason not to save.
    for picture in ["0".repeat(32), small(b"").await] {
        let made = ann.upload(b"x", json!({ "parent": own, "name": "b", "on_conflict": "rename", "picture": picture })).await.ok();
        assert_eq!(ann.get(&format!("/api/items/{}/picture", id_of(&made))).await.status, 204);
    }
    for bad in [&b"<svg/>"[..], b""] {
        assert_eq!(ann.raw("PUT", &format!("{path}?revision=1"), &[], bad).await.status, 400);
    }
    // A package has one too.
    let entries = json!([{ "path": "a", "kind": "file", "object": small(b"a").await }]);
    let save = json!({ "key": "k".repeat(32), "parent": own, "name": "c.rtfd", "entries": entries, "picture": small(PNG).await });
    let package = id_of(&ann.call("POST", "/api/packages", save).await.ok());
    assert_eq!(&ann.get(&format!("/api/items/{package}/picture")).await.body[..], PNG);

    // They go when the contents do, and only then.
    w.app.tidy().await.unwrap();
    assert_eq!(&ann.get(&format!("{path}?version={old}")).await.body[..], jpeg);
    for item in ann.get(&format!("/api/items/{own}/children")).await.ok()["items"].as_array().unwrap() {
        ann.call("DELETE", &format!("/api/items/{}?for_good=true", item["id"].as_str().unwrap()), json!({})).await.ok();
    }
    w.app.db.run(|tx| Ok(tx.execute("UPDATE objects SET dropped_at = 1 WHERE dropped_at IS NOT NULL", ())?)).await.unwrap();
    for _ in 0..2 {
        w.app.tidy().await.unwrap();
    }
    assert_eq!(objects().await, 0, "something was left behind");
}

/// What files say, as the reader takes it out and people look for it.
#[tokio::test(flavor = "multi_thread")]
async fn files_are_found_by_what_they_say() {
    let w = World::new().await;
    let (ann, bob) = (w.mac("ann").await, w.mac("bob").await);
    let own = ann.space("My Files").await;
    // The index follows a moment later.
    let find = async |who: &Person<'_>, asked: &str, many: usize| {
        for _ in 0..200 {
            let found = who.get(&format!("/api/search/text?lines=true&q={asked}")).await.ok();
            if found["complete"] == true && found["found"].as_array().unwrap().len() == many {
                return found["found"].clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("“{asked}” isn't found {many} times");
    };
    let admin = w.administrator("ann").await;
    let waiting = async || admin.get("/api/admin/overview").await.ok()["texts"].clone();

    // Plain text needs no reader, and data never counts.
    let file = ann.put(&own, "Contract.RTF", br"{\rtf1 The merger with Nordvik closes in May.}").await;
    let note = ann.put(&own, "note.txt", "Lunch with Nordvik on Friday".as_bytes()).await;
    ann.put(&own, "data.txt", b"1.5, 2.5, 3.5, nordvik, 4.5, 5.5, 6.5, 7.5, 8.5, 9.5, 10.5").await;
    ann.put(&own, "code.rs", b"let nordvik = lunch();").await;
    let found = find(&ann, "nordvik", 1).await;
    assert_eq!((&found[0]["id"], &found[0]["line"]), (&json!(note), &json!(["Lunch with ", "Nordvik", " on Friday"])));
    let mut told = waiting().await;
    for _ in 0..100 {
        if told["trouble"].is_string() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        told = waiting().await;
    }
    assert!(told["waiting"] == 1 && told["trouble"].is_string(), "{told}");

    // Once there is one, it reads what waited too. One document is too much for it.
    let listener = std::os::unix::net::UnixListener::bind(&w.app.config.document_reader).unwrap();
    std::thread::spawn(move || {
        for mut asked in listener.incoming().flatten() {
            use std::io::{Read, Write};
            let mut size = vec![];
            while size.last() != Some(&b'\n') {
                size.push((&asked).bytes().next().unwrap().unwrap());
            }
            let mut document = vec![0; std::str::from_utf8(&size).unwrap().trim().parse().unwrap()];
            asked.read_exact(&mut document).unwrap();
            if document.starts_with(b"%PDF") {
                // How the server tries whether others can be read. Not every machine has what it takes.
                asked.write_all(b"read 10\nEverything").unwrap();
            } else if !document.ends_with(b"crash") {
                filgruvan::reader::answer(&[size, document].concat()[..], asked).unwrap();
            }
        }
    });
    ann.put(&own, "bad.pdf", b"crash").await;
    ann.put(&own, "other.docx", br"{\rtf1 Nothing of note}").await;
    find(&ann, "nordvik", 2).await;
    find(&ann, "nordv%20merg", 1).await;
    find(&bob, "nordvik", 0).await;
    let told = waiting().await;
    assert!(told["waiting"] == 0 && told["trouble"].is_null() && told["read"] == 3, "{told}");
    // No line for Finder.
    assert!(ann.get("/api/search/text?q=merger").await.ok()["found"][0].get("line").is_none());

    // Nothing of it can be read on the server's disk or the NAS.
    let mut folders = vec![w.dir.path().to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else if entry.file_type().unwrap().is_file() {
                let data = fs::read(entry.path()).unwrap().to_ascii_lowercase();
                assert!(!data.windows(7).any(|part| part == b"nordvik"), "{:?}", entry.path());
            }
        }
    }

    // Not in the trash, nor in a folder that is there.
    let folder = ann.call("POST", "/api/folders", json!({ "parent": own, "name": "F" })).await.ok()["id"].clone();
    ann.call("PATCH", &format!("/api/items/{file}"), json!({ "parent": folder })).await.ok();
    let trash = async |on: bool| {
        let path = format!("/api/items/{}", folder.as_str().unwrap());
        let now = ann.get(&path).await.ok();
        ann.call("PATCH", &path, json!({ "trashed": on, "base": now["content_rev"], "seen": now["meta_rev"] })).await.ok()
    };
    trash(true).await;
    find(&ann, "merger", 0).await;
    trash(false).await;
    find(&ann, "merger", 1).await;

    // Whoever it is shared with, for as long as that is so.
    let people = ann.get("/api/people").await.ok();
    let bobs = people.as_array().unwrap().iter().find(|p| p["name"] == "Bob").unwrap()["principal"].clone();
    let share = format!("/api/items/{}/sharing", folder.as_str().unwrap());
    let with = |role: Value| json!({ "kind": "user", "principal": bobs, "role": role });
    ann.call("PUT", &share, with(json!("viewer"))).await.ok();
    find(&bob, "merger", 1).await;
    ann.call("PUT", &share, with(json!(null))).await.ok();
    find(&bob, "merger", 0).await;

    // New contents say something else. The old ones still say it when they come back.
    let revision = ann.get(&format!("/api/items/{file}")).await.ok()["content_rev"].clone();
    ann.upload(br"{\rtf1 It was called off.}", json!({ "item": file, "base": revision })).await.ok();
    find(&ann, "merger", 0).await;
    find(&ann, "called", 1).await;
    let old = ann.get(&format!("/api/items/{file}/versions")).await.ok()[1]["id"].as_str().unwrap().to_owned();
    ann.call("POST", &format!("/api/items/{file}/versions/{old}/restore"), json!({})).await.ok();
    find(&ann, "merger", 1).await;

    // A text goes when its contents do.
    let texts = async || w.app.db.run(|tx| Ok(tx.query_row("SELECT count(*) FROM texts", (), |r| r.get::<_, i64>(0))?)).await.unwrap();
    assert_eq!(texts().await, 4);
    for item in ann.get(&format!("/api/items/{own}/children")).await.ok()["items"].as_array().unwrap() {
        ann.call("DELETE", &format!("/api/items/{}?for_good=true", item["id"].as_str().unwrap()), json!({})).await.ok();
    }
    find(&ann, "nordvik", 0).await;
    w.app.db.run(|tx| Ok(tx.execute("UPDATE objects SET dropped_at = 1 WHERE dropped_at IS NOT NULL", ())?)).await.unwrap();
    for _ in 0..2 {
        w.app.tidy().await.unwrap();
    }
    let objects = w.app.db.run(|tx| Ok(tx.query_row("SELECT count(*) FROM objects", (), |r| r.get::<_, i64>(0))?)).await.unwrap();
    assert_eq!((texts().await, objects), (0, 0), "something was left behind");
}

fn routes(files: &[&str]) -> std::collections::BTreeSet<String> {
    let paths = files.iter().flat_map(|text| text.split("route(\"").skip(1));
    paths.map(|rest| rest.split('"').next().unwrap().to_owned()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_can_let_viewers_see_the_past() {
    for past in [false, true] {
        let w = World::with(|config| config.viewers_see_past = past).await;
        let (ann, cat) = (w.administrator("ann").await, w.browser("cat").await);
        let own = ann.space("My Files").await;
        let made = ann.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok();
        let plans = made["id"].as_str().unwrap();
        let (file, binned) = (ann.put(plans, "a.txt", b"first").await, ann.put(plans, "b.txt", b"x").await);
        ann.upload(b"second", json!({ "item": file })).await.ok();
        let b = ann.get(&format!("/api/items/{binned}")).await.ok();
        let away = json!({ "trashed": true, "base": b["content_rev"], "seen": b["meta_rev"] });
        ann.call("PATCH", &format!("/api/items/{binned}"), away).await.ok();
        let old = ann.get(&format!("/api/items/{file}/versions")).await.ok()[1]["id"].as_str().unwrap().to_owned();
        let people = ann.get("/api/people?q=Cat").await.ok();
        let to = json!({ "kind": "user", "principal": people[0]["principal"], "role": "viewer" });
        ann.call("PUT", &format!("/api/items/{plans}/sharing"), to).await.ok();
        // It is only said if not, as older apps take it for granted.
        let seen = cat.get(&format!("/api/items/{file}")).await.ok();
        assert_eq!(seen["past"], if past { json!(null) } else { json!(false) });
        let answer = cat.get(&format!("/api/items/{file}/content?version={old}")).await;
        assert_eq!((answer.status, &answer.body[..] == b"first"), (if past { 200 } else { 403 }, past));
        assert_eq!(cat.get(&format!("/api/items/{file}/content")).await.body, "second");
        // What was deleted before it was shared shows to nobody new, see `docs/sharing.md`.
        let b = ann.put(plans, "c.txt", b"x").await;
        let c = ann.get(&format!("/api/items/{b}")).await.ok();
        let away = json!({ "trashed": true, "base": c["content_rev"], "seen": c["meta_rev"] });
        ann.call("PATCH", &format!("/api/items/{b}"), away).await.ok();
        assert_eq!(cat.get("/api/trash?all=true").await.ok().as_array().unwrap().len(), usize::from(past));
        assert_eq!(cat.get(&format!("/api/items/{b}/content")).await.status, if past { 200 } else { 404 });
    }
}

/// Every route that names an item, for someone with each kind of access.
#[tokio::test(flavor = "multi_thread")]
async fn each_route_asks_who_may() {
    let w = World::new().await;
    let mut here = json!({ "code": w.cache_code("Office").await, "address": "http://127.0.0.1:9", "certificate": "", "version": "1",
        "held": 0, "size": 1, "sent": 0, "fetched": 0 });
    for path in ["/api/caches/join", "/api/caches/here"] {
        w.as_cache(CACHE_KEY, path, &here).await.ok();
        here["code"] = json!(null);
    }
    // Bob's folder. Ann is an administrator, whom that gives no access; Dan has
    // none either, Cat may view and Eve change.
    w.idp.people.lock().unwrap().get_mut("eve").unwrap().groups = vec!["users".into()];
    let (admin, owner, viewer) = (w.administrator("ann").await, w.mac("bob").await, w.browser("cat").await);
    let (outsider, editor) = (w.browser("dan").await, w.mac("eve").await);
    let own = owner.space("My Files").await;
    let folder = async |parent: &str, name: &str| {
        let made = owner.call("POST", "/api/folders", json!({ "parent": parent, "name": name })).await.ok();
        made["id"].as_str().unwrap().to_owned()
    };
    let private = folder(&own, "Private").await;
    let plans = folder(&private, "Plans").await;
    let small = async |who: &Person<'_>| who.raw("POST", "/api/uploads/small", &[], "x").await.ok()["id"].as_str().unwrap().to_owned();
    let fork = small(&owner).await;
    let done = owner.upload(b"first", json!({ "parent": plans, "name": "secret.txt", "fork": fork })).await.ok();
    let (file, fork) = (done["item"]["id"].as_str().unwrap().to_owned(), small(&owner).await);
    owner.upload(b"second", json!({ "item": file, "fork": fork })).await.ok();
    let object = small(&owner).await;
    let entries = json!([{ "path": "a", "kind": "file", "object": object }]);
    let save = json!({ "key": "k".repeat(32), "parent": plans, "name": "secret.rtfd", "entries": entries });
    let package = owner.call("POST", "/api/packages", save).await.ok()["item"]["id"].as_str().unwrap().to_owned();
    let share = format!("/api/items/{plans}/sharing");
    let people = owner.get("/api/people").await.ok();
    let id_of = |name: &str| people.as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["principal"].clone();
    for (name, role) in [("Cat", "viewer"), ("Eve", "editor")] {
        owner.call("PUT", &share, json!({ "kind": "user", "principal": id_of(name), "role": role })).await.ok();
    }
    let versions = owner.get(&format!("/api/items/{file}/versions")).await.ok();
    let old = versions[1]["id"].as_str().unwrap().to_owned();
    let now = filgruvan::db::now();

    // What each may do: view, change, or neither for the folder's owner only.
    const VIEW: [u16; 4] = [404, 404, 200, 200];
    // Only who may change it sees its past, unless the server is set otherwise.
    const PAST: [u16; 4] = [404, 404, 403, 200];
    const CHANGE: [u16; 4] = [404, 404, 403, 200];
    const OWN: [u16; 4] = [404, 404, 403, 403];
    let none = || json!({});
    let patch = |p: Value| p;
    let to_dan = json!({ "kind": "user", "principal": id_of("Dan"), "role": "viewer" });
    let asked: Vec<(&str, &str, String, Value, [u16; 4])> = vec![
        ("GET", "/api/items/{id}", file.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/children", plans.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/content", file.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/content", format!("{file}/content?version={old}"), none(), PAST),
        ("GET", "/api/items/{id}/content", package.clone(), none(), VIEW),
        // Too small for a list.
        ("GET", "/api/items/{id}/blocks", file.clone(), none(), [404, 404, 204, 204]),
        ("GET", "/api/items/{id}/blocks", format!("{package}/blocks?object={object}"), none(), [404, 404, 204, 204]),
        ("GET", "/api/items/{id}/nearby", file.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/nearby", format!("{package}/nearby?object={object}"), none(), VIEW),
        ("GET", "/api/items/{id}/fork", file.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/picture", file.clone(), none(), [404, 404, 204, 204]),
        ("GET", "/api/items/{id}/picture", format!("{file}/picture?version={old}"), none(), [404, 404, 403, 204]),
        ("GET", "/api/items/{id}/manifest", package.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/parts/{object}", format!("{package}/parts/{object}"), none(), VIEW),
        ("GET", "/api/items/{id}/timeline", file.clone(), none(), PAST),
        ("GET", "/api/items/{id}/versions", file.clone(), none(), PAST),
        ("GET", "/api/items/{id}/sharing", plans.clone(), none(), VIEW),
        ("GET", "/api/items/{id}/public-links", plans.clone(), none(), OWN),
        ("POST", "/api/items/{id}/public-links", plans.clone(), none(), OWN),
        ("POST", "/api/items/{id}/public-links", file.clone(), none(), OWN),
        ("PUT", "/api/items/{id}/keep", plans.clone(), json!({ "keep": true }), VIEW),
        ("PUT", "/api/items/{id}/keep", private.clone(), json!({ "keep": true }), [404; 4]),
        ("GET", "/api/history/{id}", format!("{plans}?at={now}"), none(), PAST),
        ("GET", "/api/history/{id}/moments", plans.clone(), none(), PAST),
        ("POST", "/api/uploads/known", String::new(), json!({ "hashes": [], "item": package }), VIEW),
        ("POST", "/api/items/{id}/versions/{version}/restore", format!("{file}/versions/{old}/restore"), none(), CHANGE),
        ("POST", "/api/history/{id}/restore", format!("{plans}/restore"), json!({ "at": now, "items": [file] }), CHANGE),
        ("POST", "/api/folders", String::new(), json!({ "parent": plans, "name": "new" }), CHANGE),
        ("POST", "/api/links", String::new(), json!({ "parent": plans, "name": "link", "target": "x" }), CHANGE),
        ("PATCH", "/api/items/{id}", file.clone(), patch(json!({ "name": "renamed.txt" })), CHANGE),
        ("PATCH", "/api/items/{id}", file.clone(), patch(json!({ "trashed": true })), CHANGE),
        // In the trash, it doesn't exist for who may only view.
        ("PATCH", "/api/items/{id}", file.clone(), patch(json!({ "trashed": false })), [404, 404, 404, 200]),
        ("PATCH", "/api/items/{id}", plans.clone(), patch(json!({ "name": "Budget" })), CHANGE),
        ("PATCH", "/api/items/{id}", plans.clone(), patch(json!({ "trashed": true })), OWN),
        ("PATCH", "/api/items/{id}", private.clone(), patch(json!({ "name": "x" })), [404; 4]),
        // Whoever may change it can label it. Taking that away is for its owner.
        ("PUT", "/api/items/{id}/label", plans.clone(), json!({ "label": "CUI" }), CHANGE),
        ("PUT", "/api/items/{id}/label", plans.clone(), json!({ "label": null }), OWN),
        ("PUT", "/api/items/{id}/label", private.clone(), json!({ "label": "CUI" }), [404; 4]),
        ("DELETE", "/api/items/{id}", plans.clone(), none(), OWN),
        ("PUT", "/api/items/{id}/sharing", plans.clone(), to_dan, OWN),
        ("PUT", "/api/items/{id}/sharing", private.clone(), json!({ "kind": "user", "principal": id_of("Eve"), "role": "editor" }), [404; 4]),
        ("DELETE", "/api/items/{id}", file.clone(), none(), CHANGE),
    ];
    let mut covered = std::collections::BTreeSet::new();
    for (method, route, what, mut body, expected) in asked {
        covered.insert(route.to_owned());
        // The rest of the path, if only an id is given.
        let path = match route.split_once("{id}") {
            Some((start, end)) if !what.contains(['/', '?']) => format!("{start}{what}{end}"),
            Some((start, _)) => format!("{start}{what}"),
            None => route.to_owned(),
        };
        if body["trashed"] == true {
            let current = owner.get(&path).await.ok();
            body["base"] = current["content_rev"].clone();
            body["seen"] = current["meta_rev"].clone();
        }
        for (who, status) in [&admin, &outsider, &viewer, &editor].into_iter().zip(expected) {
            let answer = if method == "GET" { who.get(&path).await } else { who.call(method, &path, body.clone()).await };
            assert_eq!(answer.status, status, "{method} {path} {body}: {:?}", String::from_utf8_lossy(&answer.body));
            let text = String::from_utf8_lossy(&answer.body).to_lowercase();
            let told = ["secret", "plans", "budget", "private"].iter().any(|word| text.contains(word));
            assert!(status == 200 || !told, "{method} {path} says too much: {text}");
        }
        assert_eq!(w.raw(method, &path).await, 401, "{method} {path}");
    }

    // Saving, which takes an upload of one's own.
    let into = owner.put(&plans, "again.txt", b"x").await;
    for (who, status) in [(&admin, 404), (&outsider, 404), (&viewer, 403), (&editor, 200)] {
        for commit in [json!({ "item": into }), json!({ "parent": plans, "name": format!("{status}.txt") })] {
            assert_eq!(who.upload(b"new", commit).await.status, status);
        }
        let entries = json!([{ "path": "a", "kind": "file", "object": small(who).await }]);
        for place in [json!({ "item": package }), json!({ "parent": plans, "name": format!("{status}.rtfd") })] {
            let mut save = json!({ "key": filgruvan::crypto::new_id(), "entries": entries });
            save.as_object_mut().unwrap().extend(place.as_object().unwrap().clone());
            let answer = who.call("POST", "/api/packages", save).await.status;
            // The second one finds its upload used by the first.
            assert!(answer == status || (status == 200 && answer == 410), "{answer}");
        }
    }
    covered.extend(["/api/packages", "/api/uploads/{id}/commit"].map(str::to_owned));

    // The body of this one isn't JSON.
    for (who, status) in [(&admin, 404), (&outsider, 404), (&viewer, 403), (&editor, 200)] {
        let answer = who.raw("PUT", &format!("/api/items/{into}/picture?revision=1"), &[], PNG).await;
        assert_eq!(answer.status, status);
    }

    // Moving, in and out.
    for (who, status) in [(&admin, 404), (&outsider, 404), (&viewer, 403), (&editor, 200)] {
        let theirs = who.space("My Files").await;
        let brought = who.put(&theirs, "brought.txt", b"x").await;
        for (what, to) in [(&brought, &plans), (&into, &theirs)] {
            let answer = who.call("PATCH", &format!("/api/items/{what}"), json!({ "parent": to })).await;
            assert_eq!(answer.status, status, "{:?}", String::from_utf8_lossy(&answer.body));
        }
    }

    // Another's upload doesn't exist either.
    let upload = owner.call("POST", "/api/uploads", json!({ "size": 1 })).await.ok()["id"].as_str().unwrap().to_owned();
    for (method, route) in [("GET", ""), ("DELETE", ""), ("PUT", "/parts/0"), ("POST", "/finish")] {
        for who in [&admin, &editor] {
            let answer = who.call(method, &format!("/api/uploads/{upload}{route}"), none()).await.status;
            assert_eq!(answer, 410, "{method} {route}");
        }
    }
    let answer = editor.call("POST", &format!("/api/uploads/{upload}/commit"), json!({ "parent": plans, "name": "x" })).await;
    assert_eq!(answer.status, 410);
    covered.extend(["/api/uploads/{id}", "/api/uploads/{id}/parts/{part}", "/api/uploads/{id}/finish"].map(str::to_owned));

    // Lists only have what one may see.
    for path in ["/api/spaces", "/api/trash", "/api/trash?all=true", "/api/search?q=secret", "/api/search?q=budget", "/api/search/text?q=second&lines=true", "/api/changes?since=", "/api/deletions?since=0", "/api/keeps", "/api/labelled"] {
        for who in [&admin, &outsider] {
            let answer = who.get(path).await;
            let text = String::from_utf8_lossy(&answer.body).to_lowercase();
            assert!(answer.status == 200 || answer.status == 410, "{path}");
            assert!(["secret", "budget", "private", &plans, &file].iter().all(|word| !text.contains(word)), "{path}: {text}");
        }
        for who in [&viewer, &editor] {
            let answer = who.get(path).await;
            let text = String::from_utf8_lossy(&answer.body).into_owned();
            assert!(!text.contains("Private") && !text.contains(&own) && !text.contains(&private), "{path}: {text}");
        }
        covered.insert(path.split('?').next().unwrap().to_owned());
    }
    // These are only about oneself, or make something of one's own.
    covered.extend(["/api/people", "/api/uploads", "/api/uploads/small", "/api/me", "/api/sessions"].map(str::to_owned));
    let session = owner.get("/api/me").await.ok()["session"].as_str().unwrap().to_owned();
    assert!(!String::from_utf8_lossy(&editor.get("/api/sessions").await.body).contains(&session));
    assert_eq!(editor.call("DELETE", &format!("/api/sessions/{session}"), none()).await.status, 404);
    covered.insert("/api/sessions/{id}".into());
    // The link that this makes goes with its item. `links` has what it opens.
    covered.extend(["/api/public-links", "/api/public-links/{id}"].map(str::to_owned));
    // Anyone signed in sees the logo: `a_logo_of_ones_own`.
    covered.insert("/api/logo/{theme}".into());
    // `events_arrive_when_something_visible_changes` has this one, and
    // `the_audit_log_is_for_auditors` those of the log.
    covered.extend(["/api/events", "/api/{*unknown}"].map(str::to_owned));
    let all = [include_str!("../src/api/mod.rs"), include_str!("../src/api/files.rs"), include_str!("../src/api/sharing.rs"),
        include_str!("../src/api/keeping.rs"), include_str!("../src/api/logo.rs"), include_str!("../src/api/texts.rs"), include_str!("../src/api/links.rs"),
        include_str!("../src/api/labels.rs")];
    let all = routes(&all).into_iter().filter(|route| !route.starts_with("/api/admin/") && !route.starts_with("/api/public/") && route != "/s/{token}").collect::<std::collections::BTreeSet<_>>();
    assert_eq!(all.difference(&covered).collect::<Vec<_>>(), Vec::<&String>::new(), "routes without a check here");
}

/// What counts is what someone may do when all of a request has arrived.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_request_gains_nothing() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let w = World::new().await;
    let (ann, cat) = (w.administrator("ann").await, w.mac("cat").await);
    let own = cat.space("My Files").await;
    let slow = async |who: &Person<'_>, path: &str, body: Value, meanwhile: &'static str| {
        let body = body.to_string();
        let mut stream = tokio::net::TcpStream::connect(w.app.config.listen).await.unwrap();
        let head = format!(
            "POST {path} HTTP/1.1\r\nhost: x\r\nx-filgruvan: 1\r\n{}: {}\r\ncontent-type: application/json\r\n\
             content-length: {}\r\nconnection: close\r\n\r\n",
            who.credential.0,
            who.credential.1,
            body.len()
        );
        stream.write_all((head + &body[..5]).as_bytes()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        w.app.db.run(move |tx| Ok(tx.execute_batch(meanwhile)?)).await.unwrap();
        stream.write_all(&body.as_bytes()[5..]).await.unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer.split(' ').nth(1).unwrap().parse::<u16>().unwrap()
    };
    let shared = ann.call("POST", "/api/admin/spaces", json!({
        "name": "Design", "members": [{ "kind": "group", "principal": "design", "role": "editor" }]
    }));
    let shared = shared.await.ok()["id"].as_str().unwrap().to_owned();
    let folder = |parent: &str| json!({ "parent": parent, "name": "New" });
    assert_eq!(slow(&cat, "/api/folders", folder(&shared), "").await, 200);
    let left = "UPDATE users SET groups = '[]' WHERE name = 'Cat'";
    assert_eq!(slow(&cat, "/api/folders", folder(&shared), left).await, 404);
    let ended = "DELETE FROM sessions WHERE user = (SELECT id FROM users WHERE name = 'Cat')";
    assert_eq!(slow(&cat, "/api/folders", folder(&own), ended).await, 401);
    let group = json!({ "name": "Late", "members": [] });
    let closed = "DELETE FROM opened";
    assert_eq!(slow(&ann, "/api/admin/groups", group.clone(), closed).await, 403);
    assert_eq!(ann.opens("return_to=/admin", "ann").await, "/admin");
    let demoted = "UPDATE users SET is_admin = 0 WHERE name = 'Ann'";
    assert_eq!(slow(&ann, "/api/admin/groups", group, demoted).await, 403);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_administrators_manage() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    let all = routes(&[
        include_str!("../src/api/admin.rs"), include_str!("../src/api/caches.rs"),
        include_str!("../src/api/logo.rs"), include_str!("../src/api/scim.rs"), include_str!("../src/api/labels.rs"),
    ]);
    for route in all.into_iter().filter(|route| route.starts_with("/api/admin/")) {
        let path = route.replace("{theme}", "light").replace("{id}", &folder).replace("{folder}", &folder) + "?kind=user&principal=x";
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            let answer = bob.call(method, &path, json!({ "name": "x", "members": [] })).await.status;
            assert!(answer == 403 || answer == 405, "{method} {route}: {answer}");
            let answer = w.raw(method, &path).await;
            assert!(answer == 401 || answer == 405, "{method} {route}: {answer}");
        }
    }

    // A group of one's own, and a folder shared with it.
    let cat = w.browser("cat").await;
    let people = bob.get("/api/people?q=cat").await.ok();
    assert_eq!((people.as_array().unwrap().len(), &people[0]["name"]), (1, &json!("Cat")));
    let group = json!({ "name": "Family", "members": [people[0]["principal"]] });
    let id = ann.call("POST", "/api/admin/groups", group.clone()).await.ok()["id"].clone();
    assert_eq!(ann.call("POST", "/api/admin/groups", group).await.status, 400, "the same name again");
    let groups = ann.get("/api/admin/groups").await.ok();
    let provider = ["admins", "design", "users"].map(|name| json!({ "name": name, "label": name }));
    assert_eq!((&groups["local"][0]["name"], &groups["provider"]), (&json!("Family"), &json!(provider)));
    let sharing = format!("/api/items/{folder}/sharing");
    let to = json!({ "kind": "local", "principal": id, "role": "viewer" });
    let now = bob.call("PUT", &sharing, to).await.ok();
    assert_eq!((&now["grants"][0]["name"], &now["grants"][0]["by"]), (&json!("Family"), &json!("Bob")));
    assert_eq!(cat.get(&format!("/api/items/{folder}")).await.ok()["kind"], "space");
    // Ann sees that it is shared, but not what it is.
    let shares = ann.get("/api/admin/shares").await.ok();
    let share = &shares[0];
    assert_eq!((&share["folder_name"], &share["home"]["name"], &share["role"]), (&json!("Plans"), &json!("Bob"), &json!("viewer")));
    assert_eq!(ann.get(&format!("/api/items/{folder}/children")).await.status, 404);
    assert_eq!(ann.get(&sharing).await.status, 404);
    // A space isn't one of them.
    let end = |folder: &str| format!("/api/admin/shares/{folder}?kind=local&principal={}", id.as_str().unwrap());
    assert_eq!(ann.call("DELETE", &end(&own), json!({})).await.status, 404);
    ann.call("DELETE", &end(&folder), json!({})).await.ok();
    assert_eq!(cat.get(&format!("/api/items/{folder}")).await.status, 404);
    assert_eq!(ann.call("DELETE", &end(&folder), json!({})).await.status, 404);

    let group = format!("/api/admin/groups/{}", id.as_str().unwrap());
    bob.call("PUT", &sharing, json!({ "kind": "local", "principal": id, "role": "editor" })).await.ok();
    ann.call("PUT", &group, json!({ "name": "Kin", "members": [] })).await.ok();
    assert_eq!(cat.get(&format!("/api/items/{folder}")).await.status, 404);
    ann.call("DELETE", &group, json!({})).await.ok();
    assert_eq!(ann.get("/api/admin/shares").await.ok(), json!([]));
    let log: Vec<_> = log(&ann, "limit=1000").await.iter().map(|e| format!("{} {}", e["type"], e["summary"]).replace('"', "")).collect();
    for line in ["delete_group Kin", "change_group Kin: nobody", "share Plans: Family (editor)", "unshare Plans: Family", "create_group Family: Cat"] {
        assert!(log.iter().any(|entry| entry == line), "{line} in {log:?}");
    }
}

/// Bob shares with a group that Cat is in, until Pocket ID says otherwise.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_folder_follows_people_and_groups() {
    let w = World::new().await;
    let (ann, bob, cat) = (w.administrator("ann").await, w.mac("bob").await, w.mac("cat").await);
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    let file = bob.put(&folder, "a.txt", b"one").await;
    let sharing = format!("/api/items/{folder}/sharing");
    let start = cat.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    let design = json!({ "kind": "group", "principal": "design", "role": "editor" });
    bob.call("PUT", &sharing, design.clone()).await.ok();
    let gained = cat.get(&format!("/api/changes?since={start}")).await.ok();
    assert_eq!((&gained["changed"][0]["id"], &gained["changed"][0]["can_share"]), (&json!(folder), &json!(false)));
    // She renames it. It stays the same folder for both, and nothing is sent again.
    cat.call("PATCH", &format!("/api/items/{folder}"), json!({ "name": "Budget" })).await.ok();
    cat.upload(b"two", json!({ "item": file })).await.ok();
    let seen = bob.get(&format!("/api/items/{folder}")).await.ok();
    assert_eq!((&seen["name"], &seen["parent"], &seen["is_share"]), (&json!("Budget"), &json!(own), &json!(true)));
    assert_eq!(&bob.get(&format!("/api/items/{file}/content")).await.body[..], b"two");
    // Out of the group in Pocket ID.
    let before = cat.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    w.idp.people.lock().unwrap().get_mut("cat").unwrap().groups = vec!["users".into()];
    w.an_hour_later().await;
    assert_eq!(cat.get(&format!("/api/items/{file}")).await.status, 404);
    let lost = cat.get(&format!("/api/changes?since={before}")).await.ok();
    assert_eq!(lost["deleted"], json!([file, folder]), "what was in it, and then the folder");
    // By name, and then Bob is taken off the server.
    let people = bob.get("/api/people").await.ok();
    let id_of = |name: &str| people.as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["principal"].clone();
    bob.call("PUT", &sharing, json!({ "kind": "user", "principal": id_of("Cat"), "role": "viewer" })).await.ok();
    let before = cat.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    ann.call("DELETE", &format!("/api/admin/users/{}", id_of("Bob").as_str().unwrap()), json!({})).await.ok();
    let lost = cat.get(&format!("/api/changes?since={before}")).await.ok();
    assert_eq!(lost["deleted"], json!([file, folder]));
    assert_eq!(ann.get("/api/admin/shares").await.ok(), json!([]));
}

/// The NAS goes away while the server runs, and comes back.
#[tokio::test(flavor = "multi_thread")]
async fn the_past_can_be_seen_and_brought_back() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    let own = ann.space("My Files").await;
    let folder = ann.call("POST", "/api/folders", json!({ "parent": own, "name": "d" })).await.ok();
    let folder = folder["id"].as_str().unwrap();
    let file = ann.put(folder, "a.txt", b"first").await;
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(5));
    pause().await;
    let then = filgruvan::db::now();
    pause().await;
    ann.upload(b"second!", json!({ "item": file })).await.ok();
    let path = format!("/api/items/{folder}");
    assert_eq!(ann.call("PATCH", &path, json!({ "trashed": true })).await.status, 400);
    let current = ann.get(&path).await.ok();
    ann.call("PATCH", &path, json!({ "trashed": true, "base": current["content_rev"], "seen": current["meta_rev"] })).await.ok();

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
    let ann = w.administrator("ann").await;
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
    let ann = w.administrator("ann").await;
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
    // Two branches can have the same first edit sequence. The second
    // branch must reject an offline delete based on the first branch.
    let config = Config::load(&new.path().join("filgruvan.toml")).unwrap();
    let first_edit = |stale: Option<i64>| {
        use filgruvan::{error::Error, model};
        let (db, _) = app::open(&config).unwrap();
        db.run_blocking(|tx| {
            let user = model::User {
                id: tx.query_row("SELECT id FROM users", (), |r| r.get(0))?,
                name: String::new(), email: String::new(), groups: vec![], is_admin: false,
            };
            let access = model::Access::of(tx, &user)?;
            let version = &model::versions(tx, &access, &id)?[0].id;
            let edited = model::restore_version(tx, &access, &user, &id, version, 50)?;
            assert!(edited.content_rev < 1 << 53, "exact even in the browser");
            if stale.is_some() {
                assert!(matches!(model::delete(tx, &access, &id, stale, None, false), Err(Error::Changed)));
            }
            Ok(edited.content_rev)
        }).unwrap()
    };
    let first = first_edit(None);
    fs::rename(config.database(), new.path().join("first.db")).unwrap();
    let (ok, text) = command(&["restore", &name]);
    assert!(ok, "{text}");
    assert_ne!(first_edit(Some(first)), first);

    let (ok, text) = command(&["verify"]);
    assert!(ok && text.contains("1 of 1"), "{text}");
    let (ok, text) = command(&["rotate-key"]);
    assert!(ok && text.contains("new master key"), "{text}");
    let (ok, text) = command(&["verify"]);
    assert!(ok && text.contains("1 of 1"), "after rotating: {text}");
    {
        let (db, _) = app::open(&config).unwrap();
        let page = db.run_blocking(|tx| audit::page(tx, &audit::Filter::default(), None, 100, true)).unwrap();
        let said: Vec<_> = page.events.iter().map(|e| (e["type"].as_str().unwrap(), e["from"]["via"].as_str())).collect();
        assert_eq!(said[0], ("rotate_key", Some("command")));
        let restored = page.events.iter().find(|e| e["type"] == "restore_backup").expect("a line where the backup begins");
        assert_eq!(restored["summary"], name);
    }
    let (ok, text) = command(&["check"]);
    assert!(ok, "{text}");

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
    let hers = ann.put(&own, "hers", b"x").await;
    assert!(read("event: changed", 5).await);
    ann.call("PUT", &format!("/api/items/{hers}/keep"), json!({ "keep": true })).await.ok();
    assert!(read("event: changed", 5).await, "her other Macs are to hear of it");
}

#[tokio::test(flavor = "multi_thread")]
async fn what_someone_keeps_downloaded_follows_them() {
    let w = World::new().await;
    let (laptop, desktop, bob) = (w.mac("ann").await, w.mac("ann").await, w.mac("bob").await);
    let own = laptop.space("My Files").await;
    let folder = laptop.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok();
    let folder = folder["id"].as_str().unwrap();
    let file = laptop.put(folder, "a.txt", b"one").await;
    let start = desktop.get("/api/changes").await.ok()["cursor"].as_str().unwrap().to_owned();
    let keep = format!("/api/items/{folder}/keep");
    assert_eq!(laptop.call("PUT", &keep, json!({ "keep": true })).await.ok()["keep"], true);
    let news = desktop.get(&format!("/api/changes?since={start}")).await.ok();
    assert_eq!((&news["changed"][0]["id"], &news["changed"][0]["keep"]), (&json!(folder), &json!(true)));
    // A new Mac asks for all of it.
    let kept = w.mac("ann").await.get("/api/keeps").await.ok();
    assert_eq!((&kept[0]["id"], &kept[0]["files"], &kept[0]["bytes"]), (&json!(folder), &json!(1), &json!(3)));
    assert_eq!(kept[0]["path"][1]["keep"], true);
    let inside = desktop.get(&format!("/api/items/{file}")).await.ok();
    assert_eq!((&inside["keep"], &inside["path"][1]["keep"]), (&Value::Null, &json!(true)));
    assert_eq!(bob.get("/api/keeps").await.ok(), json!([]));
    assert_eq!(bob.call("PUT", &keep, json!({ "keep": true })).await.status, 404);
    assert_eq!(laptop.call("PUT", &keep, json!({})).await.status, 422, "it has to be said");

    // A Mac with choices of its own hears nothing of these.
    let me = laptop.get("/api/me").await.ok();
    assert_eq!(me["sync_kept_folders"], true);
    let apart = [("authorization", desktop.credential.1.as_str()), ("x-filgruvan-keeps-apart", "1")];
    let seen = send("GET", &format!("{}/api/items/{folder}", w.base), &apart, "").await.ok();
    assert_eq!((&seen["keep"], &seen["path"][1]["keep"]), (&Value::Null, &Value::Null));
    let own = desktop.space("My Files").await;
    let kept = desktop.call("POST", "/api/keeps", json!({ "choices": { &own: true, folder: false } })).await.ok();
    assert_eq!((&kept[0]["id"], &kept[0]["files"], &kept[0]["except"]), (&json!(own), &json!(0), &json!([folder])));
    let private = bob.space("My Files").await;
    for method in ["POST", "PUT"] {
        let kept = desktop.call(method, "/api/keeps", json!({ "choices": { &private: true } })).await.ok();
        assert!(kept.as_array().unwrap().iter().all(|k| k["id"] != private.as_str()), "{method}");
    }
    assert_eq!(laptop.get("/api/keeps").await.ok()[0]["id"], folder, "still there");
    let kept = desktop.call("PUT", "/api/keeps", json!({ "choices": { &own: true } })).await.ok();
    assert_eq!((kept.as_array().unwrap().len(), &kept[0]["id"]), (1, &json!(own)));
    desktop.call("PUT", &format!("/api/items/{own}/keep"), json!({ "keep": false })).await.ok();

    assert_eq!(desktop.call("PUT", &keep, json!({ "keep": null })).await.ok()["keep"], Value::Null);
    assert_eq!(laptop.get("/api/keeps").await.ok(), json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_can_leave_it_to_each_mac_what_to_keep_downloaded() {
    let w = World::with(|config| config.sync_kept_folders = false).await;
    let mac = w.mac("ann").await;
    let own = mac.space("My Files").await;
    assert_eq!(mac.get("/api/me").await.ok()["sync_kept_folders"], false);
    for (path, body) in [(format!("/api/items/{own}/keep"), json!({ "keep": true })), ("/api/keeps".into(), json!({ "choices": { &own: true } }))] {
        let answer = mac.call("PUT", &path, body).await;
        assert_eq!((answer.status, answer.code().as_str()), (403, "keeps_not_synced"));
    }
    // What was chosen before can still be asked for, so that each Mac goes on from there.
    assert_eq!(mac.get("/api/keeps").await.ok(), json!([]));
    let kept = mac.call("POST", "/api/keeps", json!({ "choices": { &own: true } })).await.ok();
    assert_eq!(kept[0]["id"], own.as_str());
}

/// X25519MLKEM768, as OpenSSL numbers a group that has no name of its own.
const HYBRID: i32 = 0x0100_0000 | 0x11ec;

/// What the two ends made their secret with.
fn group_of(ssl: &openssl::ssl::SslRef) -> i32 {
    use foreign_types::ForeignTypeRef;
    const NEGOTIATED_GROUP: i32 = 134;
    unsafe { openssl_sys::SSL_ctrl(ssl.as_ptr(), NEGOTIATED_GROUP, 0, std::ptr::null_mut()) as i32 }
}

/// Apple's has it from macOS 26 on, and OpenSSL from 3.5.
fn server_has_hybrid() -> bool {
    let status = filgruvan::crypto::status();
    if !status.module.contains("Apple") {
        return !status.fips_mode;
    }
    status.platform.split([' ', '.']).nth(1).and_then(|major| major.parse::<u32>().ok()).is_some_and(|major| major >= 26)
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
                    group_of(ssl),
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
        let (version, cipher, protocol, _) = connect(|_| {}).await.unwrap_or_else(|e| panic!("key {n}: {e}"));
        assert_eq!((&*version, &*cipher, protocol.as_deref()), ("TLSv1.3", "TLS_AES_256_GCM_SHA384", Some("h2")));
        connect(|c| c.set_alpn_protos(b"\x08http/1.1").unwrap()).await.unwrap();
        let small = connect(|c| {
            c.set_ciphersuites("TLS_AES_128_GCM_SHA256").unwrap();
            c.set_groups_list("P-384").unwrap();
            c.set_alpn_protos(b"\x08http/1.1").unwrap();
        });
        assert_eq!(small.await.unwrap().1, "TLS_AES_128_GCM_SHA256");
        assert!(connect(|c| c.set_groups_list("X25519").unwrap()).await.is_err(), "X25519");
        assert_eq!(connect(|c| c.set_groups_list("P-384:P-256").unwrap()).await.unwrap().3, Nid::SECP384R1.as_raw());
        // The hybrid with ML-KEM, if this computer has it at both ends. FIPS mode doesn't use it.
        let is_known = SslConnector::builder(SslMethod::tls_client()).unwrap().set_groups_list("X25519MLKEM768").is_ok();
        if is_known && server_has_hybrid() {
            // Whatever the client likes better or guessed first.
            let choices: [fn(&mut SslConnectorBuilder); 4] = [
                |_| {},
                |c| c.set_groups_list("X25519MLKEM768").unwrap(),
                |c| c.set_groups_list("P-256:X25519MLKEM768").unwrap(),
                |c| c.set_groups_list("X25519:P-384:X25519MLKEM768").unwrap(),
            ];
            for (n, choice) in choices.into_iter().enumerate() {
                assert_eq!(connect(choice).await.unwrap().3, HYBRID, "choice {n}");
            }
        }
        assert!(connect(|c| c.set_ciphersuites("TLS_CHACHA20_POLY1305_SHA256").unwrap()).await.is_err(), "ChaCha20");
        assert!(connect(|c| c.set_max_proto_version(Some(SslVersion::TLS1_2)).unwrap()).await.is_err(), "TLS 1.2");
    }
}

// MARK: - The audit log

/// What the log has, for someone who may read it.
async fn log(who: &Person<'_>, query: &str) -> Vec<Value> {
    who.get(&format!("/api/audit/events?{query}")).await.ok()["events"].as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_audit_log_is_for_auditors() {
    // Cat is in this group, and no administrator.
    let w = World::with(|config| config.sign_in.audit_group = Some("design".into())).await;
    let (ann, bob, cat) = (w.administrator("ann").await, w.mac("bob").await, w.administrator("cat").await);
    let me = async |who: &Person<'_>| who.get("/api/me").await.ok()["reads_audit"].clone();
    assert_eq!((me(&ann).await, me(&bob).await, me(&cat).await), (json!(true), json!(false), json!(true)));
    for route in routes(&[include_str!("../src/api/audit.rs")]) {
        let path = route.replace("{id}", "x");
        for method in ["GET", "POST", "DELETE", "PUT", "PATCH"] {
            let answer = bob.call(method, &path, json!({ "name": "x" })).await;
            assert!([403, 405].contains(&answer.status), "{method} {route}: {}", answer.status);
            assert!(!String::from_utf8_lossy(&answer.body).contains("sign_in"), "{method} {route}");
            assert!([401, 405].contains(&w.raw(method, &path).await), "{method} {route}");
        }
        // It can't be changed by those who read it either.
        for method in ["POST", "DELETE", "PUT", "PATCH"].into_iter().filter(|_| !route.contains("keys")) {
            assert_eq!(ann.call(method, &path, json!({})).await.status, 405, "{method} {route}");
        }
    }
    assert!(!log(&cat, "").await.is_empty());
    assert_eq!(cat.get("/api/admin/overview").await.status, 403, "the group opens nothing else");

    // Bob's attempts are in it, with his name.
    let refused = log(&cat, "type=access_refused&result=refused").await;
    let his = refused.iter().find(|e| e["actor"]["name"] == "Bob" && e["details"]["asked"] == "GET /api/audit/events").expect("his attempt");
    assert_eq!((&his["reason"], &his["from"]["client"], &his["from"]["address"]), (&json!("forbidden"), &json!("Test Mac"), &json!("127.0.0.1")));

    // A key reads the log, and that's it.
    let key = async |who: &Person<'_>, body: Value| who.call("POST", "/api/audit/keys", body).await;
    for wrong in [json!({ "name": " " }), json!({ "name": "x", "days": 0 }), json!({ "name": "x", "days": 366 })] {
        assert_eq!(key(&cat, wrong).await.status, 400);
    }
    let made = key(&cat, json!({ "name": "Collector", "days": 30 })).await.ok();
    let program = |made: &Value| Person { world: &w, credential: ("authorization", format!("Bearer {}", made["key"].as_str().unwrap())) };
    let collector = program(&made);
    assert!(!log(&collector, "").await.is_empty());
    assert!(collector.get("/api/audit/types").await.ok().as_array().unwrap().len() > 40);
    for path in ["/api/me", "/api/spaces", "/api/changes", "/api/search?q=x", "/api/audit/keys", "/api/admin/overview", "/api/admin/users", "/api/events"] {
        assert_eq!(collector.get(path).await.status, 401, "{path}");
    }
    assert_eq!(key(&collector, json!({ "name": "Another" })).await.status, 401);
    let read = log(&ann, "type=read_log").await;
    assert!(read.iter().any(|e| e["actor"] == json!({ "kind": "program", "id": made["id"], "name": "Collector" })), "{read:?}");
    let listed = ann.get("/api/audit/keys").await;
    assert!(!String::from_utf8_lossy(&listed.body).contains(made["key"].as_str().unwrap()), "shown once");
    assert_eq!((&listed.json()[0]["name"], &listed.json()[0]["by"]), (&json!("Collector"), &json!("Cat")));

    // It ends when it is deleted, when its time is over, and with what Cat may do.
    let short = program(&key(&cat, json!({ "name": "Short" })).await.ok());
    log(&short, "").await;
    w.app.db.run(|tx| Ok(tx.execute("UPDATE audit_keys SET expires_at = 1 WHERE name = 'Short'", ())?)).await.unwrap();
    assert_eq!(short.get("/api/audit/events").await.status, 401);
    let third = key(&cat, json!({ "name": "Third" })).await.ok();
    ann.call("DELETE", &format!("/api/audit/keys/{}", third["id"].as_str().unwrap()), json!({})).await.ok();
    assert_eq!(program(&third).get("/api/audit/events").await.status, 401);
    w.app.db.run(|tx| Ok(tx.execute("UPDATE users SET groups = '[\"users\"]' WHERE name = 'Cat'", ())?)).await.unwrap();
    assert_eq!(collector.get("/api/audit/events").await.status, 401);
    assert_eq!(cat.get("/api/audit/events").await.status, 403);
    let forged = Person { world: &w, credential: ("authorization", "Bearer filgruvan-audit-guess".into()) };
    assert_eq!(forged.get("/api/audit/events").await.status, 401);
    let keys: Vec<_> = log(&ann, "category=log&limit=1000").await.iter().map(|e| e["type"].as_str().unwrap().to_owned()).collect();
    assert_eq!((keys.iter().filter(|t| *t == "create_key").count(), keys.iter().filter(|t| *t == "delete_key").count()), (3, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_question_to_the_audit_log_is_no_empty_answer() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    for wrong in ["type=sign_ins", "category=sign_in", "type=share&category=files", "result=ok", "since=yesterday", "typ=share", "limit=-1"] {
        assert_eq!(ann.get(&format!("/api/audit/events?{wrong}")).await.status, 400, "{wrong}");
    }
    let gone = ann.get("/api/audit/events?cursor=00000000-5").await;
    assert_eq!((gone.status, gone.code()), (410, "cursor_expired".into()));
    let start = ann.get("/api/audit/events?cursor=now").await.ok();
    assert_eq!((&start["events"], &start["more"]), (&json!([]), &json!(false)));
    let from = filgruvan::db::now();
    let own = ann.space("My Files").await;
    let id = ann.put(&own, "a.txt", b"x").await;
    let since = log(&ann, &format!("cursor={}", start["cursor"].as_str().unwrap())).await;
    assert_eq!(since.iter().map(|e| &e["type"]).collect::<Vec<_>>(), ["upload"]);
    // Both ways to say a time, and the end isn't included.
    let text = jiff::Timestamp::from_millisecond(from).unwrap().to_string();
    for query in [format!("since={from}&item={id}"), format!("since={text}&type=upload,save")] {
        assert_eq!(log(&ann, &query).await, since, "{query}");
    }
    assert!(log(&ann, &format!("item={id}&until={}", since[0]["at"])).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_audit_log_tells_who_did_what() {
    let w = World::new().await;
    let (ann, bob, cat) = (w.administrator("ann").await, w.mac("bob").await, w.browser("cat").await);
    let own = bob.space("My Files").await;
    let folder = async |name: &str| bob.call("POST", "/api/folders", json!({ "parent": own, "name": name })).await.ok()["id"].as_str().unwrap().to_owned();
    let (plans, other) = (folder("Plans").await, folder("Other").await);
    let contents = b"nobody may find these words in the log";
    let file = bob.put(&plans, "draft.txt", contents).await;
    let path = format!("/api/items/{file}");
    bob.upload(b"nor may anyone find those", json!({ "item": file })).await.ok();
    bob.call("PATCH", &path, json!({ "name": "final.txt" })).await.ok();
    bob.call("PATCH", &path, json!({ "parent": other })).await.ok();
    // Someone who takes it in pieces has it too, and once is enough to say so.
    for range in ["bytes=0-", "bytes=3-9", "bytes=9-12"] {
        assert_eq!(bob.raw("GET", &format!("{path}/content"), &[("range", range)], "").await.status, 206);
    }
    let whole = bob.get(&format!("{path}/content")).await;
    let tag = whole.headers["etag"].to_str().unwrap().to_owned();
    assert_eq!(bob.raw("GET", &format!("{path}/content"), &[("if-none-match", &tag)], "").await.status, 304);
    bob.get(&format!("{path}/content?inline=true")).await;
    let now = bob.get(&path).await.ok();
    bob.call("PATCH", &path, json!({ "trashed": true, "base": now["content_rev"], "seen": now["meta_rev"] })).await.ok();
    bob.call("PATCH", &path, json!({ "trashed": false })).await.ok();
    bob.call("DELETE", &format!("{path}?for_good=true"), json!({})).await.ok();
    // Found by the item that is gone.
    let entries = log(&ann, &format!("item={file}")).await;
    let types: Vec<_> = entries.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["upload", "save", "rename", "move", "download", "download", "preview", "trash", "restore", "delete"]);
    let numbers: Vec<i64> = entries.iter().map(|e| e["id"].as_str().unwrap().split_once('-').unwrap().1.parse().unwrap()).collect();
    assert!(numbers.is_sorted());
    for entry in &entries {
        assert_eq!((&entry["actor"]["name"], &entry["result"]), (&json!("Bob"), &json!("done")));
        let from = &entry["from"];
        assert_eq!((&from["address"], &from["via"], &from["client"]), (&json!("127.0.0.1"), &json!("device"), &json!("Test Mac")));
    }
    assert_eq!((&entries[2]["details"]["was"], &entries[2]["details"]["name"]), (&json!("draft.txt"), &json!("final.txt")));
    assert_eq!((&entries[3]["details"]["path_was"], &entries[3]["item"]["path"]), (&json!("My Files/Plans/final.txt"), &json!("My Files/Other/final.txt")));
    assert_eq!((&entries[4]["details"]["part"], entries[5]["details"].get("part")), (&json!("bytes"), None));

    // Sharing, with who it was done to.
    let people = bob.get("/api/people").await.ok();
    let person = |name: &str| people.as_array().unwrap().iter().find(|p| p["name"] == name).unwrap()["principal"].clone();
    for role in [json!("viewer"), json!("editor"), json!(null)] {
        bob.call("PUT", &format!("/api/items/{plans}/sharing"), json!({ "kind": "user", "principal": person("Cat"), "role": role })).await.ok();
    }
    let about_cat = log(&ann, &format!("category=sharing&user={}", person("Cat").as_str().unwrap())).await;
    assert_eq!(about_cat.iter().map(|e| e["type"].as_str().unwrap()).collect::<Vec<_>>(), ["share", "change_role", "unshare"]);
    assert_eq!(about_cat[1]["details"], json!({ "role": "editor", "was": "viewer" }));

    // What is hidden looks like nothing to Cat, but not to an auditor.
    for _ in 0..3 {
        assert_eq!(cat.get(&format!("/api/items/{other}")).await.status, 404);
    }
    assert_eq!(cat.get("/api/items/00000000000000000000000000000000").await.status, 404);
    let hidden = log(&ann, "type=access_refused").await;
    let hidden: Vec<_> = hidden.iter().filter(|e| e["reason"] == "not_visible").collect();
    assert_eq!((hidden.len(), &hidden[0]["item"]["name"], &hidden[0]["actor"]["name"]), (1, &json!("Other"), &json!("Cat")));
    audit::settle(&w.app, true).await;
    let counted = log(&ann, &format!("type=access_refused&item={other}&newest_first=true")).await;
    assert_eq!((counted.len(), &counted[0]["details"]["again"]), (2, &json!(2)));

    // It all stays when Bob is gone, with his name.
    let before = log(&ann, "limit=1000").await;
    let bobs = person("Bob");
    ann.call("DELETE", &format!("/api/admin/users/{}", bobs.as_str().unwrap()), json!({})).await.ok();
    let after = log(&ann, "limit=1000").await;
    assert_eq!(after[..before.len()], before);
    let last: Vec<_> = after[before.len()..].iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert!(last.contains(&"end_session") && last.contains(&"delete_user"), "{last:?}");

    // Nothing in it opens anything or tells what is in a file.
    let raw = w.app.db.run(|tx| {
        let mut query = tx.prepare("SELECT concat_ws(' ', user, action, detail, address, item, result, more) FROM audit")?;
        Ok(query.query_map((), |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?.join("\n"))
    });
    let raw = raw.await.unwrap();
    let credentials = [&ann, &bob, &cat].map(|who| who.credential.1.rsplit([' ', '=']).next().unwrap().to_owned());
    for secret in credentials.iter().map(String::as_str).chain(["these words", "find those", idp::SECRET, "Bearer", "filgruvan-session"]) {
        assert!(secret.len() > 5 && !raw.contains(secret), "{secret}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_sign_ins_are_in_the_audit_log() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    for _ in 0..4 {
        send("GET", &format!("{}/auth/callback?code=x&state=y", w.base), &[], "").await;
        w.post("/auth/device/token", &json!({ "code": "x", "verifier": "a guess" })).await;
        assert_eq!(w.logout_everywhere("not.a.token").await, 400);
    }
    w.visit("/auth/login", "eve").await;
    assert_eq!(w.raw("GET", "/api/spaces").await, 401);
    let old = Person { world: &w, credential: ("cookie", "filgruvan-session=an-old-one".into()) };
    assert_eq!(old.get("/api/spaces").await.status, 401);
    let not_done = async || {
        let all = log(&ann, "limit=1000").await.into_iter().filter(|e| e["result"] != "done");
        all.map(|e| (e["type"].as_str().unwrap().to_owned(), e["reason"].as_str().unwrap().to_owned(), e["details"]["again"].clone())).collect::<Vec<_>>()
    };
    let found = not_done().await;
    for (kind, reason) in [("sign_in_failed", "not_begun_here"), ("sign_in_failed", "unknown_code"), ("access_refused", "bad_logout_token"),
        ("sign_in_refused", "not_in_group"), ("access_refused", "no_credential"), ("access_refused", "not_signed_in")] {
        assert_eq!(found.iter().filter(|(k, r, _)| k == kind && r == reason).count(), 1, "{kind} {reason} in {found:?}");
    }
    audit::settle(&w.app, true).await;
    let counted = not_done().await.into_iter().filter(|(_, _, again)| again == &json!(3)).count();
    assert_eq!(counted, 3);
}

/// One reads page by page while many others write.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_auditor_misses_nothing_while_others_write() {
    const WRITERS: usize = 6;
    const EACH: usize = 20;
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let own = bob.space("My Files").await;
    let mut cursor = ann.get("/api/audit/events?cursor=now").await.ok()["cursor"].as_str().unwrap().to_owned();
    let mut writers = tokio::task::JoinSet::new();
    for writer in 0..WRITERS {
        let (url, token, own) = (format!("{}/api/folders", w.base), bob.credential.1.clone(), own.clone());
        writers.spawn(async move {
            for n in 0..EACH {
                let body = json!({ "parent": own, "name": format!("{writer} {n}") }).to_string();
                let headers = [("authorization", token.as_str()), ("content-type", "application/json")];
                assert_eq!(send("POST", &url, &headers, body).await.status, 200);
            }
        });
    }
    let (mut seen, mut pages) = (vec![], 0);
    loop {
        // Asked before the page is: what is written after it comes with the next one.
        while let Some(done) = writers.try_join_next() {
            done.unwrap();
        }
        let over = writers.is_empty();
        let page = ann.get(&format!("/api/audit/events?limit=7&type=create_folder&cursor={cursor}")).await.ok();
        seen.extend(page["events"].as_array().unwrap().iter().map(|e| (e["id"].as_str().unwrap().to_owned(), e["item"]["name"].as_str().unwrap().to_owned())));
        cursor = page["cursor"].as_str().unwrap().to_owned();
        pages += 1;
        if over && page["more"] == false {
            break;
        }
    }
    assert!(pages > WRITERS * EACH / 7);
    let names: std::collections::BTreeSet<_> = seen.iter().map(|(_, name)| name).collect();
    assert_eq!((seen.len(), names.len()), (WRITERS * EACH, WRITERS * EACH), "each of them, once");
    let numbers: Vec<i64> = seen.iter().map(|(id, _)| id.split_once('-').unwrap().1.parse().unwrap()).collect();
    assert!(numbers.is_sorted());
    // One writer's own come in the order in which it made them.
    for writer in 0..WRITERS {
        let own: Vec<_> = names_of(&seen, writer);
        assert_eq!(own, (0..EACH).collect::<Vec<_>>());
    }
}

/// The real program, stopped as the system does it, and started with other settings.
#[tokio::test(flavor = "multi_thread")]
async fn starts_stops_and_settings_are_in_the_audit_log() {
    let idp = Idp::start(0, &[]).await;
    let dir = tempfile::tempdir().unwrap();
    let listen = prepare(dir.path(), &idp.issuer, "").listen;
    let file = dir.path().join("filgruvan.toml");
    for settings in ["", "[retention]\ntrash_days = 7"] {
        fs::write(&file, fs::read_to_string(&file).unwrap() + settings).unwrap();
        let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_filgruvan"));
        let mut server = server.arg("--config").arg(&file).arg("serve").spawn().unwrap();
        for _ in 0..200 {
            if tokio::net::TcpStream::connect(listen).await.is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        let stop = std::process::Command::new("kill").arg(server.id().to_string()).status().unwrap();
        assert!(stop.success() && server.wait().unwrap().success());
    }
    let config = Config::load(&file).unwrap();
    let (db, _) = app::open(&config).unwrap();
    let page = db.run_blocking(|tx| audit::page(tx, &audit::Filter::default(), None, 100, false)).unwrap();
    let types: Vec<_> = page.events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(types, ["server_start", "server_stop", "server_start", "change_settings", "server_stop"]);
    assert_eq!(page.events[3]["details"], json!({ "trash_days": { "was": 30, "now": 7 } }));
    let text = json!(page.events).to_string();
    for secret in [idp::SECRET, dir.path().to_str().unwrap(), "master.key"] {
        assert!(!text.contains(secret), "{secret}");
    }
}

fn names_of(seen: &[(String, String)], writer: usize) -> Vec<usize> {
    let own = seen.iter().filter_map(|(_, name)| name.split_once(' ')).filter(|(by, _)| *by == writer.to_string());
    own.map(|(_, n)| n.parse().unwrap()).collect()
}

/// Whoever adds a route has to say what of it is recorded.
#[test]
fn the_audit_guide_has_every_route() {
    let guide = include_str!("../../docs/audit.md");
    let mut sources = vec![include_str!("../src/auth.rs").to_owned(), include_str!("../src/serve.rs").to_owned()];
    for file in fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src/api")).unwrap() {
        sources.push(fs::read_to_string(file.unwrap().path()).unwrap());
    }
    let all = routes(&sources.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(all.len() > 50);
    let missing: Vec<_> = all.iter().filter(|route| !guide.contains(&format!("`{route}`"))).collect();
    assert!(missing.is_empty(), "docs/audit.md doesn't say what is recorded of {missing:?}");
}

// MARK: - Administration

fn rules(on: bool, password: bool, days: Option<u32>) -> Value {
    json!({ "on": on, "password": password, "days": days })
}

async fn id_of(admin: &Person<'_>, name: &str) -> String {
    let users = admin.get("/api/admin/users").await.ok();
    users.as_array().unwrap().iter().find(|u| u["name"] == name).unwrap()["id"].as_str().unwrap().to_owned()
}

/// A Mac's sign-in lasts for months. Whoever has its token gets no further than
/// the files.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_browser_with_a_fresh_passkey_administers() {
    let w = World::new().await;
    let (mac, web, cat) = (w.mac("ann").await, w.browser("ann").await, w.mac("cat").await);
    let all = routes(&[
        include_str!("../src/api/admin.rs"), include_str!("../src/api/caches.rs"), include_str!("../src/api/logo.rs"),
        include_str!("../src/api/scim.rs"), include_str!("../src/api/links.rs"), include_str!("../src/api/audit.rs"),
        include_str!("../src/api/agents.rs"),
    ]);
    let all: Vec<_> = all.into_iter().filter(|route| route.starts_with("/api/admin/") || route.starts_with("/api/audit/")).collect();
    assert!(all.len() > 20);
    for route in &all {
        let path = route.replace("{theme}", "light").replace("{id}", "x").replace("{folder}", "x") + "?kind=user&principal=x";
        for method in ["GET", "POST", "PUT", "PATCH", "DELETE"] {
            for (who, code) in [(&mac, "forbidden"), (&web, "admin_closed")] {
                let answer = who.call(method, &path, json!({ "name": "x", "members": [] })).await;
                assert!(answer.status == 405 || (answer.status == 403 && answer.code() == code), "{method} {route}: {}", answer.status);
            }
        }
    }
    let me = async |who: &Person<'_>| who.get("/api/me").await.ok()["admin_for"].clone();
    assert_eq!((me(&mac).await, me(&web).await), (Value::Null, Value::Null));
    // Others' devices are for administrators. One's own never need a passkey.
    let ended = async |who: &Person<'_>, of: &Person<'_>| who.call("DELETE", &format!("/api/sessions/{}", of.get("/api/me").await.ok()["session"].as_str().unwrap()), json!({})).await.status;
    assert_eq!((ended(&mac, &cat).await, ended(&web, &cat).await, ended(&cat, &web).await), (403, 403, 404));

    // It opens for a while, for this browser.
    assert_eq!(web.opens("return_to=/admin/people", "ann").await, "/admin/people");
    assert!((9 * 60_000..=600_000).contains(&me(&web).await.as_i64().unwrap()));
    assert_eq!((web.get("/api/admin/users").await.status, mac.get("/api/admin/users").await.status), (200, 403));
    assert_eq!(w.browser("ann").await.get("/api/admin/users").await.code(), "admin_closed", "not in another");
    assert_eq!(ended(&web, &cat).await, 200);
    let entry = log(&web, "type=open_administration").await.remove(0);
    assert_eq!((&entry["actor"]["name"], &entry["from"]["via"]), (&json!("Ann"), &json!("web")));
    w.app.db.run(|tx| Ok(tx.execute("UPDATE opened SET until = until - 600000", ())?)).await.unwrap();
    assert_eq!(web.get("/api/admin/users").await.code(), "admin_closed");

    // Someone who may not, and a device, aren't even sent there.
    let bob = w.browser("bob").await;
    assert_eq!((bob.get("/auth/admin").await.status, mac.get("/auth/admin").await.status), (403, 403));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_that_is_old_or_someone_elses_opens_nothing() {
    let w = World::new().await;
    let web = w.browser("ann").await;
    let closed = async || assert_eq!(web.get("/api/admin/users").await.code(), "admin_closed");
    // Being signed in there, or a provider that doesn't say when.
    for passkey in [Some(3600), Some(200), Some(-3600), None] {
        *w.idp.passkey.lock().unwrap() = passkey;
        assert_eq!(web.opens("return_to=/admin?a=b", "ann").await, "/admin?a=b&not-opened=no-passkey", "{passkey:?}");
        closed().await;
    }
    *w.idp.passkey.lock().unwrap() = Some(0);
    assert_eq!(web.opens("return_to=/admin", "bob").await, "/admin?not-opened=someone-else");
    closed().await;
    assert_eq!(web.opens("return_to=/admin", "eve").await, "/admin?not-opened=no-access");
    closed().await;
    // Only to pages here.
    assert_eq!(web.opens("return_to=//evil.example", "bob").await, "/admin?not-opened=someone-else");
    // In a browser where that session is not.
    let begun = web.get("/auth/admin?return_to=/admin").await;
    let back = send("GET", &format!("{}&as=ann", begun.location()), &[], "").await.location().replace("localhost", "127.0.0.1");
    let other = w.browser("ann").await;
    let cookies = format!("{}; {}", begun.cookie("filgruvan-flow").unwrap(), other.credential.1);
    assert_eq!(send("GET", &back, &[("cookie", &cookies)], "").await.location(), "/admin?not-opened=failed");
    closed().await;
    assert_eq!(other.get("/api/admin/users").await.code(), "admin_closed");
    // Nor once they are no administrator any more.
    w.idp.people.lock().unwrap().get_mut("ann").unwrap().groups = vec!["users".into()];
    assert_eq!(web.opens("return_to=/admin", "ann").await, "/admin?not-opened=no-access");
    assert_eq!(web.get("/api/admin/users").await.code(), "forbidden");
}

/// Without the provider nobody can show a passkey.
#[tokio::test(flavor = "multi_thread")]
async fn administration_stays_closed_without_the_provider() {
    let w = World::with(|config| {
        config.sign_in.issuer = "http://127.0.0.1:9".into();
    }).await;
    let made = "INSERT INTO users VALUES ('u', 'ann', 'Ann', '', '[\"admins\"]', 1, ?1, ?1)";
    let at = db_now();
    w.app.db.run(move |tx| {
        tx.execute(made, [at])?;
        let token = sha256(b"hers");
        Ok(tx.execute("INSERT INTO sessions VALUES ('s', ?1, 'u', 'web', 'Safari', ?2, ?2, ?3, NULL, NULL, ?2)", (token, at, at + 3_600_000))?)
    }).await.unwrap();
    let web = Person { world: &w, credential: ("cookie", "filgruvan-session=hers".into()) };
    assert_eq!(web.get("/auth/admin?return_to=/admin").await.location(), "/admin?not-opened=unavailable");
    assert_eq!(web.get("/api/admin/users").await.code(), "admin_closed");
    // The website goes there by itself, so it is a page that says why.
    assert_eq!(web.get("/auth/login?return_to=/files").await.location(), "/?sign-in=unavailable");
}

fn db_now() -> i64 {
    filgruvan::db::now()
}

/// If a server wants it, each action that could do much harm needs a passkey of
/// its own, once.
#[tokio::test(flavor = "multi_thread")]
async fn risky_actions_can_each_need_a_passkey() {
    let w = World::with(|config| config.sign_in.confirm_risky_actions = true).await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    let bobs = id_of(&ann, "Bob").await;
    let made = async |path: &str, body: Value| ann.call("POST", path, body).await.ok()["id"].as_str().unwrap().to_owned();
    // These do no harm, or less than before.
    let space = made("/api/admin/spaces", json!({ "name": "Team", "members": [] })).await;
    let group = made("/api/admin/groups", json!({ "name": "Nobody", "members": [] })).await;
    ann.call("PATCH", &format!("/api/admin/spaces/{space}"), json!({ "name": "All" })).await.ok();
    ann.call("PUT", &format!("/api/admin/groups/{group}"), json!({ "name": "Us", "members": [] })).await.ok();
    ann.call("PUT", "/api/admin/public-links/rules", rules(false, true, Some(7))).await.ok();
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    bob.call("PUT", &format!("/api/items/{folder}/sharing"), json!({ "kind": "local", "principal": group, "role": "viewer" })).await.ok();

    bob.call("PUT", &format!("/api/items/{folder}/label"), json!({ "label": "CUI" })).await.ok();

    let members = json!([{ "kind": "user", "principal": bobs, "role": "editor" }]);
    let actions = [
        ("DELETE", format!("/api/admin/labels/{folder}"), json!({}), format!("unlabel:{folder}")),
        ("PUT", format!("/api/admin/spaces/{space}/members"), members.clone(), format!("share_space:{space}")),
        ("POST", "/api/admin/spaces".into(), json!({ "name": "New", "members": members }), "create_space".into()),
        ("PUT", format!("/api/admin/groups/{group}"), json!({ "name": "Us", "members": [bobs] }), format!("change_group:{group}")),
        ("POST", "/api/admin/groups".into(), json!({ "name": "Them", "members": [bobs] }), "create_group".into()),
        ("DELETE", format!("/api/admin/shares/{folder}?kind=local&principal={group}"), json!({}), format!("unshare:{folder}")),
        ("DELETE", format!("/api/admin/groups/{group}"), json!({}), format!("delete_group:{group}")),
        ("POST", "/api/admin/scim".into(), json!({}), "set_up_scim".into()),
        ("POST", "/api/admin/caches".into(), json!({ "name": "Oslo" }), "add_cache".into()),
        ("POST", "/api/audit/keys".into(), json!({ "name": "Key" }), "create_key".into()),
        ("PUT", "/api/admin/public-links/rules".into(), rules(true, true, Some(7)), "set_public_links".into()),
        ("PUT", "/api/admin/agents".into(), json!({ "on": true, "words": false, "without": [], "spaces": [], "barred": [] }), "set_agents".into()),
        ("DELETE", format!("/api/admin/spaces/{space}"), json!({}), format!("delete_space:{space}")),
        ("DELETE", format!("/api/admin/users/{bobs}"), json!({}), format!("delete_user:{bobs}")),
    ];
    for (method, path, body, action) in &actions {
        let ask = async || ann.call(method, path, body.clone()).await;
        let answer = ask().await;
        assert_eq!((answer.status, answer.code().as_str(), answer.json()["action"].as_str()), (403, "unconfirmed", Some(action.as_str())), "{action}");
        // One for something else is no use, nor one from a while ago.
        ann.opens("confirm=delete_user:x", "ann").await;
        assert_eq!(ask().await.code(), "unconfirmed", "{action}");
        assert_eq!(ann.opens(&format!("return_to=/opened&confirm={action}"), "ann").await, "/opened");
        w.app.db.run(|tx| Ok(tx.execute("UPDATE confirmed SET until = until - 120000", ())?)).await.unwrap();
        assert_eq!(ask().await.code(), "unconfirmed", "{action}");
        ann.opens(&format!("confirm={action}"), "ann").await;
        ask().await.ok();
        // It is used up. What is gone can't be asked for again.
        if *method != "DELETE" && action != "create_group" && !action.starts_with("change_group") {
            let body = match action.as_str() {
                "set_public_links" => rules(true, false, Some(7)),
                "set_agents" => json!({ "on": true, "words": false, "without": [], "spaces": [space], "barred": [] }),
                _ => body.clone(),
            };
            assert_eq!(ann.call(method, path, body).await.code(), "unconfirmed", "{action}");
        }
    }
    // Fewer links never need one.
    ann.call("PUT", "/api/admin/public-links/rules", rules(true, true, Some(3))).await.ok();
    assert_eq!(ann.call("PUT", "/api/admin/public-links/rules", rules(true, true, None)).await.code(), "unconfirmed");
    ann.call("PUT", "/api/admin/public-links/rules", rules(false, false, None)).await.ok();
    let confirmed = log(&ann, "type=open_administration&limit=1000").await;
    assert!(confirmed.iter().any(|e| e["details"]["confirms"] == format!("delete_user:{bobs}")), "{confirmed:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_label_keeps_things_out_of_public_links() {
    let w = World::new().await;
    let (ann, bob) = (w.administrator("ann").await, w.mac("bob").await);
    ann.call("PUT", "/api/admin/public-links/rules", rules(true, false, None)).await.ok();
    let own = bob.space("My Files").await;
    let folder = bob.call("POST", "/api/folders", json!({ "parent": own, "name": "Plans" })).await.ok()["id"].as_str().unwrap().to_owned();
    let (open, secret) = (bob.put(&folder, "open.txt", b"open").await, bob.put(&folder, "drawing.txt", b"drawing").await);
    let made = bob.call("POST", &format!("/api/items/{folder}/public-links"), json!({ "label": "" })).await.ok();
    let token = made["address"].as_str().unwrap().rsplit('/').next().unwrap().to_owned();
    let visit = async |path: &str| send("GET", &format!("{}/api/public/{token}{path}", w.base), &[], "").await;
    let label = async |id: &str, label: Value| bob.call("PUT", &format!("/api/items/{id}/label"), json!({ "label": label })).await;

    let zip = format!("/items/{folder}/zip");
    assert!(String::from_utf8_lossy(&visit("").await.body).contains("drawing.txt"));
    assert!(String::from_utf8_lossy(&visit(&zip).await.body).contains("drawing.txt"));
    assert_eq!(label(&secret, json!("Secret")).await.status, 400, "there is no such label");
    assert_eq!(label(&secret, json!("CUI")).await.ok()["label"], "CUI");
    for path in ["", &zip] {
        let seen = visit(path).await;
        let text = String::from_utf8_lossy(&seen.body);
        assert!(seen.status == 200 && text.contains("open.txt") && !text.contains("drawing"), "{path}: {text}");
    }
    assert_eq!(visit(&format!("/items/{secret}/content")).await.status, 404);
    visit(&format!("/items/{open}/content")).await;
    let refused = bob.call("POST", &format!("/api/items/{secret}/public-links"), json!({ "label": "" })).await;
    assert_ne!(refused.status, 200);

    // On the folder, it stops the link, until it goes.
    label(&folder, json!("CUI")).await.ok();
    for path in ["", &zip, &format!("/items/{open}/content")] {
        assert_eq!(visit(path).await.status, 404, "{path}");
    }
    assert_eq!(label(&open, json!(null)).await.status, 400, "it counts for all in the folder");
    let found = bob.get("/api/labelled").await.ok();
    assert_eq!((found.as_array().unwrap().len(), &found[0]["name"]), (1, &json!("Plans")));
    let all = ann.get("/api/admin/labels").await.ok();
    assert_eq!((&all["labels"], &all["items"][0]["id"], &all["items"][0]["owner"]), (&json!(["CUI"]), &json!(folder), &json!("Bob")));
    ann.call("DELETE", &format!("/api/admin/labels/{folder}"), json!({})).await.ok();
    assert!(String::from_utf8_lossy(&visit("").await.body).contains("drawing.txt"));

    ann.call("PUT", "/api/admin/labels", json!({ "labels": ["CUI", "Board only"] })).await.ok();
    assert_eq!(bob.get("/api/me").await.ok()["labels"], json!(["CUI", "Board only"]));
    label(&open, json!("Board only")).await.ok();
    let events = log(&ann, "type=label&limit=100").await;
    let ann_took = events.iter().find(|e| e["details"]["label"].is_null()).unwrap();
    assert_eq!((events.len(), &ann_took["details"]["was"]), (4, &json!("CUI")), "{events:?}");
}

/// Keys and links go on by themselves, so they must not outlive a dismissal.
#[tokio::test(flavor = "multi_thread")]
async fn what_someone_made_rests_once_the_provider_refuses_them() {
    let w = World::new().await;
    let ann = w.administrator("ann").await;
    ann.call("PUT", "/api/admin/public-links/rules", rules(true, false, None)).await.ok();
    w.idp.people.lock().unwrap().get_mut("bob").unwrap().groups.push("admins".into());
    let (web, mac) = (w.administrator("bob").await, w.mac("bob").await);
    let key = web.call("POST", "/api/audit/keys", json!({ "name": "Key" })).await.ok()["key"].as_str().unwrap().to_owned();
    let key = Person { world: &w, credential: ("authorization", format!("Bearer {key}")) };
    let own = mac.space("My Files").await;
    let file = mac.put(&own, "plan.txt", b"plan").await;
    mac.call("POST", &format!("/api/items/{file}/public-links"), json!({ "label": "" })).await.ok();
    let state = async || {
        let link = ann.get("/api/admin/public-links").await.ok()["links"][0]["state"].as_str().unwrap().to_owned();
        let works = ann.get("/api/audit/keys").await.ok()[0]["works"].as_bool().unwrap();
        let read = key.get("/api/audit/events?limit=1").await.status;
        assert_eq!((works, link == "works"), (read == 200, read == 200), "{link} {works} {read}");
        read
    };
    let until = async |wanted: u16| {
        for _ in 0..100 {
            // One question only: it may change between two of them.
            if key.get("/api/audit/events?limit=1").await.status == wanted {
                assert_eq!(state().await, wanted);
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        panic!("it should come to {wanted}");
    };
    assert_eq!(state().await, 200);
    let disabled = |is: bool| w.idp.people.lock().unwrap().get_mut("bob").unwrap().disabled = is;

    // Signing out of the provider in a browser is no dismissal.
    assert_eq!(w.logout_everywhere(&w.idp.logout_token(json!({ "sub": "bob", "sid": "sid-bob" }))).await, 200);
    assert_eq!(state().await, 200);
    // Nor is a browser's grant that ended with it.
    w.browser("bob").await;
    w.app.db.run(|tx| Ok(tx.execute("UPDATE sessions SET refresh_token = NULL WHERE kind = 'device'", ())?)).await.unwrap();
    disabled(true);
    w.an_hour_later().await;
    assert_eq!(state().await, 200);

    // Without any session here, the provider's own word has to do.
    assert_eq!(w.logout_everywhere(&w.idp.logout_token(json!({ "sub": "bob" }))).await, 200);
    assert_eq!(state().await, 401);
    // Until they are let in again.
    disabled(false);
    let mac = w.mac("bob").await;
    assert_eq!(state().await, 200);
    // If the same word comes for someone who is still welcome, a device clears it up.
    assert_eq!(w.logout_everywhere(&w.idp.logout_token(json!({ "sub": "bob" }))).await, 200);
    until(200).await;

    // The hourly check finds it as well.
    disabled(true);
    w.an_hour_later().await;
    assert_eq!((state().await, mac.get("/api/me").await.status), (401, 401));
}

/// The server at `w`, started again from its newest backup.
async fn started_again(w: &World) -> World {
    let new = tempfile::tempdir().unwrap();
    for file in ["filgruvan.toml", "master.key", "secret"] {
        fs::copy(w.dir.path().join(file), new.path().join(file)).unwrap();
    }
    fs::rename(w.dir.path().join("nas"), new.path().join("nas")).unwrap();
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_filgruvan"));
    assert!(command.arg("--config").arg(new.path().join("filgruvan.toml")).arg("restore").output().unwrap().status.success());
    let mut config = Config::load(&new.path().join("filgruvan.toml")).unwrap();
    config.listen = format!("127.0.0.1:{}", free_port()).parse().unwrap();
    config.public_url = format!("http://localhost:{}", config.listen.port()).parse().unwrap();
    let base = format!("http://{}", config.listen);
    let lock = Lock::take(&config).unwrap();
    let app = app::start(config, lock).unwrap();
    let running = app.clone();
    tokio::spawn(async { serve::serve(running, std::future::pending()).await.unwrap() });
    for _ in 0..100 {
        if tokio::net::TcpStream::connect(app.config.listen).await.is_ok() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    World { dir: new, base, idp: w.idp.clone(), app }
}

/// What was taken away after a backup isn't given back by it.
#[tokio::test(flavor = "multi_thread")]
async fn a_restore_lets_nobody_in_again() {
    let w = World::new().await;
    let (ann, bob, lost) = (w.administrator("ann").await, w.mac("bob").await, w.mac("cat").await);
    ann.call("PUT", "/api/admin/public-links/rules", rules(true, false, None)).await.ok();
    let own = bob.space("My Files").await;
    let file = bob.put(&own, "plan.txt", b"plan").await;
    bob.call("POST", &format!("/api/items/{file}/public-links"), json!({ "label": "" })).await.ok();
    let made = ann.call("POST", "/api/audit/keys", json!({ "name": "Key" })).await.ok();
    let token = ann.call("POST", "/api/admin/scim", json!({})).await.ok()["token"].as_str().unwrap().to_owned();
    let code = w.cache_code("Oslo").await;
    let here = |code: Option<&str>| json!({
        "code": code, "address": "http://localhost:1", "certificate": "", "version": "1", "held": 0, "size": 1, "sent": 0, "fetched": 0,
    });
    let cache = "c".repeat(43);
    w.as_cache(&cache, "/api/caches/join", &here(Some(&code))).await.ok();
    assert_eq!(w.as_cache(&cache, "/api/caches/here", &here(None)).await.status, 200);
    ann.call("POST", "/api/admin/backup", json!({})).await.ok();
    ann.call("DELETE", &format!("/api/audit/keys/{}", made["id"].as_str().unwrap()), json!({})).await.ok();
    ann.call("DELETE", &format!("/api/sessions/{}", lost.get("/api/me").await.ok()["session"].as_str().unwrap()), json!({})).await.ok();
    assert_eq!(lost.get("/api/me").await.code(), "signed_out");

    let new = started_again(&w).await;
    let there = |old: &Person<'_>| Person { world: &new, credential: old.credential.clone() };
    // Devices keep their files, which may be newer than the backup, and wait.
    for device in [&bob, &lost] {
        let answer = there(device).get("/api/me").await;
        assert_eq!((answer.status, answer.code().as_str()), (401, "sign_in_again"));
    }
    let events = there(&bob).get("/api/events").await;
    assert_eq!((events.status, events.code().as_str()), (401, "sign_in_again"), "this is what a Mac's app asks");
    assert_eq!(there(&ann).get("/api/me").await.code(), "signed_out", "a browser holds nothing");
    let bearer = |token: &str| Person { world: &new, credential: ("authorization", format!("Bearer {token}")) };
    assert_eq!(bearer(made["key"].as_str().unwrap()).get("/api/audit/events").await.status, 401);
    assert_eq!(bearer(&token).get("/scim/v2/Users").await.status, 401);
    assert_eq!(new.as_cache(&cache, "/api/caches/here", &here(None)).await.status, 401);
    new.an_hour_later().await;
    assert_eq!(there(&bob).get("/api/me").await.code(), "sign_in_again");

    // An administrator signs in and looks. A link waits for its maker too.
    let ann = new.administrator("ann").await;
    assert_eq!(ann.get("/api/audit/keys").await.ok(), json!([]));
    assert_eq!(ann.get("/api/admin/caches").await.ok(), json!([]));
    let state = async || ann.get("/api/admin/public-links").await.ok()["links"][0]["state"].clone();
    assert_eq!(state().await, "switched_off");
    ann.call("PUT", "/api/admin/public-links/rules", rules(true, false, None)).await.ok();
    assert_eq!(state().await, "resting");
    let again = new.mac("bob").await;
    assert_eq!(state().await, "works");
    assert_eq!(again.get(&format!("/api/items/{file}/content")).await.body, "plan");
}
