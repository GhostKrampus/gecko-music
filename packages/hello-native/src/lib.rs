//! Smallest possible native .gko package, used by the phase 0 spike and the
//! loader's integration tests.
//!
//! Methods:
//! * `hello` `{"name": "..."}` -> `{"greeting": "...", "host_time_ms": n}`
//! * `add` `{"a": n, "b": n}` -> `{"sum": n}`
//! * `crash` aborts the process (used to test crash tracking on a device).

use std::sync::OnceLock;

use gko_abi::{level, status, GkoBuf, GkoHostTable, GkoPackageTable, GkoStr, GKO_ABI_VERSION};

const ID: &str = "app.gecko.test.hello-native";
const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Host(*const GkoHostTable);
// SAFETY: the host table is read-only and outlives the package; its
// functions may be called from any thread.
unsafe impl Send for Host {}
// SAFETY: as above.
unsafe impl Sync for Host {}

static HOST: OnceLock<Host> = OnceLock::new();
static TABLE: OnceLock<TableBox> = OnceLock::new();

struct TableBox(GkoPackageTable);
// SAFETY: `'static` strings and function pointers, never changed once built.
unsafe impl Send for TableBox {}
// SAFETY: as above.
unsafe impl Sync for TableBox {}

fn host() -> Option<&'static GkoHostTable> {
    // SAFETY: only non-null pointers are stored, and the host keeps the
    // table alive while the package is loaded.
    HOST.get().map(|h| unsafe { &*h.0 })
}

fn log(lvl: u32, msg: &str) {
    if let Some(h) = host() {
        (h.log)(h.ctx, lvl, GkoStr::new(msg));
    }
}

extern "C" fn call(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32 {
    // SAFETY: the host passes strings valid for the duration of the call.
    let decoded = unsafe { (method.as_str(), input.as_str()) };
    let (code, body) = match decoded {
        (Ok(method), Ok(input)) => answer(method, input),
        _ => (status::BAD_INPUT, "invalid utf-8".into()),
    };
    if !out.is_null() {
        // SAFETY: a non-null answer slot from the host is valid for writes.
        unsafe { *out = GkoBuf::from_vec(body.into_bytes()) };
    }
    code
}

fn answer(method: &str, input: &str) -> (i32, String) {
    let input: serde_json::Value =
        match serde_json::from_str(if input.is_empty() { "{}" } else { input }) {
            Ok(v) => v,
            Err(e) => return (status::BAD_INPUT, e.to_string()),
        };
    match method {
        "hello" => {
            let name = input["name"].as_str().unwrap_or("world");
            let now = host().map_or(0, |h| (h.now_ms)(h.ctx));
            log(level::INFO, &format!("hello called for {name}"));
            let body = serde_json::json!({ "greeting": format!("Hello, {name}, from native code"), "host_time_ms": now });
            (status::OK, body.to_string())
        }
        "add" => match (input["a"].as_i64(), input["b"].as_i64()) {
            (Some(a), Some(b)) => (status::OK, serde_json::json!({ "sum": a + b }).to_string()),
            _ => (status::BAD_INPUT, "need integer a and b".into()),
        },
        "crash" => std::process::abort(),
        _ => (status::UNKNOWN_METHOD, String::new()),
    }
}

extern "C" fn free_buf(buf: GkoBuf) {
    // SAFETY: the host frees only buffers `call` made, once each.
    drop(unsafe { buf.into_vec() });
}

extern "C" fn shutdown() {
    log(level::DEBUG, "shutdown");
}

/// # Safety
/// Called by the Gecko host with a host table that outlives the package.
#[no_mangle]
pub unsafe extern "C" fn gko_entry(
    host: *const GkoHostTable,
    abi_version: u32,
) -> *const GkoPackageTable {
    if host.is_null() || abi_version != GKO_ABI_VERSION || (*host).abi_version != GKO_ABI_VERSION {
        return std::ptr::null();
    }
    let _ = HOST.set(Host(host));
    let table = TABLE.get_or_init(|| {
        TableBox(GkoPackageTable {
            abi_version: GKO_ABI_VERSION,
            id: GkoStr::new(ID),
            version: GkoStr::new(VERSION),
            call,
            free_buf,
            shutdown,
        })
    });
    &raw const table.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn methods() {
        let (code, body) = answer("add", r#"{"a": 2, "b": 40}"#);
        assert_eq!((code, body.as_str()), (status::OK, r#"{"sum":42}"#));
        assert_eq!(answer("add", r#"{"a": 2}"#).0, status::BAD_INPUT);
        let (code, body) = answer("hello", "");
        assert_eq!(code, status::OK);
        assert!(body.contains("Hello, world"));
        assert_eq!(answer("nope", "{}").0, status::UNKNOWN_METHOD);
        assert_eq!(answer("add", "[").0, status::BAD_INPUT);
    }
}
