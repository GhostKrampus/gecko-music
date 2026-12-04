//! Testing packages without a phone.
//!
//! * [`call`] runs your `handle` the way the host does (JSON text in and
//!   out), so serialization mistakes show up in `cargo test`.
//! * [`MockServer`] is a tiny local HTTP server for faking the service your
//!   package talks to.
//!
//! ```ignore
//! let srv = MockServer::start(|req| match req.path.as_str() {
//!     "/rest/ping.view" => (200, r#"{"subsonic-response":{"status":"ok"}}"#.into()),
//!     _ => (404, String::new()),
//! }).unwrap();
//! let out = gko_sdk::testing::call(handle, "test", &json!({"settings": {"server": srv.url()}}));
//! ```

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;

use crate::{CallError, CallResult};

/// Call `handle` as the host would: the input goes through JSON text and
/// back, and panics come back as failures.
///
/// # Errors
/// Whatever the package returns, after a JSON round trip like the real loader's.
pub fn call(handle: fn(&str, &Value) -> CallResult, method: &str, input: &Value) -> CallResult {
    let text = input.to_string();
    let parsed: Value =
        serde_json::from_str(&text).map_err(|e| CallError::bad_input(e.to_string()))?;
    match std::panic::catch_unwind(|| handle(method, &parsed)) {
        Ok(Ok(v)) => Ok(serde_json::from_str(&v.to_string())?),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(CallError::failed("package panicked")),
    }
}

type BytesHandler = Arc<dyn Fn(&MockRequest) -> (u16, Vec<u8>) + Send + Sync>;

/// A request the mock server got.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct MockRequest {
    pub method: String,
    /// Path without the query.
    pub path: String,
    /// Decoded query parameters, in order.
    pub query: Vec<(String, String)>,
    /// Header names are lower case.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl MockRequest {
    #[must_use]
    pub fn param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v.as_str())
    }
}

/// A local HTTP server answering with `handler`. It runs until the test
/// process ends; each test gets its own port.
pub struct MockServer {
    url: String,
    requests: Arc<Mutex<Vec<MockRequest>>>,
}

impl MockServer {
    /// `handler` returns (status, body). Bodies starting with `{` or `[`
    /// are sent as JSON, others as text; bytes via [`MockServer::start_bytes`].
    ///
    /// # Errors
    /// If no local port can be opened.
    pub fn start(
        handler: impl Fn(&MockRequest) -> (u16, String) + Send + Sync + 'static,
    ) -> std::io::Result<MockServer> {
        Self::start_bytes(move |r| {
            let (s, b) = handler(r);
            (s, b.into_bytes())
        })
    }

    /// Like [`MockServer::start`], answering with raw bytes.
    ///
    /// # Errors
    /// If no local port can be opened.
    pub fn start_bytes(
        handler: impl Fn(&MockRequest) -> (u16, Vec<u8>) + Send + Sync + 'static,
    ) -> std::io::Result<MockServer> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}", listener.local_addr()?);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let handler: BytesHandler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let handler = handler.clone();
                let log = log.clone();
                std::thread::spawn(move || {
                    let Some(req) = read_request(&mut stream) else {
                        return;
                    };
                    log.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(req.clone());
                    let (status, body) = handler(&req);
                    let ct = match body.first() {
                        Some(b'{' | b'[') => "application/json",
                        _ => "application/octet-stream",
                    };
                    let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(&body);
                });
            }
        });
        Ok(MockServer { url, requests })
    }

    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn url(&self) -> String {
        self.url.clone()
    }

    /// Every request so far.
    #[must_use]
    pub fn requests(&self) -> Vec<MockRequest> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn read_request(stream: &mut std::net::TcpStream) -> Option<MockRequest> {
    let mut data = Vec::new();
    let mut buf = [0u8; 8192];
    let head_end = loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
    };
    let head = String::from_utf8_lossy(&data[..head_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| {
            l.split_once(':')
                .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        })
        .collect();
    let len: usize = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = data[head_end..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    let (path, q) = target.split_once('?').unwrap_or((&target, ""));
    let query = q
        .split('&')
        .filter(|kv| !kv.is_empty())
        .map(|kv| {
            let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
            (
                crate::stream::url_decode(k),
                crate::stream::url_decode(&v.replace('+', " ")),
            )
        })
        .collect();
    Some(MockRequest {
        method,
        path: path.to_string(),
        query,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn handle(method: &str, input: &Value) -> CallResult {
        match method {
            "echo" => Ok(input.clone()),
            "boom" => panic!("boom"),
            _ => Err(CallError::unknown(method)),
        }
    }

    #[test]
    fn calls_like_the_host() {
        assert_eq!(
            call(handle, "echo", &json!({"a": 1})).unwrap(),
            json!({"a": 1})
        );
        assert_eq!(
            call(handle, "boom", &json!({})).unwrap_err().message,
            "package panicked"
        );
        assert_eq!(
            call(handle, "x", &json!({})).unwrap_err().code,
            gko_abi::status::UNKNOWN_METHOD
        );
    }
}
