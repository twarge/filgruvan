//! Listening, TLS, and what every answer carries.

use crate::{
    api,
    app::{App, background, note_start, note_stop},
    audit, auth,
    config::Config,
    crypto::{Tls, TlsStream},
};
use axum::{
    Router,
    extract::{Request, State, connect_info::Connected},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    serve::{IncomingStream, Listener},
};
use std::{
    io,
    net::SocketAddr,
    pin::Pin,
    sync::{Arc, RwLock},
    task::{Context, Poll},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};

pub fn router(app: App) -> Router {
    Router::new()
        .merge(api::routes())
        .merge(auth::routes())
        .route("/healthz", get(async || "ok"))
        .merge(web::routes())
        .layer(middleware::from_fn_with_state(app.clone(), audit::watch))
        .layer(middleware::from_fn_with_state(app.clone(), headers))
        .with_state(app)
}

async fn headers(State(app): State<App>, request: Request, next: Next) -> Response {
    const PAGE: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; \
        media-src 'self'; frame-src 'self'; connect-src 'self'; manifest-src 'self'; base-uri 'none'; \
        form-action 'none'; frame-ancestors 'none'";
    let private = !request.uri().path().starts_with("/assets/");
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    let mut set = |name: HeaderName, value: &'static str| {
        headers.entry(name).or_insert(HeaderValue::from_static(value));
    };
    set(header::CONTENT_SECURITY_POLICY, PAGE);
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    // Addresses here can hold a sign-in code: tell nobody.
    set(header::REFERRER_POLICY, "no-referrer");
    set(HeaderName::from_static("cross-origin-resource-policy"), "same-origin");
    if private {
        set(header::CACHE_CONTROL, "no-store");
    }
    if app.config.is_https() {
        set(header::STRICT_TRANSPORT_SECURITY, "max-age=31536000");
    }
    response
}

/// The web interface, compiled into the server.
mod web {
    use super::*;
    use crate::crypto::{hex, sha256};

    const FILES: &[(&str, &str, &[u8])] = &[
        ("/assets/app.js", "text/javascript; charset=utf-8", include_bytes!("../web/app.js")),
        ("/assets/files.js", "text/javascript; charset=utf-8", include_bytes!("../web/files.js")),
        ("/assets/past.js", "text/javascript; charset=utf-8", include_bytes!("../web/past.js")),
        ("/assets/admin.js", "text/javascript; charset=utf-8", include_bytes!("../web/admin.js")),
        ("/assets/search.js", "text/javascript; charset=utf-8", include_bytes!("../web/search.js")),
        ("/assets/share.js", "text/javascript; charset=utf-8", include_bytes!("../web/share.js")),
        ("/assets/ui.js", "text/javascript; charset=utf-8", include_bytes!("../web/ui.js")),
        ("/assets/app.css", "text/css; charset=utf-8", include_bytes!("../web/app.css")),
        ("/assets/icon.svg", "image/svg+xml", include_bytes!("../web/icon.svg")),
    ];

    pub fn routes() -> Router<App> {
        let mut router = Router::new();
        for &(path, kind, body) in FILES {
            let tag = format!("\"{}\"", hex(&sha256(body)[..8]));
            router = router.route(
                path,
                get(async move |request: Request| {
                    let headers =
                        [(header::CONTENT_TYPE, kind), (header::ETAG, &tag), (header::CACHE_CONTROL, "no-cache")];
                    if request.headers().get(header::IF_NONE_MATCH).is_some_and(|v| v == tag.as_str()) {
                        (StatusCode::NOT_MODIFIED, headers).into_response()
                    } else {
                        (headers, body).into_response()
                    }
                }),
            );
        }
        // Every other address is a place in the interface.
        router.fallback(get(async || {
            ([(header::CONTENT_TYPE, "text/html; charset=utf-8")], include_str!("../web/index.html"))
        }))
    }
}

/// The address at the other end.
#[derive(Clone)]
pub struct Peer(pub SocketAddr);

impl Connected<IncomingStream<'_, Incoming>> for Peer {
    fn connect_info(stream: IncomingStream<'_, Incoming>) -> Self {
        Self(*stream.remote_addr())
    }
}

/// Connections that are ready to talk: TLS is already set up.
struct Incoming {
    ready: mpsc::Receiver<(Stream, SocketAddr)>,
    local: SocketAddr,
}

enum Stream {
    Tls(Box<TlsStream>),
    Plain(TcpStream),
}

macro_rules! either {
    ($self:ident, $stream:ident => $call:expr) => {
        match $self.get_mut() {
            Stream::Tls(s) => {
                let $stream = Pin::new(&mut **s);
                $call
            }
            Stream::Plain(s) => {
                let $stream = Pin::new(s);
                $call
            }
        }
    };
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context, buf: &mut ReadBuf) -> Poll<io::Result<()>> {
        either!(self, s => s.poll_read(cx, buf))
    }
}
impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context, buf: &[u8]) -> Poll<io::Result<usize>> {
        either!(self, s => s.poll_write(cx, buf))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        either!(self, s => s.poll_flush(cx))
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context) -> Poll<io::Result<()>> {
        either!(self, s => s.poll_shutdown(cx))
    }
}

impl Listener for Incoming {
    type Io = Stream;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Stream, SocketAddr) {
        match self.ready.recv().await {
            Some(connection) => connection,
            None => std::future::pending().await,
        }
    }
    fn local_addr(&self) -> io::Result<SocketAddr> {
        Ok(self.local)
    }
}

/// Accepts, and sets up TLS for each connection by itself, so that a slow or
/// hostile client delays only its own.
async fn accept(listener: TcpListener, tls: Option<Arc<RwLock<Tls>>>, ready: mpsc::Sender<(Stream, SocketAddr)>) {
    loop {
        let (stream, peer) = match listener.accept().await {
            Ok(connection) => connection,
            Err(e) => {
                tracing::warn!("accepting a connection: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        _ = stream.set_nodelay(true);
        let (tls, ready) = (tls.as_ref().map(|tls| tls.read().unwrap().clone()), ready.clone());
        tokio::spawn(async move {
            let stream = match tls {
                None => Stream::Plain(stream),
                Some(tls) => match tokio::time::timeout(Duration::from_secs(10), tls.accept(stream)).await {
                    Ok(Ok(stream)) => Stream::Tls(Box::new(stream)),
                    Ok(Err(e)) => return tracing::debug!("TLS with {peer}: {e}"),
                    Err(_) => return,
                },
            };
            _ = ready.send((stream, peer)).await;
        });
    }
}

fn load_tls(config: &Config) -> Result<Option<Tls>, String> {
    let Some(files) = &config.tls else { return Ok(None) };
    let read = |path: &std::path::Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    Tls::new(&read(&files.certificate)?, &read(&files.key)?).map(Some)
}

/// Picks up a renewed certificate without a restart.
async fn watch_certificate(config: Config, tls: Arc<RwLock<Tls>>) {
    let stamp = || {
        let files = config.tls.as_ref()?;
        let modified = |p: &std::path::Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        Some((modified(&files.certificate)?, modified(&files.key)?))
    };
    let mut last: Option<(SystemTime, SystemTime)> = stamp();
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let current = stamp();
        if current.is_none() || current == last {
            continue;
        }
        // If the two files don't match yet, try again in a minute.
        match load_tls(&config) {
            Ok(Some(new)) => {
                *tls.write().unwrap() = new;
                last = current;
                tracing::info!("using the renewed certificate");
            }
            Ok(None) => return,
            Err(e) => tracing::warn!("the renewed certificate: {e}"),
        }
    }
}

pub async fn serve(app: App, stop: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
    let config = app.config.clone();
    let tls = load_tls(&config)?.map(|tls| Arc::new(RwLock::new(tls)));
    let listener = TcpListener::bind(config.listen).await.map_err(|e| format!("{}: {e}", config.listen))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    if let Some(tls) = &tls {
        tokio::spawn(watch_certificate(config.clone(), tls.clone()));
    }
    note_start(&app).await.map_err(|e| format!("{e:?}"))?;
    let (sender, ready) = mpsc::channel(64);
    tokio::spawn(accept(listener, tls, sender));
    tokio::spawn(background(app.clone()));
    tokio::spawn(crate::words::follow(app.clone()));
    tokio::spawn(crate::reader::follow(app.clone()));
    tracing::info!("{} on {} ({})", app.crypto.module, app.crypto.platform, app.crypto.detail);
    tracing::info!("listening on {local}, as {}", config.public_url);

    // Streams of events never end by themselves, so waiting has its limit.
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let server = axum::serve(
        Incoming { ready, local },
        router(app.clone()).into_make_service_with_connect_info::<Peer>(),
    )
    .with_graceful_shutdown(async move {
        stop.await;
        _ = stopping.send(());
    });
    let result = tokio::select! {
        result = async { server.await } => result.map_err(|e| e.to_string()),
        _ = async { _ = stopped.await; tokio::time::sleep(Duration::from_secs(5)).await } => Ok(()),
    };
    note_stop(&app).await;
    result
}
