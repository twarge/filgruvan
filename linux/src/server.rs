//! A Filgruvan server, as this client talks to it.

use crate::{
    crypto::{Connector, PART},
    error::{Error, Refusal, Result},
    item::{Changes, Committed, Item, Page, Received, Sent},
};
use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{Method, Request, Response, body::Incoming, header};
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;
use url::Url;

/// How long the server may say nothing.
const PATIENCE: Duration = Duration::from_secs(90);

/// Lets the tests stop everything after so many steps, as a crash or a lost
/// connection would. Each step that changes something passes here twice:
/// before it, and after it but before anyone knows.
#[derive(Clone, Default)]
pub struct Fuse(Option<Arc<AtomicI64>>);

impl Fuse {
    pub fn after(steps: i64) -> Self {
        Self(Some(Arc::new(AtomicI64::new(steps))))
    }

    pub fn step(&self) -> Result<()> {
        match &self.0 {
            Some(left) if left.fetch_sub(1, Ordering::SeqCst) <= 0 => Err(Error::Stop("The fuse has blown.".into())),
            _ => Ok(()),
        }
    }

    pub fn has_blown(&self) -> bool {
        self.0.as_ref().is_some_and(|left| left.load(Ordering::SeqCst) < 0)
    }
}

#[derive(Clone)]
pub struct Server {
    pub address: Url,
    token: Option<String>,
    client: Client<Connector, Full<Bytes>>,
    /// Turns to send a part, whatever number of files they are of. Each is in
    /// memory here and there until all of it has arrived.
    pub turns: Arc<Semaphore>,
    pub fuse: Fuse,
}

/// Reads an address as someone would type it. Plain HTTP is only for a server
/// on this very computer.
pub fn address(text: &str) -> Option<Url> {
    let text = text.trim();
    let text = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
    let mut url = Url::parse(&text).ok()?;
    let host = url.host_str().filter(|host| !host.is_empty())?;
    let is_local = ["localhost", "127.0.0.1", "[::1]"].contains(&host);
    if !(url.scheme() == "https" || url.scheme() == "http" && is_local) || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Some(url)
}

impl Server {
    pub fn new(address: Url, token: Option<String>) -> Result<Self> {
        let connector = Connector::new(address.scheme() == "https")?;
        let client = Client::builder(TokioExecutor::new()).pool_idle_timeout(Duration::from_secs(30)).build(connector);
        Ok(Self { address, token, client, turns: Arc::new(Semaphore::new(8)), fuse: Fuse::default() })
    }

    pub fn url(&self, path: &str, query: &[(&str, &str)]) -> Url {
        let mut url = self.address.clone();
        url.set_path(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    /// The token is for one server, so redirects aren't followed.
    async fn send(&self, method: Method, url: &Url, headers: &[(header::HeaderName, String)], body: Bytes) -> Result<Response<Incoming>> {
        // The whole address could have a sign-in in it.
        tracing::trace!("{method} {}", url.path());
        let mut request = Request::builder().method(method).uri(url.as_str()).header("x-filgruvan-keeps-apart", "1");
        if let Some(token) = &self.token {
            request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        for (name, value) in headers {
            request = request.header(name, value);
        }
        let request = request.body(Full::new(body)).map_err(|e| Error::Stop(format!("A request made no sense: {e}")))?;
        let answer = tokio::time::timeout(PATIENCE, self.client.request(request)).await;
        let answer = answer.map_err(|_| Error::Offline("it doesn’t answer".into()))?.map_err(|e| Error::Offline(reason(&e)))?;
        if answer.status().is_success() {
            return Ok(answer);
        }
        let status = answer.status().as_u16();
        let body = read(answer, 1 << 20).await?;
        match serde_json::from_slice::<Refusal>(&body) {
            // The server is there, but what it needs isn't.
            Ok(refusal) if [502, 503, 504].contains(&status) => Err(Error::Offline(refusal.message)),
            Ok(refusal) => Err(Error::Refused(Refusal { status, ..refusal })),
            // Not our server's words: a proxy, or another server altogether.
            Err(_) => Err(Error::Offline(format!("something else answered, with {status}"))),
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        parse(&read(self.send(Method::GET, &self.url(path, query), &[], Bytes::new()).await?, 1 << 30).await?)
    }

    /// Anything that changes something.
    pub async fn call<T: DeserializeOwned>(&self, method: Method, path: &str, body: &Value) -> Result<T> {
        let json = [(header::CONTENT_TYPE, "application/json".to_owned())];
        self.fuse.step()?;
        let answer = read(self.send(method, &self.url(path, &[]), &json, body.to_string().into()).await?, 1 << 28).await?;
        self.fuse.step()?;
        parse(&answer)
    }

    async fn send_data<T: DeserializeOwned>(&self, method: Method, path: &str, data: Bytes) -> Result<T> {
        self.fuse.step()?;
        let answer = read(self.send(method, &self.url(path, &[]), &[], data).await?, 1 << 20).await?;
        self.fuse.step()?;
        parse(&answer)
    }

    /// Whether a Filgruvan server answers here, and not some other one.
    pub async fn is_there(&self) -> Result<bool> {
        match self.send(Method::GET, &self.url("/healthz", &[]), &[], Bytes::new()).await {
            Ok(answer) => Ok(read(answer, 1000).await.is_ok_and(|body| &body[..] == b"ok")),
            Err(Error::Refused(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    // MARK: Items

    pub async fn item(&self, id: &str) -> Result<Item> {
        self.get(&format!("/api/items/{id}"), &[]).await
    }

    /// The space of whoever is signed in.
    pub async fn own_space(&self) -> Result<String> {
        let me: Value = self.get("/api/me", &[]).await?;
        let own = me["desktop_and_documents"]["folder"].as_str();
        own.map(str::to_owned).ok_or_else(|| Error::Stop("The server doesn’t say whose files these are.".into()))
    }

    /// What the server calls the drive with its files, if it is new enough to say.
    pub async fn drive_name(&self) -> Result<Option<String>> {
        let me: Value = self.get("/api/me", &[]).await?;
        Ok(me["drive_name"].as_str().map(str::to_owned))
    }

    pub async fn tops(&self) -> Result<Page> {
        self.get("/api/spaces", &[]).await
    }

    pub async fn children(&self, id: &str, after: Option<&str>) -> Result<Page> {
        let mut query = vec![("limit", "1000")];
        query.extend(after.map(|after| ("after", after)));
        self.get(&format!("/api/items/{id}/children"), &query).await
    }

    pub async fn changes(&self, since: &str) -> Result<Changes> {
        self.get("/api/changes", &[("since", since)]).await
    }

    pub async fn update(&self, id: &str, patch: &Value) -> Result<Item> {
        self.call(Method::PATCH, &format!("/api/items/{id}"), patch).await
    }

    pub async fn make_folder(&self, parent: &str, name: &str, modified: i64) -> Result<Item> {
        self.call(Method::POST, "/api/folders", &json!({ "parent": parent, "name": name, "modified": modified })).await
    }

    pub async fn make_link(&self, parent: &str, name: &str, target: &str) -> Result<Item> {
        self.call(Method::POST, "/api/links", &json!({ "parent": parent, "name": name, "target": target })).await
    }

    // MARK: Contents

    /// Starts an upload of this length, and says what it is called.
    pub async fn begin(&self, size: u64) -> Result<String> {
        let made: Value = self.call(Method::POST, "/api/uploads", &json!({ "size": size })).await?;
        made["id"].as_str().map(str::to_owned).ok_or_else(strange)
    }

    pub async fn received(&self, upload: &str) -> Result<Vec<u64>> {
        Ok(self.get::<Received>(&format!("/api/uploads/{upload}"), &[]).await?.received)
    }

    pub async fn send_part(&self, upload: &str, part: u64, data: Bytes) -> Result<()> {
        self.send_data::<Value>(Method::PUT, &format!("/api/uploads/{upload}/parts/{part}"), data).await.map(drop)
    }

    pub async fn finish(&self, upload: &str) -> Result<Sent> {
        self.call(Method::POST, &format!("/api/uploads/{upload}/finish"), &json!({})).await
    }

    /// All of a small file at once.
    pub async fn send_small(&self, data: Bytes) -> Result<Sent> {
        assert!(data.len() <= PART);
        self.send_data(Method::POST, "/api/uploads/small", data).await
    }

    pub async fn commit(&self, upload: &str, body: &Value) -> Result<Committed> {
        self.call(Method::POST, &format!("/api/uploads/{upload}/commit"), body).await
    }

    pub async fn commit_package(&self, body: &Value) -> Result<Committed> {
        self.call(Method::POST, "/api/packages", body).await
    }

    /// If the server can't be told, it forgets the upload by itself in a while.
    pub async fn discard(&self, upload: &str) {
        _ = self.call::<Value>(Method::DELETE, &format!("/api/uploads/{upload}"), &json!({})).await;
    }

    /// Contents, from `from` on if they still are those of `tag`.
    pub async fn contents(&self, path: &str, from: u64, tag: Option<&str>) -> Result<Download> {
        let mut headers = vec![];
        if let Some(tag) = tag.filter(|_| from > 0) {
            headers = vec![(header::RANGE, format!("bytes={from}-")), (header::IF_RANGE, tag.to_owned())];
        }
        let answer = self.send(Method::GET, &self.url(path, &[]), &headers, Bytes::new()).await?;
        let text = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok());
        Ok(Download {
            revision: text("x-filgruvan-revision").and_then(|v| v.parse().ok()),
            tag: text("etag").map(str::to_owned),
            from: if answer.status() == 206 { from } else { 0 },
            body: answer.into_body(),
        })
    }

    /// Runs `heard` once connected and after every change, until the
    /// connection ends.
    pub async fn listen(&self, mut heard: impl FnMut()) -> Result<()> {
        let mut body = self.send(Method::GET, &self.url("/api/events", &[]), &[], Bytes::new()).await?.into_body();
        let mut line = vec![];
        while let Some(data) = next(&mut body).await? {
            for byte in data {
                if byte != b'\n' {
                    line.push(byte);
                    continue;
                }
                if line.starts_with(b"event:") {
                    heard();
                }
                line.clear();
            }
        }
        Err(Error::Offline("the connection ended".into()))
    }
}

pub struct Download {
    pub revision: Option<i64>,
    pub tag: Option<String>,
    /// Where it begins.
    pub from: u64,
    body: Incoming,
}

impl Download {
    pub async fn next(&mut self) -> Result<Option<Bytes>> {
        next(&mut self.body).await
    }
}

/// The server sends something at least every 20 seconds, even with no news.
async fn next(body: &mut Incoming) -> Result<Option<Bytes>> {
    loop {
        let frame = tokio::time::timeout(PATIENCE, body.frame()).await.map_err(|_| Error::Offline("it stopped sending".into()))?;
        match frame.transpose().map_err(|e| Error::Offline(e.to_string()))? {
            None => return Ok(None),
            Some(frame) => {
                if let Ok(data) = frame.into_data() {
                    return Ok(Some(data));
                }
            }
        }
    }
}

async fn read(answer: Response<Incoming>, most: usize) -> Result<Bytes> {
    let body = tokio::time::timeout(PATIENCE * 2, Limited::new(answer.into_body(), most).collect()).await;
    let body = body.map_err(|_| Error::Offline("it stopped sending".into()))?;
    Ok(body.map_err(|e| Error::Offline(e.to_string()))?.to_bytes())
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|e| {
        tracing::warn!("an answer made no sense: {e}");
        strange()
    })
}

fn strange() -> Error {
    Error::Offline("it didn’t answer as expected".into())
}

/// The last cause says the most.
fn reason(error: &dyn std::error::Error) -> String {
    let mut last = error;
    while let Some(next) = last.source() {
        last = next;
    }
    last.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_as_people_type_them() {
        let read = |text| address(text).map(String::from);
        assert_eq!(read("files.example.com").as_deref(), Some("https://files.example.com/"));
        assert_eq!(read(" https://files.example.com:8443/files?x=1#y ").as_deref(), Some("https://files.example.com:8443/"));
        assert_eq!(read("http://localhost:8443").as_deref(), Some("http://localhost:8443/"));
        for bad in ["", "http://files.example.com", "https://ann:secret@files.example.com", "ftp://x", "https://"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}
