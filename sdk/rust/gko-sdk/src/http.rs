//! HTTP and HTTPS for packages.
//!
//! ```ignore
//! use gko_sdk::http::Client;
//!
//! let api = Client::new("https://api.example.com/v1").bearer(&token);
//! let me: serde_json::Value = api.get("me").query("market", "US").json()?;
//! let r = api.post("token").form(&[("grant_type", "refresh_token"), ("refresh_token", &rt)]).send()?;
//! ```
//!
//! TLS is built in (rustls with the Mozilla roots), so HTTPS works the same
//! on every phone. Errors come back as [`CallError`]s the host can show:
//! 401/403 become [`CallError::auth_required`], 429 becomes
//! [`CallError::rate_limited`].

use std::io::Read;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::{url_encode, CallError, CallResult};

/// The largest body read into memory (64 MiB). Use [`Request::reader`] for
/// more.
pub const MAX_BODY: u64 = 64 << 20;

/// A client with a base URL and headers sent on every request.
#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    base: String,
    headers: Vec<(String, String)>,
}

impl Client {
    /// `base` is prefixed to relative paths ("" for absolute URLs only).
    #[must_use]
    pub fn new(base: &str) -> Client {
        Client::with_timeouts(base, Duration::from_secs(10), Duration::from_secs(30))
    }

    #[must_use]
    pub fn with_timeouts(base: &str, connect: Duration, read: Duration) -> Client {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(connect)
            .timeout_read(read)
            .user_agent(concat!(
                "Gecko/",
                env!("CARGO_PKG_VERSION"),
                " (Android; .gko)"
            ))
            .redirects(8)
            .build();
        Client {
            agent,
            base: base.trim_end_matches('/').to_string(),
            headers: Vec::new(),
        }
    }

    /// Send `name: value` on every request.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Client {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    /// `Authorization: Bearer <token>` on every request.
    #[must_use]
    pub fn bearer(self, token: &str) -> Client {
        self.header("Authorization", &format!("Bearer {token}"))
    }

    #[must_use]
    pub fn base(&self) -> &str {
        &self.base
    }

    /// The full URL for `path` (absolute URLs pass through).
    #[must_use]
    pub fn url(&self, path: &str) -> String {
        if path.starts_with("http://") || path.starts_with("https://") || self.base.is_empty() {
            path.to_string()
        } else {
            format!("{}/{}", self.base, path.trim_start_matches('/'))
        }
    }

    #[must_use]
    pub fn request(&self, method: &str, path: &str) -> Request {
        Request {
            client: self.clone(),
            method: method.to_string(),
            url: self.url(path),
            query: Vec::new(),
            headers: self.headers.clone(),
            body: Body::None,
        }
    }

    #[must_use]
    pub fn get(&self, path: &str) -> Request {
        self.request("GET", path)
    }
    #[must_use]
    pub fn post(&self, path: &str) -> Request {
        self.request("POST", path)
    }
    #[must_use]
    pub fn put(&self, path: &str) -> Request {
        self.request("PUT", path)
    }
    #[must_use]
    pub fn patch(&self, path: &str) -> Request {
        self.request("PATCH", path)
    }
    #[must_use]
    pub fn delete(&self, path: &str) -> Request {
        self.request("DELETE", path)
    }
}

enum Body {
    None,
    Json(Value),
    Form(Vec<(String, String)>),
    Bytes(Vec<u8>, String),
}

/// One request, built up and then sent.
pub struct Request {
    client: Client,
    method: String,
    url: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Body,
}

impl Request {
    #[must_use]
    pub fn query(mut self, name: &str, value: impl std::fmt::Display) -> Request {
        self.query.push((name.to_string(), value.to_string()));
        self
    }

    #[must_use]
    pub fn queries<K: AsRef<str>, V: ToString>(
        mut self,
        pairs: impl IntoIterator<Item = (K, V)>,
    ) -> Request {
        for (k, v) in pairs {
            self.query.push((k.as_ref().to_string(), v.to_string()));
        }
        self
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Request {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.headers.push((name.to_string(), value.to_string()));
        self
    }

    #[must_use]
    pub fn bearer(self, token: &str) -> Request {
        self.header("Authorization", &format!("Bearer {token}"))
    }

    /// HTTP basic auth.
    #[must_use]
    pub fn basic(self, user: &str, password: &str) -> Request {
        let v = base64(format!("{user}:{password}").as_bytes());
        self.header("Authorization", &format!("Basic {v}"))
    }

    /// A JSON body.
    #[must_use]
    pub fn json_body<T: Serialize>(mut self, body: &T) -> Request {
        self.body = Body::Json(serde_json::to_value(body).unwrap_or(Value::Null));
        self
    }

    /// An `application/x-www-form-urlencoded` body.
    #[must_use]
    pub fn form(mut self, pairs: &[(&str, &str)]) -> Request {
        self.body = Body::Form(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        );
        self
    }

    /// Raw bytes with a content type.
    #[must_use]
    pub fn bytes(mut self, body: Vec<u8>, content_type: &str) -> Request {
        self.body = Body::Bytes(body, content_type.to_string());
        self
    }

    /// The URL with its query string.
    #[must_use]
    pub fn full_url(&self) -> String {
        if self.query.is_empty() {
            return self.url.clone();
        }
        let q: Vec<String> = self
            .query
            .iter()
            .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
            .collect();
        let sep = if self.url.contains('?') { '&' } else { '?' };
        format!("{}{sep}{}", self.url, q.join("&"))
    }

    fn call(self) -> Result<ureq::Response, CallError> {
        let url = self.full_url();
        let mut req = self.client.agent.request(&self.method, &url);
        for (k, v) in &self.headers {
            req = req.set(k, v);
        }
        let res = match self.body {
            Body::None => req.call(),
            Body::Json(v) => req.send_json(v),
            Body::Form(pairs) => {
                let p: Vec<(&str, &str)> = pairs
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                req.send_form(&p)
            }
            Body::Bytes(b, ct) => req.set("Content-Type", &ct).send_bytes(&b),
        };
        match res {
            Ok(r) => Ok(r),
            Err(ureq::Error::Status(code, r)) => {
                let body = r.into_string().unwrap_or_default();
                Err(status_error(code, &body))
            }
            Err(ureq::Error::Transport(t)) => Err(CallError::failed(format!(
                "Could not reach {}: {t}",
                host(&url)
            ))),
        }
    }

    /// Send, and read the whole answer.
    ///
    /// # Errors
    /// If the request can't be sent or times out, or the server answers 4xx
    /// or 5xx: then the error from [`status_error`] (401 and 403 ask for a
    /// login, 429 is rate limited).
    pub fn send(self) -> CallResult<Response> {
        let r = self.call()?;
        let status = r.status();
        let headers = r
            .headers_names()
            .into_iter()
            .filter_map(|n| {
                r.header(&n)
                    .map(|v| (n.to_ascii_lowercase(), v.to_string()))
            })
            .collect();
        let mut body = Vec::new();
        r.into_reader().take(MAX_BODY).read_to_end(&mut body)?;
        Ok(Response {
            status,
            headers,
            body,
        })
    }

    /// Send and parse a JSON answer.
    ///
    /// # Errors
    /// As [`Request::send`], or if the answer isn't the JSON `T` expects.
    pub fn json<T: DeserializeOwned>(self) -> CallResult<T> {
        self.send()?.json()
    }

    /// Send and read the answer as text.
    ///
    /// # Errors
    /// As [`Request::send`].
    pub fn text(self) -> CallResult<String> {
        Ok(self.send()?.text())
    }

    /// Send and stream the answer (big downloads).
    ///
    /// # Errors
    /// As [`Request::send`].
    pub fn reader(self) -> CallResult<Box<dyn Read + Send + Sync>> {
        Ok(self.call()?.into_reader())
    }
}

/// A finished response.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Response {
    pub status: u16,
    /// Header names are lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }

    #[must_use]
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Parse the body as JSON.
    ///
    /// # Errors
    /// If the body isn't the JSON `T` expects.
    pub fn json<T: DeserializeOwned>(&self) -> CallResult<T> {
        serde_json::from_slice(&self.body)
            .map_err(|e| CallError::failed(format!("The server's answer was not understood: {e}")))
    }
}

fn host(url: &str) -> &str {
    let rest = url.split("://").nth(1).unwrap_or(url);
    rest.split(['/', '?']).next().unwrap_or(rest)
}

/// The error for an HTTP status, with the server's own message if it sent
/// one in a common JSON shape.
#[must_use]
pub fn status_error(code: u16, body: &str) -> CallError {
    let detail = serde_json::from_str::<Value>(body).ok().and_then(|v| {
        let pick = |v: &Value| -> Option<String> {
            for k in ["message", "error_description", "detail", "error"] {
                match v.get(k) {
                    Some(Value::String(s)) => return Some(s.clone()),
                    Some(o @ Value::Object(_)) => {
                        if let Some(Value::String(s)) = o.get("message") {
                            return Some(s.clone());
                        }
                    }
                    _ => {}
                }
            }
            None
        };
        pick(&v)
    });
    let msg = match detail {
        Some(d) => format!("HTTP {code}: {d}"),
        None => format!("HTTP {code}"),
    };
    match code {
        401 | 403 => CallError::auth_required(msg),
        429 => CallError::rate_limited(msg),
        _ => CallError::failed(msg),
    }
}

/// Standard base64 (for basic auth and the like).
#[must_use]
pub fn base64(data: &[u8]) -> String {
    crate::http_base64(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MockServer;

    #[test]
    fn builds_urls() {
        let c = Client::new("https://api.example.com/v1/");
        assert_eq!(c.url("me"), "https://api.example.com/v1/me");
        assert_eq!(c.url("https://other/x"), "https://other/x");
        let r = c.get("search").query("q", "a b").query("type", "track");
        assert_eq!(
            r.full_url(),
            "https://api.example.com/v1/search?q=a%20b&type=track"
        );
        assert_eq!(base64(b"kim:sesame"), "a2ltOnNlc2FtZQ==");
    }

    #[test]
    fn talks_http() {
        let srv = MockServer::start(|req| match req.path.as_str() {
            "/v1/me" if req.header("authorization") == Some("Bearer t0k") => {
                (200, r#"{"name":"Kim"}"#.into())
            }
            "/v1/me" => (401, r#"{"error":{"message":"expired"}}"#.into()),
            "/v1/token" => (200, format!(r#"{{"got":"{}"}}"#, req.body)),
            "/v1/slow" => (429, String::new()),
            _ => (404, String::new()),
        })
        .unwrap();
        let c = Client::new(&format!("{}/v1", srv.url()));
        let me: Value = c.clone().bearer("t0k").get("me").json().unwrap();
        assert_eq!(me["name"], "Kim");
        let e = c.get("me").send().unwrap_err();
        assert_eq!(e.code, gko_abi::status::AUTH_REQUIRED);
        assert!(e.message.contains("expired"));
        let r: Value = c
            .post("token")
            .form(&[("a", "1"), ("b", "x y")])
            .json()
            .unwrap();
        assert_eq!(r["got"], "a=1&b=x+y");
        assert_eq!(
            c.get("slow").send().unwrap_err().code,
            gko_abi::status::RATE_LIMITED
        );
    }
}
