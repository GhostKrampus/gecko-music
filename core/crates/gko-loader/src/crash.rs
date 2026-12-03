//! Crash tracking for native packages.
//!
//! Before calling into a native package the host writes a marker naming it;
//! after the call returns the marker is removed. If the process dies inside
//! the call, the marker survives. On the next start [`CrashGuard::open`]
//! counts it, and a package with two crashes in a row is disabled until the
//! user re-enables it (safe mode).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Crashes in a row before a package is disabled.
pub const CRASH_LIMIT: u32 = 2;

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
struct CrashState {
    /// Consecutive crashes per package id.
    crashes: BTreeMap<String, u32>,
    disabled: Vec<String>,
}

pub struct CrashGuard {
    dir: PathBuf,
    state: Mutex<CrashState>,
}

/// Removes the in-call marker when dropped (the call returned or unwound).
pub struct ActiveCall<'a> {
    guard: &'a CrashGuard,
}

impl Drop for ActiveCall<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.guard.marker_path());
    }
}

impl CrashGuard {
    /// Open the guard in `dir` and account for a crash left by the last run.
    ///
    /// # Errors
    /// If the crash directory can't be created.
    pub fn open(dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let guard = CrashGuard {
            dir: dir.to_path_buf(),
            state: Mutex::new(Self::load(dir)),
        };
        if let Ok(id) = std::fs::read_to_string(guard.marker_path()) {
            let id = id.trim().to_string();
            if !id.is_empty() {
                log::warn!("native package {id} was running when the app last died");
                let mut state = guard.state.lock();
                let n = {
                    let n = state.crashes.entry(id.clone()).or_insert(0);
                    *n += 1;
                    *n
                };
                if n >= CRASH_LIMIT && !state.disabled.contains(&id) {
                    log::error!("disabling native package {id} after {n} crashes in a row");
                    state.disabled.push(id);
                }
            }
            std::fs::remove_file(guard.marker_path())?;
            guard.save()?;
        }
        Ok(guard)
    }

    fn load(dir: &Path) -> CrashState {
        std::fs::read(dir.join("crashes.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    fn save(&self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&*self.state.lock())?;
        let tmp = self.dir.join("crashes.json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, self.dir.join("crashes.json"))
    }

    fn marker_path(&self) -> PathBuf {
        self.dir.join("active-native-call")
    }

    pub fn is_disabled(&self, id: &str) -> bool {
        self.state.lock().disabled.iter().any(|d| d == id)
    }

    pub fn crash_count(&self, id: &str) -> u32 {
        self.state.lock().crashes.get(id).copied().unwrap_or(0)
    }

    /// Mark `id` as running native code until the returned value is dropped.
    ///
    /// # Errors
    /// If the call marker can't be written.
    pub fn enter(&self, id: &str) -> std::io::Result<ActiveCall<'_>> {
        std::fs::write(self.marker_path(), id)?;
        Ok(ActiveCall { guard: self })
    }

    /// A call finished normally: the crash streak resets.
    ///
    /// # Errors
    /// If the crash record can't be written.
    pub fn record_success(&self, id: &str) -> std::io::Result<()> {
        let changed = self.state.lock().crashes.remove(id).is_some();
        if changed {
            self.save()?;
        }
        Ok(())
    }

    /// Start a call that cannot hold an [`ActiveCall`] (for example one made
    /// from Kotlin across the FFI). Pair it with [`CrashGuard::end_call`].
    ///
    /// # Errors
    /// If the call marker can't be written.
    pub fn begin_call(&self, id: &str) -> std::io::Result<()> {
        std::fs::write(self.marker_path(), id)
    }

    /// Finish a call started with [`CrashGuard::begin_call`]. `ok == false`
    /// means the package threw: it counts as a crash even though the process
    /// survived. Returns whether the package is now disabled.
    ///
    /// # Errors
    /// If the crash record can't be written.
    pub fn end_call(&self, id: &str, ok: bool) -> std::io::Result<bool> {
        let _ = std::fs::remove_file(self.marker_path());
        if ok {
            self.record_success(id)?;
        } else {
            self.record_crash(id)?;
        }
        Ok(self.is_disabled(id))
    }

    /// Count a crash the host caught (the process kept running).
    ///
    /// # Errors
    /// If the crash record can't be written.
    pub fn record_crash(&self, id: &str) -> std::io::Result<()> {
        {
            let mut state = self.state.lock();
            let n = {
                let n = state.crashes.entry(id.to_string()).or_insert(0);
                *n += 1;
                *n
            };
            if n >= CRASH_LIMIT && !state.disabled.iter().any(|d| d == id) {
                log::error!("disabling package {id} after {n} crashes in a row");
                state.disabled.push(id.to_string());
            }
        }
        self.save()
    }

    /// The user turned the package back on from safe mode.
    ///
    /// # Errors
    /// If the crash record can't be removed.
    pub fn reenable(&self, id: &str) -> std::io::Result<()> {
        {
            let mut state = self.state.lock();
            state.disabled.retain(|d| d != id);
            state.crashes.remove(id);
        }
        self.save()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Simulate a process dying inside a call: the marker is written and the
    /// guard is dropped without the `ActiveCall` being dropped.
    fn crash_inside(dir: &Path, id: &str) {
        let g = CrashGuard::open(dir).unwrap();
        std::mem::forget(g.enter(id).unwrap());
    }

    #[test]
    fn two_crashes_disable() {
        let dir = tempfile::tempdir().unwrap();
        crash_inside(dir.path(), "pkg.a");
        let g = CrashGuard::open(dir.path()).unwrap();
        assert_eq!(g.crash_count("pkg.a"), 1);
        assert!(!g.is_disabled("pkg.a"));
        drop(g);
        crash_inside(dir.path(), "pkg.a");
        let g = CrashGuard::open(dir.path()).unwrap();
        assert!(g.is_disabled("pkg.a"));
        g.reenable("pkg.a").unwrap();
        assert!(!CrashGuard::open(dir.path()).unwrap().is_disabled("pkg.a"));
    }

    #[test]
    fn success_resets_streak() {
        let dir = tempfile::tempdir().unwrap();
        crash_inside(dir.path(), "pkg.b");
        let g = CrashGuard::open(dir.path()).unwrap();
        {
            let _call = g.enter("pkg.b").unwrap();
        }
        g.record_success("pkg.b").unwrap();
        drop(g);
        crash_inside(dir.path(), "pkg.b");
        let g = CrashGuard::open(dir.path()).unwrap();
        assert_eq!(g.crash_count("pkg.b"), 1);
        assert!(!g.is_disabled("pkg.b"));
    }

    #[test]
    fn normal_calls_leave_no_marker() {
        let dir = tempfile::tempdir().unwrap();
        let g = CrashGuard::open(dir.path()).unwrap();
        drop(g.enter("pkg.c").unwrap());
        drop(g);
        let g = CrashGuard::open(dir.path()).unwrap();
        assert_eq!(g.crash_count("pkg.c"), 0);
    }

    #[test]
    fn caught_crashes_disable_too() {
        let dir = tempfile::tempdir().unwrap();
        let g = CrashGuard::open(dir.path()).unwrap();
        g.begin_call("dex").unwrap();
        assert!(!g.end_call("dex", false).unwrap());
        g.begin_call("dex").unwrap();
        assert!(g.end_call("dex", true).is_ok_and(|d| !d), "success resets");
        g.begin_call("dex").unwrap();
        assert!(!g.end_call("dex", false).unwrap());
        g.begin_call("dex").unwrap();
        assert!(
            g.end_call("dex", false).unwrap(),
            "second crash in a row disables"
        );
        assert!(!dir.path().join("active-native-call").exists());
        // Survives a restart.
        assert!(CrashGuard::open(dir.path()).unwrap().is_disabled("dex"));
    }
}
