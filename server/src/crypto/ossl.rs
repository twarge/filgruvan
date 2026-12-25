//! The system's OpenSSL 3, which on Ubuntu 24.04 with Pro's `fips-updates` is
//! Canonical's validated provider. With the kernel in FIPS mode, Ubuntu's
//! OpenSSL loads that provider itself and serves nothing else.
//!
//! Everything goes through EVP. OpenSSL's older direct calls, such as
//! `SHA256()`, bypass the provider and so the validated code.

use super::{NONCE, Refused, Status, TAG, Validation, WRAPPED};
use foreign_types::ForeignType;
use openssl::{
    bn::BigNum,
    cipher::Cipher,
    cipher_ctx::{CipherCtx, CipherCtxFlags},
    ecdsa::EcdsaSig,
    error::ErrorStack,
    hash::{MessageDigest, hash},
    nid::Nid,
    pkey::{PKey, Public},
    ssl,
};
use std::{
    ffi::{CStr, c_char, c_int, c_void},
    pin::Pin,
    ptr,
    time::Duration,
};
use tokio::net::TcpStream;

unsafe extern "C" {
    fn EVP_CIPHER_CTX_get_updated_iv(ctx: *mut openssl_sys::EVP_CIPHER_CTX, buf: *mut c_void, len: usize) -> c_int;
    fn EVP_CIPHER_get0_provider(cipher: *const openssl_sys::EVP_CIPHER) -> *mut c_void;
    fn OSSL_PROVIDER_get0_name(provider: *const c_void) -> *const c_char;
    fn OSSL_PROVIDER_get_params(provider: *const c_void, params: *mut Param) -> c_int;
    fn EVP_default_properties_is_fips_enabled(context: *mut c_void) -> c_int;
    fn EVP_KDF_fetch(context: *mut c_void, name: *const c_char, properties: *const c_char) -> *mut c_void;
    fn EVP_KDF_free(kdf: *mut c_void);
    fn EVP_KDF_CTX_new(kdf: *mut c_void) -> *mut c_void;
    fn EVP_KDF_CTX_free(ctx: *mut c_void);
    fn EVP_KDF_derive(ctx: *mut c_void, key: *mut u8, len: usize, params: *const Param) -> c_int;
}

/// `OSSL_PARAM`.
#[repr(C)]
struct Param {
    key: *const c_char,
    data_type: u32,
    data: *mut c_void,
    data_size: usize,
    return_size: usize,
}

impl Param {
    const END: Self = Self { key: ptr::null(), data_type: 0, data: ptr::null_mut(), data_size: 0, return_size: 0 };

    /// The module only reads what is given to it so.
    fn given(key: &'static CStr, data_type: u32, data: &[u8]) -> Self {
        Self { key: key.as_ptr(), data_type, data: data.as_ptr().cast_mut().cast(), data_size: data.len(), return_size: 0 }
    }

    /// The module reads text up to its closing zero, whatever length it is told.
    fn text(key: &'static CStr, text: &'static CStr) -> Self {
        const TEXT: u32 = 4;
        Self { data: text.as_ptr().cast_mut().cast(), ..Self::given(key, TEXT, text.to_bytes()) }
    }
}

impl From<ErrorStack> for Refused {
    fn from(_: ErrorStack) -> Self {
        Refused
    }
}

pub fn random(out: &mut [u8]) -> Result<(), Refused> {
    Ok(openssl::rand::rand_bytes(out)?)
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let digest = hash(MessageDigest::sha256(), data).expect("the cryptographic module failed to hash");
    (&*digest).try_into().unwrap()
}

/// PBKDF2 with HMAC-SHA-256. Not with `PKCS5_PBKDF2_HMAC`: that turns off the
/// provider's own checks of SP 800-132, on the lengths and the rounds.
pub fn stretch(password: &[u8], salt: &[u8; 16], rounds: u32) -> Result<[u8; 32], Refused> {
    const UNSIGNED: u32 = 2;
    const BYTES: u32 = 5;
    let (rounds, checked) = (rounds.to_ne_bytes(), 0u32.to_ne_bytes());
    let params = [
        Param::text(c"digest", c"SHA256"),
        Param::given(c"pass", BYTES, password),
        Param::given(c"salt", BYTES, salt),
        Param::given(c"iter", UNSIGNED, &rounds),
        Param::given(c"pkcs5", UNSIGNED, &checked),
        Param::END,
    ];
    let mut out = [0; 32];
    let done = unsafe {
        let kdf = EVP_KDF_fetch(ptr::null_mut(), c"PBKDF2".as_ptr(), ptr::null());
        let ctx = if kdf.is_null() { ptr::null_mut() } else { EVP_KDF_CTX_new(kdf) };
        let done = !ctx.is_null() && EVP_KDF_derive(ctx, out.as_mut_ptr(), out.len(), params.as_ptr()) == 1;
        EVP_KDF_CTX_free(ctx);
        EVP_KDF_free(kdf);
        done
    };
    if !done {
        _ = ErrorStack::get(); // Or the next one to look would think it was theirs.
        return Err(Refused);
    }
    Ok(out)
}

/// Seals with no nonce given, so that the provider generates it inside the
/// module (SP 800-38D, 8.2.2). Giving one would leave the approved mode.
pub fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8], out: &mut [u8]) -> Result<(), Refused> {
    assert_eq!(out.len(), NONCE + plain.len() + TAG);
    let (nonce, rest) = out.split_at_mut(NONCE);
    let (body, tag) = rest.split_at_mut(plain.len());
    let mut ctx = CipherCtx::new()?;
    ctx.encrypt_init(Some(Cipher::aes_256_gcm()), Some(key), None)?;
    ctx.cipher_update(aad, None)?;
    // An empty update still makes the provider choose the nonce.
    ctx.cipher_update(plain, Some(body))?;
    ctx.cipher_final(&mut [0; TAG])?;
    ctx.tag(tag)?;
    if unsafe { EVP_CIPHER_CTX_get_updated_iv(ctx.as_ptr(), nonce.as_mut_ptr().cast(), NONCE) } != 1 {
        return Err(Refused);
    }
    Ok(())
}

pub fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8], out: &mut [u8]) -> Result<(), Refused> {
    assert_eq!(sealed.len(), NONCE + out.len() + TAG);
    let (nonce, rest) = sealed.split_at(NONCE);
    let (body, tag) = rest.split_at(out.len());
    let mut ctx = CipherCtx::new()?;
    ctx.decrypt_init(Some(Cipher::aes_256_gcm()), Some(key), Some(nonce))?;
    ctx.set_tag(tag)?;
    ctx.cipher_update(aad, None)?;
    ctx.cipher_update(body, Some(out))?;
    ctx.cipher_final(&mut [0; TAG])?;
    Ok(())
}

pub fn wrap(kek: &[u8; 32], plain: &[u8; 32]) -> Result<[u8; WRAPPED], Refused> {
    key_wrap(kek, plain, true)
}

pub fn unwrap(kek: &[u8; 32], wrapped: &[u8; WRAPPED]) -> Result<[u8; 32], Refused> {
    key_wrap(kek, wrapped, false)
}

fn key_wrap<const N: usize>(kek: &[u8; 32], input: &[u8], encrypt: bool) -> Result<[u8; N], Refused> {
    let mut ctx = CipherCtx::new()?;
    ctx.set_flags(CipherCtxFlags::FLAG_WRAP_ALLOW);
    let cipher = Cipher::fetch(None, "AES-256-WRAP", None)?;
    if encrypt {
        ctx.encrypt_init(Some(&cipher), Some(kek), None)?;
    } else {
        ctx.decrypt_init(Some(&cipher), Some(kek), None)?;
    }
    let mut out = zeroize::Zeroizing::new(vec![0; input.len() + 16]);
    let written = ctx.cipher_update(input, Some(&mut out))?;
    out[..written].try_into().map_err(|_| Refused)
}

fn verify(key: &PKey<Public>, hash: MessageDigest, message: &[u8], signature: &[u8]) -> Result<bool, ErrorStack> {
    openssl::sign::Verifier::new(hash, key)?.verify_oneshot(signature, message)
}

pub fn verify_rs256(n: &[u8], e: &[u8], message: &[u8], sig: &[u8]) -> bool {
    let check = || {
        let key = openssl::rsa::Rsa::from_public_components(BigNum::from_slice(n)?, BigNum::from_slice(e)?)?;
        Ok::<_, ErrorStack>(key.size() >= 256 && verify(&PKey::from_rsa(key)?, MessageDigest::sha256(), message, sig)?)
    };
    check().unwrap_or(false)
}

pub fn verify_es256(point: &[u8; 64], message: &[u8], sig: &[u8; 64]) -> bool {
    verify_ecdsa(Nid::X9_62_PRIME256V1, MessageDigest::sha256(), point, message, sig).unwrap_or(false)
}

pub fn verify_es384(point: &[u8; 96], message: &[u8], sig: &[u8; 96]) -> bool {
    verify_ecdsa(Nid::SECP384R1, MessageDigest::sha384(), point, message, sig).unwrap_or(false)
}

/// `point` is x then y, `sig` is r then s.
fn verify_ecdsa(
    curve: Nid, hash: MessageDigest, point: &[u8], message: &[u8], sig: &[u8],
) -> Result<bool, ErrorStack> {
    use openssl::ec::{EcGroup, EcKey};
    let halves = |both: &[u8]| {
        let (a, b) = both.split_at(both.len() / 2);
        Ok::<_, ErrorStack>((BigNum::from_slice(a)?, BigNum::from_slice(b)?))
    };
    let ((x, y), (r, s)) = (halves(point)?, halves(sig)?);
    let key = EcKey::from_public_key_affine_coordinates(&*EcGroup::from_curve_name(curve)?, &x, &y)?;
    verify(&PKey::from_ec_key(key)?, hash, message, &EcdsaSig::from_private_components(r, s)?.to_der()?)
}

pub type TlsStream = tokio_openssl::SslStream<TcpStream>;

/// The server's end of TLS: TLS 1.3 only.
#[derive(Clone)]
pub struct Tls(ssl::SslAcceptor);

const SUITES: &str = "TLS_AES_256_GCM_SHA384:TLS_AES_128_GCM_SHA256";
/// What is recorded today stays secret from the quantum computers of later. The
/// hybrid holds as long as one of its halves does. A client that has it but
/// guessed another is asked again, as "/" says. It takes OpenSSL 3.5.
const HYBRID: &str = "X25519MLKEM768 / P-256:P-384";
const CURVES: &str = "P-256:P-384";

/// The hybrid first where there is one. FIPS mode keeps to the curves that the
/// certificates for Ubuntu name.
fn choose_groups(tls: &mut ssl::SslContextBuilder) -> Result<(), ErrorStack> {
    let is_fips = unsafe { EVP_default_properties_is_fips_enabled(ptr::null_mut()) } == 1;
    if !is_fips && tls.set_groups_list(HYBRID).is_ok() { Ok(()) } else { tls.set_groups_list(CURVES) }
}

impl Tls {
    /// From a certificate chain and its private key, both in PEM.
    pub fn new(chain: &[u8], key: &[u8]) -> Result<Self, String> {
        let build = || {
            let mut chain = openssl::x509::X509::stack_from_pem(chain)?.into_iter();
            let mut tls = ssl::SslAcceptor::mozilla_modern_v5(ssl::SslMethod::tls_server())?;
            tls.set_min_proto_version(Some(ssl::SslVersion::TLS1_3))?;
            tls.set_ciphersuites(SUITES)?;
            choose_groups(&mut tls)?;
            if let Some(leaf) = chain.next() {
                tls.set_certificate(&leaf)?;
            }
            chain.try_for_each(|c| tls.add_extra_chain_cert(c))?;
            tls.set_private_key(&*PKey::private_key_from_pem(key)?)?;
            tls.check_private_key()?;
            tls.set_alpn_select_callback(|_, offered| {
                ssl::select_next_proto(b"\x02h2\x08http/1.1", offered).ok_or(ssl::AlpnError::NOACK)
            });
            Ok::<_, ErrorStack>(tls.build())
        };
        build().map(Self).map_err(|e| format!("the certificate or its key: {e}"))
    }

    pub async fn accept(&self, stream: TcpStream) -> std::io::Result<TlsStream> {
        let mut stream = tokio_openssl::SslStream::new(ssl::Ssl::new(self.0.context())?, stream)?;
        Pin::new(&mut stream).accept().await.map_err(std::io::Error::other)?;
        Ok(stream)
    }
}

/// One request to another server, on a connection of its own. Trusts
/// what the system trusts, and follows no redirects.
pub async fn fetch_over(
    over: super::Over, method: &str, url: &str, headers: &[(&str, String)], body: Vec<u8>, patience: Duration,
) -> Result<super::Response, String> {
    let work = async {
        let url = url::Url::parse(url).map_err(|e| e.to_string())?;
        let host = url.host_str().ok_or("the address has no host")?;
        let port = url.port_or_known_default().ok_or("the address has no port")?;
        let found = tokio::net::lookup_host((host.trim_matches(['[', ']']), port)).await.map_err(|e| e.to_string())?;
        let is_wanted = |address: &std::net::SocketAddr| match over {
            super::Over::Any => true,
            super::Over::V4 => address.is_ipv4(),
            super::Over::V6 => address.is_ipv6(),
            super::Over::Public => super::is_public(address.ip()),
        };
        let addresses: Vec<_> = found.filter(is_wanted).collect();
        let stream = TcpStream::connect(&addresses[..]).await.map_err(|e| e.to_string())?;
        if url.scheme() == "https" {
            let connect = || {
                let mut tls = ssl::SslConnector::builder(ssl::SslMethod::tls_client())?;
                tls.set_min_proto_version(Some(ssl::SslVersion::TLS1_2))?;
                tls.build().configure()?.into_ssl(host)
            };
            let ssl = connect().map_err(|e| e.to_string())?;
            let mut stream = tokio_openssl::SslStream::new(ssl, stream).map_err(|e| e.to_string())?;
            Pin::new(&mut stream).connect().await.map_err(|e| e.to_string())?;
            exchange(stream, method, &url, headers, body).await
        } else {
            exchange(stream, method, &url, headers, body).await
        }
    };
    tokio::time::timeout(patience, work).await.map_err(|_| format!("no answer in {} seconds", patience.as_secs()))?
}

async fn exchange<S>(
    stream: S, method: &str, url: &url::Url, headers: &[(&str, String)], body: Vec<u8>,
) -> Result<super::Response, String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
{
    use http_body_util::{BodyExt, Full, Limited};
    let io = hyper_util::rt::TokioIo::new(stream);
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io).await.map_err(|e| e.to_string())?;
    tokio::spawn(connection);
    let mut request = hyper::Request::builder()
        .method(method)
        .uri(&url[url::Position::BeforePath..url::Position::AfterQuery])
        .header("host", &url[url::Position::BeforeHost..url::Position::AfterPort]);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let request = request.body(Full::new(bytes::Bytes::from(body))).map_err(|e| e.to_string())?;
    let response = sender.send_request(request).await.map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    let body = Limited::new(response.into_body(), 8 << 20).collect().await.map_err(|e| e.to_string())?;
    Ok(super::Response { status, body: body.to_bytes().to_vec() })
}

pub fn status() -> Status {
    // Three separate facts: OpenSSL is set to approved algorithms only; the
    // AES this server uses really is served by the FIPS provider; and an
    // algorithm that isn't approved is refused.
    let provider = Cipher::fetch(None, "AES-256-GCM", None).ok().map(|cipher| Provider::of(&cipher));
    let fips_mode = unsafe { EVP_default_properties_is_fips_enabled(ptr::null_mut()) } == 1
        && provider.as_ref().is_some_and(|p| p.name == "fips")
        && Cipher::fetch(None, "ChaCha20-Poly1305", None).is_err();
    let version = provider.map(|p| p.version).unwrap_or_default();
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |name: &str| {
        release.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')).map(|v| v.trim_matches('"').to_owned())
    };
    let platform = field("PRETTY_NAME").unwrap_or_else(|| std::env::consts::OS.to_owned());
    // Each certificate names one build of the module. Ubuntu 24.04's is in
    // section 2.2 of the security policy for certificate 5115.
    let certified = match (field("ID").as_deref(), field("VERSION_ID").as_deref()) {
        (Some("ubuntu"), Some("24.04")) if fips_mode => Some((5115, "3.0.13-0ubuntu3+Fips1")),
        _ => None,
    };
    let (validation, detail) = match (fips_mode, certified) {
        (true, Some((number, build))) if build == version => (
            Validation::Validated,
            format!("This is the build certificate {number} names. It was tested on Intel Xeon Gold 6226, AWS Graviton3 and IBM Telum."),
        ),
        (true, Some((number, build))) => (
            Validation::Updated,
            format!("Certificate {number} names build {build}. This is a later build from Ubuntu Pro, with security fixes."),
        ),
        (true, None) => (
            Validation::UntestedPlatform,
            format!("OpenSSL's FIPS provider is active, but this server knows of no certificate covering it on {platform}."),
        ),
        (false, _) => (
            Validation::None,
            "OpenSSL is not in FIPS mode. On Ubuntu Pro, run “sudo pro enable fips-updates” and restart.".to_owned(),
        ),
    };
    Status {
        module: format!("OpenSSL {} {version}", if fips_mode { "FIPS provider" } else { "default provider" }),
        fips_mode,
        platform,
        certificate: certified.map(|(number, _)| number),
        validation,
        detail,
    }
}

struct Provider {
    name: String,
    version: String,
}

impl Provider {
    fn of(cipher: &Cipher) -> Self {
        let mut version: *const c_char = ptr::null();
        unsafe {
            let provider = EVP_CIPHER_get0_provider(cipher.as_ptr());
            let mut params = [
                // 6 is OSSL_PARAM_UTF8_PTR: the provider lends its own string.
                Param {
                    key: c"version".as_ptr(),
                    data_type: 6,
                    data: (&raw mut version).cast(),
                    data_size: 0,
                    return_size: 0,
                },
                Param::END,
            ];
            OSSL_PROVIDER_get_params(provider, params.as_mut_ptr());
            let text = |p: *const c_char| {
                if p.is_null() { String::new() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
            };
            Self { name: text(OSSL_PROVIDER_get0_name(provider)), version: text(version) }
        }
    }
}
