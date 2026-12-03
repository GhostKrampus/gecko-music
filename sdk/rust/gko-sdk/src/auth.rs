//! Logins (`auth`) for services with real accounts.
//!
//! Two ways to log in, declared in gko.json:
//!
//! * **Fields**: user name and password settings (`"type": "password",
//!   "secret": true`). The host keeps the password in the phone's keystore
//!   and passes it in `settings` on each call.
//! * **Browser (OAuth 2 with PKCE)**: `"login": {"type": "browser"}`. The
//!   host calls `login_start` `{settings, redirect_uri}`; you answer with a
//!   [`LoginStart`] (the authorization URL). The host opens it in a browser
//!   tab, catches the redirect to `redirect_uri`
//!   (`gecko://auth/<package id>`), and calls `login_finish` `{settings,
//!   redirect_uri, callback_url, state}`. You exchange the code and answer
//!   with a [`LoginDone`]: tokens to keep (in `store`, saved in the
//!   keystore) and the account name to show.
//!
//! Call `logout` `{settings}` to forget server-side sessions; the host
//! clears what it stored. When a token stops working, fail any call with
//! [`crate::CallError::auth_required`]: the host shows "Log in again".
//!
//! [`Pkce`] makes the verifier and challenge; [`query_param`] reads the
//! code from the callback URL.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::url_encode;

/// Answer to `login_start`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoginStart {
    /// Where to send the person.
    pub url: String,
    /// Echoed back to `login_finish`: put your PKCE verifier and state in
    /// here (the host keeps it for this login only).
    #[serde(default)]
    pub state: Value,
}

/// Answer to `login_finish`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LoginDone {
    /// Shown as "Logged in as …".
    #[serde(default)]
    pub account: Option<String>,
    /// Values to keep, merged into `settings` on later calls (secret ones
    /// go to the keystore).
    #[serde(default)]
    pub store: Map<String, Value>,
}

impl LoginDone {
    #[must_use]
    pub fn new(account: Option<String>) -> LoginDone {
        LoginDone {
            account,
            store: Map::new(),
        }
    }
    pub fn keep(mut self, key: &str, value: impl Into<Value>) -> LoginDone {
        self.store.insert(key.into(), value.into());
        self
    }
}

/// PKCE (RFC 7636) verifier and S256 challenge.
#[derive(Debug, Clone)]
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl Pkce {
    /// A fresh random verifier (32 bytes from the OS).
    #[must_use]
    pub fn new() -> Pkce {
        Pkce::from_verifier(base64url(&random_bytes::<32>()))
    }

    #[must_use]
    pub fn from_verifier(verifier: String) -> Pkce {
        let challenge = base64url(&sha256(verifier.as_bytes()));
        Pkce {
            verifier,
            challenge,
        }
    }
}

impl Default for Pkce {
    fn default() -> Self {
        Self::new()
    }
}

/// Random bytes from the OS (`/dev/urandom` on Android and Linux), mixed
/// with the clock through SHA-256 if that can't be read.
#[must_use]
pub fn random_bytes<const N: usize>() -> [u8; N] {
    use std::io::Read;
    let mut out = [0u8; N];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut out))
        .is_ok();
    if !ok {
        let mut seed = sha256(
            format!(
                "{}-{}-{:?}",
                crate::now_ms(),
                std::process::id(),
                std::thread::current().id()
            )
            .as_bytes(),
        );
        for chunk in out.chunks_mut(32) {
            chunk.copy_from_slice(&seed[..chunk.len()]);
            seed = sha256(&seed);
        }
    }
    out
}

/// Build an OAuth 2 authorization URL with PKCE.
#[must_use]
pub fn authorize_url(
    endpoint: &str,
    client_id: &str,
    redirect_uri: &str,
    scopes: &[&str],
    pkce: &Pkce,
    state: &str,
) -> String {
    format!(
        "{endpoint}?response_type=code&client_id={}&redirect_uri={}&scope={}&code_challenge_method=S256&code_challenge={}&state={}",
        url_encode(client_id),
        url_encode(redirect_uri),
        url_encode(&scopes.join(" ")),
        pkce.challenge,
        url_encode(state)
    )
}

/// A query parameter from a URL (the `code` in an OAuth callback).
#[must_use]
pub fn query_param(url: &str, name: &str) -> Option<String> {
    let q = url.split_once('?')?.1.split('#').next()?;
    q.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (k == name).then(|| crate::stream::url_decode(&v.replace('+', " ")))
    })
}

fn base64url(b: &[u8]) -> String {
    let s: String = crate::http_base64(b);
    s.trim_end_matches('=').replace('+', "-").replace('/', "_")
}

/// SHA-256 (for PKCE and request signing).
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    let mut out = [0u8; 32];
    for (i, x) in h.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_answers() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pkce_matches_the_rfc() {
        // RFC 7636 appendix B.
        let p = Pkce::from_verifier("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
        assert_eq!(p.challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let fresh = Pkce::new();
        assert!(fresh.verifier.len() >= 43);
    }

    #[test]
    fn callback_urls() {
        let u = "gecko://auth/com.x?code=a%2Fb&state=s1#frag";
        assert_eq!(query_param(u, "code").as_deref(), Some("a/b"));
        assert_eq!(query_param(u, "state").as_deref(), Some("s1"));
        assert_eq!(query_param(u, "nope"), None);
        let url = authorize_url(
            "https://acc.example/authorize",
            "id",
            "gecko://auth/com.x",
            &["read", "stream"],
            &Pkce::from_verifier("v".into()),
            "s",
        );
        assert!(url.contains("redirect_uri=gecko%3A%2F%2Fauth%2Fcom.x&scope=read%20stream"));
    }
}
