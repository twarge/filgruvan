//! The system's OpenSSL, for all of it: hashes, random numbers and TLS. In
//! FIPS mode this is the validated module. Hashes go through EVP, as OpenSSL's
//! older calls bypass it.

use crate::error::{Error, Result};
use hyper_util::rt::TokioIo;
use openssl::{
    hash::{Hasher, MessageDigest},
    ssl::{SslConnector, SslMethod, SslVersion},
};
use std::{
    future::Future,
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
};

/// What the server accepts, and nothing else.
const SUITES: &str = "TLS_AES_256_GCM_SHA384:TLS_AES_128_GCM_SHA256";
const GROUPS: &str = "P-256:P-384";

/// The length of the parts that a file is sent in, and hashed in.
pub const PART: usize = 4 << 20;

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = openssl::hash::hash(MessageDigest::sha256(), data).expect("OpenSSL failed to hash");
    (&*digest).try_into().unwrap()
}

/// The hash of some contents as the server has it: that of the hashes of its
/// parts.
pub struct ContentHash(Hasher);

impl Default for ContentHash {
    fn default() -> Self {
        Self(Hasher::new(MessageDigest::sha256()).expect("OpenSSL failed to hash"))
    }
}

impl ContentHash {
    pub fn part(&mut self, data: &[u8]) {
        if !data.is_empty() {
            self.0.update(&sha256(data)).expect("OpenSSL failed to hash");
        }
    }

    pub fn done(mut self) -> String {
        hex(&self.0.finish().expect("OpenSSL failed to hash"))
    }
}

pub fn hash_of(data: &[u8]) -> String {
    let mut hash = ContentHash::default();
    data.chunks(PART).for_each(|part| hash.part(part));
    hash.done()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    openssl::rand::rand_bytes(&mut bytes).expect("OpenSSL has no random numbers to give");
    bytes
}

/// 128 bits in hex.
pub fn new_id() -> String {
    hex(&random::<16>())
}

/// Connects to the server, with TLS unless it is on this very computer.
#[derive(Clone)]
pub struct Connector(Option<SslConnector>);

impl Connector {
    pub fn new(encrypted: bool) -> Result<Self> {
        let build = || {
            let mut tls = SslConnector::builder(SslMethod::tls_client())?;
            tls.set_min_proto_version(Some(SslVersion::TLS1_3))?;
            tls.set_ciphersuites(SUITES)?;
            tls.set_groups_list(GROUPS)?;
            Ok::<_, openssl::error::ErrorStack>(tls.build())
        };
        let tls = encrypted.then(build).transpose().map_err(|e| Error::Stop(format!("OpenSSL can’t be used: {e}")))?;
        Ok(Self(tls))
    }
}

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<tokio_openssl::SslStream<TcpStream>>),
}

impl tower_service::Service<hyper::Uri> for Connector {
    type Response = TokioIo<Stream>;
    type Error = io::Error;
    type Future = Pin<Box<dyn Future<Output = io::Result<TokioIo<Stream>>> + Send>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, uri: hyper::Uri) -> Self::Future {
        let tls = self.0.clone();
        Box::pin(async move {
            let work = async {
                let host = uri.host().unwrap_or_default().trim_matches(['[', ']']).to_owned();
                let port = uri.port_u16().unwrap_or(if tls.is_some() { 443 } else { 80 });
                let stream = TcpStream::connect((host.as_str(), port)).await?;
                stream.set_nodelay(true)?;
                let Some(tls) = tls else { return Ok(TokioIo::new(Stream::Plain(stream))) };
                let ssl = tls.configure()?.into_ssl(&host)?;
                let mut stream = tokio_openssl::SslStream::new(ssl, stream)?;
                Pin::new(&mut stream).connect().await.map_err(io::Error::other)?;
                Ok(TokioIo::new(Stream::Tls(Box::new(stream))))
            };
            tokio::time::timeout(Duration::from_secs(20), work).await.map_err(|_| io::ErrorKind::TimedOut)?
        })
    }
}

impl hyper_util::client::legacy::connect::Connection for Stream {
    fn connected(&self) -> hyper_util::client::legacy::connect::Connected {
        hyper_util::client::legacy::connect::Connected::new()
    }
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, data),
            Self::Tls(s) => Pin::new(s).poll_write(cx, data),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_hash_as_on_the_server() {
        for len in [0, 1, PART - 1, PART, PART + 1, 2 * PART + 5] {
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let parts: Vec<_> = data.chunks(PART).map(filgruvan::crypto::sha256).collect();
            assert_eq!(hash_of(&data), filgruvan::model::content_hash(parts.iter().map(|p| &p[..])), "{len}");
        }
    }
}
