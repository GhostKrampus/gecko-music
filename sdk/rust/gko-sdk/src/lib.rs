//! Helpers for native `.gko` packages.
//!
//! A package writes one function, `fn handle(method: &str, input: &Value)
//! -> Result<Value, CallError>`, and exports it with [`gko_package!`]:
//!
//! ```ignore
//! use gko_sdk::{gko_package, CallError, Value};
//!
//! fn handle(method: &str, input: &Value) -> Result<Value, CallError> {
//!     match method {
//!         "hello" => Ok(serde_json::json!({ "hi": input["name"] })),
//!         _ => Err(CallError::unknown(method)),
//!     }
//! }
//!
//! gko_package!("com.you.hello", handle);
//! ```
//!
//! Every call is a method name plus JSON in, JSON out. Panics never cross the
//! C boundary: they come back to the host as a failed call.
//!
//! What the SDK gives you for each kind of package (docs/sdk.md has the
//! full contract of every method):
//!
//! | Module        | For                                                        |
//! |---------------|------------------------------------------------------------|
//! | [`http`]      | HTTP and HTTPS requests: JSON, forms, headers, bytes        |
//! | [`settings`]  | Your gko.json settings and logins, as the host passes them  |
//! | [`source`]    | Library sources (`library.source`): tracks, sync sessions  |
//! | [`stream`]    | Streaming services (`stream.resolve`): file, HLS, DASH     |
//! | [`catalog`]   | Browse and search (`catalog`): tracks, albums, playlists   |
//! | [`lyrics`]    | Lyrics (`lyrics.source`): gkl/1, LRC, enhanced LRC, TTML   |
//! | [`scrobble`]  | Scrobblers (`scrobble`): now playing and plays             |
//! | [`auth`]      | Logins (`auth`): OAuth in the browser, tokens kept safe    |
//! | [`testing`]   | Calling your package in unit tests, a local HTTP server    |

pub use gko_abi;
pub use serde_json::{self, json, Value};

pub mod auth;
pub mod catalog;
#[cfg(feature = "http")]
pub mod http;
pub mod lyrics;
pub mod scrobble;
pub mod settings;
pub mod source;
pub mod stream;
pub mod testing;

pub use settings::Settings;

use std::sync::OnceLock;

use gko_abi::{status, GkoBuf, GkoHostTable, GkoStr};

/// A failed call: a status code and a message the host shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CallError {
    pub code: i32,
    pub message: String,
}

impl CallError {
    pub fn bad_input(msg: impl Into<String>) -> Self {
        CallError {
            code: status::BAD_INPUT,
            message: msg.into(),
        }
    }
    pub fn failed(msg: impl Into<String>) -> Self {
        CallError {
            code: status::FAILED,
            message: msg.into(),
        }
    }
    #[must_use]
    pub fn unknown(method: &str) -> Self {
        CallError {
            code: status::UNKNOWN_METHOD,
            message: format!("unknown method {method}"),
        }
    }
    /// The login is missing or no longer works: the host asks the person
    /// to log in again.
    pub fn auth_required(msg: impl Into<String>) -> Self {
        CallError {
            code: status::AUTH_REQUIRED,
            message: msg.into(),
        }
    }
    pub fn rate_limited(msg: impl Into<String>) -> Self {
        CallError {
            code: status::RATE_LIMITED,
            message: msg.into(),
        }
    }
}

impl From<serde_json::Error> for CallError {
    fn from(e: serde_json::Error) -> Self {
        CallError::failed(format!("unexpected data: {e}"))
    }
}

impl From<std::io::Error> for CallError {
    fn from(e: std::io::Error) -> Self {
        CallError::failed(e.to_string())
    }
}

impl std::fmt::Display for CallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<(i32, String)> for CallError {
    fn from((code, message): (i32, String)) -> Self {
        CallError { code, message }
    }
}

#[doc(hidden)]
pub struct Host(pub *const GkoHostTable);
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

#[doc(hidden)]
pub static HOST: OnceLock<Host> = OnceLock::new();

/// Write to the host's log (Android logcat, the developer call log).
pub fn log(level: u32, msg: &str) {
    if let Some(h) = HOST.get() {
        let h = unsafe { &*h.0 };
        (h.log)(h.ctx, level, GkoStr::new(msg));
    }
}

pub fn info(msg: &str) {
    log(gko_abi::level::INFO, msg);
}

pub fn warn(msg: &str) {
    log(gko_abi::level::WARN, msg);
}

pub fn debug(msg: &str) {
    log(gko_abi::level::DEBUG, msg);
}

/// The host's clock, in ms since the Unix epoch (the system clock in tests).
pub fn now_ms() -> u64 {
    if let Some(h) = HOST.get() {
        let h = unsafe { &*h.0 };
        return (h.now_ms)(h.ctx);
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// `Result` for package code.
pub type CallResult<T = Value> = Result<T, CallError>;

/// Turn any serializable answer into the JSON a call returns.
pub fn to_value<T: serde::Serialize>(v: T) -> CallResult {
    serde_json::to_value(v).map_err(|e| CallError::failed(e.to_string()))
}

/// Read a typed input (`#[derive(Deserialize)]`) from a call's JSON.
pub fn from_input<T: serde::de::DeserializeOwned>(input: &Value) -> CallResult<T> {
    serde_json::from_value(input.clone()).map_err(|e| CallError::bad_input(e.to_string()))
}

#[doc(hidden)]
#[allow(clippy::not_unsafe_ptr_arg_deref)] // `out` comes from the host, per the ABI.
pub fn reply(out: *mut GkoBuf, code: i32, body: String) -> i32 {
    if !out.is_null() {
        unsafe { *out = GkoBuf::from_vec(body.into_bytes()) };
    }
    code
}

#[doc(hidden)]
#[allow(clippy::not_unsafe_ptr_arg_deref)]
pub fn dispatch(
    handle: fn(&str, &Value) -> Result<Value, CallError>,
    method: GkoStr,
    input: GkoStr,
    out: *mut GkoBuf,
) -> i32 {
    let (Ok(method), Ok(input)) = (unsafe { method.as_str() }, unsafe { input.as_str() }) else {
        return reply(out, status::BAD_INPUT, "invalid utf-8".into());
    };
    let input: Value = match serde_json::from_str(if input.is_empty() { "{}" } else { input }) {
        Ok(v) => v,
        Err(e) => return reply(out, status::BAD_INPUT, e.to_string()),
    };
    match std::panic::catch_unwind(|| handle(method, &input)) {
        Ok(Ok(v)) => reply(out, status::OK, v.to_string()),
        Ok(Err(e)) => reply(out, e.code, e.message),
        Err(_) => reply(out, status::FAILED, "package panicked".into()),
    }
}

/// Export a package's C entry point (`gko_entry`) around its `handle`
/// function. An optional third argument is a `fn()` run at shutdown.
#[macro_export]
macro_rules! gko_package {
    ($id:expr, $handle:path) => {
        $crate::gko_package!($id, $handle, || {});
    };
    ($id:expr, $handle:path, $shutdown:expr) => {
        #[doc(hidden)]
        const __GKO_ID: &str = $id;
        #[doc(hidden)]
        fn __gko_handle(
            method: &str,
            input: &$crate::Value,
        ) -> Result<$crate::Value, $crate::CallError> {
            $handle(method, input)
        }
        #[doc(hidden)]
        fn __gko_shutdown() {
            let f: fn() = $shutdown;
            f()
        }
        mod __gko_export {
            use super::{__gko_handle, __gko_shutdown, __GKO_ID};
            use $crate::gko_abi::{GkoBuf, GkoHostTable, GkoPackageTable, GkoStr, GKO_ABI_VERSION};

            struct TableBox(GkoPackageTable);
            unsafe impl Send for TableBox {}
            unsafe impl Sync for TableBox {}
            static TABLE: std::sync::OnceLock<TableBox> = std::sync::OnceLock::new();

            extern "C" fn call(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32 {
                $crate::dispatch(__gko_handle, method, input, out)
            }

            extern "C" fn free_buf(buf: GkoBuf) {
                drop(unsafe { buf.into_vec() });
            }

            extern "C" fn shutdown() {
                let _ = std::panic::catch_unwind(__gko_shutdown);
            }

            /// # Safety
            /// `host` must stay valid until `shutdown` returns.
            #[no_mangle]
            pub unsafe extern "C" fn gko_entry(
                host: *const GkoHostTable,
                abi_version: u32,
            ) -> *const GkoPackageTable {
                if abi_version != GKO_ABI_VERSION || host.is_null() {
                    return std::ptr::null();
                }
                let _ = $crate::HOST.set($crate::Host(host));
                let table = TABLE.get_or_init(|| {
                    TableBox(GkoPackageTable {
                        abi_version: GKO_ABI_VERSION,
                        id: GkoStr::new(__GKO_ID),
                        version: GkoStr::new(env!("CARGO_PKG_VERSION")),
                        call,
                        free_buf,
                        shutdown,
                    })
                });
                &table.0
            }
        }
    };
}

/// Standard base64.
#[must_use]
pub fn http_base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if c.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

/// Read an optional string field.
pub fn opt_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// Percent-encode a URL query value or path segment.
#[must_use]
pub fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Read a string field, or fail with a clear message.
pub fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, CallError> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| CallError::bad_input(format!("\"{key}\" is required")))
}
