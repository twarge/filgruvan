//! A program for an office with many devices, `filgruvan cache`: large files
//! come through its internet line once, and from here to each device.
//!
//! It holds parts of files as they are in the store, each file encrypted with a
//! key of its own that never comes here. So it needs no care of its own: what
//! it sends is worth nothing without the server, which tells a device the key.
//! A device also brings a ticket. The server says what that is for.
//!
//! If the store is in the same office, it can read there and fetches nothing.
//! See docs/office-cache.md, and `api::nearby` for the server's side.

pub mod home;

use crate::{
    config::{TlsFiles, is_local},
    api::caches::Here,
    crypto::{self, OVERHEAD, Over, fetch, fetch_over, hex, new_secret, sha256},
    serve::{connections, listen},
    store::{CHUNK, chunks, sealed_chunk, sealed_chunk_len},
};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Path as Part, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    net::{IpAddr, SocketAddr, UdpSocket},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{OnceCell, OwnedSemaphorePermit, Semaphore};
use url::Url;

/// `cache.toml`. `cache.example.toml` explains each setting.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub server: Url,
    pub listen: SocketAddr,
    /// Where devices reach it, if that isn't this machine's own address.
    pub address: Option<Url>,
    /// Where the parts are kept.
    pub data: PathBuf,
    /// How much of them, in GB.
    pub size: u64,
    pub key_file: PathBuf,
    /// The server's own store, if it is mounted here.
    pub store: Option<PathBuf>,
    pub tls: Option<TlsFiles>,
    #[serde(default = "yes")]
    pub require_fips: bool,
}

fn yes() -> bool {
    true
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let mut settings: Self = toml::from_str(&fs::read_to_string(path).map_err(|e| at(&e))?).map_err(|e| at(&e))?;
        let folder = path.parent().unwrap_or(Path::new("."));
        settings.data = folder.join(&settings.data);
        settings.key_file = folder.join(&settings.key_file);
        settings.store = settings.store.map(|store| folder.join(store));
        if let Some(tls) = &mut settings.tls {
            (tls.certificate, tls.key) = (folder.join(&tls.certificate), folder.join(&tls.key));
        }
        if settings.server.scheme() != "https" && !is_local(&settings.server) {
            return Err(at(&"server must be an https address"));
        }
        if settings.tls.is_none() && !settings.listen.ip().is_loopback() {
            return Err(at(&"without [tls], it may only listen on 127.0.0.1 or [::1]"));
        }
        if settings.size == 0 {
            return Err(at(&"size must be at least 1"));
        }
        Ok(settings)
    }

    pub(crate) fn key(&self) -> Result<String, String> {
        use std::os::unix::fs::PermissionsExt;
        let at = |e: &dyn std::fmt::Display| format!("the key {}: {e}", self.key_file.display());
        if fs::metadata(&self.key_file).map_err(|e| at(&e))?.permissions().mode() & 0o077 != 0 {
            return Err(at(&"other users can read it. Run “chmod 600” on it"));
        }
        Ok(fs::read_to_string(&self.key_file).map_err(|e| at(&e))?.trim().to_owned())
    }

    /// Makes the key and the certificate if there are none.
    pub fn prepare(&self) -> Result<(), String> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        if !self.key_file.exists() {
            let made = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&self.key_file);
            made.and_then(|mut file| writeln!(file, "{}", new_secret())).map_err(|e| format!("the key {}: {e}", self.key_file.display()))?;
        }
        self.tls.as_ref().map_or(Ok(()), home::certificate)
    }

    /// What the server has to know, except for the numbers.
    fn here(&self) -> Result<Here, String> {
        let certificate = self.tls.as_ref().map(|tls| {
            let at = |e: &dyn std::fmt::Display| format!("{}: {e}", tls.certificate.display());
            let chain = fs::read(&tls.certificate).map_err(|e| at(&e))?;
            Ok::<_, String>(hex(&sha256(&CertificateDer::from_pem_slice(&chain).map_err(|e| at(&e))?)))
        });
        let address = match &self.address {
            Some(address) => address.clone(),
            None => {
                let own = if self.listen.ip().is_unspecified() { own_address(&self.server)? } else { self.listen.ip() };
                let scheme = if self.tls.is_some() { "https" } else { "http" };
                let address = format!("{scheme}://{}", SocketAddr::new(own, self.listen.port()));
                address.parse().map_err(|e| format!("{address}: {e}"))?
            }
        };
        let version = env!("CARGO_PKG_VERSION").into();
        let size = self.size.saturating_mul(1_000_000_000);
        Ok(Here { code: None, address, certificate: certificate.transpose()?.unwrap_or_default(), version, held: 0, size, sent: 0, fetched: 0 })
    }
}

// MARK: - What is kept

/// The parts on this machine's disk. The ones not used for longest go first.
struct Shelf {
    folder: PathBuf,
    most: u64,
    held: u64,
    clock: u64,
    /// Length, and when it was last used by `clock`.
    parts: HashMap<String, (u64, u64)>,
    by_use: BTreeMap<u64, String>,
}

impl Shelf {
    fn open(folder: &Path, most: u64) -> io::Result<Self> {
        let folder = folder.join("parts");
        fs::create_dir_all(&folder)?;
        let mut found: Vec<(SystemTime, String, u64)> = vec![];
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let (name, about) = (entry.file_name().into_string().unwrap_or_default(), entry.metadata()?);
            if name.ends_with(".new") {
                // Cut off while it was written.
                fs::remove_file(entry.path())?;
            } else if about.is_file() && name.contains('-') {
                found.push((about.modified()?, name, about.len()));
            }
        }
        found.sort();
        let mut shelf = Self { folder, most, held: 0, clock: 0, parts: HashMap::new(), by_use: BTreeMap::new() };
        found.into_iter().for_each(|(_, name, length)| shelf.add(name, length));
        shelf.shrink(most);
        Ok(shelf)
    }

    fn add(&mut self, name: String, length: u64) {
        self.forget(&name);
        self.clock += 1;
        self.held += length;
        self.by_use.insert(self.clock, name.clone());
        self.parts.insert(name, (length, self.clock));
    }

    fn forget(&mut self, name: &str) {
        if let Some((length, used)) = self.parts.remove(name) {
            self.held -= length;
            self.by_use.remove(&used);
        }
    }

    fn shrink(&mut self, most: u64) {
        while self.held > most
            && let Some((_, name)) = self.by_use.pop_first()
        {
            _ = fs::remove_file(self.folder.join(&name));
            self.forget(&name);
        }
    }

    /// Where it is, if it is there. It counts as used.
    fn find(&mut self, name: &str) -> Option<PathBuf> {
        let (length, _) = *self.parts.get(name)?;
        self.add(name.to_owned(), length);
        Some(self.folder.join(name))
    }
}

/// A part from the shelf. A disk can go bad, and only the devices could tell.
fn take(shelf: &Mutex<Shelf>, name: &str) -> Option<Vec<u8>> {
    let path = shelf.lock().unwrap().find(name)?;
    let mut data = fs::read(&path).unwrap_or_default();
    if data.len() > 32 && sha256(&data[32..]) == data[..32] {
        data.drain(..32);
        return Some(data);
    }
    tracing::warn!("{name} was damaged or gone");
    _ = fs::remove_file(path);
    shelf.lock().unwrap().forget(name);
    None
}

fn put(shelf: &Mutex<Shelf>, name: &str, part: &[u8]) {
    let folder = shelf.lock().unwrap().folder.clone();
    let (temporary, data) = (folder.join(format!("{name}.new")), [&sha256(part)[..], part].concat());
    let written = fs::write(&temporary, &data).and_then(|()| fs::rename(&temporary, folder.join(name)));
    let mut shelf = shelf.lock().unwrap();
    match written {
        Ok(()) => {
            shelf.add(name.to_owned(), data.len() as u64);
            let most = shelf.most;
            shelf.shrink(most);
        }
        Err(e) => {
            // The disk may be fuller than the settings expect.
            tracing::warn!("a part could not be kept: {e}");
            _ = fs::remove_file(temporary);
            let most = shelf.held - shelf.held / 8;
            shelf.shrink(most);
        }
    }
}

// MARK: - Answering

/// What a ticket is for.
struct Opened {
    object: String,
    size: u64,
}

/// A part in memory, for as long as anyone is being sent it. Only so many are.
type Held = OnceCell<(Bytes, OwnedSemaphorePermit)>;

struct Cache {
    server: Url,
    key: String,
    store: Option<PathBuf>,
    shelf: Arc<Mutex<Shelf>>,
    /// By the hash of the ticket, with the last time it was used.
    opened: Mutex<HashMap<[u8; 32], (Instant, Arc<OnceCell<Opened>>)>>,
    held: Mutex<HashMap<(String, u64), Weak<Held>>>,
    memory: Arc<Semaphore>,
    line: Semaphore,
    sent: AtomicU64,
    fetched: AtomicU64,
}

/// After this without a request, a device has to come with a new ticket.
const IDLE: Duration = Duration::from_secs(600);
const MOST_TICKETS: usize = 10_000;

enum Trouble {
    /// The server knows no such ticket.
    Unknown,
    Away(String),
}

impl IntoResponse for Trouble {
    fn into_response(self) -> Response {
        match self {
            Self::Unknown => StatusCode::UNAUTHORIZED.into_response(),
            Self::Away(why) => {
                tracing::warn!("{why}");
                StatusCode::BAD_GATEWAY.into_response()
            }
        }
    }
}

impl Cache {
    async fn ask(&self, method: &str, path: &str, body: String) -> Result<Vec<u8>, Trouble> {
        let _turn = self.line.acquire().await.unwrap();
        let url = self.server.join(path).map_err(|e| Trouble::Away(e.to_string()))?;
        let headers = [("authorization", format!("Bearer {}", self.key)), ("content-type", "application/json".into())];
        match fetch(method, url.as_str(), &headers, body.into_bytes(), Duration::from_secs(120)).await {
            Ok(answer) if answer.status == 200 => Ok(answer.body),
            Ok(answer) if answer.status == 404 => Err(Trouble::Unknown),
            Ok(answer) if answer.status == 401 => Err(Trouble::Away("the server doesn’t know this cache’s key".into())),
            Ok(answer) => Err(Trouble::Away(format!("the server answered {}", answer.status))),
            Err(e) => Err(Trouble::Away(format!("the server: {e}"))),
        }
    }

    /// Several requests come with a new ticket at once, and it can be shown
    /// only once.
    async fn open(&self, ticket: &str) -> Result<Arc<OnceCell<Opened>>, Trouble> {
        let name = sha256(ticket.as_bytes());
        let cell = {
            let mut opened = self.opened.lock().unwrap();
            if opened.len() >= MOST_TICKETS {
                opened.retain(|_, (used, _)| used.elapsed() < IDLE);
            }
            if opened.len() >= MOST_TICKETS && !opened.contains_key(&name) {
                return Err(Trouble::Away("too many tickets at once".into()));
            }
            let entry = opened.entry(name).or_insert_with(|| (Instant::now(), Arc::default()));
            if entry.0.elapsed() >= IDLE {
                *entry = (Instant::now(), Arc::default());
            }
            entry.0 = Instant::now();
            entry.1.clone()
        };
        let redeemed = cell.get_or_try_init(async || {
            #[derive(Deserialize)]
            struct Answer {
                object: String,
                size: u64,
            }
            let body = serde_json::json!({ "ticket": ticket }).to_string();
            let answer = self.ask("POST", "/api/nearby/tickets", body).await?;
            let Answer { object, size } = serde_json::from_slice(&answer).map_err(|e| Trouble::Away(format!("the server: {e}")))?;
            // It becomes the name of a file here.
            if crate::db::is_id(&object) { Ok(Opened { object, size }) } else { Err(Trouble::Unknown) }
        });
        if let Err(trouble) = redeemed.await {
            self.opened.lock().unwrap().remove(&name);
            return Err(trouble);
        }
        Ok(cell)
    }

    /// Reads or fetches a part once for all who want it at the same time.
    async fn part(&self, opened: &Opened, index: u64) -> Result<Arc<Held>, Trouble> {
        let held = {
            let mut held = self.held.lock().unwrap();
            if held.len() > 1000 {
                held.retain(|_, part| part.strong_count() > 0);
            }
            let known = held.entry((opened.object.clone(), index)).or_default();
            known.upgrade().unwrap_or_else(|| {
                let new = Arc::new(Held::new());
                *known = Arc::downgrade(&new);
                new
            })
        };
        held.get_or_try_init(async || {
            let room = tokio::time::timeout(Duration::from_secs(100), self.memory.clone().acquire_owned());
            let room = room.await.map_err(|_| Trouble::Away("too many are being sent something".into()))?.unwrap();
            Ok((self.find(&opened.object, opened.size, index).await?.into(), room))
        })
        .await?;
        Ok(held)
    }

    async fn find(&self, object: &str, size: u64, index: u64) -> Result<Vec<u8>, Trouble> {
        if let Some(store) = self.store.clone() {
            let id = object.to_owned();
            let read = tokio::task::spawn_blocking(move || sealed_chunk(&store, &id, size, index));
            match tokio::time::timeout(Duration::from_secs(10), read).await {
                Ok(Ok(Ok(part))) => return Ok(part),
                Ok(Ok(Err(e))) => tracing::warn!("the store: {e}"),
                _ => tracing::warn!("the store doesn’t answer"),
            }
        }
        let name = format!("{object}-{index}");
        let (shelf, wanted) = (self.shelf.clone(), name.clone());
        let kept = tokio::task::spawn_blocking(move || take(&shelf, &wanted)).await;
        if let Ok(Some(part)) = kept
            && part.len() == sealed_chunk_len(size, index)
        {
            return Ok(part);
        }
        let part = self.ask("GET", &format!("/api/nearby/objects/{object}/parts/{index}"), String::new()).await?;
        if part.len() != sealed_chunk_len(size, index) {
            return Err(Trouble::Away("the server sent a part of the wrong length".into()));
        }
        self.fetched.fetch_add(part.len() as u64, Ordering::Relaxed);
        let shelf = self.shelf.clone();
        let kept = tokio::task::spawn_blocking(move || {
            put(&shelf, &name, &part);
            part
        });
        kept.await.map_err(|e| Trouble::Away(e.to_string()))
    }
}

async fn send(State(cache): State<Arc<Cache>>, Part(index): Part<u64>, headers: HeaderMap) -> Result<Response, Trouble> {
    let ticket = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    let opened = cache.open(ticket.ok_or(Trouble::Unknown)?).await?;
    let opened = opened.get().expect("it was just opened");
    if index >= chunks(opened.size) {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    let held = cache.part(opened, index).await?;
    let part = held.get().expect("it was just read").0.clone();
    cache.sent.fetch_add(part.len() as u64, Ordering::Relaxed);
    const PIECE: usize = 256 << 10;
    let length = part.len();
    // Each piece keeps the part in memory for others until it is sent.
    let pieces = (0..length).step_by(PIECE).map(move |from| {
        let _held = &held;
        Ok::<_, std::convert::Infallible>(part.slice(from..length.min(from + PIECE)))
    });
    let headers = [(header::CONTENT_LENGTH, length.to_string()), (header::CONTENT_TYPE, "application/octet-stream".into())];
    Ok((headers, Body::from_stream(futures_util::stream::iter(pieces))).into_response())
}

/// Says now and then what it was good for.
async fn report(cache: Arc<Cache>) {
    let mut last = (0, 0);
    loop {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        let now = (cache.sent.load(Ordering::Relaxed), cache.fetched.load(Ordering::Relaxed));
        if now != last {
            let megabytes = |n: u64| n / 1_000_000;
            let held = cache.shelf.lock().unwrap().held;
            tracing::info!(
                "in the last hour, {} MB went to devices and {} MB came from the server. {} MB are kept",
                megabytes(now.0 - last.0), megabytes(now.1 - last.1), megabytes(held)
            );
            last = now;
        }
    }
}

// MARK: - What the server knows of it

/// This machine's address on the way to the server. Nothing is sent for it.
fn own_address(server: &Url) -> Result<IpAddr, String> {
    let way = |to: (&str, u16)| {
        let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
        socket.connect(to).ok()?;
        Some(socket.local_addr().ok()?.ip()).filter(|own| !own.is_unspecified())
    };
    // A server may only have an IPv6 address. Then it is the way to anywhere.
    let own = way((server.host_str().unwrap_or(""), server.port_or_known_default().unwrap_or(443)));
    let own = own.or_else(|| way(("192.0.2.1", 443)));
    own.ok_or_else(|| "This machine has no IPv4 address. Set “address” in the settings".into())
}

/// The server's address and the code in a link that an administrator got.
pub fn link(text: &str) -> Option<(Url, String)> {
    let mut url: Url = text.trim().parse().ok()?;
    let code = url.path().strip_prefix("/cache/")?.trim_end_matches('/').to_owned();
    if code.is_empty() || code.contains('/') || !(url.scheme() == "https" || (url.scheme() == "http" && is_local(&url))) {
        return None;
    }
    url.set_path("");
    url.set_query(None);
    url.set_fragment(None);
    (url.username().is_empty() && url.password().is_none()).then_some((url, code))
}

#[derive(Deserialize)]
struct Known {
    name: String,
}

/// Sends what this cache is. The answer has its name.
async fn tell(over: Over, settings: &Settings, key: &str, path: &str, here: &Here) -> Result<Known, (u16, String)> {
    let away = |why: String| (0, why);
    let url = settings.server.join(path).map_err(|e| away(e.to_string()))?;
    let headers = [("authorization", format!("Bearer {key}")), ("content-type", "application/json".into())];
    let body = serde_json::to_vec(here).map_err(|e| away(e.to_string()))?;
    let answer = fetch_over(over, "POST", url.as_str(), &headers, body, Duration::from_secs(20)).await.map_err(away)?;
    if answer.status == 200 {
        return serde_json::from_slice(&answer.body).map_err(|e| away(e.to_string()));
    }
    let said = serde_json::from_slice::<serde_json::Value>(&answer.body).unwrap_or_default();
    Err((answer.status, said["message"].as_str().map_or_else(|| format!("it answered {}", answer.status), str::to_owned)))
}

/// Has the server know this cache, by the code in a link. Returns its name there.
pub async fn join(settings: &Settings, code: &str) -> Result<String, String> {
    let here = Here { code: Some(code.into()), ..settings.here()? };
    match tell(Over::Any, settings, &settings.key()?, "/api/caches/join", &here).await {
        Ok(known) => Ok(known.name),
        Err((404, _)) => Err("This link was used already, or is older than an hour. Get a new one from an administrator".into()),
        Err((_, why)) => Err(format!("{}: {why}", settings.server)),
    }
}

/// Tells the server every few minutes that this cache is there. It learns the
/// office's addresses from that, of which there may be one of each kind.
async fn check_in(settings: Settings, cache: Arc<Cache>) {
    let mut last = None;
    let mut wait = Duration::from_secs(5);
    loop {
        let mine = settings.clone();
        // Looking up a name can take long.
        let here = tokio::task::spawn_blocking(move || mine.here()).await.map_err(|e| e.to_string()).flatten();
        let now = match here {
            Ok(here) => {
                let (sent, fetched) = (cache.sent.load(Ordering::Relaxed), cache.fetched.load(Ordering::Relaxed));
                let here = Here { held: cache.shelf.lock().unwrap().held, sent, fetched, ..here };
                let ask = |over| tell(over, &settings, &cache.key, "/api/caches/here", &here);
                match tokio::join!(ask(Over::V4), ask(Over::V6)) {
                    (Ok(known), _) | (_, Ok(known)) => Ok(format!("the server knows it as “{}”, at {}", known.name, here.address)),
                    (Err((401, _)), _) | (_, Err((401, _))) => {
                        Err("the server doesn’t know this cache any more. Get a new link from an administrator, and use it with --join".into())
                    }
                    // What the server said is worth more than why it can't be reached.
                    (Err((0, _)), Err((status, why))) if status > 0 => Err(why),
                    (Err((_, why)), _) => Err(format!("the server: {why}")),
                }
            }
            Err(why) => Err(why),
        };
        let is_there = now.is_ok();
        if last.as_ref() != Some(&now) {
            match &now {
                Ok(text) => tracing::info!("{text}"),
                Err(why) => tracing::warn!("{why}"),
            }
            last = Some(now);
        }
        wait = if is_there { EACH } else { (wait * 2).min(EACH) };
        tokio::time::sleep(wait).await;
    }
}

/// The server takes it for gone after three times that.
const EACH: Duration = Duration::from_secs(300);

// MARK: - Running

pub async fn run(settings: Settings, stop: impl Future<Output = ()>) -> Result<(), String> {
    crypto::self_test()?;
    let status = crypto::status();
    if settings.require_fips && !status.fips_mode {
        return Err(format!("{} To run without FIPS anyway, set require_fips = false", status.detail));
    }
    let shelf = Shelf::open(&settings.data, settings.size.saturating_mul(1_000_000_000));
    let shelf = shelf.map_err(|e| format!("{}: {e}", settings.data.display()))?;
    let cache = Arc::new(Cache {
        server: settings.server.clone(),
        key: settings.key()?,
        store: settings.store.clone(),
        shelf: Arc::new(Mutex::new(shelf)),
        opened: Mutex::default(),
        held: Mutex::default(),
        memory: Arc::new(Semaphore::new(MEMORY / (CHUNK as usize + OVERHEAD))),
        line: Semaphore::new(8),
        sent: AtomicU64::new(0),
        fetched: AtomicU64::new(0),
    });
    let (ready, local) = listen(settings.listen, settings.tls.clone()).await?;
    let (reports, news) = (tokio::spawn(report(cache.clone())), tokio::spawn(check_in(settings.clone(), cache.clone())));
    tracing::info!("{} on {} ({})", status.module, status.platform, status.detail);
    tracing::info!("listening on {local}, a cache for {}", settings.server);
    let router = Router::new().route("/healthz", get(async || "ok")).route("/parts/{part}", get(send)).with_state(cache);
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let answering = connections(ready, router, async move {
        stop.await;
        _ = stopping.send(());
    });
    tokio::select! {
        () = answering => {}
        _ = async { _ = stopped.await; tokio::time::sleep(Duration::from_secs(5)).await } => {}
    }
    reports.abort();
    news.abort();
    Ok(())
}

/// For parts that are being sent.
const MEMORY: usize = 256 << 20;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shelf_keeps_what_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let shelf = Mutex::new(Shelf::open(dir.path(), 400).unwrap());
        let part = |n: u8| vec![n; 68]; // 100 with its hash
        for n in 0..4 {
            put(&shelf, &format!("a-{n}"), &part(n));
        }
        assert_eq!(take(&shelf, "a-0"), Some(part(0)));
        put(&shelf, "a-4", &part(4));
        assert!(take(&shelf, "a-1").is_none() && take(&shelf, "a-0").is_some(), "the one not used for longest goes");
        assert_eq!(fs::read_dir(dir.path().join("parts")).unwrap().count(), 4);
        // The same one again takes no more room.
        put(&shelf, "a-4", &part(5));
        assert_eq!(shelf.lock().unwrap().held, 400);
        assert_eq!(take(&shelf, "a-4"), Some(part(5)));

        // What is damaged is no longer there.
        fs::write(dir.path().join("parts/a-4"), [7; 100]).unwrap();
        assert!(take(&shelf, "a-4").is_none() && !dir.path().join("parts/a-4").exists());
        // It finds all again, but nothing that was cut off, and keeps to a new limit.
        fs::write(dir.path().join("parts/a-9.new"), "x").unwrap();
        drop(shelf);
        let shelf = Shelf::open(dir.path(), 200).unwrap();
        assert_eq!((shelf.held, shelf.parts.len()), (200, 2));
        assert_eq!(fs::read_dir(dir.path().join("parts")).unwrap().count(), 2);
    }

    #[test]
    fn a_link_says_which_server() {
        let read = |text: &str| link(text).map(|(url, code)| (url.to_string(), code));
        assert_eq!(read(" https://files.example.com/cache/abc\n"), Some(("https://files.example.com/".into(), "abc".into())));
        assert_eq!(read("http://localhost:8443/cache/abc"), Some(("http://localhost:8443/".into(), "abc".into())));
        for wrong in ["", "abc", "https://files.example.com", "https://files.example.com/cache/", "http://files.example.com/cache/abc",
            "https://files.example.com/cache/abc/program", "https://a:b@files.example.com/cache/abc"] {
            assert_eq!(read(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn the_example_is_a_good_start() {
        let settings = Settings::load(Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/cache.example.toml"))).unwrap();
        assert!(settings.require_fips && settings.tls.is_some() && settings.store.is_none() && settings.size == 200);
    }
}
