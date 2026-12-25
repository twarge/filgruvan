//! Apple's corecrypto: CommonCrypto for hashing and random bytes, and
//! CryptoKit, Security and URLSession through `apple/CoreCrypto.swift`.
//!
//! TLS is rustls with corecrypto doing all of its arithmetic, limited to
//! AES-GCM, the NIST curves and the hybrid with ML-KEM. Network.framework would
//! be the more native choice, but has no public way to refuse X25519 by itself,
//! which is not approved for key agreement.

use super::{NONCE, Refused, Status, TAG, Validation, WRAPPED};
use rustls::{
    CipherSuite, NamedGroup, SignatureAlgorithm, SignatureScheme, SupportedCipherSuite, Tls13CipherSuite,
    crypto::{
        ActiveKeyExchange, CipherSuiteCommon, CompletedKeyExchange, CryptoProvider, GetRandomFailed, KeyProvider,
        SecureRandom, SharedSecret, SupportedKxGroup, WebPkiSupportedAlgorithms,
        cipher::{
            AeadKey, InboundOpaqueMessage, InboundPlainMessage, Iv, MessageDecrypter, MessageEncrypter, Nonce,
            OutboundOpaqueMessage, OutboundPlainMessage, PrefixedPayload, Tls13AeadAlgorithm, UnsupportedOperationError,
            make_tls13_aad,
        },
        hash, hmac,
        tls13::HkdfUsingHmac,
    },
    sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey},
};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use std::{
    ffi::{CString, c_char, c_int, c_void},
    sync::Arc,
    time::Duration,
};
use tokio::net::TcpStream;
use zeroize::Zeroizing;

unsafe extern "C" {
    fn fg_gcm_seal_random(
        key: *const u8, key_len: usize, aad: *const u8, aad_len: usize, plain: *const u8, plain_len: usize,
        nonce: *mut u8, sealed: *mut u8,
    ) -> c_int;
    fn fg_gcm_seal_tls13(
        key: *const u8, key_len: usize, nonce: *const u8, aad: *const u8, aad_len: usize, plain: *const u8,
        plain_len: usize, sealed: *mut u8,
    ) -> c_int;
    fn fg_gcm_open(
        key: *const u8, key_len: usize, nonce: *const u8, aad: *const u8, aad_len: usize, sealed: *const u8,
        sealed_len: usize, plain: *mut u8,
    ) -> c_int;
    fn fg_kw_wrap(kek: *const u8, plain: *const u8, wrapped: *mut u8) -> c_int;
    fn fg_kw_unwrap(kek: *const u8, wrapped: *const u8, plain: *mut u8) -> c_int;
    fn fg_verify_rs256(
        pkcs1: *const u8, pkcs1_len: usize, message: *const u8, message_len: usize, sig: *const u8, sig_len: usize,
    ) -> c_int;
    fn fg_verify_es256(point: *const u8, message: *const u8, message_len: usize, sig: *const u8) -> c_int;
    fn fg_verify_es384(point: *const u8, message: *const u8, message_len: usize, sig: *const u8) -> c_int;
    fn fg_ecdh_new(bits: c_int, point: *mut u8) -> *mut c_void;
    fn fg_ecdh_agree(object: *mut c_void, peer: *const u8, peer_len: usize, secret: *mut u8) -> c_int;
    fn fg_hybrid_exists() -> bool;
    fn fg_hybrid_answer(peer: *const u8, peer_len: usize, share: *mut u8, secret: *mut u8) -> c_int;
    fn fg_signer_new(kind: c_int, der: *const u8, len: usize) -> *mut c_void;
    fn fg_signer_sign(object: *mut c_void, message: *const u8, len: usize, out: *mut u8, capacity: usize) -> isize;
    fn fg_object_free(object: *mut c_void);
    fn fg_http(
        over: c_int, method: *const c_char, url: *const c_char, headers: *const c_char, body: *const u8, body_len: usize,
        patience: f64, context: *mut c_void, done: extern "C" fn(*mut c_void, c_int, *const u8, usize),
    );

    // CommonCrypto
    fn CCRandomGenerateBytes(bytes: *mut u8, count: usize) -> i32;
    fn CC_SHA256_Init(c: *mut Sha256Context) -> c_int;
    fn CC_SHA256_Update(c: *mut Sha256Context, data: *const u8, len: u32) -> c_int;
    fn CC_SHA256_Final(md: *mut u8, c: *mut Sha256Context) -> c_int;
    fn CC_SHA384_Init(c: *mut Sha384Context) -> c_int;
    fn CC_SHA384_Update(c: *mut Sha384Context, data: *const u8, len: u32) -> c_int;
    fn CC_SHA384_Final(md: *mut u8, c: *mut Sha384Context) -> c_int;
    fn CCKeyDerivationPBKDF(
        algorithm: u32, password: *const u8, password_len: usize, salt: *const u8, salt_len: usize, prf: u32,
        rounds: u32, key: *mut u8, key_len: usize,
    ) -> i32;
    fn CCHmac(algorithm: u32, key: *const u8, key_len: usize, data: *const u8, len: usize, mac: *mut u8);
}

fn ok(status: c_int) -> Result<(), Refused> {
    if status == 0 { Ok(()) } else { Err(Refused) }
}

pub fn random(out: &mut [u8]) -> Result<(), Refused> {
    ok(unsafe { CCRandomGenerateBytes(out.as_mut_ptr(), out.len()) })
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut context = Sha256::new();
    context.add(data);
    context.end()
}

/// PBKDF2 with HMAC-SHA-256.
pub fn stretch(password: &[u8], salt: &[u8; 16], rounds: u32) -> Result<[u8; 32], Refused> {
    const PBKDF2: u32 = 2;
    const HMAC_SHA256: u32 = 3;
    let mut out = [0; 32];
    ok(unsafe {
        CCKeyDerivationPBKDF(
            PBKDF2, password.as_ptr(), password.len(), salt.as_ptr(), salt.len(), HMAC_SHA256, rounds,
            out.as_mut_ptr(), out.len(),
        )
    })?;
    Ok(out)
}

pub fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8], out: &mut [u8]) -> Result<(), Refused> {
    assert_eq!(out.len(), NONCE + plain.len() + TAG);
    let (nonce, sealed) = out.split_at_mut(NONCE);
    ok(unsafe {
        fg_gcm_seal_random(
            key.as_ptr(), 32, aad.as_ptr(), aad.len(), plain.as_ptr(), plain.len(), nonce.as_mut_ptr(),
            sealed.as_mut_ptr(),
        )
    })
}

pub fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8], out: &mut [u8]) -> Result<(), Refused> {
    assert_eq!(sealed.len(), NONCE + out.len() + TAG);
    let (nonce, sealed) = sealed.split_at(NONCE);
    ok(unsafe {
        fg_gcm_open(
            key.as_ptr(), 32, nonce.as_ptr(), aad.as_ptr(), aad.len(), sealed.as_ptr(), sealed.len(), out.as_mut_ptr(),
        )
    })
}

pub fn wrap(kek: &[u8; 32], plain: &[u8; 32]) -> Result<[u8; WRAPPED], Refused> {
    let mut out = [0; WRAPPED];
    ok(unsafe { fg_kw_wrap(kek.as_ptr(), plain.as_ptr(), out.as_mut_ptr()) })?;
    Ok(out)
}

pub fn unwrap(kek: &[u8; 32], wrapped: &[u8; WRAPPED]) -> Result<[u8; 32], Refused> {
    let mut out = [0; 32];
    ok(unsafe { fg_kw_unwrap(kek.as_ptr(), wrapped.as_ptr(), out.as_mut_ptr()) })?;
    Ok(out)
}

pub fn verify_rs256(n: &[u8], e: &[u8], message: &[u8], sig: &[u8]) -> bool {
    let key = der::rsa_public_key(n, e);
    let status = unsafe {
        fg_verify_rs256(key.as_ptr(), key.len(), message.as_ptr(), message.len(), sig.as_ptr(), sig.len())
    };
    status == 0
}

pub fn verify_es256(point: &[u8; 64], message: &[u8], sig: &[u8; 64]) -> bool {
    unsafe { fg_verify_es256(point.as_ptr(), message.as_ptr(), message.len(), sig.as_ptr()) == 0 }
}

pub fn verify_es384(point: &[u8; 96], message: &[u8], sig: &[u8; 96]) -> bool {
    unsafe { fg_verify_es384(point.as_ptr(), message.as_ptr(), message.len(), sig.as_ptr()) == 0 }
}

pub async fn fetch_over(
    over: super::Over, method: &str, url: &str, headers: &[(&str, String)], body: Vec<u8>, patience: Duration,
) -> Result<super::Response, String> {
    extern "C" fn done(context: *mut c_void, status: c_int, body: *const u8, len: usize) {
        let out = unsafe { &mut *context.cast::<Option<(c_int, Vec<u8>)>>() };
        let body = if body.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(body, len) } };
        *out = Some((status, body.to_vec()));
    }
    if over == super::Over::Public {
        // URLSession looks the name up again by itself. An answer that changes
        // in between would get past this, but not on Linux, which connects to
        // the very addresses it checked.
        let parsed = url::Url::parse(url).map_err(|e| e.to_string())?;
        let host = parsed.host_str().ok_or("the address has no host")?.trim_matches(['[', ']']);
        let port = parsed.port_or_known_default().ok_or("the address has no port")?;
        let mut found = tokio::net::lookup_host((host, port)).await.map_err(|e| e.to_string())?;
        if !found.all(|address| super::is_public(address.ip())) {
            return Err("that address is not on the internet".into());
        }
    }
    let c = |s: &str| CString::new(s).map_err(|_| "a NUL in the request".to_owned());
    let lines: Vec<String> = headers.iter().map(|(name, value)| format!("{name}: {value}")).collect();
    let (method, url, headers) = (c(method)?, c(url)?, c(&lines.join("\n"))?);
    let over = match over {
        super::Over::Any | super::Over::Public => 0,
        super::Over::V4 => 4,
        super::Over::V6 => 6,
    };
    tokio::task::spawn_blocking(move || {
        let mut out: Option<(c_int, Vec<u8>)> = None;
        let body_ptr = if body.is_empty() { std::ptr::null() } else { body.as_ptr() };
        unsafe {
            fg_http(
                over, method.as_ptr(), url.as_ptr(), headers.as_ptr(), body_ptr, body.len(), patience.as_secs_f64(),
                (&raw mut out).cast(), done,
            )
        };
        match out {
            Some((0, message)) => Err(String::from_utf8_lossy(&message).into_owned()),
            Some((status, body)) => Ok(super::Response { status: status as u16, body }),
            None => Err("no answer".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn status() -> Status {
    let version = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|v| v.trim().to_owned())
        .unwrap_or_else(|| "(unknown version)".into());
    let major = version.split('.').next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
    // User-space corecrypto on Apple silicon, from Apple's list of 14 October
    // 2026. Each certificate covers one macOS release.
    let certificate = match major {
        15 => Some(5184),
        _ => None,
    };
    let (validation, detail) = match (certificate, major) {
        (Some(_), _) => (Validation::Validated, format!("Apple's corecrypto is validated on macOS {major}.")),
        (None, 26) => (
            Validation::None,
            "NIST is still reviewing Apple's corecrypto for macOS 26.".to_owned(),
        ),
        _ => (
            Validation::None,
            format!("Apple's corecrypto is in use, but it has no FIPS 140-3 certificate for macOS {major} yet."),
        ),
    };
    Status {
        fips_mode: true,
        module: "Apple corecrypto (user space, Apple silicon)".into(),
        platform: format!("macOS {version}"),
        certificate,
        validation,
        detail,
    }
}

/// An object owned on the Swift side.
struct Object(*mut c_void);
// CryptoKit's keys are values and SecKey is thread-safe.
unsafe impl Send for Object {}
unsafe impl Sync for Object {}
impl Drop for Object {
    fn drop(&mut self) {
        unsafe { fg_object_free(self.0) }
    }
}

// MARK: - Hashing

#[repr(C)]
#[derive(Clone)]
struct Sha256Context {
    count: [u32; 2],
    hash: [u32; 8],
    buffer: [u32; 16],
}
#[repr(C)]
#[derive(Clone)]
struct Sha384Context {
    count: [u64; 2],
    hash: [u64; 8],
    buffer: [u64; 16],
}

macro_rules! hasher {
    ($name:ident, $context:ident, $len:literal, $init:ident, $update:ident, $final:ident, $algorithm:expr) => {
        #[derive(Clone)]
        struct $name($context);
        impl $name {
            fn new() -> Self {
                let mut context = unsafe { std::mem::zeroed() };
                unsafe { $init(&mut context) };
                Self(context)
            }
            fn add(&mut self, data: &[u8]) {
                for part in data.chunks(1 << 30) {
                    unsafe { $update(&mut self.0, part.as_ptr(), part.len() as u32) };
                }
            }
            fn end(mut self) -> [u8; $len] {
                let mut out = [0; $len];
                unsafe { $final(out.as_mut_ptr(), &mut self.0) };
                out
            }
        }
        impl hash::Context for $name {
            fn fork_finish(&self) -> hash::Output {
                hash::Output::new(&self.clone().end())
            }
            fn fork(&self) -> Box<dyn hash::Context> {
                Box::new(self.clone())
            }
            fn finish(self: Box<Self>) -> hash::Output {
                hash::Output::new(&self.end())
            }
            fn update(&mut self, data: &[u8]) {
                self.add(data)
            }
        }
        impl hash::Hash for HashOf<$len> {
            fn start(&self) -> Box<dyn hash::Context> {
                Box::new($name::new())
            }
            fn hash(&self, data: &[u8]) -> hash::Output {
                let mut context = $name::new();
                context.add(data);
                hash::Output::new(&context.end())
            }
            fn output_len(&self) -> usize {
                $len
            }
            fn algorithm(&self) -> hash::HashAlgorithm {
                $algorithm
            }
        }
    };
}
struct HashOf<const N: usize>;
hasher!(Sha256, Sha256Context, 32, CC_SHA256_Init, CC_SHA256_Update, CC_SHA256_Final, hash::HashAlgorithm::SHA256);
hasher!(Sha384, Sha384Context, 48, CC_SHA384_Init, CC_SHA384_Update, CC_SHA384_Final, hash::HashAlgorithm::SHA384);

/// HMAC with CommonCrypto's algorithm number and its output length.
struct Hmac(u32, usize);
struct HmacKey(u32, usize, Zeroizing<Vec<u8>>);
static HMAC_SHA256: Hmac = Hmac(2, 32);
static HMAC_SHA384: Hmac = Hmac(3, 48);

impl hmac::Hmac for Hmac {
    fn with_key(&self, key: &[u8]) -> Box<dyn hmac::Key> {
        Box::new(HmacKey(self.0, self.1, Zeroizing::new(key.to_vec())))
    }
    fn hash_output_len(&self) -> usize {
        self.1
    }
}
impl hmac::Key for HmacKey {
    fn sign_concat(&self, first: &[u8], middle: &[&[u8]], last: &[u8]) -> hmac::Tag {
        let mut message = Zeroizing::new(first.to_vec());
        middle.iter().for_each(|part| message.extend_from_slice(part));
        message.extend_from_slice(last);
        let mut out = [0; 48];
        unsafe { CCHmac(self.0, self.2.as_ptr(), self.2.len(), message.as_ptr(), message.len(), out.as_mut_ptr()) };
        hmac::Tag::new(&out[..self.1])
    }
    fn tag_len(&self) -> usize {
        self.1
    }
}

// MARK: - TLS records

struct Gcm(usize);
struct RecordKey(AeadKey, usize, Iv);
static AES_256: Gcm = Gcm(32);
static AES_128: Gcm = Gcm(16);

impl Tls13AeadAlgorithm for Gcm {
    fn encrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageEncrypter> {
        Box::new(RecordKey(key, self.0, iv))
    }
    fn decrypter(&self, key: AeadKey, iv: Iv) -> Box<dyn MessageDecrypter> {
        Box::new(RecordKey(key, self.0, iv))
    }
    fn key_len(&self) -> usize {
        self.0
    }
    fn extract_keys(&self, _: AeadKey, _: Iv) -> Result<rustls::ConnectionTrafficSecrets, UnsupportedOperationError> {
        Err(UnsupportedOperationError)
    }
}

impl MessageEncrypter for RecordKey {
    fn encrypt(&mut self, m: OutboundPlainMessage<'_>, seq: u64) -> Result<OutboundOpaqueMessage, rustls::Error> {
        let total = self.encrypted_payload_len(m.payload.len());
        let mut plain = Vec::with_capacity(m.payload.len() + 1);
        m.payload.copy_to_vec(&mut plain);
        plain.push(m.typ.into());
        let mut sealed = vec![0; total];
        let (nonce, aad) = (Nonce::new(&self.2, seq), make_tls13_aad(total));
        ok(unsafe {
            fg_gcm_seal_tls13(
                self.0.as_ref().as_ptr(), self.1, nonce.0.as_ptr(), aad.as_ptr(), aad.len(), plain.as_ptr(),
                plain.len(), sealed.as_mut_ptr(),
            )
        })
        .map_err(|_| rustls::Error::EncryptError)?;
        let mut payload = PrefixedPayload::with_capacity(total);
        payload.extend_from_slice(&sealed);
        Ok(OutboundOpaqueMessage::new(
            rustls::ContentType::ApplicationData,
            rustls::ProtocolVersion::TLSv1_2,
            payload,
        ))
    }
    fn encrypted_payload_len(&self, len: usize) -> usize {
        len + 1 + TAG
    }
}

impl MessageDecrypter for RecordKey {
    fn decrypt<'a>(
        &mut self, mut m: InboundOpaqueMessage<'a>, seq: u64,
    ) -> Result<InboundPlainMessage<'a>, rustls::Error> {
        let payload = &mut m.payload;
        let len = payload.len().checked_sub(TAG).ok_or(rustls::Error::DecryptError)?;
        let (nonce, aad) = (Nonce::new(&self.2, seq), make_tls13_aad(payload.len()));
        let mut plain = vec![0; len];
        ok(unsafe {
            fg_gcm_open(
                self.0.as_ref().as_ptr(), self.1, nonce.0.as_ptr(), aad.as_ptr(), aad.len(), payload.as_ptr(),
                payload.len(), plain.as_mut_ptr(),
            )
        })
        .map_err(|_| rustls::Error::DecryptError)?;
        payload[..len].copy_from_slice(&plain);
        payload.truncate(len);
        m.into_tls13_unpadded_message()
    }
}

// MARK: - Key agreement

#[derive(Debug)]
struct Curve {
    bits: c_int,
    point: usize,
    secret: usize,
    group: NamedGroup,
}
static P256: &Curve = &Curve { bits: 256, point: 65, secret: 32, group: NamedGroup::secp256r1 };
static P384: &Curve = &Curve { bits: 384, point: 97, secret: 48, group: NamedGroup::secp384r1 };

struct Agreement(&'static Curve, Object, Vec<u8>);

impl SupportedKxGroup for &'static Curve {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        let mut point = vec![0; self.point];
        let object = unsafe { fg_ecdh_new(self.bits, point.as_mut_ptr()) };
        if object.is_null() {
            return Err(rustls::Error::General("no key for key agreement".into()));
        }
        Ok(Box::new(Agreement(self, Object(object), point)))
    }
    fn name(&self) -> NamedGroup {
        self.group
    }
}

impl ActiveKeyExchange for Agreement {
    fn complete(self: Box<Self>, peer: &[u8]) -> Result<SharedSecret, rustls::Error> {
        let mut secret = Zeroizing::new(vec![0; self.0.secret]);
        if peer.len() != self.0.point || peer[0] != 4 {
            return Err(rustls::PeerMisbehaved::InvalidKeyShare.into());
        }
        ok(unsafe { fg_ecdh_agree(self.1.0, peer.as_ptr(), peer.len(), secret.as_mut_ptr()) })
            .map_err(|_| rustls::PeerMisbehaved::InvalidKeyShare)?;
        Ok(SharedSecret::from(&secret[..]))
    }
    fn pub_key(&self) -> &[u8] {
        &self.2
    }
    fn group(&self) -> NamedGroup {
        self.0.group
    }
}

/// X25519MLKEM768: what is recorded today stays secret from the quantum
/// computers of later. It holds as long as one of its halves does. The server
/// only ever answers with it, as the client makes ML-KEM's key.
#[derive(Debug)]
struct Hybrid;

impl Hybrid {
    /// ML-KEM's part comes first in all three, then that of X25519.
    const ASKED: usize = 1184 + 32;
    const ANSWER: usize = 1088 + 32;
    const SECRET: usize = 32 + 32;

    /// From macOS 26 on.
    fn exists() -> bool {
        unsafe { fg_hybrid_exists() }
    }
}

impl SupportedKxGroup for Hybrid {
    fn start(&self) -> Result<Box<dyn ActiveKeyExchange>, rustls::Error> {
        Err(rustls::Error::General("this server only answers".into()))
    }
    fn start_and_complete(&self, peer: &[u8]) -> Result<CompletedKeyExchange, rustls::Error> {
        let (mut share, mut secret) = (vec![0; Self::ANSWER], Zeroizing::new([0; Self::SECRET]));
        if peer.len() != Self::ASKED {
            return Err(rustls::PeerMisbehaved::InvalidKeyShare.into());
        }
        ok(unsafe { fg_hybrid_answer(peer.as_ptr(), peer.len(), share.as_mut_ptr(), secret.as_mut_ptr()) })
            .map_err(|_| rustls::PeerMisbehaved::InvalidKeyShare)?;
        Ok(CompletedKeyExchange { group: self.name(), pub_key: share, secret: SharedSecret::from(&secret[..]) })
    }
    fn name(&self) -> NamedGroup {
        NamedGroup::X25519MLKEM768
    }
}

// MARK: - The certificate's key

#[derive(Clone)]
struct CertificateKey(Arc<Object>, SignatureScheme, SignatureAlgorithm);

impl std::fmt::Debug for CertificateKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CertificateKey({:?})", self.1)
    }
}
impl SigningKey for CertificateKey {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered.contains(&self.1).then(|| Box::new(self.clone()) as _)
    }
    fn algorithm(&self) -> SignatureAlgorithm {
        self.2
    }
}
impl Signer for CertificateKey {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        let mut out = vec![0; 1024];
        let len =
            unsafe { fg_signer_sign(self.0.0, message.as_ptr(), message.len(), out.as_mut_ptr(), out.len()) };
        out.truncate(usize::try_from(len).map_err(|_| rustls::Error::General("signing failed".into()))?);
        Ok(out)
    }
    fn scheme(&self) -> SignatureScheme {
        self.1
    }
}

#[derive(Debug)]
struct Module;

impl KeyProvider for Module {
    fn load_private_key(&self, key: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, rustls::Error> {
        let load = |kind, der: &[u8], scheme, algorithm| {
            let object = unsafe { fg_signer_new(kind, der.as_ptr(), der.len()) };
            (!object.is_null()).then(|| Arc::new(CertificateKey(Arc::new(Object(object)), scheme, algorithm)) as _)
        };
        let der = key.secret_der();
        let rsa = match &key {
            PrivateKeyDer::Pkcs8(_) => der::pkcs8_inner(der).unwrap_or(der),
            _ => der,
        };
        load(256, der, SignatureScheme::ECDSA_NISTP256_SHA256, SignatureAlgorithm::ECDSA)
            .or_else(|| load(384, der, SignatureScheme::ECDSA_NISTP384_SHA384, SignatureAlgorithm::ECDSA))
            .or_else(|| load(0, rsa, SignatureScheme::RSA_PSS_SHA256, SignatureAlgorithm::RSA))
            .ok_or_else(|| {
                rustls::Error::General("the private key must be ECDSA P-256 or P-384, or RSA of 2048 bits or more".into())
            })
    }
}
impl SecureRandom for Module {
    fn fill(&self, buf: &mut [u8]) -> Result<(), GetRandomFailed> {
        random(buf).map_err(|_| GetRandomFailed)
    }
}

static AES_256_GCM_SHA384: Tls13CipherSuite = Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_256_GCM_SHA384,
        hash_provider: &HashOf::<48>,
        confidentiality_limit: 1 << 24,
    },
    hkdf_provider: &HkdfUsingHmac(&HMAC_SHA384),
    aead_alg: &AES_256,
    quic: None,
};
static AES_128_GCM_SHA256: Tls13CipherSuite = Tls13CipherSuite {
    common: CipherSuiteCommon {
        suite: CipherSuite::TLS13_AES_128_GCM_SHA256,
        hash_provider: &HashOf::<32>,
        confidentiality_limit: 1 << 24,
    },
    hkdf_provider: &HkdfUsingHmac(&HMAC_SHA256),
    aead_alg: &AES_128,
    quic: None,
};

fn provider() -> CryptoProvider {
    let mut groups: Vec<&'static dyn SupportedKxGroup> = vec![&P256, &P384];
    if Hybrid::exists() {
        groups.insert(0, &Hybrid);
    }
    CryptoProvider {
        cipher_suites: vec![
            SupportedCipherSuite::Tls13(&AES_256_GCM_SHA384),
            SupportedCipherSuite::Tls13(&AES_128_GCM_SHA256),
        ],
        kx_groups: groups,
        // The server checks no certificates: clients sign in through the
        // identity provider, and requests to it go through URLSession.
        signature_verification_algorithms: WebPkiSupportedAlgorithms { all: &[], mapping: &[] },
        secure_random: &Module,
        key_provider: &Module,
    }
}

pub type TlsStream = tokio_rustls::server::TlsStream<TcpStream>;

/// The server's end of TLS: TLS 1.3 only.
#[derive(Clone)]
pub struct Tls(tokio_rustls::TlsAcceptor);

impl Tls {
    /// From a certificate chain and its private key, both in PEM.
    pub fn new(chain: &[u8], key: &[u8]) -> Result<Self, String> {
        let chain = CertificateDer::pem_slice_iter(chain)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("the certificate: {e}"))?;
        if chain.is_empty() {
            return Err("the certificate file holds no certificate".into());
        }
        let key = PrivateKeyDer::from_pem_slice(key).map_err(|e| format!("the private key: {e}"))?;
        let certified = CertifiedKey::new(chain, Module.load_private_key(key).map_err(|e| e.to_string())?);
        let mut config = rustls::ServerConfig::builder_with_provider(provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(SingleCertAndKey::from(certified)));
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Self(Arc::new(config).into()))
    }

    pub async fn accept(&self, stream: TcpStream) -> std::io::Result<TlsStream> {
        self.0.accept(stream).await
    }
}

/// The little DER that Security wants and the identity provider doesn't send.
mod der {
    fn element(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match body.len() {
            n @ 0..=127 => out.push(n as u8),
            n => {
                let bytes = n.to_be_bytes();
                let bytes = &bytes[bytes.iter().position(|b| *b != 0).unwrap()..];
                out.push(0x80 | bytes.len() as u8);
                out.extend(bytes);
            }
        }
        out.extend(body);
        out
    }

    fn integer(magnitude: &[u8]) -> Vec<u8> {
        let start = magnitude.iter().position(|b| *b != 0).unwrap_or(magnitude.len());
        let mut body = vec![];
        if magnitude.get(start).is_none_or(|b| b & 0x80 != 0) {
            body.push(0);
        }
        body.extend(&magnitude[start..]);
        element(2, &body)
    }

    pub fn rsa_public_key(n: &[u8], e: &[u8]) -> Vec<u8> {
        element(0x30, &[integer(n), integer(e)].concat())
    }

    fn read(tag: u8, input: &[u8]) -> Option<(&[u8], &[u8])> {
        let (&first, rest) = input.split_first()?;
        let (&len, rest) = rest.split_first()?;
        let (len, rest) = if len < 0x80 {
            (len as usize, rest)
        } else {
            let (bytes, rest) = rest.split_at_checked((len & 0x7f) as usize)?;
            (bytes.iter().try_fold(0usize, |n, b| n.checked_mul(256)?.checked_add(*b as usize))?, rest)
        };
        if first != tag { None } else { rest.split_at_checked(len) }
    }

    /// The algorithm's own key inside a PKCS#8 wrapper.
    pub fn pkcs8_inner(der: &[u8]) -> Option<&[u8]> {
        let (body, _) = read(0x30, der)?;
        let (_, body) = read(2, body)?;
        let (_, body) = read(0x30, body)?;
        read(4, body).map(|(key, _)| key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With an ordinary client, the server's tests do it.
    #[test]
    fn the_hybrid_takes_no_share_that_is_none() {
        if !Hybrid::exists() {
            return;
        }
        // Zeros are a key for ML-KEM, though nobody's, but a bad point of X25519.
        let mut share = vec![0; Hybrid::ASKED];
        assert!(Hybrid.start_and_complete(&share).is_err(), "a point that gives zeros");
        share[1184] = 9;
        let (one, two) = (Hybrid.start_and_complete(&share).unwrap(), Hybrid.start_and_complete(&share).unwrap());
        assert_eq!((one.pub_key.len(), one.secret.secret_bytes().len()), (Hybrid::ANSWER, Hybrid::SECRET));
        assert!(one.pub_key[..1088] != two.pub_key[..1088] && one.pub_key[1088..] != two.pub_key[1088..], "new each time");
        assert!(one.secret.secret_bytes()[..32] != two.secret.secret_bytes()[..32]);
        assert!(one.secret.secret_bytes()[32..] != two.secret.secret_bytes()[32..]);
        assert!(Hybrid.start_and_complete(&share[1..]).is_err() && Hybrid.start_and_complete(&[]).is_err(), "too short");
        share[..1152].fill(0xff);
        assert!(Hybrid.start_and_complete(&share).is_err(), "numbers beyond ML-KEM's (FIPS 203, 7.2)");
    }
}
