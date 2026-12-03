//! Kotlin API (UniFFI). The Kotlin shell uses this for headless starts
//! (Android Auto, lockscreen, Media3 session) with no Flutter engine.

use std::sync::Arc;

use gecko_core::{Core, CoreConfig};

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum GeckoError {
    #[error("{reason}")]
    Failed { reason: String },
}

impl From<anyhow::Error> for GeckoError {
    fn from(e: anyhow::Error) -> Self {
        GeckoError::Failed {
            reason: format!("{e:#}"),
        }
    }
}

impl From<gecko_core::CoreError> for GeckoError {
    fn from(e: gecko_core::CoreError) -> Self {
        GeckoError::Failed {
            reason: e.to_string(),
        }
    }
}

impl From<gecko_core::PlayerError> for GeckoError {
    fn from(e: gecko_core::PlayerError) -> Self {
        GeckoError::Failed {
            reason: e.to_string(),
        }
    }
}

#[derive(uniffi::Record)]
pub struct ShellStatus {
    pub version: String,
    pub started_by: String,
    pub track_count: u64,
    pub state: String,
    pub queue_len: u32,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub index: Option<u32>,
    pub track_id: Option<String>,
    pub shuffle: bool,
    pub repeat: String,
}

fn shell_status(core: &Core) -> Result<ShellStatus, GeckoError> {
    let s = core.status()?;
    let track_id = core.player().current().map(|t| t.id.clone());
    Ok(ShellStatus {
        version: s.version,
        started_by: s.started_by,
        track_count: s.track_count,
        state: serde_json::to_value(s.state)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        queue_len: s.queue_len as u32,
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
        index: s.index.map(|i| i as u32),
        track_id,
        shuffle: s.shuffle,
        repeat: serde_json::to_value(s.repeat)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
    })
}

/// Receives every core event as JSON on a core-owned thread.
#[uniffi::export(with_foreign)]
pub trait CoreListener: Send + Sync {
    fn on_event(&self, json: String);
}

/// Start the core from Kotlin (headless), or attach to the running one.
#[uniffi::export]
pub fn shell_start_core(data_dir: String, started_by: String) -> Result<ShellStatus, GeckoError> {
    let core = Core::start(CoreConfig {
        data_dir: data_dir.into(),
        started_by,
    })?;
    shell_status(&core)
}

#[uniffi::export]
pub fn shell_status_now() -> Result<ShellStatus, GeckoError> {
    shell_status(&*Core::get()?)
}

#[uniffi::export]
pub fn shell_ping() -> String {
    format!("gecko-core {}", gecko_core::CORE_VERSION)
}

#[uniffi::export]
pub fn shell_toggle() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.toggle())?)
}

#[uniffi::export]
pub fn shell_next() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.next())?)
}

#[uniffi::export]
pub fn shell_previous() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.previous())?)
}

#[uniffi::export]
pub fn shell_seek(position_ms: u64) -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.seek(position_ms))?)
}

#[uniffi::export]
pub fn shell_play_index(index: u32) -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| p.play_index(index as usize))?)
}

/// Queue entry ids in play order (for the media session's playlist).
#[uniffi::export]
pub fn shell_queue_ids() -> Result<Vec<String>, GeckoError> {
    Ok(Core::get()?
        .player()
        .queue()
        .iter()
        .map(|t| t.id.clone())
        .collect())
}

/// How the shell wants the next stream routed.
#[derive(uniffi::Record)]
pub struct ShellRoute {
    pub route: String,
    pub bit_perfect: bool,
    pub reason: Option<String>,
    /// "float", "i16", "i24" or "i32".
    pub format: String,
    /// The output device and what it supports, for the output panel.
    pub device: String,
}

/// Implemented in Kotlin: picks the output route and the device format
/// (mixer attributes on Android 14+: bit-perfect or hi-res) right before
/// each stream opens.
#[uniffi::export(with_foreign)]
pub trait RouteProvider: Send + Sync {
    /// `integer` is true for integer PCM sources (WAV, FLAC, ALAC...), whose
    /// samples reach a 32-bit integer device exactly; false for float and
    /// lossy sources.
    fn prepare(
        &self,
        sample_rate: u32,
        channels: u16,
        bits_per_sample: u16,
        integer: bool,
    ) -> ShellRoute;
}

struct PolicyAdapter(Arc<dyn RouteProvider>);

impl gecko_audio::RoutePolicy for PolicyAdapter {
    fn prepare(&self, spec: gecko_audio::StreamSpec) -> gecko_audio::RouteDecision {
        let r = self.0.prepare(
            spec.sample_rate,
            spec.channels,
            spec.bits_per_sample,
            spec.kind == gecko_audio::SampleKind::Int,
        );
        gecko_audio::RouteDecision {
            route: r.route,
            bit_perfect: r.bit_perfect,
            reason: r.reason,
            format: gecko_audio::SampleFormat::from_shell(&r.format),
            device: r.device,
        }
    }
}

#[uniffi::export]
pub fn shell_set_route_provider(provider: Arc<dyn RouteProvider>) -> Result<(), GeckoError> {
    Core::get()?.set_route_policy(Some(Arc::new(PolicyAdapter(provider))));
    Ok(())
}

/// The output device changed: reopen the stream so the route is decided again.
#[uniffi::export]
pub fn shell_reroute() -> Result<(), GeckoError> {
    Ok(Core::get()?.reroute()?)
}

/// Pause, for audio focus loss, headphones unplugged, calls.
#[uniffi::export]
pub fn shell_pause() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| match p.state() {
        gecko_core::PlaybackState::Playing | gecko_core::PlaybackState::Loading => p.pause(),
        _ => Ok(()),
    })?)
}

/// Resume after a transient focus loss.
#[uniffi::export]
pub fn shell_play() -> Result<(), GeckoError> {
    Ok(Core::get()?.command(|p| match p.state() {
        gecko_core::PlaybackState::Paused => p.play(),
        _ => Ok(()),
    })?)
}

#[uniffi::export]
pub fn shell_listen(listener: Arc<dyn CoreListener>) -> Result<(), GeckoError> {
    let sub = Core::get()?.subscribe();
    std::thread::Builder::new()
        .name("gecko-events-kotlin".into())
        .spawn(move || {
            while let Some(event) = sub.recv() {
                listener.on_event(serde_json::to_string(&event).unwrap_or_default());
            }
        })
        .map_err(|e| GeckoError::Failed {
            reason: e.to_string(),
        })?;
    Ok(())
}

#[uniffi::export]
pub fn shell_native_spike(
    package_dir: String,
    official_key_hex: String,
    method: String,
    input_json: String,
) -> Result<String, GeckoError> {
    Ok(crate::spike::load_and_call(
        &package_dir,
        &official_key_hex,
        &method,
        &input_json,
    )?)
}

/// Android code from a verified package, installed read-only.
#[derive(uniffi::Record)]
pub struct AndroidCodeInfo {
    pub id: String,
    pub version: String,
    pub dex_paths: Vec<String>,
    pub entry: String,
}

/// Verify a package's signature (official key only) and install its dex files
/// read-only. Kotlin then loads them with `PackageClassLoader`.
#[uniffi::export]
pub fn shell_install_android_code(
    package_dir: String,
    official_key_hex: String,
) -> Result<AndroidCodeInfo, GeckoError> {
    let code = crate::spike::install_android(&package_dir, &official_key_hex)?;
    Ok(AndroidCodeInfo {
        id: code.id,
        version: code.version,
        dex_paths: code
            .dex_paths
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect(),
        entry: code.entry,
    })
}

/// Mark the start of a call into package code, so a process death inside it
/// is blamed on the package at the next start.
#[uniffi::export]
pub fn shell_package_call_begin(id: String) -> Result<(), GeckoError> {
    Ok(crate::spike::call_begin(&id)?)
}

/// The call returned (`ok = true`) or threw. Returns whether the package is
/// now disabled (two crashes in a row).
#[uniffi::export]
pub fn shell_package_call_end(id: String, ok: bool) -> Result<bool, GeckoError> {
    Ok(crate::spike::call_end(&id, ok)?)
}

/// Re-enable a package the crash guard turned off.
#[uniffi::export]
pub fn shell_package_reenable(id: String) -> Result<(), GeckoError> {
    Ok(crate::spike::reenable(&id)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kotlin_and_dart_share_one_core() {
        let dir = std::env::temp_dir().join(format!("gecko-bridge-test-{}", std::process::id()));
        let k = shell_start_core(dir.to_string_lossy().into(), "kotlin-headless".into()).unwrap();
        assert_eq!(k.started_by, "kotlin-headless");
        let d = crate::api::core::start_core(dir.to_string_lossy().into()).unwrap();
        assert_eq!(d.started_by, "kotlin-headless");
        assert_eq!(shell_ping(), crate::api::core::ping());
    }
}
