//! A real server in this process, computers that sync with it, and a line
//! between them that can be cut.
#![allow(dead_code)]

#[path = "../../../server/tests/support/idp.rs"]
mod idp;

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use bytes::Bytes;
use filer::{
    disk::Disk,
    item::{Item, Kind},
    records::Records,
    server::{Fuse, Server},
    sync::{Engine, Outcome, Settings},
};
use filgruvan::{
    app::{self, App, Lock},
    config::Config,
    crypto::{new_secret, sha256},
    db::Db,
    keys::MasterKeys,
    serve,
    store::Store,
};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Request};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

pub struct World {
    pub dir: tempfile::TempDir,
    pub base: String,
    pub idp: Arc<idp::Idp>,
    pub app: App,
}

fn private(path: &Path, text: &str) {
    fs::write(path, text).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn configure(dir: &Path, issuer: &str, tls: bool) -> Config {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (scheme, files) = if tls { ("https", "[tls]\ncertificate = \"cert.pem\"\nkey = \"key.pem\"") } else { ("http", "") };
    let text = format!(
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
        {files}
        "#,
        idp::CLIENT
    );
    fs::write(dir.join("filgruvan.toml"), text).unwrap();
    Config::load(&dir.join("filgruvan.toml")).unwrap()
}

/// A certificate for `name` that vouches for itself.
pub fn certify(dir: &Path, name: &str) {
    use openssl::{asn1::Asn1Time, bn::BigNum, ec::*, hash::MessageDigest, nid::Nid, pkey::PKey, x509::*};
    let key = PKey::from_ec_key(EcKey::generate(&EcGroup::from_curve_name(Nid::X9_62_PRIME256V1).unwrap()).unwrap()).unwrap();
    let mut subject = X509Name::builder().unwrap();
    subject.append_entry_by_text("CN", name).unwrap();
    let subject = subject.build();
    let mut new = X509::builder().unwrap();
    new.set_version(2).unwrap();
    new.set_serial_number(&BigNum::from_u32(1).unwrap().to_asn1_integer().unwrap()).unwrap();
    new.set_subject_name(&subject).unwrap();
    new.set_issuer_name(&subject).unwrap();
    new.set_pubkey(&key).unwrap();
    new.set_not_before(&Asn1Time::days_from_now(0).unwrap()).unwrap();
    new.set_not_after(&Asn1Time::days_from_now(1).unwrap()).unwrap();
    let names = extension::SubjectAlternativeName::new().dns(name).build(&new.x509v3_context(None, None)).unwrap();
    new.append_extension(names).unwrap();
    new.sign(&key, MessageDigest::sha256()).unwrap();
    fs::write(dir.join("cert.pem"), new.build().to_pem().unwrap()).unwrap();
    private(&dir.join("key.pem"), &String::from_utf8(key.private_key_to_pem_pkcs8().unwrap()).unwrap());
}

async fn get(url: &str, cookie: &str) -> (HeaderMap, String) {
    if url.starts_with("https:") {
        let client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new());
        let client = client.build::<_, Full<Bytes>>(filer::crypto::Connector::new(true).unwrap());
        let request = Request::builder().uri(url).header("cookie", cookie).body(Full::new(Bytes::new())).unwrap();
        let answer = client.request(request).await.unwrap();
        let headers = answer.headers().clone();
        let body = answer.into_body().collect().await.unwrap().to_bytes();
        return (headers, String::from_utf8_lossy(&body).into_owned());
    }
    let url = Url::parse(&url.replacen("http://localhost", "http://127.0.0.1", 1)).unwrap();
    let stream = tokio::net::TcpStream::connect((url.host_str().unwrap(), url.port().unwrap())).await.unwrap();
    let (mut sender, connection) = hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream)).await.unwrap();
    tokio::spawn(connection);
    let request = Request::builder().uri(&url[url::Position::BeforePath..]).header("host", "test").header("cookie", cookie);
    let answer = sender.send_request(request.body(Full::new(Bytes::new())).unwrap()).await.unwrap();
    let headers = answer.headers().clone();
    let body = answer.into_body().collect().await.unwrap().to_bytes();
    (headers, String::from_utf8_lossy(&body).into_owned())
}

fn location(headers: &HeaderMap) -> String {
    headers["location"].to_str().unwrap().to_owned()
}

/// Goes to the provider as `who` and back, as a browser would. Returns what
/// the server says at last.
pub async fn visit(start: &str, who: &str) -> (HeaderMap, String) {
    let (begun, body) = get(start, "").await;
    assert!(begun.contains_key("set-cookie"), "{body}");
    let flow = begun["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
    let (back, _) = get(&format!("{}&as={}", location(&begun), who.to_lowercase()), "").await;
    get(&location(&back), &flow).await
}

impl World {
    pub async fn new() -> Self {
        Self::with(None).await
    }

    /// With a name to certify, the server speaks TLS.
    pub async fn with(certified: Option<&str>) -> Self {
        let people: &[(&str, &[&str])] = &[("Ann", &["users", "admins"]), ("Bob", &["users"])];
        let idp = idp::Idp::start(0, people).await;
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("nas")).unwrap();
        private(&dir.path().join("secret"), idp::SECRET);
        if let Some(name) = certified {
            certify(dir.path(), name);
        }
        let config = configure(dir.path(), &idp.issuer, certified.is_some());
        // This makes the folders too.
        let lock = Lock::take(&config).unwrap();
        MasterKeys::generate().save(&config.master_key, false).unwrap();
        let store = Store::init(&config.storage).unwrap();
        Db::open(&config.database(), Some(&store)).unwrap();
        Self::start(dir, idp, config, lock).await
    }

    async fn start(dir: tempfile::TempDir, idp: Arc<idp::Idp>, config: Config, lock: Lock) -> Self {
        let base = match config.is_https() {
            true => format!("https://localhost:{}", config.listen.port()),
            false => format!("http://{}", config.listen),
        };
        let app = app::start(config, lock).unwrap();
        let running = app.clone();
        tokio::spawn(async { serve::serve(running, std::future::pending()).await.unwrap() });
        while tokio::net::TcpStream::connect(app.config.listen).await.is_err() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Self { dir, base, idp, app }
    }

    pub fn back_up(&self) -> PathBuf {
        let backup = self.dir.path().join("backup.db");
        self.app.db.copy_to(&backup).unwrap();
        backup
    }

    /// Another server that has the files of this one, and its database as of
    /// the backup. The rest is as `filgruvan restore` does it.
    pub async fn restored(&self, backup: &Path) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let copied = std::process::Command::new("cp").arg("-R").arg(self.dir.path().join(".")).arg(dir.path()).status().unwrap();
        assert!(copied.success());
        let config = configure(dir.path(), &self.idp.issuer, false);
        for end in ["", "-wal", "-shm"] {
            _ = fs::remove_file(format!("{}{end}", config.database().display()));
        }
        fs::copy(backup, config.database()).unwrap();
        let lock = Lock::take(&config).unwrap();
        let new = Self::start(dir, self.idp.clone(), config, lock).await;
        new.app.db.run(|tx| Ok(filgruvan::db::restored(tx)?)).await.unwrap();
        new
    }

    pub async fn sql(&self, sql: &'static str) {
        self.app.db.run(move |tx| Ok(tx.execute_batch(sql)?)).await.unwrap();
    }

    pub async fn token(&self, who: &str) -> String {
        let verifier = new_secret();
        let challenge = B64.encode(sha256(verifier.as_bytes()));
        let (headers, _) = visit(&format!("{}/auth/device?name=Test&state=s&challenge={challenge}", self.base), who).await;
        let url = Url::parse(&location(&headers)).unwrap();
        let code = url.query_pairs().find(|(key, _)| key == "code").unwrap().1.into_owned();
        let server = Server::new(Url::parse(&self.base).unwrap(), None).unwrap();
        let body = json!({ "code": code, "verifier": verifier });
        let got: Value = server.call(hyper::Method::POST, "/auth/device/token", &body).await.unwrap();
        got["token"].as_str().unwrap().to_owned()
    }

    pub async fn server(&self, who: &str) -> Server {
        Server::new(Url::parse(&self.base).unwrap(), Some(self.token(who).await)).unwrap()
    }

    /// The server as someone sees it who changes things elsewhere.
    pub async fn elsewhere(&self, who: &str) -> Elsewhere {
        let server = self.server(who).await;
        let mine = server.tops().await.unwrap().items.into_iter().find(|item| !item.shared).unwrap().id;
        Elsewhere { server, mine }
    }

    pub async fn computer(&self, who: &str) -> Computer {
        Computer::new(self.server(who).await, who)
    }
}

pub struct Elsewhere {
    pub server: Server,
    /// The personal space.
    pub mine: String,
}

impl Elsewhere {
    /// Paths are from the top of the personal space.
    pub async fn find(&self, path: &str) -> Option<Item> {
        let mut at = self.server.item(&self.mine).await.unwrap();
        for name in path.split('/').filter(|name| !name.is_empty()) {
            at = self.server.children(&at.id, None).await.unwrap().items.into_iter().find(|item| item.name == name)?;
        }
        Some(at)
    }

    pub async fn at(&self, path: &str) -> Item {
        self.find(path).await.unwrap_or_else(|| panic!("no {path} on the server"))
    }

    fn split(path: &str) -> (&str, &str) {
        path.rsplit_once('/').unwrap_or(("", path))
    }

    pub async fn folder(&self, path: &str) -> Item {
        let (parent, name) = Self::split(path);
        self.server.make_folder(&self.at(parent).await.id, name, 1_700_000_000_000).await.unwrap()
    }

    pub async fn write(&self, path: &str, text: impl Into<Bytes>) -> Item {
        let text = text.into();
        let sent = self.server.begin(text.len() as u64).await.unwrap();
        if !text.is_empty() {
            self.server.send_part(&sent, 0, text).await.unwrap();
        }
        let body = match self.find(path).await {
            Some(item) => json!({ "item": item.id, "base": item.content_rev }),
            None => {
                let (parent, name) = Self::split(path);
                json!({ "parent": self.at(parent).await.id, "name": name })
            }
        };
        self.server.commit(&sent, &body).await.unwrap().item
    }

    pub async fn mv(&self, from: &str, to: &str) {
        let (parent, name) = Self::split(to);
        let patch = json!({ "parent": self.at(parent).await.id, "name": name });
        self.server.update(&self.at(from).await.id, &patch).await.unwrap();
    }

    pub async fn remove(&self, path: &str) {
        let item = self.at(path).await;
        let patch = json!({ "trashed": true, "base": item.content_rev, "seen": item.meta_rev });
        self.server.update(&item.id, &patch).await.unwrap();
    }

    pub async fn read(&self, item: &Item) -> Vec<u8> {
        let mut download = self.server.contents(&format!("/api/items/{}/content", item.id), 0, None).await.unwrap();
        let mut all = vec![];
        while let Some(data) = download.next().await.unwrap() {
            all.extend_from_slice(&data);
        }
        all
    }

    /// All of the personal space, as `Computer::tree` shows it.
    pub async fn tree(&self) -> BTreeMap<String, String> {
        let mut all = BTreeMap::new();
        let mut todo = vec![(self.mine.clone(), String::new())];
        while let Some((id, above)) = todo.pop() {
            for item in self.server.children(&id, None).await.unwrap().items {
                let path = format!("{above}{}", item.name);
                let text = match item.kind {
                    Kind::File => show(&self.read(&item).await),
                    Kind::Link => format!("-> {}", item.target.clone().unwrap()),
                    Kind::Package => "package".into(),
                    _ => {
                        todo.push((item.id.clone(), format!("{path}/")));
                        "/".into()
                    }
                };
                all.insert(path, text);
            }
        }
        all
    }
}

fn show(data: &[u8]) -> String {
    if data.len() > 200 { format!("{} bytes {}", data.len(), filer::crypto::hash_of(data)) } else { String::from_utf8_lossy(data).into_owned() }
}

/// Shares a folder of Ann's with Bob, or ends that.
pub async fn share(ann: &Elsewhere, folder: &str, role: Option<&str>) {
    let people: serde_json::Value = ann.server.get("/api/people", &[("q", "Bob")]).await.unwrap();
    let mut to = people[0].clone();
    to["role"] = serde_json::json!(role);
    ann.server.call::<serde_json::Value>(hyper::Method::PUT, &format!("/api/items/{folder}/sharing"), &to).await.unwrap();
}

pub fn quick() -> Settings {
    Settings {
        quiet: Duration::from_millis(30),
        aside: Duration::from_millis(100),
        many: 20,
        parallel: 4,
        stretch: Duration::from_secs(20),
    }
}

/// A computer with a synced folder.
pub struct Computer {
    pub home: tempfile::TempDir,
    pub engine: Option<Engine>,
    pub server: Server,
    pub settings: Settings,
    who: String,
}

impl Computer {
    pub fn new(server: Server, who: &str) -> Self {
        // Not where the system keeps temporary files: that can be a disk in
        // memory, which is another kind.
        let home = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
        Disk::prepare(&home.path().join("Filer")).unwrap();
        let mut new = Self { home, engine: None, server, settings: quick(), who: who.to_owned() };
        new.start(Fuse::default());
        new
    }

    /// Starts the client anew, as after a crash.
    pub fn start(&mut self, fuse: Fuse) {
        self.engine = None;
        let root = self.home.path().join("Filer");
        let id = fs::read_to_string(root.join(".filer/id")).unwrap();
        let mut disk = Disk::open(&root, &id).unwrap();
        let mut server = self.server.clone();
        (disk.fuse, server.fuse) = (fuse.clone(), fuse);
        let records = Records::open(&self.records()).unwrap();
        self.engine = Some(Engine::new(server, disk, records, id, self.who.clone(), self.settings.clone()));
    }

    pub fn records(&self) -> PathBuf {
        self.home.path().join("records.db")
    }

    pub fn at(&self, path: &str) -> PathBuf {
        let mine = self.home.path().join("Filer/My Files");
        if path.is_empty() { mine } else { mine.join(path) }
    }

    pub fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        fs::write(self.at(path), text).unwrap();
    }

    pub fn read(&self, path: &str) -> String {
        show(&fs::read(self.at(path)).unwrap_or_else(|e| panic!("{path}: {e}")))
    }

    pub fn has(&self, path: &str) -> bool {
        self.at(path).symlink_metadata().is_ok()
    }

    pub fn mv(&self, from: &str, to: &str) {
        fs::rename(self.at(from), self.at(to)).unwrap();
    }

    pub async fn step(&mut self) -> filer::error::Result<Outcome> {
        self.engine.as_mut().unwrap().settle().await
    }

    /// Syncs until nothing is left that only has to wait for a moment.
    pub async fn sync(&mut self) -> Outcome {
        let begun = std::time::Instant::now();
        loop {
            let done = self.step().await.unwrap();
            let kept = fs::read_dir(self.home.path().join("Filer/.filer/aside")).unwrap().count();
            match done.again.filter(|again| *again < Duration::from_secs(1)) {
                Some(again) if begun.elapsed() < Duration::from_secs(20) => tokio::time::sleep(again).await,
                Some(_) => panic!("never done: {done:?}\n{:#?}\n{}", self.tree(), self.dump()),
                None => {
                    assert_eq!(kept, 0, "something is left aside: {done:?} {:?}", fs::read_dir(self.home.path().join("Filer/.filer/aside")).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>());
                    return done;
                }
            }
        }
    }

    /// The same, when nothing is expected to be wrong.
    pub async fn sync_well(&mut self) {
        let done = self.sync().await;
        assert!(done.problems.is_empty() && done.held == 0, "{done:?}");
    }

    /// What it has noted, for when a test fails.
    pub fn dump(&self) -> String {
        let records = self.engine.as_ref().unwrap().work.records();
        let mut lines: Vec<_> = records
            .items
            .values()
            .map(|i| format!("server {} in {:?}: “{}” {:?} rev {} trashed {:?}", &i.id[..4], i.parent.as_deref().map(|p| &p[..4]), i.name, i.kind, i.content_rev, i.trashed))
            .chain(records.synced.values().map(|s| {
                format!("synced {} in {:?}: “{}” “{}” {:?} rev {} inode {}", &s.id[..4], s.parent.as_deref().map(|p| &p[..4]), s.name, s.served, s.kind, s.rev, s.inode)
            }))
            .collect();
        lines.sort();
        lines.join("\n")
    }

    /// All that is in the personal space here.
    pub fn tree(&self) -> BTreeMap<String, String> {
        fn add(at: &Path, above: &str, all: &mut BTreeMap<String, String>) {
            for entry in fs::read_dir(at).into_iter().flatten().map(Result::unwrap) {
                let path = format!("{above}{}", entry.file_name().to_string_lossy());
                let kind = entry.file_type().unwrap();
                let text = if kind.is_symlink() {
                    format!("-> {}", fs::read_link(entry.path()).unwrap().display())
                } else if kind.is_dir() {
                    if filer::names::is_package(&path) {
                        "package".into()
                    } else {
                        add(&entry.path(), &format!("{path}/"), all);
                        "/".into()
                    }
                } else {
                    show(&fs::read(entry.path()).unwrap())
                };
                all.insert(path, text);
            }
        }
        let mut all = BTreeMap::new();
        add(&self.at(""), "", &mut all);
        all
    }
}

/// Passes on what is said between a client and the server, until it has
/// passed on so many bytes. Then every connection is cut, and new ones too.
pub struct Line {
    pub address: Url,
    left: Arc<AtomicI64>,
}

impl Line {
    pub async fn to(server: &str) -> Self {
        let to = Url::parse(server).unwrap();
        let to = format!("{}:{}", to.host_str().unwrap(), to.port().unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = Url::parse(&format!("http://{}/", listener.local_addr().unwrap())).unwrap();
        let left = Arc::new(AtomicI64::new(i64::MAX));
        let line = Self { address, left: left.clone() };
        tokio::spawn(async move {
            while let Ok((here, _)) = listener.accept().await {
                let Ok(there) = tokio::net::TcpStream::connect(&to).await else { continue };
                let (left, (hr, hw), (tr, tw)) = (left.clone(), here.into_split(), there.into_split());
                tokio::spawn(async move {
                    // When one direction ends, both do.
                    tokio::select! {
                        () = pass(hr, tw, left.clone()) => {}
                        () = pass(tr, hw, left) => {}
                    }
                });
            }
        });
        line
    }

    pub fn cut_after(&self, bytes: i64) {
        self.left.store(bytes, Ordering::SeqCst);
    }

    pub fn mend(&self) {
        self.cut_after(i64::MAX);
    }
}

async fn pass(mut from: tokio::net::tcp::OwnedReadHalf, mut to: tokio::net::tcp::OwnedWriteHalf, left: Arc<AtomicI64>) {
    let mut data = vec![0; 16 << 10];
    loop {
        let len = match from.read(&mut data).await {
            Ok(len) if len > 0 => len,
            _ => return,
        };
        let may = left.fetch_sub(len as i64, Ordering::SeqCst).clamp(0, len as i64) as usize;
        if to.write_all(&data[..may]).await.is_err() || may < len {
            return;
        }
    }
}

/// Numbers that look random, and are the same each time.
pub struct Dice(pub u64);

impl Dice {
    pub fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % sides as u64) as usize
    }
}
