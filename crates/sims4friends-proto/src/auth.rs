//! Room-code authentication and hashing helpers.
//!
//! The room code never travels over the wire. Both sides prove knowledge of it
//! with an HMAC over the exact bytes of the `Hello` and `Challenge` payloads,
//! which also authenticates the identities (and so the launcher hash a client
//! will accept as an update).

use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};
use std::io::{self, Read};

type HmacSha256 = Hmac<Sha256>;

pub const CLIENT_LABEL: &[u8] = b"sims4friends-client";
pub const HOST_LABEL: &[u8] = b"sims4friends-host";

/// `SHA256("s4together-psk-v1" || trimmed room code)`.
pub fn derive_key(room_code: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    // The program's first name. It stays, so that older versions can still connect and update.
    h.update(b"s4together-psk-v1");
    h.update(room_code.trim().as_bytes());
    h.finalize().into()
}

/// `HMAC-SHA256(key, label || hello_payload || challenge_payload)`.
pub fn transcript_mac(key: &[u8; 32], label: &[u8], hello_payload: &[u8], challenge_payload: &[u8]) -> [u8; 32] {
    let mut m = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    m.update(label);
    m.update(hello_payload);
    m.update(challenge_payload);
    m.finalize().into_bytes().into()
}

/// Constant-time check of a hex MAC received from the peer.
pub fn verify_mac(key: &[u8; 32], label: &[u8], hello_payload: &[u8], challenge_payload: &[u8], mac_hex: &str) -> bool {
    let Some(given) = from_hex(mac_hex) else { return false };
    let mut m = HmacSha256::new_from_slice(key).expect("hmac accepts any key length");
    m.update(label);
    m.update(hello_payload);
    m.update(challenge_payload);
    m.verify_slice(&given).is_ok()
}

/// 32 random bytes as hex.
pub fn nonce() -> String {
    let mut b = [0u8; 32];
    getrandom::getrandom(&mut b).expect("OS randomness available");
    to_hex(&b)
}

pub fn to_hex(bytes: &[u8]) -> String {
    const D: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(D[(b >> 4) as usize] as char);
        s.push(D[(b & 15) as usize] as char);
    }
    s
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.as_bytes();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let v = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    };
    s.chunks(2).map(|p| Some(v(p[0])? << 4 | v(p[1])?)).collect()
}

pub fn sha256_hex(data: &[u8]) -> String {
    to_hex(&Sha256::digest(data))
}

/// Streaming SHA-256 of a reader (files).
pub fn sha256_reader<R: Read>(mut r: R) -> io::Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(to_hex(&h.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_roundtrip_and_tamper() {
        let k = derive_key("  secret ");
        assert_eq!(k, derive_key("secret"));
        let mac = to_hex(&transcript_mac(&k, CLIENT_LABEL, b"h", b"c"));
        assert!(verify_mac(&k, CLIENT_LABEL, b"h", b"c", &mac));
        assert!(!verify_mac(&k, HOST_LABEL, b"h", b"c", &mac));
        assert!(!verify_mac(&k, CLIENT_LABEL, b"h2", b"c", &mac));
        assert!(!verify_mac(&derive_key("anders"), CLIENT_LABEL, b"h", b"c", &mac));
        assert!(!verify_mac(&k, CLIENT_LABEL, b"h", b"c", "zz"));
    }

    #[test]
    fn known_vectors() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(from_hex("00ff").unwrap(), vec![0, 255]);
        assert_eq!(nonce().len(), 64);
        // Fixed vector the Python tests can compare against.
        assert_eq!(to_hex(&derive_key("test")), sha256_hex(b"s4together-psk-v1test"));
    }
}
