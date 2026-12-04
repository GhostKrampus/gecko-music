//! The native .gko C ABI (phase 0 spike version).
//!
//! A native package is a `.so` exporting one symbol, [`ENTRY_SYMBOL`]:
//!
//! ```c
//! const GkoPackageTable *gko_entry(const GkoHostTable *host, uint32_t abi_version);
//! ```
//!
//! In the spike every call is `method + JSON in -> JSON out`. Phase 3's
//! `gko-bindgen` replaces this with typed tables generated from the WIT host
//! API, keeping the same entry point and version handshake.

use std::ffi::c_void;

/// Bumped on any breaking change to these tables.
pub const GKO_ABI_VERSION: u32 = 1;

/// Name of the exported entry point.
pub const ENTRY_SYMBOL: &[u8] = b"gko_entry\0";

/// Borrowed UTF-8 bytes. Valid only for the duration of the call.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct GkoStr {
    pub ptr: *const u8,
    pub len: usize,
}

impl GkoStr {
    #[must_use]
    pub fn new(s: &str) -> Self {
        GkoStr {
            ptr: s.as_ptr(),
            len: s.len(),
        }
    }

    /// # Safety
    /// `ptr` must point to `len` readable bytes for the returned lifetime.
    ///
    /// # Errors
    /// If the bytes are not UTF-8.
    pub unsafe fn as_str<'a>(&self) -> Result<&'a str, std::str::Utf8Error> {
        if self.len == 0 || self.ptr.is_null() {
            return Ok("");
        }
        // SAFETY: non-null and `len` readable bytes for `'a`, per the
        // caller's contract; the bytes are only read.
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(self.ptr, self.len) })
    }
}

/// Owned bytes allocated by the package; returned to it through `free_buf`.
#[repr(C)]
pub struct GkoBuf {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
}

impl GkoBuf {
    pub const EMPTY: GkoBuf = GkoBuf {
        ptr: std::ptr::null_mut(),
        len: 0,
        cap: 0,
    };

    /// Package side: hand a `Vec<u8>` across the boundary.
    #[must_use]
    pub fn from_vec(v: Vec<u8>) -> Self {
        let mut v = std::mem::ManuallyDrop::new(v);
        GkoBuf {
            ptr: v.as_mut_ptr(),
            len: v.len(),
            cap: v.capacity(),
        }
    }

    /// Host side: read an answer before handing it back to `free_buf`.
    ///
    /// # Safety
    /// A non-null buffer must be one the package's `call` just returned,
    /// not yet freed: `len` initialized bytes owned by the package.
    #[must_use]
    pub unsafe fn as_bytes(&self) -> &[u8] {
        if self.ptr.is_null() || self.len == 0 {
            return &[];
        }
        // SAFETY: per the contract, `len` initialized bytes the package
        // keeps alive until `free_buf`, which needs this borrow to end.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }

    /// Package side: take a buffer back to free it.
    ///
    /// # Safety
    /// Must come from [`GkoBuf::from_vec`] in the same library.
    #[must_use]
    pub unsafe fn into_vec(self) -> Vec<u8> {
        if self.ptr.is_null() {
            return Vec::new();
        }
        // SAFETY: rebuild the Vec that `from_vec` leaked, with its own
        // pointer, length and capacity, from the same allocator; this
        // safely reconstructs the Vec without leaking memory.
        unsafe { Vec::from_raw_parts(self.ptr, self.len, self.cap) }
    }
}

/// Log levels for [`GkoHostTable::log`].
pub mod level {
    pub const ERROR: u32 = 1;
    pub const WARN: u32 = 2;
    pub const INFO: u32 = 3;
    pub const DEBUG: u32 = 4;
}

/// Status codes returned by [`GkoPackageTable::call`].
pub mod status {
    pub const OK: i32 = 0;
    pub const UNKNOWN_METHOD: i32 = 1;
    pub const BAD_INPUT: i32 = 2;
    pub const FAILED: i32 = 3;
    /// The package needs the person to log in (again): the host shows the
    /// package's login.
    pub const AUTH_REQUIRED: i32 = 4;
    /// The server asked to slow down; the host retries later.
    pub const RATE_LIMITED: i32 = 5;
}

/// What the host gives a package. Every function receives `ctx` back.
#[repr(C)]
pub struct GkoHostTable {
    pub abi_version: u32,
    pub ctx: *mut c_void,
    pub log: extern "C" fn(ctx: *mut c_void, level: u32, msg: GkoStr),
    pub now_ms: extern "C" fn(ctx: *mut c_void) -> u64,
}

/// What a package gives the host. Must stay valid until `shutdown` returns.
#[repr(C)]
pub struct GkoPackageTable {
    pub abi_version: u32,
    /// Package id, static for the library's lifetime.
    pub id: GkoStr,
    pub version: GkoStr,
    /// Call `method` with JSON `input`; on any status, `out` may hold a JSON
    /// result or error message that the host frees with `free_buf`.
    pub call: extern "C" fn(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32,
    pub free_buf: extern "C" fn(buf: GkoBuf),
    pub shutdown: extern "C" fn(),
}

/// Signature of the entry point.
pub type GkoEntryFn =
    unsafe extern "C" fn(host: *const GkoHostTable, abi_version: u32) -> *const GkoPackageTable;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_cross_and_come_back() {
        let s = String::from("héllo");
        let g = GkoStr::new(&s);
        assert_eq!(g.len, s.len());
        // SAFETY: `g` points into `s`, alive for this test.
        assert_eq!(unsafe { g.as_str() }, Ok("héllo"));
        // SAFETY: an empty string is never dereferenced.
        assert_eq!(unsafe { GkoStr::new("").as_str() }, Ok(""));
        let bad = [0xff, 0xfe];
        let g = GkoStr {
            ptr: bad.as_ptr(),
            len: bad.len(),
        };
        // SAFETY: `g` points into `bad`, alive for this test.
        assert!(unsafe { g.as_str() }.is_err());
    }

    #[test]
    fn buffers_are_read_then_freed() {
        let buf = GkoBuf::from_vec(b"{\"ok\":true}".to_vec());
        // SAFETY: just made by `from_vec`, not freed yet.
        assert_eq!(unsafe { buf.as_bytes() }, b"{\"ok\":true}");
        // SAFETY: made by `from_vec` in this library, freed once.
        assert_eq!(unsafe { buf.into_vec() }, b"{\"ok\":true}".to_vec());
        // SAFETY: the empty buffer is never dereferenced.
        assert!(unsafe { GkoBuf::EMPTY.as_bytes() }.is_empty());
        // SAFETY: as above.
        assert!(unsafe { GkoBuf::EMPTY.into_vec() }.is_empty());
    }
}
