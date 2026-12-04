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
#[non_exhaustive]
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
#[non_exhaustive]
pub struct LoginDone {
    /// Shown as "Logged in as …".
    #[serde(default)]
    pub account: Option<String>,
    /// Values to keep, merged into `settings` on later calls (secret ones
    /// go to the keystore).
    #[serde(default)]
    pub store: Map<String, Value>,
}

impl LoginStart {
    /// Send the person to `url`; `state` comes back to `login_finish`.
    #[must_use]
    pub fn new(url: impl Into<String>, state: Value) -> LoginStart {
        LoginStart {
            url: url.into(),
            state,
        }
    }
}

impl LoginDone {
    #[must_use]
    pub fn new(account: Option<String>) -> LoginDone {
        LoginDone {
            account,
            store: Map::new(),
        }
    }
    #[must_use]
    pub fn keep(mut self, key: &str, value: impl Into<Value>) -> LoginDone {
        self.store.insert(key.into(), value.into());
        self
    }
}

/// PKCE (RFC 7636) verifier and S256 challenge.
#[derive(Debug, Clone)]
#[non_exhaustive]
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

/// Random bytes from the OS's secure generator.
///
/// # Panics
/// If the OS has no random source, which Android and Linux always have.
#[must_use]
pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    #[allow(clippy::expect_used)]
    getrandom::getrandom(&mut out).expect("the OS has no random source");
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
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// SHA-256 (for PKCE and request signing).
#[must_use]
pub fn sha256(data: &[u8]) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(data).into()
}

/// Lower-case hex, as token digests are usually sent.
#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(DIGITS[usize::from(b >> 4)]));
        out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_answers() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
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
