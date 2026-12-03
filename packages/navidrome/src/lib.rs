//! Official **Navidrome** package (native .gko): any Subsonic or
//! `OpenSubsonic` server (Navidrome, Gonic, Airsonic, Ampache…) as a library
//! source.
//!
//! Every call takes `settings`: `server`, `username`, `password` (the host
//! keeps it in the phone's keystore and passes it per call; this package
//! never stores it), `quality` (`original` or a kbps cap) and `scrobble`.
//!
//! Methods (JSON in, JSON out):
//!
//! * `test` → `{"ok": true, "server": "navidrome 0.53.3", "openSubsonic": true}`.
//! * `scan_start` `{settings, artwork_dir}` → `{"session": n}`.
//! * `scan_next` `{session, max}` → `{"tracks": [TrackInput], "unchanged": [],
//!   "done": bool, "files": n, "errors": n}`, the same shape as Local Library,
//!   so the host's library sync drives both.
//! * `scan_cancel` `{session}`.
//! * `resolve` `{settings, id}` → the stream for a track. Library tracks
//!   are `gko://app.gecko.navidrome/<song id>`, so no login token is ever
//!   stored in the library and a changed password just works.
//! * `star` `{settings, id, on}`.
//! * `now_playing` / `scrobble` `{settings, source_id, time}`.
//! * `lyrics` `{settings, source_id, title, artist}` → gkl/1 lyrics, or
//!   `null`.
//!
//! Streams are asked for with `format=raw`, so the server sends the
//! original file: FLAC, ALAC, WAV, DSF stay bit-perfect. A kbps cap
//! (`quality`) asks the server to transcode instead.
//!
//! Built on the Rust SDK (sdk/rust/gko-sdk): a worked example of a library
//! source, a streaming service, a lyrics source and a scrobbler in one.

use std::collections::{HashSet, VecDeque};

use gko_sdk::http::Client;
use gko_sdk::lyrics::{Line, Lyrics};
use gko_sdk::source::{existing_artwork, save_artwork, Batch, Sessions, Track};
use gko_sdk::stream::{package_uri, Resolved};
use gko_sdk::{
    auth, gko_package, info, json, opt_str, warn, CallError, CallResult, Settings, Value,
};
use md5::{Digest, Md5};

pub const ID: &str = "app.gecko.navidrome";
const CLIENT: &str = "gecko";
const API: &str = "1.16.1";
const PAGE: usize = 500;

/// A server and the login to it.
#[derive(Debug, Clone)]
pub struct Server {
    pub base: String,
    pub user: String,
    password: String,
    pub quality: String,
}

impl Server {
    /// The server from the package settings, with its URL normalised.
    ///
    /// # Errors
    /// If the server URL or user name is missing.
    pub fn from_settings(input: &Value) -> CallResult<Server> {
        let s = Settings::of(input);
        let mut base = s.url("server", "server address")?;
        // People paste the web player's address; the API lives at /rest.
        if let Some(b) = base.strip_suffix("/rest") {
            base = b.to_string();
        }
        if let Some(b) = base.strip_suffix("/app") {
            base = b.to_string();
        }
        Ok(Server {
            base,
            user: s.require("username", "user name")?.to_string(),
            password: s.str("password").unwrap_or("").to_string(),
            quality: s.str("quality").unwrap_or("original").to_string(),
        })
    }

    /// Token auth: md5(password + salt), so the password itself never goes
    /// over the wire.
    fn auth(&self) -> Vec<(&'static str, String)> {
        let salt: String = auth::random_bytes::<6>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let token: String = Md5::digest(format!("{}{salt}", self.password).as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        vec![
            ("u", self.user.clone()),
            ("t", token),
            ("s", salt),
            ("v", API.into()),
            ("c", CLIENT.into()),
        ]
    }

    #[must_use]
    pub fn url(&self, method: &str, params: &[(&str, String)]) -> String {
        Client::new(&self.base)
            .get(&format!("rest/{method}.view"))
            .queries(self.auth())
            .query("f", "json")
            .queries(params.iter().map(|(k, v)| (*k, v.clone())))
            .full_url()
    }

    /// The stream for a song, as `resolve` answers.
    #[must_use]
    pub fn stream(&self, id: &str, suffix: Option<&str>) -> Resolved {
        let mut params = vec![("id", id.to_string())];
        match self.quality.parse::<u32>() {
            Ok(kbps) => {
                params.push(("maxBitRate", kbps.to_string()));
                params.push(("format", "mp3".into()));
            }
            Err(_) => params.push(("format", "raw".into())),
        }
        let mut url = Client::new(&self.base)
            .get("rest/stream.view")
            .queries(self.auth())
            .queries(params)
            .full_url();
        // A hint for the decoder (it still checks the bytes).
        if let Some(s) = suffix.filter(|s| self.quality == "original" && !s.is_empty()) {
            url.push_str(&format!("&_=x.{s}"));
        }
        Resolved::file(url)
    }

    /// Call the API; returns the `subsonic-response` object.
    ///
    /// # Errors
    /// If the request fails or the server answers with a Subsonic error (wrong password is auth-required).
    pub fn get(&self, method: &str, params: &[(&str, String)]) -> CallResult<Value> {
        let v: Value = Client::new("")
            .get(&self.url(method, params))
            .json()
            .map_err(|e| match e.code {
                gko_sdk::gko_abi::status::AUTH_REQUIRED => {
                    CallError::auth_required("The server refused the login")
                }
                _ if e.message.starts_with("HTTP 404") => {
                    CallError::failed("No Subsonic API at this address: check the server address")
                }
                _ => e,
            })?;
        let r = v.get("subsonic-response").cloned().unwrap_or(Value::Null);
        if r["status"].as_str() == Some("ok") {
            return Ok(r);
        }
        let msg = r["error"]["message"]
            .as_str()
            .unwrap_or("the server reported an error");
        Err(match r["error"]["code"].as_i64().unwrap_or(0) {
            40 | 41 => CallError::auth_required("Wrong user name or password"),
            _ => CallError::failed(msg),
        })
    }

    fn bytes(&self, method: &str, params: &[(&str, String)]) -> CallResult<Vec<u8>> {
        Ok(Client::new("").get(&self.url(method, params)).send()?.body)
    }
}

/// A song object from the API, as a library track.
pub fn track_from(server: &Server, s: &Value, artwork: Option<String>) -> Option<Track> {
    let id = s["id"].as_str()?;
    if s["isDir"].as_bool() == Some(true) || s["isVideo"].as_bool() == Some(true) {
        return None;
    }
    let text = |k: &str| opt_str(s, k).map(str::to_string);
    let num = |k: &str| s[k].as_u64();
    let original = server.quality == "original";
    let suffix = text("suffix");
    Some(Track {
        source_id: id.to_string(),
        uri: package_uri(ID, id),
        title: text("title").unwrap_or_else(|| "Untitled".into()),
        artist: text("displayArtist").or_else(|| text("artist")),
        album: text("album"),
        album_artist: text("displayAlbumArtist").or_else(|| text("albumArtist")),
        track_no: num("track").map(|n| n as u32),
        disc_no: num("discNumber").map(|n| n as u32),
        year: num("year").map(|n| n as i32),
        genre: text("genre"),
        duration_ms: num("duration").map(|d| d * 1000),
        codec: if original {
            suffix.as_deref().map(codec_name)
        } else {
            Some("MP3".into())
        },
        sample_rate: if original {
            num("samplingRate").map(|n| n as u32)
        } else {
            None
        },
        bits_per_sample: if original {
            num("bitDepth").map(|n| n as u32).filter(|b| *b > 0)
        } else {
            None
        },
        channels: num("channelCount").map(|n| n as u32),
        bitrate_kbps: if original {
            num("bitRate").map(|n| n as u32)
        } else {
            server.quality.parse().ok()
        },
        file_size: if original { num("size") } else { None },
        artwork,
        ..Default::default()
    })
}

fn codec_name(suffix: &str) -> String {
    match suffix.to_ascii_lowercase().as_str() {
        "flac" => "FLAC",
        "m4a" | "alac" | "mp4" => "M4A",
        "mp3" => "MP3",
        "ogg" | "oga" => "Vorbis",
        "opus" => "Opus",
        "wav" => "WAV",
        "aif" | "aiff" | "aifc" => "AIFF",
        "dsf" => "DSF",
        "dff" => "DFF",
        "wv" => "WavPack",
        "ape" => "APE",
        other => return other.to_ascii_uppercase(),
    }
    .to_string()
}

/// The server's lyrics as gkl/1.
#[must_use]
pub fn lyrics_from(r: &Value) -> Option<Lyrics> {
    // OpenSubsonic: structured lyrics, synced when it can.
    if let Some(list) = r["lyricsList"]["structuredLyrics"].as_array() {
        let pick = list
            .iter()
            .find(|l| l["synced"].as_bool() == Some(true))
            .or_else(|| list.first())?;
        let synced = pick["synced"].as_bool().unwrap_or(false);
        let offset = pick["offset"].as_i64().unwrap_or(0);
        let lines: Vec<Line> = pick["line"]
            .as_array()?
            .iter()
            .map(|l| Line {
                start: synced.then(|| (l["start"].as_i64().unwrap_or(0) - offset).max(0) as u64),
                text: l["value"].as_str().unwrap_or("").to_string(),
                ..Default::default()
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        return Some(Lyrics::new(lines).source("Server"));
    }
    let text = r["lyrics"]["value"].as_str()?.trim();
    (!text.is_empty()).then(|| Lyrics::plain(text).source("Server"))
}

// ---------------------------------------------------------------- syncing

struct Scan {
    server: Server,
    artwork_dir: Option<String>,
    ready: VecDeque<Track>,
    /// Next search3 offset.
    offset: usize,
    /// Album walk, for servers whose empty search lists nothing.
    albums: Option<VecDeque<String>>,
    album_offset: usize,
    albums_listed: bool,
    seen: HashSet<String>,
    files: u64,
    errors: u64,
    done: bool,
}

static SCANS: Sessions<Scan> = Sessions::new();

impl Scan {
    fn cover(&mut self, id: Option<&str>) -> Option<String> {
        let (id, dir) = (id?, self.artwork_dir.clone()?);
        let key = format!("navidrome|{}|{id}", self.server.base);
        if let Some(name) = existing_artwork(&dir, &key) {
            return Some(name);
        }
        match self.server.bytes(
            "getCoverArt",
            &[("id", id.to_string()), ("size", "800".into())],
        ) {
            Ok(b) if b.len() > 64 && b[0] != b'{' => save_artwork(&dir, &key, &b),
            _ => None,
        }
    }

    fn take(&mut self, songs: &[Value]) {
        for s in songs {
            let Some(id) = s["id"].as_str() else { continue };
            if !self.seen.insert(id.to_string()) {
                continue;
            }
            self.files += 1;
            let art = self.cover(s["coverArt"].as_str().or(s["albumId"].as_str()));
            match track_from(&self.server, s, art) {
                Some(t) => self.ready.push_back(t),
                None => self.errors += 1,
            }
        }
    }

    /// Fetch more songs. Returns false when everything is listed.
    fn fill(&mut self) -> CallResult<bool> {
        if self.albums.is_none() {
            let page = [
                ("query", String::new()),
                ("songCount", PAGE.to_string()),
                ("songOffset", self.offset.to_string()),
                ("artistCount", "0".into()),
                ("albumCount", "0".into()),
            ];
            let songs = self
                .server
                .get("search3", &page)
                .ok()
                .and_then(|r| r["searchResult3"]["song"].as_array().cloned())
                .unwrap_or_default();
            if !songs.is_empty() {
                self.offset += songs.len();
                self.take(&songs);
                return Ok(songs.len() == PAGE);
            }
            if self.offset > 0 {
                return Ok(false);
            }
            info("server search lists nothing; walking albums");
            self.albums = Some(VecDeque::new());
        }
        if self.albums.as_ref().is_some_and(VecDeque::is_empty) && !self.albums_listed {
            let r = self.server.get(
                "getAlbumList2",
                &[
                    ("type", "alphabeticalByName".into()),
                    ("size", PAGE.to_string()),
                    ("offset", self.album_offset.to_string()),
                ],
            )?;
            let list = r["albumList2"]["album"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            self.album_offset += list.len();
            self.albums_listed = list.len() < PAGE;
            let albums = self.albums.as_mut().unwrap();
            albums.extend(
                list.iter()
                    .filter_map(|a| a["id"].as_str().map(str::to_string)),
            );
        }
        let Some(album) = self.albums.as_mut().unwrap().pop_front() else {
            return Ok(!self.albums_listed);
        };
        match self.server.get("getAlbum", &[("id", album)]) {
            Ok(r) => self.take(&r["album"]["song"].as_array().cloned().unwrap_or_default()),
            Err(e) => {
                warn(&format!("album skipped: {e}"));
                self.errors += 1;
            }
        }
        Ok(true)
    }
}

fn track_id(input: &Value) -> CallResult<String> {
    if let Some(id) = opt_str(input, "source_id").or(opt_str(input, "id")) {
        return Ok(id.to_string());
    }
    opt_str(input, "uri")
        .and_then(gko_sdk::stream::id_from_uri)
        .ok_or_else(|| CallError::bad_input("\"id\" is required"))
}

/// Handle one call. Public so tests can drive the package directly.
///
/// # Errors
/// Unknown methods, bad input, and server errors.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "test" => {
            let server = Server::from_settings(input)?;
            let r = server.get("ping", &[])?;
            let kind = r["type"].as_str().unwrap_or("Subsonic");
            let version = r["serverVersion"]
                .as_str()
                .or(r["version"].as_str())
                .unwrap_or("");
            Ok(json!({
                "ok": true,
                "server": format!("{kind} {version}").trim(),
                "openSubsonic": r["openSubsonic"].as_bool().unwrap_or(false),
                "message": format!("Connected to {kind} as {}", server.user),
            }))
        }
        "scan_start" => {
            let server = Server::from_settings(input)?;
            // Fail early, with the reason, rather than empty the library.
            server.get("ping", &[])?;
            let session = SCANS.open(Scan {
                server,
                artwork_dir: opt_str(input, "artwork_dir").map(str::to_string),
                ready: VecDeque::new(),
                offset: 0,
                albums: None,
                album_offset: 0,
                albums_listed: false,
                seen: HashSet::new(),
                files: 0,
                errors: 0,
                done: false,
            });
            info("server sync started");
            Ok(json!({ "session": session }))
        }
        "scan_next" => {
            let (id, mut scan) = SCANS.take(input)?;
            let max = input["max"].as_u64().unwrap_or(250).clamp(1, 2000) as usize;
            while scan.ready.len() < max && !scan.done {
                scan.done = !scan.fill()?;
            }
            let n = scan.ready.len().min(max);
            let batch = Batch {
                tracks: scan.ready.drain(..n).collect(),
                unchanged: Vec::new(),
                done: scan.done && scan.ready.is_empty(),
                files: scan.files,
                errors: scan.errors,
            };
            if batch.done {
                info(&format!("server sync done: {} songs", scan.files));
            } else {
                SCANS.put(id, scan);
            }
            gko_sdk::to_value(batch)
        }
        "scan_cancel" => {
            SCANS.close(input);
            Ok(json!({}))
        }
        "resolve" => {
            let server = Server::from_settings(input)?;
            let id = track_id(input)?;
            server.stream(&id, opt_str(input, "suffix")).into_value()
        }
        "star" => {
            let server = Server::from_settings(input)?;
            let on = input["on"].as_bool().unwrap_or(true);
            server.get(
                if on { "star" } else { "unstar" },
                &[("id", track_id(input)?)],
            )?;
            Ok(json!({ "ok": true }))
        }
        "now_playing" | "scrobble" => {
            if !Settings::of(input).bool("scrobble", true) {
                return Ok(json!({ "ok": false, "skipped": true }));
            }
            // Only our own tracks: the server knows nothing of the others.
            if opt_str(input, "source").is_some_and(|s| s != ID) {
                return Ok(json!({ "ok": false, "skipped": true }));
            }
            let server = Server::from_settings(input)?;
            let mut params = vec![
                ("id", track_id(input)?),
                ("submission", (method == "scrobble").to_string()),
            ];
            if let Some(t) = input["time"].as_u64() {
                params.push(("time", (t * 1000).to_string()));
            }
            server.get("scrobble", &params)?;
            Ok(json!({ "ok": true }))
        }
        "lyrics" => {
            let server = Server::from_settings(input)?;
            if opt_str(input, "source").is_none_or(|s| s == ID) {
                if let Ok(id) = track_id(input) {
                    if let Some(l) = server
                        .get("getLyricsBySongId", &[("id", id)])
                        .ok()
                        .and_then(|r| lyrics_from(&r))
                    {
                        return l.into_value();
                    }
                }
            }
            let (Some(artist), Some(title)) = (opt_str(input, "artist"), opt_str(input, "title"))
            else {
                return Ok(Value::Null);
            };
            let r = server.get(
                "getLyrics",
                &[("artist", artist.to_string()), ("title", title.to_string())],
            )?;
            match lyrics_from(&r) {
                Some(l) => l.into_value(),
                None => Ok(Value::Null),
            }
        }
        _ => Err(CallError::unknown(method)),
    }
}

fn shutdown() {
    SCANS.clear();
}

gko_package!(ID, handle, shutdown);

#[cfg(test)]
mod tests {
    use super::*;
    use gko_sdk::testing::{call, MockServer};

    fn settings(url: &str) -> Value {
        json!({"server": url, "username": "kim", "password": "sesame", "quality": "original"})
    }

    fn ok(body: Value) -> (u16, String) {
        let mut r = json!({"status": "ok", "version": "1.16.1", "type": "navidrome", "serverVersion": "0.53.3", "openSubsonic": true});
        r.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        (200, json!({ "subsonic-response": r }).to_string())
    }

    fn song(i: usize) -> Value {
        json!({"id": format!("s{i}"), "title": format!("Song {i}"), "artist": "Juno Vale", "album": "Night Ferry",
               "albumId": "al1", "coverArt": "al1", "track": i, "duration": 200, "suffix": "flac",
               "samplingRate": 96000, "bitDepth": 24, "bitRate": 2300, "channelCount": 2, "size": 50_000_000})
    }

    /// A fake Navidrome with 3 songs, checking the token on every call.
    fn navidrome() -> MockServer {
        MockServer::start_bytes(|req| {
            let salt = req.param("s").unwrap_or("");
            let want: String = Md5::digest(format!("sesame{salt}").as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if req.param("t") != Some(&want)
                || req.param("u") != Some("kim")
                || req.param("password").is_some()
            {
                return (200, json!({"subsonic-response": {"status": "failed", "error": {"code": 40, "message": "Wrong username or password"}}}).to_string().into_bytes());
            }
            let (s, b) = match req.path.as_str() {
                "/rest/ping.view" => ok(json!({})),
                "/rest/search3.view" => {
                    let off: usize = req.param("songOffset").unwrap_or("0").parse().unwrap();
                    let songs: Vec<Value> = (0..3).skip(off).map(song).collect();
                    ok(json!({"searchResult3": {"song": songs}}))
                }
                "/rest/getCoverArt.view" => return (200, [0xff, 0xd8, 0xff].repeat(40)),
                "/rest/getLyricsBySongId.view" => ok(
                    json!({"lyricsList": {"structuredLyrics": [{"synced": true, "line": [{"start": 1000, "value": "Hello"}]}]}}),
                ),
                "/rest/scrobble.view" | "/rest/star.view" => ok(json!({})),
                _ => (404, String::new()),
            };
            (s, b.into_bytes())
        })
    }

    #[test]
    fn settings_and_token_auth() {
        let s = Server::from_settings(&json!({"settings": {"server": "music.example.com/rest", "username": "kim", "password": "sesame"}})).unwrap();
        assert_eq!(s.base, "https://music.example.com");
        let u = s.url("ping", &[("q", "a b&c".into())]);
        assert!(u.starts_with("https://music.example.com/rest/ping.view?u=kim&t="));
        assert!(u.contains("&v=1.16.1&c=gecko&f=json&q=a%20b%26c"));
        assert!(!u.contains("sesame"), "the password never goes in a URL");
        assert!(
            Server::from_settings(&json!({"settings": {"server": "", "username": "x"}})).is_err()
        );
    }

    #[test]
    fn syncs_a_library() {
        let srv = navidrome();
        let art = std::env::temp_dir().join(format!("nd-art-{}", std::process::id()));
        let t = call(handle, "test", json!({"settings": settings(&srv.url())})).unwrap();
        assert_eq!(t["server"], "navidrome 0.53.3");
        let start = call(
            handle,
            "scan_start",
            json!({"settings": settings(&srv.url()), "artwork_dir": art}),
        )
        .unwrap();
        let b = call(
            handle,
            "scan_next",
            json!({"session": start["session"], "max": 2}),
        )
        .unwrap();
        assert_eq!(b["tracks"].as_array().unwrap().len(), 2);
        assert_eq!(b["done"], false);
        let t0 = &b["tracks"][0];
        assert_eq!(t0["uri"], "gko://app.gecko.navidrome/s0");
        assert_eq!(t0["codec"], "FLAC");
        assert_eq!(t0["bits_per_sample"], 24);
        assert!(t0["artwork"].as_str().unwrap().starts_with("pkg-"));
        let b = call(
            handle,
            "scan_next",
            json!({"session": start["session"], "max": 2}),
        )
        .unwrap();
        assert_eq!(b["tracks"].as_array().unwrap().len(), 1);
        assert_eq!(b["done"], true);
        assert_eq!(b["files"], 3);
        // Covers were fetched once for the album.
        assert_eq!(
            srv.requests()
                .iter()
                .filter(|r| r.path.ends_with("getCoverArt.view"))
                .count(),
            1
        );
        let _ = std::fs::remove_dir_all(art);
    }

    #[test]
    fn resolves_streams_and_lyrics() {
        let srv = navidrome();
        let r = call(handle, "resolve", json!({"settings": settings(&srv.url()), "uri": "gko://app.gecko.navidrome/s1", "id": "s1"})).unwrap();
        assert_eq!(r["kind"], "file");
        let url = r["url"].as_str().unwrap();
        assert!(url.starts_with(&format!("{}/rest/stream.view?", srv.url())));
        assert!(url.contains("id=s1&format=raw"));
        let mut lossy = settings(&srv.url());
        lossy["quality"] = json!("320");
        let r = call(handle, "resolve", json!({"settings": lossy, "id": "s1"})).unwrap();
        assert!(r["url"]
            .as_str()
            .unwrap()
            .contains("maxBitRate=320&format=mp3"));
        let l = call(
            handle,
            "lyrics",
            json!({"settings": settings(&srv.url()), "source_id": "s1"}),
        )
        .unwrap();
        assert_eq!(l["synced"], true);
        assert_eq!(l["lines"][0]["start"], 1000);
        let s = call(
            handle,
            "scrobble",
            json!({"settings": settings(&srv.url()), "source_id": "s1", "time": 1700000000}),
        )
        .unwrap();
        assert_eq!(s["ok"], true);
        let skipped = call(handle, "scrobble", json!({"settings": settings(&srv.url()), "source": "app.gecko.local-library", "source_id": "/x.flac"})).unwrap();
        assert_eq!(skipped["skipped"], true);
    }

    #[test]
    fn wrong_password_asks_to_log_in() {
        let srv = navidrome();
        let mut s = settings(&srv.url());
        s["password"] = json!("nope");
        let e = call(handle, "test", json!({ "settings": s })).unwrap_err();
        assert_eq!(e.code, gko_sdk::gko_abi::status::AUTH_REQUIRED);
        assert_eq!(e.message, "Wrong user name or password");
        assert_eq!(
            call(handle, "nope", json!({})).unwrap_err().code,
            gko_sdk::gko_abi::status::UNKNOWN_METHOD
        );
    }

    #[test]
    fn songs_become_tracks() {
        let s = Server::from_settings(&json!({"server": "h", "username": "u"})).unwrap();
        assert!(track_from(&s, &json!({"id": "d", "isDir": true}), None).is_none());
        let lossy = Server {
            quality: "192".into(),
            ..s
        };
        let t = track_from(&lossy, &song(1), None).unwrap();
        assert_eq!(t.codec.as_deref(), Some("MP3"));
        assert_eq!(t.bitrate_kbps, Some(192));
        assert_eq!(t.sample_rate, None);
    }
}
