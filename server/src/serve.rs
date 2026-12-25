//! Listening, TLS, and what every answer carries.

use crate::{
    api,
    app::{App, background, note_start, note_stop},
    audit, auth,
    config::TlsFiles,
    crypto::{Tls, TlsStream},
    store::CHUNK,
};
use axum::{
    Router,
    extract::{Request, State, connect_info::ConnectInfo},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
};
use hyper::{body::Incoming, service::service_fn};
use hyper_util::{
    rt::{TokioExecutor, TokioIo},
    server::{conn::auto::Builder, graceful::GracefulShutdown},
};
use std::{
    io,
    net::SocketAddr,
    pin::{Pin, pin},
    sync::{Arc, RwLock},
    task::{Context, Poll},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::mpsc,
};
use tower_service::Service;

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
        ("/assets/labels.js", "text/javascript; charset=utf-8", include_bytes!("../web/labels.js")),
        ("/assets/links.js", "text/javascript; charset=utf-8", include_bytes!("../web/links.js")),
        ("/assets/agents.js", "text/javascript; charset=utf-8", include_bytes!("../web/agents.js")),
        ("/assets/connect.js", "text/javascript; charset=utf-8", include_bytes!("../web/connect.js")),
        ("/assets/public.js", "text/javascript; charset=utf-8", include_bytes!("../web/public.js")),
        ("/assets/show.js", "text/javascript; charset=utf-8", include_bytes!("../web/show.js")),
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

pub(crate) enum Stream {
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

/// Accepts, and sets up TLS for each connection by itself, so that a slow or
/// hostile client delays only its own.
async fn accept(listener: TcpListener, tls: Option<Arc<RwLock<Tls>>>, ready: mpsc::Sender<(Stream, SocketAddr)>) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = ready.closed() => return,
        };
        let (stream, peer) = match accepted {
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

fn load_tls(files: &TlsFiles) -> Result<Tls, String> {
    let read = |path: &std::path::Path| std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    Tls::new(&read(&files.certificate)?, &read(&files.key)?)
}

/// Picks up a renewed certificate without a restart.
async fn watch_certificate(files: TlsFiles, tls: Arc<RwLock<Tls>>) {
    let stamp = || {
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
        match load_tls(&files) {
            Ok(new) => {
                *tls.write().unwrap() = new;
                last = current;
                tracing::info!("using the renewed certificate");
            }
            Err(e) => tracing::warn!("the renewed certificate: {e}"),
        }
    }
}

/// Listens at an address, with these certificates if there are any. Gives out
/// connections that are ready to be answered, and says where it listens.
pub(crate) async fn listen(
    address: SocketAddr, files: Option<TlsFiles>,
) -> Result<(mpsc::Receiver<(Stream, SocketAddr)>, SocketAddr), String> {
    let tls = files.as_ref().map(load_tls).transpose()?.map(|tls| Arc::new(RwLock::new(tls)));
    let listener = TcpListener::bind(address).await.map_err(|e| format!("{address}: {e}"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    if let (Some(files), Some(tls)) = (files, &tls) {
        tokio::spawn(watch_certificate(files, tls.clone()));
    }
    let (sender, ready) = mpsc::channel(64);
    tokio::spawn(accept(listener, tls, sender));
    Ok((ready, local))
}

/// How much may be on its way here over one connection before the sender has to
/// wait for an answer. A device sends everything over one, so this divided by
/// the time there and back is as fast as it can upload: at 30 ms, 2 Gbit/s.
/// With Hyper's own 1 MB it was under 270 Mbit/s, on any line.
const WINDOW: u32 = 8 << 20;

/// Answers each connection until `stop`, and then finishes what was asked.
pub(crate) async fn connections(mut ready: mpsc::Receiver<(Stream, SocketAddr)>, router: Router, stop: impl Future<Output = ()>) {
    let mut http = Builder::new(TokioExecutor::new());
    http.http2().initial_connection_window_size(WINDOW).initial_stream_window_size(CHUNK as u32);
    let open = GracefulShutdown::new();
    let mut stop = pin!(stop);
    loop {
        let (stream, peer) = tokio::select! {
            next = ready.recv() => match next { Some(next) => next, None => break },
            () = &mut stop => break,
        };
        let router = router.clone();
        let answer = service_fn(move |mut request: hyper::Request<Incoming>| {
            request.extensions_mut().insert(ConnectInfo(Peer(peer)));
            router.clone().call(request)
        });
        let connection = http.serve_connection_with_upgrades(TokioIo::new(stream), answer).into_owned();
        let connection = open.watch(connection);
        tokio::spawn(async move {
            if let Err(e) = connection.await {
                tracing::debug!("{peer}: {e}");
            }
        });
    }
    open.shutdown().await;
}

pub async fn serve(app: App, stop: impl Future<Output = ()> + Send + 'static) -> Result<(), String> {
    let config = app.config.clone();
    let (ready, local) = listen(config.listen, config.tls.clone()).await?;
    note_start(&app).await.map_err(|e| format!("{e:?}"))?;
    tokio::spawn(background(app.clone()));
    tokio::spawn(crate::words::follow(app.clone()));
    tokio::spawn(crate::reader::follow(app.clone()));
    tracing::info!("{} on {} ({})", app.crypto.module, app.crypto.platform, app.crypto.detail);
    tracing::info!("listening on {local}, as {}", config.public_url);

    // Streams of events never end by themselves, so waiting has its limit.
    let (stopping, stopped) = tokio::sync::oneshot::channel();
    let server = connections(ready, router(app.clone()), async move {
        stop.await;
        _ = stopping.send(());
    });
    let result = tokio::select! {
        () = server => Ok(()),
        _ = async { _ = stopped.await; tokio::time::sleep(Duration::from_secs(5)).await } => Ok(()),
    };
    note_stop(&app).await;
    result
}
