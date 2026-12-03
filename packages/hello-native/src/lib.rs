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
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

static HOST: OnceLock<Host> = OnceLock::new();
static TABLE: OnceLock<TableBox> = OnceLock::new();

struct TableBox(GkoPackageTable);
unsafe impl Send for TableBox {}
unsafe impl Sync for TableBox {}

fn host() -> Option<&'static GkoHostTable> {
    HOST.get().map(|h| unsafe { &*h.0 })
}

fn log(lvl: u32, msg: &str) {
    if let Some(h) = host() {
        (h.log)(h.ctx, lvl, GkoStr::new(msg));
    }
}

fn reply(out: *mut GkoBuf, code: i32, body: String) -> i32 {
    if !out.is_null() {
        unsafe { *out = GkoBuf::from_vec(body.into_bytes()) };
    }
    code
}

extern "C" fn call(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32 {
    let (Ok(method), Ok(input)) = (unsafe { method.as_str() }, unsafe { input.as_str() }) else {
        return reply(out, status::BAD_INPUT, "invalid utf-8".into());
    };
    let input: serde_json::Value =
        match serde_json::from_str(if input.is_empty() { "{}" } else { input }) {
            Ok(v) => v,
            Err(e) => return reply(out, status::BAD_INPUT, e.to_string()),
        };
    match method {
        "hello" => {
            let name = input["name"].as_str().unwrap_or("world");
            let now = host().map_or(0, |h| (h.now_ms)(h.ctx));
            log(level::INFO, &format!("hello called for {name}"));
            let body = serde_json::json!({ "greeting": format!("Hello, {name}, from native code"), "host_time_ms": now });
            reply(out, status::OK, body.to_string())
        }
        "add" => match (input["a"].as_i64(), input["b"].as_i64()) {
            (Some(a), Some(b)) => reply(
                out,
                status::OK,
                serde_json::json!({ "sum": a + b }).to_string(),
            ),
            _ => reply(out, status::BAD_INPUT, "need integer a and b".into()),
        },
        "crash" => std::process::abort(),
        _ => status::UNKNOWN_METHOD,
    }
}

extern "C" fn free_buf(buf: GkoBuf) {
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
