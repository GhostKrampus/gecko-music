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
// SAFETY: the host table is read-only and the host keeps it alive until
// after `shutdown`; its functions may be called from any thread.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

#[doc(hidden)]
pub static HOST: OnceLock<Host> = OnceLock::new();

/// The host table `gko_entry` was given, once loaded by a host.
fn host() -> Option<&'static GkoHostTable> {
    // SAFETY: `gko_entry` stores only non-null pointers, and the host keeps
    // the table alive for as long as the package is loaded.
    HOST.get().map(|h| unsafe { &*h.0 })
}

/// Write to the host's log (Android logcat, the developer call log).
pub fn log(level: u32, msg: &str) {
    if let Some(h) = host() {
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
#[must_use]
pub fn now_ms() -> u64 {
    if let Some(h) = host() {
        return (h.now_ms)(h.ctx);
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// `Result` for package code.
pub type CallResult<T = Value> = Result<T, CallError>;

/// Turn any serializable answer into the JSON a call returns.
///
/// # Errors
/// If `v` can't be serialized.
pub fn to_value<T: serde::Serialize>(v: T) -> CallResult {
    serde_json::to_value(v).map_err(|e| CallError::failed(e.to_string()))
}

/// Read a typed input (`#[derive(Deserialize)]`) from a call's JSON.
///
/// # Errors
/// [`CallError::bad_input`] if `input` doesn't match `T`.
pub fn from_input<T: serde::de::DeserializeOwned>(input: &Value) -> CallResult<T> {
    serde_json::from_value(input.clone()).map_err(|e| CallError::bad_input(e.to_string()))
}

/// Hand `body` back through the host's answer slot.
///
/// # Safety
/// `out` must be null or valid for writes, as the host's `call` passes it.
unsafe fn reply(out: *mut GkoBuf, code: i32, body: String) -> i32 {
    if !out.is_null() {
        // SAFETY: non-null and writable per this function's contract.
        unsafe { *out = GkoBuf::from_vec(body.into_bytes()) };
    }
    code
}

/// The body of a package's exported `call`: decode, run `handle`, answer.
///
/// # Safety
/// `method` and `input` must point to `len` readable bytes and `out` must
/// be null or valid for writes, for the duration of the call (the ABI's
/// promise for `call`).
#[doc(hidden)]
pub unsafe fn dispatch(
    handle: fn(&str, &Value) -> Result<Value, CallError>,
    method: GkoStr,
    input: GkoStr,
    out: *mut GkoBuf,
) -> i32 {
    // SAFETY: both strings are valid for this call, per the contract.
    let decoded = unsafe { (method.as_str(), input.as_str()) };
    let (code, body) = match decoded {
        (Ok(method), Ok(input)) => answer(handle, method, input),
        _ => (status::BAD_INPUT, "invalid utf-8".into()),
    };
    // SAFETY: `out` is null or writable, per the contract.
    unsafe { reply(out, code, body) }
}

fn answer(
    handle: fn(&str, &Value) -> Result<Value, CallError>,
    method: &str,
    input: &str,
) -> (i32, String) {
    let input: Value = match serde_json::from_str(if input.is_empty() { "{}" } else { input }) {
        Ok(v) => v,
        Err(e) => return (status::BAD_INPUT, e.to_string()),
    };
    match std::panic::catch_unwind(|| handle(method, &input)) {
        Ok(Ok(v)) => (status::OK, v.to_string()),
        Ok(Err(e)) => (e.code, e.message),
        Err(_) => (status::FAILED, "package panicked".into()),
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
            // SAFETY: the table holds only `'static` strings and plain
            // function pointers and is never changed after it is built.
            unsafe impl Send for TableBox {}
            // SAFETY: as above.
            unsafe impl Sync for TableBox {}
            static TABLE: std::sync::OnceLock<TableBox> = std::sync::OnceLock::new();

            extern "C" fn call(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32 {
                // SAFETY: the host passes valid strings and answer slot, per
                // the ABI.
                unsafe { $crate::dispatch(__gko_handle, method, input, out) }
            }

            extern "C" fn free_buf(buf: GkoBuf) {
                // SAFETY: the host only frees buffers this package's `call`
                // made with `GkoBuf::from_vec`, once each.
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
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(data)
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
                out.push(char::from(b));
            }
            _ => {
                const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(char::from(DIGITS[usize::from(b >> 4)]));
                out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
            }
        }
    }
    out
}

/// Read a string field, or fail with a clear message.
///
/// # Errors
/// [`CallError::bad_input`] if the field is missing or not a string.
pub fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, CallError> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| CallError::bad_input(format!("\"{key}\" is required")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn handle(method: &str, input: &Value) -> CallResult {
        match method {
            "echo" => Ok(input.clone()),
            "boom" => panic!("package bug"),
            _ => Err(CallError::unknown(method)),
        }
    }

    fn run(method: &str, input: &str) -> (i32, String) {
        let mut out = GkoBuf::EMPTY;
        // SAFETY: both strings live for the call and `out` is writable.
        let code = unsafe {
            dispatch(
                handle,
                GkoStr::new(method),
                GkoStr::new(input),
                &raw mut out,
            )
        };
        // SAFETY: `dispatch` filled `out` with `GkoBuf::from_vec`.
        let body = String::from_utf8(unsafe { out.into_vec() }).unwrap();
        (code, body)
    }

    #[test]
    fn dispatch_answers_every_outcome() {
        assert_eq!(run("echo", r#"{"a":1}"#), (status::OK, r#"{"a":1}"#.into()));
        assert_eq!(run("echo", ""), (status::OK, "{}".into()));
        assert_eq!(run("nope", "{}").0, status::UNKNOWN_METHOD);
        assert_eq!(run("echo", "{").0, status::BAD_INPUT);
        assert_eq!(
            run("boom", "{}"),
            (status::FAILED, "package panicked".into())
        );
    }

    #[test]
    fn dispatch_without_an_answer_slot() {
        // SAFETY: a null answer slot is allowed.
        let code = unsafe {
            dispatch(
                handle,
                GkoStr::new("echo"),
                GkoStr::new("{}"),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(code, status::OK);
    }

    #[test]
    fn fields_and_encoding() {
        let v = json!({"a": "x", "empty": "", "n": 1});
        assert_eq!(opt_str(&v, "a"), Some("x"));
        assert_eq!(opt_str(&v, "empty"), None);
        assert_eq!(str_field(&v, "a").unwrap(), "x");
        assert_eq!(str_field(&v, "n").unwrap_err().code, status::BAD_INPUT);
        assert_eq!(url_encode("a b/ü~"), "a%20b%2F%C3%BC~");
        assert_eq!(http_base64(b"hi"), "aGk=");
        assert!(
            now_ms() > 1_600_000_000_000,
            "falls back to the system clock"
        );
    }
}
