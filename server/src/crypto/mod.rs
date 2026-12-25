//! The build selects Apple's corecrypto on macOS or system OpenSSL on
//! Linux. Ubuntu Pro supplies Canonical's FIPS provider. Both backends write
//! the same format, so moving a store between hosts requires no conversion.
//!
//! The interface limits callers to AES-256-GCM with module-generated nonces,
//! AES Key Wrap, SHA-2, ECDSA, RSA, and PBKDF2 for the passwords of public
//! links.

#[cfg(all(target_os = "macos", not(feature = "openssl")))]
mod apple;
#[cfg(all(target_os = "macos", not(feature = "openssl")))]
use apple as module;

#[cfg(any(target_os = "linux", feature = "openssl", test))]
#[cfg_attr(not(any(target_os = "linux", feature = "openssl")), allow(dead_code))]
mod ossl;
#[cfg(any(target_os = "linux", feature = "openssl"))]
use ossl as module;

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
compile_error!("filgruvan runs on macOS and Linux");

use serde::Serialize;
use zeroize::{Zeroize, ZeroizeOnDrop};

pub use module::{Tls, TlsStream, fetch_over, verify_es256, verify_es384, verify_rs256};

/// Bytes a sealed message is longer than its plaintext: nonce and tag.
pub const OVERHEAD: usize = NONCE + TAG;
const NONCE: usize = 12;
const TAG: usize = 16;
pub const WRAPPED: usize = 40;

/// The module failed, or a message was not what this key sealed. Which is
/// deliberately not said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the data was altered, or belongs to another key")
    }
}
impl std::error::Error for Refused {}

/// A 256-bit AES key, wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct Key([u8; 32]);

impl std::fmt::Debug for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Key(…)")
    }
}

impl Key {
    pub fn generate() -> Self {
        Self(random())
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Nonce, ciphertext and tag. `context` is authenticated, not stored.
    pub fn seal(&self, context: &[u8], plain: &[u8]) -> Vec<u8> {
        let mut out = vec![0; plain.len() + OVERHEAD];
        module::seal(&self.0, context, plain, &mut out).expect("the cryptographic module failed to encrypt");
        out
    }

    pub fn open(&self, context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Refused> {
        if sealed.len() < OVERHEAD {
            return Err(Refused);
        }
        let mut plain = vec![0; sealed.len() - OVERHEAD];
        module::open(&self.0, context, sealed, &mut plain)?;
        Ok(plain)
    }

    pub fn wrap(&self, inner: &Key) -> [u8; WRAPPED] {
        module::wrap(&self.0, &inner.0).expect("the cryptographic module failed to wrap a key")
    }

    pub fn unwrap_key(&self, wrapped: &[u8; WRAPPED]) -> Result<Key, Refused> {
        module::unwrap(&self.0, wrapped).map(Key)
    }
}

/// Bytes from the module's approved random generator.
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    module::random(&mut bytes).expect("the cryptographic module has no random bytes to give");
    bytes
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    module::sha256(data)
}

/// What is kept of a password: PBKDF2 with HMAC-SHA-256. It takes long on
/// purpose, so never do this in a transaction or on an async thread.
pub fn stretch(password: &[u8], salt: &[u8; 16], rounds: u32) -> [u8; 32] {
    module::stretch(password, salt, rounds).expect("the cryptographic module failed to derive from a password")
}

/// Whether two secrets are the same, in a time that doesn't tell where they differ.
pub fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0, |all, (a, b)| all | (a ^ b))) == 0
}

/// A new random identifier: 128 bits in hex.
pub fn new_id() -> String {
    hex(&random::<16>())
}

/// A new secret to hand to a client: 256 bits, URL-safe.
pub fn new_secret() -> String {
    use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
    BASE64_URL_SAFE_NO_PAD.encode(random::<32>())
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
        _ = write!(s, "{b:02x}");
        s
    })
}

pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = [0; N];
    for (i, pair) in text.chunks_exact(2).enumerate() {
        out[i] = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// What the server can truthfully say about its module on this machine.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    pub module: String,
    /// The module enforces its approved mode. On Linux the server refuses to
    /// start without this, unless told otherwise.
    pub fips_mode: bool,
    pub platform: String,
    /// The CMVP certificate naming this module, if one does.
    pub certificate: Option<u32>,
    /// `validated`: a certificate covers this module on this operating system.
    /// `updated`: it did, until security fixes were made to the module.
    /// `untested_platform`: the module is validated, but not on this platform.
    /// `none`: no certificate covers it.
    pub validation: Validation,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Validation {
    Validated,
    Updated,
    UntestedPlatform,
    None,
}

pub fn status() -> Status {
    module::status()
}

/// Checks the module against published answers before it is trusted with
/// anything. The modules run their own self-tests too; this also proves this
/// server's bindings to them.
pub fn self_test() -> Result<(), String> {
    let check = |ok: bool, what: &str| if ok { Ok(()) } else { Err(format!("{what} self-test failed")) };
    check(
        hex(&sha256(b"abc")) == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "SHA-256",
    )?;
    // RFC 3394, section 4.6: 256 bits of key data with a 256-bit key.
    let kek = Key(unhex("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f").unwrap());
    let inner = Key(unhex("00112233445566778899aabbccddeeff000102030405060708090a0b0c0d0e0f").unwrap());
    let wrapped = kek.wrap(&inner);
    check(
        hex(&wrapped) == "28c9f404c4b810f4cbccb35cfb87f8263f5786e2d80ed326cbc7f0e71a99f43bfb988b9b7a02dd21",
        "AES key wrap",
    )?;
    check(kek.unwrap_key(&wrapped).as_ref() == Ok(&inner), "AES key unwrap")?;
    // NIST's GCM test case 15: a zero nonce ahead of the ciphertext and tag.
    let key = Key(unhex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308").unwrap());
    let mut sealed = unhex::<12>("cafebabefacedbaddecaf888").unwrap().to_vec();
    sealed.extend(unhex::<64>(concat!(
        "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
        "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad"
    )).unwrap());
    sealed.extend(unhex::<16>("b094dac5d93471bdec1a502270e3cc6c").unwrap());
    let plain = key.open(b"", &sealed).map_err(|_| "AES-GCM self-test failed")?;
    check(hex(&plain[..16]) == "d9313225f88406e5a55909c5aff5269a", "AES-GCM")?;
    sealed[20] ^= 1;
    check(key.open(b"", &sealed).is_err(), "AES-GCM tamper")?;
    check(
        hex(&stretch(b"passwordPASSWORDpassword", b"saltSALTsaltSALT", 4096))
            == "eddc0bcbfc4e6611add821731e42a000fdf5027024d43ec090a1fe501aaf370e",
        "PBKDF2",
    )?;
    check(random::<32>() != random::<32>(), "random generator")
}

/// Which addresses of a server to try.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Over {
    Any,
    V4,
    V6,
    /// Only those that anyone on the internet could reach. For addresses that
    /// someone else wrote down: no asking around in the server's own network.
    Public,
}

/// Whether an address is one of the internet at large.
pub fn is_public(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        std::net::IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_multicast() || ip.is_documentation()
                || a == 0 || a >= 240 || (a == 100 && (64..128).contains(&b)) || (a, b, c) == (192, 0, 0) || (a == 198 && (b & 0xfe) == 18))
        }
        std::net::IpAddr::V6(ip) => {
            // What is given out for the internet, without the parts in it that
            // are for documents or have an IPv4 address inside.
            let [a, b, ..] = ip.segments();
            a & 0xe000 == 0x2000 && a != 0x2002 && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
        }
    }
}

/// A request to another server.
pub async fn fetch(
    method: &str, url: &str, headers: &[(&str, String)], body: Vec<u8>, patience: std::time::Duration,
) -> Result<Response, String> {
    fetch_over(Over::Any, method, url, headers, body, patience).await
}

/// An answer from another server.
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_passes_its_known_answers() {
        self_test().unwrap();
    }

    #[tokio::test]
    async fn a_public_address_is_not_one_of_our_own() {
        for ip in ["127.0.0.1", "10.0.0.1", "172.16.9.9", "192.168.1.1", "169.254.169.254", "100.100.100.200", "0.0.0.0", "198.19.0.1", "192.0.0.8",
            "255.255.255.255", "224.0.0.1", "::1", "::", "fe80::1", "fd00:ec2::254", "::ffff:10.0.0.1", "64:ff9b::a00:1", "2002:a00:1::", "2001:db8::1", "2001::1", "ff02::1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["160.79.104.10", "8.8.8.8", "100.128.0.1", "2607:6bc0::10", "2a00:1450:4001::1", "::ffff:8.8.8.8"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        // Whatever it is called by, nothing gets connected to.
        let own = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = own.local_addr().unwrap().port();
        for host in ["localhost", "127.0.0.1", "[::ffff:127.0.0.1]"] {
            let url = format!("http://{host}:{port}/");
            assert!(fetch_over(Over::Public, "GET", &url, &[], vec![], std::time::Duration::from_secs(2)).await.is_err());
        }
        assert!(tokio::time::timeout(std::time::Duration::from_millis(100), own.accept()).await.is_err());
    }

    #[tokio::test]
    async fn a_request_can_choose_the_kind_of_address() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let v4 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = v4.local_addr().unwrap().port();
        let url = format!("http://localhost:{port}/a?b");
        let patience = std::time::Duration::from_secs(5);
        let ask = async |over| fetch_over(over, "POST", &url, &[("x-a", "b".into())], b"body".to_vec(), patience).await;
        let answer = async |listener: &tokio::net::TcpListener| {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut read = vec![];
            while !read.ends_with(b"body") {
                stream.read_buf(&mut read).await.unwrap();
            }
            stream.write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 3\r\nconnection: close\r\n\r\nyes").await.unwrap();
            String::from_utf8(read).unwrap().to_lowercase()
        };
        let (got, asked) = tokio::join!(ask(Over::V4), answer(&v4));
        let got = got.unwrap();
        assert_eq!((got.status, &got.body[..]), (404, &b"yes"[..]));
        assert!(asked.starts_with("post /a") && asked.contains("x-a: b\r\n") && asked.contains(&format!("host: localhost:{port}\r\n")), "{asked}");
        assert!(ask(Over::V6).await.is_err(), "nothing listens there");
        // Not every machine that runs tests has IPv6, or a localhost there.
        let known = tokio::net::lookup_host(("localhost", port)).await.unwrap().any(|address| address.is_ipv6());
        if let (true, Ok(v6)) = (known, tokio::net::TcpListener::bind(("::1", port)).await) {
            drop(v4);
            assert_eq!(tokio::join!(ask(Over::V6), answer(&v6)).0.unwrap().status, 404);
            assert!(ask(Over::V4).await.is_err());
        }
    }

    #[test]
    fn sealing_binds_the_context_and_never_repeats() {
        let key = Key::generate();
        let sealed = key.seal(b"here", b"secret");
        assert_eq!(key.open(b"here", &sealed).unwrap(), b"secret");
        assert_eq!(key.open(b"there", &sealed), Err(Refused));
        assert_eq!(Key::generate().open(b"here", &sealed), Err(Refused));
        assert_ne!(key.seal(b"here", b"secret"), sealed);
        assert_eq!(key.open(b"", &key.seal(b"", b"")).unwrap(), b"");
        assert_eq!(key.open(b"", b"short"), Err(Refused));
    }

    /// A store written on a Mac must open on Linux, and the other way round.
    #[cfg(all(target_os = "macos", not(feature = "openssl")))]
    #[test]
    fn apple_and_openssl_read_each_other() {
        let (key, inner) = (random::<32>(), random::<32>());
        for len in [0, 1, 15, 16, 17, 4096, 1 << 20] {
            let plain = vec![7; len];
            let (mut a, mut b) = (vec![0; len + OVERHEAD], vec![0; len + OVERHEAD]);
            apple::seal(&key, b"ctx", &plain, &mut a).unwrap();
            ossl::seal(&key, b"ctx", &plain, &mut b).unwrap();
            let (mut from_a, mut from_b) = (vec![0; len], vec![0; len]);
            ossl::open(&key, b"ctx", &a, &mut from_a).unwrap();
            apple::open(&key, b"ctx", &b, &mut from_b).unwrap();
            assert!(from_a == plain && from_b == plain);
        }
        let wrapped = apple::wrap(&key, &inner).unwrap();
        assert_eq!(wrapped, ossl::wrap(&key, &inner).unwrap());
        assert_eq!(ossl::unwrap(&key, &wrapped).unwrap(), inner);
        assert_eq!(apple::sha256(b"x"), ossl::sha256(b"x"));
        for password in ["eight ch", "with an å and more than one block of the hash, which is sixty-four bytes"] {
            let salt = random::<16>();
            let (a, b) = (apple::stretch(password.as_bytes(), &salt, 2000), ossl::stretch(password.as_bytes(), &salt, 2000));
            assert_eq!(a.unwrap(), b.unwrap());
        }
    }

    #[test]
    fn secrets_are_compared_whole() {
        assert!(same(b"", b"") && same(b"abc", b"abc"));
        assert!(!same(b"abc", b"abd") && !same(b"abc", b"xbc") && !same(b"abc", b"ab"));
    }

    #[test]
    fn signatures_verify_and_forgeries_do_not() {
        use openssl::{ec, hash::MessageDigest, nid::Nid, pkey::PKey, rsa::Rsa, sign::Signer};
        let rsa = Rsa::generate(2048).unwrap();
        let (n, e) = (&rsa.n().to_vec()[..], &rsa.e().to_vec()[..]);
        let key = PKey::from_rsa(rsa.clone()).unwrap();
        let mut sig = Signer::new(MessageDigest::sha256(), &key).unwrap().sign_oneshot_to_vec(b"token").unwrap();
        assert!(verify_rs256(n, e, b"token", &sig));
        assert!(!verify_rs256(n, e, b"tokem", &sig));
        sig[9] ^= 1;
        assert!(!verify_rs256(n, e, b"token", &sig));

        // A key's point and its signature of "token", each as two numbers of `N / 2` bytes.
        fn signed<const N: usize>(curve: Nid, hash: MessageDigest) -> ([u8; N], [u8; N]) {
            let both = |a: &openssl::bn::BigNumRef, b: &openssl::bn::BigNumRef| -> [u8; N] {
                let half = N as i32 / 2;
                [a.to_vec_padded(half).unwrap(), b.to_vec_padded(half).unwrap()].concat().try_into().unwrap()
            };
            let group = ec::EcGroup::from_curve_name(curve).unwrap();
            let ec = ec::EcKey::generate(&group).unwrap();
            let digest = openssl::hash::hash(hash, b"token").unwrap();
            let signature = openssl::ecdsa::EcdsaSig::sign(&digest, &ec).unwrap();
            let mut context = openssl::bn::BigNumContext::new().unwrap();
            let (mut x, mut y) = (openssl::bn::BigNum::new().unwrap(), openssl::bn::BigNum::new().unwrap());
            ec.public_key().affine_coordinates(&group, &mut x, &mut y, &mut context).unwrap();
            (both(&x, &y), both(signature.r(), signature.s()))
        }
        let (point, mut sig) = signed::<64>(Nid::X9_62_PRIME256V1, MessageDigest::sha256());
        assert!(verify_es256(&point, b"token", &sig));
        assert!(!verify_es256(&point, b"tokem", &sig));
        sig[9] ^= 1;
        assert!(!verify_es256(&point, b"token", &sig));

        let (point, mut sig) = signed::<96>(Nid::SECP384R1, MessageDigest::sha384());
        assert!(verify_es384(&point, b"token", &sig));
        assert!(!verify_es384(&point, b"tokem", &sig));
        sig[9] ^= 1;
        assert!(!verify_es384(&point, b"token", &sig));
        // The right curve with ES256's hash is no ES384.
        let (point, sig) = signed::<96>(Nid::SECP384R1, MessageDigest::sha256());
        assert!(!verify_es384(&point, b"token", &sig));
    }
}
