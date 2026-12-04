//! Official **Lyrics** package (native .gko): finds lyrics for what's
//! playing and hands them over as gkl/1, word-synced whenever it can.
//!
//! Where it looks, in order:
//!
//! 1. Files next to the song with the same name: `.ttml` (syllable-synced,
//!    Apple style), `.elrc` / `.lrc` (enhanced LRC with word stamps, or
//!    line-synced), `.txt`.
//! 2. The song's own tags: synced (SYLT) and unsynced (USLT, `LYRICS`)
//!    lyrics, which can hold LRC text too.
//! 3. LRCLIB (lrclib.net) when "Look up lyrics online" is on: synced lines,
//!    or plain text.
//!
//! With "Word-synced first" a word-synced result anywhere wins over a
//! line-synced one found earlier.
//!
//! Method: `lyrics` `{settings, title, artist, album, duration_ms, uri}` →
//! gkl/1 or `null`.

use std::path::{Path, PathBuf};

use gko_sdk::http::Client;
use gko_sdk::lyrics::{parse_any, parse_lrc, Lyrics};
use gko_sdk::{gko_package, json, opt_str, CallError, CallResult, Settings, Value};

pub const ID: &str = "app.gecko.lyrics";
const LRCLIB: &str = "https://lrclib.net/api";

/// The local file a track URI points at, if any.
fn local_file(uri: &str) -> Option<PathBuf> {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    (!p.contains("://") && !p.is_empty()).then(|| PathBuf::from(p))
}

/// `.ttml`, `.elrc`, `.lrc`, `.txt` next to the song.
#[must_use]
pub fn sidecar(song: &Path) -> Option<Lyrics> {
    let stem = song.file_stem()?.to_string_lossy().into_owned();
    let dir = song.parent()?;
    let mut best: Option<Lyrics> = None;
    for ext in ["ttml", "elrc", "lrc", "txt"] {
        for name in [
            format!("{stem}.{ext}"),
            format!("{stem}.{}", ext.to_uppercase()),
        ] {
            let Ok(text) = std::fs::read_to_string(dir.join(&name)) else {
                continue;
            };
            if let Some(l) = parse_any(&text) {
                let l = l.source(format!("{ext} file"));
                if l.word_synced() {
                    return Some(l);
                }
                if best.as_ref().is_none_or(|b| rank(&l) > rank(b)) {
                    best = Some(l);
                }
            }
        }
    }
    best
}

/// Word-synced > line-synced > plain.
fn rank(l: &Lyrics) -> u8 {
    if l.word_synced() {
        2
    } else {
        u8::from(l.synced)
    }
}

/// Lyrics in the file's tags.
#[must_use]
pub fn embedded(song: &Path) -> Option<Lyrics> {
    use lofty::prelude::*;
    let tagged = lofty::read_from_path(song).ok()?;
    let mut found: Option<Lyrics> = None;
    for tag in tagged.tags() {
        for item in tag.items() {
            if item.key() != &lofty::tag::ItemKey::Lyrics {
                continue;
            }
            let Some(text) = item.value().text() else {
                continue;
            };
            if let Some(l) = parse_any(text) {
                let l = l.source("tags");
                if found.as_ref().is_none_or(|f| rank(&l) > rank(f)) {
                    found = Some(l);
                }
            }
        }
    }
    found
}

/// LRCLIB's answer (one record) as lyrics.
pub fn from_lrclib(v: &Value) -> Option<Lyrics> {
    if v["instrumental"].as_bool() == Some(true) {
        return None;
    }
    if let Some(l) = opt_str(v, "syncedLyrics").and_then(parse_lrc) {
        return Some(l.source("LRCLIB"));
    }
    opt_str(v, "plainLyrics").map(|t| Lyrics::plain(t).source("LRCLIB"))
}

fn lrclib(input: &Value) -> CallResult<Option<Lyrics>> {
    let (Some(title), Some(artist)) = (opt_str(input, "title"), opt_str(input, "artist")) else {
        return Ok(None);
    };
    let base = opt_str(input, "lrclib_url").unwrap_or(LRCLIB);
    let api = Client::new(base).header(
        "Lrclib-Client",
        concat!("Gecko lyrics package v", env!("CARGO_PKG_VERSION")),
    );
    let mut get = api
        .get("get")
        .query("track_name", title)
        .query("artist_name", artist);
    if let Some(album) = opt_str(input, "album") {
        get = get.query("album_name", album);
    }
    if let Some(ms) = input["duration_ms"].as_u64() {
        get = get.query("duration", (ms + 500) / 1000);
    }
    match get.json::<Value>() {
        Ok(v) => {
            if let Some(l) = from_lrclib(&v) {
                return Ok(Some(l));
            }
        }
        Err(e) if e.message.starts_with("HTTP 404") => {}
        Err(e) => return Err(e),
    }
    // Not found exactly: search, preferring synced results of about the
    // same length.
    let results: Vec<Value> = api
        .get("search")
        .query("track_name", title)
        .query("artist_name", artist)
        .json()
        .unwrap_or_default();
    // Compared in whole seconds, like LRCLIB's own durations.
    let want = input["duration_ms"]
        .as_u64()
        .map(|d| f64::from(u32::try_from(d / 1000).unwrap_or(u32::MAX)));
    let pick = results
        .iter()
        .filter(|r| want.is_none_or(|w| (r["duration"].as_f64().unwrap_or(w) - w).abs() < 4.0))
        .max_by_key(|r| {
            (
                u8::from(r["syncedLyrics"].is_string()),
                u8::from(r["plainLyrics"].is_string()),
            )
        });
    Ok(pick.and_then(from_lrclib))
}

/// Every call into the package lands here.
///
/// # Errors
/// Unknown methods and bad input. Missing lyrics are an empty answer, not an error.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "lyrics" => {
            let s = Settings::of(input);
            let words_first = s.str("prefer").unwrap_or("words") == "words";
            let mut best: Option<Lyrics> = None;
            let mut consider = |l: Option<Lyrics>| -> bool {
                if let Some(l) = l {
                    let better = match &best {
                        None => true,
                        Some(b) => words_first && rank(&l) > rank(b),
                    };
                    if better {
                        best = Some(l);
                    }
                }
                best.as_ref()
                    .is_some_and(|b| b.word_synced() || !words_first)
            };
            let file = opt_str(input, "path")
                .or(opt_str(input, "uri"))
                .and_then(local_file);
            let local_enough = file
                .as_ref()
                .is_some_and(|f| consider(sidecar(f)) || consider(embedded(f)));
            if !local_enough && s.bool("online", true) {
                if let Ok(l) = lrclib(input) {
                    consider(l);
                }
            }
            match best {
                Some(l) => l.into_value(),
                None => Ok(Value::Null),
            }
        }
        "test" => Ok(json!({ "ok": true, "message": "Lyrics is ready" })),
        _ => Err(CallError::unknown(method)),
    }
}

gko_package!(ID, handle);

#[cfg(test)]
mod tests {
    use super::*;
    use gko_sdk::testing::{call, MockServer};

    #[test]
    fn sidecar_files_word_synced_first() {
        let dir = tempfile::tempdir().unwrap();
        let song = dir.path().join("01 Harbour Lights.flac");
        std::fs::write(&song, b"not really flac").unwrap();
        std::fs::write(
            dir.path().join("01 Harbour Lights.lrc"),
            "[00:01.00]Line one\n[00:03.00]Line two\n",
        )
        .unwrap();
        let l = sidecar(&song).unwrap();
        assert!(l.synced && !l.word_synced());
        std::fs::write(
            dir.path().join("01 Harbour Lights.elrc"),
            "[00:01.00]<00:01.00>Line <00:01.50>one<00:02.00>\n",
        )
        .unwrap();
        let l = sidecar(&song).unwrap();
        assert!(l.word_synced());
        assert_eq!(l.source.as_deref(), Some("elrc file"));
        // Through the package, offline.
        let out = call(handle, "lyrics", &json!({"settings": {"online": false}, "uri": song.to_str().unwrap(), "title": "x", "artist": "y"})).unwrap();
        assert_eq!(out["lines"][0]["words"][1]["text"], "one");
    }

    #[test]
    fn lrclib_lookup_and_search() {
        let srv = MockServer::start(|req| match req.path.as_str() {
            "/api/get" if req.param("track_name") == Some("Known") => {
                assert_eq!(req.param("duration"), Some("200"));
                (200, json!({"syncedLyrics": "[00:10.00]Hello\n[00:12.00]World", "plainLyrics": "Hello\nWorld"}).to_string())
            }
            "/api/get" => (
                404,
                json!({"message": "Failed to find specified track"}).to_string(),
            ),
            "/api/search" => (
                200,
                json!([
                    {"duration": 500.0, "syncedLyrics": "[00:01.00]wrong length"},
                    {"duration": 201.0, "plainLyrics": "plain match"},
                ])
                .to_string(),
            ),
            _ => (404, String::new()),
        }).unwrap();
        let base = format!("{}/api", srv.url());
        let l = call(
            handle,
            "lyrics",
            &json!({"lrclib_url": base, "title": "Known", "artist": "A", "duration_ms": 199_700}),
        )
        .unwrap();
        assert_eq!(l["synced"], true);
        assert_eq!(l["source"], "LRCLIB");
        assert_eq!(l["lines"][1]["text"], "World");
        let l = call(
            handle,
            "lyrics",
            &json!({"lrclib_url": base, "title": "Other", "artist": "A", "duration_ms": 200_000}),
        )
        .unwrap();
        assert_eq!(l["synced"], false);
        assert_eq!(l["lines"][0]["text"], "plain match");
        let none = call(
            handle,
            "lyrics",
            &json!({"settings": {"online": false}, "title": "x", "artist": "y"}),
        )
        .unwrap();
        assert!(none.is_null());
        assert!(from_lrclib(&json!({"instrumental": true})).is_none());
    }
}
