# Native package SDK

Native packages are Rust libraries that Gecko loads on the phone. Library
sources, streaming services, lyrics sources and scrobblers are all native
packages. The official Navidrome and Lyrics packages are built this way, and
anything they do, your package can do too.

The SDK is the `gko-sdk` crate (`sdk/rust/gko-sdk`). It gives you:

| Module | What it's for |
|---|---|
| `http` | HTTP and HTTPS requests: JSON, forms, headers, bearer and basic auth, byte downloads |
| `settings` | The settings and logins the person entered, passed in on every call |
| `source` | Library sources: tracks, sync sessions, cover art |
| `stream` | Streaming: hand the player a file, HLS or DASH stream with headers |
| `catalog` | Browse and search pages for services |
| `lyrics` | gkl/1 lyrics, and parsers for LRC, word-timed LRC and TTML |
| `scrobble` | Plays sent to scrobblers |
| `auth` | Browser logins (OAuth 2 with PKCE), SHA-256, random bytes |
| `testing` | Call your package like the host does; a local mock HTTP server |

## Start a package

```sh
gko new source    my-source    com.you.my-source    "My Source"
gko new service   my-service   com.you.my-service   "My Service"
gko new lyrics    my-lyrics    com.you.my-lyrics    "My Lyrics"
gko new scrobbler my-scrobbler com.you.my-scrobbler "My Scrobbler"
```

Each gives you `Cargo.toml`, `src/lib.rs` with working code and a test, and
`package/gko.json`. The same starters live in `sdk/rust/templates/` and are
built and tested with the rest of the repository.

A package is one function and one macro:

```rust
use gko_sdk::{gko_package, json, CallError, CallResult, Value};

pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "test" => Ok(json!({ "ok": true, "message": "Connected" })),
        _ => Err(CallError::unknown(method)),
    }
}

gko_package!("com.you.my-source", handle);
```

Every call is a method name plus JSON in and JSON out. A panic doesn't crash
the app: it comes back as a failed call, and a package that keeps crashing
is turned off.

## Build, sign, install

```sh
cargo test
cargo ndk -t arm64-v8a -P 26 build --release      # target/aarch64-linux-android/release/lib<name>.so
cp target/aarch64-linux-android/release/lib<name>.so package/
gko keygen my.key                                  # once
gko sign package my.key
gko pack package my-source-0.1.0.gko
```

Needs `rustup target add aarch64-linux-android`, `cargo install cargo-ndk`
and the Android NDK (`ANDROID_NDK_HOME`). Official packages are built by
`scripts/build-native.sh` and packed by `scripts/build-packages.sh`.

## gko.json

```json
{
  "gko": 1,
  "id": "com.you.my-source",
  "name": "My Source",
  "version": "0.1.0",
  "api": "gko:host@0.1",
  "description": "Your server's music in Gecko.",
  "capabilities": ["library.source", "stream.resolve", "lyrics.source", "scrobble"],
  "permissions": ["network"],
  "native": { "android-aarch64": "libmy_source.so" },
  "settings": [
    { "id": "server", "type": "url", "label": "Server address", "required": true },
    { "id": "username", "type": "text", "label": "User name", "required": true },
    { "id": "password", "type": "password", "label": "Password", "secret": true, "required": true },
    { "id": "quality", "type": "select", "label": "Streaming quality", "default": "original",
      "options": [{ "value": "original", "label": "Original" }, { "value": "320", "label": "320 kbps" }] },
    { "id": "scrobble", "type": "toggle", "label": "Report plays", "default": true }
  ],
  "login": { "type": "browser" },
  "actions": { "test": "Test connection", "sync": "Sync library" },
  "author": "You"
}
```

- **settings**: the app draws the settings page from this list. Types:
  `text`, `url`, `password`, `number` (`min`, `max`), `toggle`, `select`
  (`options`). Each can have `help`, `placeholder`, `default`, `required`.
- **secret** fields (and every `password`) are encrypted with a key in the
  phone's keystore and never written to a file. They reach your package
  only inside a call's `settings`. Don't log them or save them.
- **login** `browser`: a "Log in" button that runs the browser login below.
- **actions**: buttons on the settings page. Each calls the method with that
  name; answer `{"message": "…"}` to show a line of text. `sync` on a
  `library.source` package runs a library sync instead.
- **permissions**: shown to the person on the settings page. `network` for
  the internet, `storage.audio` for music files.

## Settings and errors

Every call's input has `settings` with the current values, secrets included:

```rust
let s = Settings::of(input);
let server = s.url("server", "server address")?;   // adds https:// if missing
let user = s.require("username", "user name")?;    // "Enter your user name…"
let token = s.secret("token")?;                    // missing → log in
let hq = s.bool("lossless", true);
```

To keep something you got (a refreshed token), answer with
`{"store": {"access_token": "…"}}` from any call. Secret fields, and the keys
`access_token`, `refresh_token`, `token`, `session` and `cookie`, go to the
keystore; the rest is saved with the settings.

Errors the app understands:

| Error | What the app does |
|---|---|
| `CallError::bad_input(msg)` | Shows `msg` (a setting is missing or wrong) |
| `CallError::failed(msg)` | Shows `msg` |
| `CallError::auth_required(msg)` | Asks the person to log in again |
| `CallError::rate_limited(msg)` | Tries again later (scrobbles are kept) |

The HTTP client turns 401 and 403 into `auth_required`, 429 into
`rate_limited`, and pulls the server's own message out of common JSON error
shapes.

## HTTP

```rust
use gko_sdk::http::Client;

let api = Client::new("https://api.example.com/v1").bearer(token);
let me: Value = api.get("me").json()?;
let page: Value = api.get("search").query("q", "harbour lights").query("limit", 50).json()?;
let r = api.post("token").form(&[("grant_type", "refresh_token"), ("refresh_token", rt)]).send()?;
let cover: Vec<u8> = api.get(&cover_url).send()?.body;
let big = api.get(&file_url).reader()?;   // stream large downloads
```

HTTPS uses rustls with the Mozilla root certificates, so it behaves the same
on every phone. Requests time out after 10 s to connect and 30 s of silence.
Bodies over 64 MiB need `reader()`.

## Library sources (`library.source`)

The host syncs a source with:

| Method | Input | Answer |
|---|---|---|
| `test` | `settings` | `{"ok": true, "message": "Connected as kim"}` |
| `scan_start` | `settings`, `artwork_dir`, `known` (`{source_id: [mtime, size]}`), `roots` (folders, for file sources) | `{"session": n}` |
| `scan_next` | `session`, `max` | a `Batch`: `tracks` and `done` (both required), `unchanged`, `files`, `errors` |
| `scan_cancel` | `session` | `{}` |

Tracks land in the library batch by batch, so the screens fill in while a
sync runs. When a sync finishes, tracks it didn't report are removed. If a
`scan_next` fails, the library keeps everything it had. Keep each sync's
state in a `Sessions<T>` static, and save covers with
`source::save_artwork(artwork_dir, key, bytes)`; it returns the name for
`Track::artwork`, and `existing_artwork` lets you skip downloads.

Give tracks the most precise audio facts you have (`codec`, `sample_rate`,
`bits_per_sample`, `dsd_rate`): the player shows them and uses them for
bit-perfect output.

## Streams (`stream.resolve`)

Tracks can point straight at a file or URL, but a track that needs a login or
a short-lived link should use a package URI, `gko://<your id>/<track id>`
(`stream::package_uri`). When it plays, the host calls:

| Method | Input | Answer |
|---|---|---|
| `resolve` | `settings`, `uri`, `id`, `quality` | `Resolved`: `url`, `kind`, `headers`, optional `codec`, `sample_rate`, `bits_per_sample`, `expires_in` |

```rust
Resolved::file(url)                       // one file, ranged HTTP
Resolved::hls(manifest).bearer(token)     // HLS with a header on every request
Resolved::dash(manifest)                  // MPEG-DASH
Resolved::auto(url)                       // let the player work it out
```

What the player plays:

- **Files over HTTP and HTTPS**: FLAC, ALAC, WAV, AIFF, DSF/DFF, MP3, AAC/M4A,
  Ogg Vorbis, Opus, Matroska/WebM audio. Read with range requests, so seeking
  doesn't download the whole file.
- **HLS** (`.m3u8`): master playlists (the best audio is picked: audio-only
  renditions first, then the highest bandwidth), MPEG-TS segments with AAC or
  MP3, fragmented MP4 segments (AAC, FLAC, ALAC), `EXT-X-MAP`, byte ranges,
  AES-128 encryption, and live playlists, which are refreshed as they grow.
- **MPEG-DASH** (`.mpd`): `SegmentTemplate` with `$Number$` or `$Time$` and
  `SegmentTimeline`, `SegmentList`, and single-file representations
  (`SegmentBase`). The highest-bandwidth audio is picked, so lossless wins
  when it's offered.

Seeking in HLS and DASH opens the segment that holds the target and trims to
the exact frame. Headers you return go on the manifest, segment and key
requests.

DRM is not part of Gecko. Streams using Widevine, FairPlay, PlayReady or
HLS `SAMPLE-AES` are refused with a clear message. For protected content,
hand playback to the service's own app or SDK instead of returning a stream.

## Catalog (`catalog`)

For services with more than the person's library:

| Method | Input | Answer |
|---|---|---|
| `home` | `settings` | `Page` of `shelves` |
| `search` | `query`, `kinds`, `offset`, `limit` | `Page` of `items` |
| `browse` | `id`, `offset`, `limit` | `Page`: a `header` item and `items` |
| `item` | `id` | one `Item` |

An `Item` has `id`, `kind` (`track`, `album`, `artist`, `playlist`, `radio`,
`podcast`, `episode`, `folder`), `title`, `subtitle`, `image`, and either a
`uri` (playable) or `browse: true` (opens with `browse`). Set `next` on a
page for more.

## Logins (`auth`)

Logins with fields (user name and password) need nothing beyond `settings`.
For a browser login, declare `"login": {"type": "browser"}` and answer:

| Method | Input | Answer |
|---|---|---|
| `login_start` | `redirect_uri` (`gecko://auth/<your id>`) | `LoginStart`: `url` to open, `state` to get back |
| `login_finish` | `redirect_uri`, `callback_url`, `state` | `LoginDone`: `account` to show, `store` (tokens) |
| `logout` | `settings` | `{}` (the app forgets what it stored) |

`auth::Pkce::new()`, `auth::authorize_url(…)` and `auth::query_param(url,
"code")` cover the usual OAuth 2 code flow with PKCE; the service starter
(`gko new service`) has the whole flow. Use your own client id registered
with the service.

## Lyrics (`lyrics.source`)

`lyrics` gets `settings`, `title`, `artist`, `album`, `duration_ms`, `uri`,
`path` (for local files), `source` and `source_id`, and answers gkl/1 or
`null`. See [lyrics.md](lyrics.md) for the format and the parsers. The app
asks the song's own source first, then the official Lyrics package, then any
other, and stops at the first word-synced answer.

## Scrobblers (`scrobble`)

`now_playing` when a song starts, `scrobble` once it has played half its
length or four minutes (songs under 30 seconds never count). Input:
`settings` plus a `Play` (`title`, `artist`, `album`, `album_artist`,
`duration_ms`, `time` in Unix seconds, `source`, `source_id`, `uri`).
Answer `{"ok": true}`. Plays that fail with a network or rate-limit error
are kept and sent again later, oldest first.

## Testing

```rust
use gko_sdk::testing::{call, MockServer};

let srv = MockServer::start(|req| match req.path.as_str() {
    "/v1/me" if req.header("authorization") == Some("Bearer t") => (200, r#"{"name":"Kim"}"#.into()),
    _ => (404, String::new()),
}).unwrap();
let out = call(handle, "test", &json!({"settings": {"server": srv.url(), "token": "t"}}));
```

`call` sends input and output through JSON text like the host, and turns a
panic into a failed call. `srv.requests()` lists what your package sent.
To call a built package on a computer: `gko call <dir> <public-key> <method>
'<json>'`.

## How it fits together

- The C ABI is in `core/crates/gko-abi`: one exported `gko_entry` function
  that returns a table of `call`, `free_buf` and `shutdown`. `gko_package!`
  writes it for you.
- The app keeps each package's settings and registers them with the core
  (`package_register`); the core passes them in on every call, including
  the player's `resolve`. Plain settings are kept by the core across
  restarts; secrets stay in the Android keystore and are handed over at
  each start (by Kotlin too, so Android Auto can play package tracks before
  the app is opened). An answer the host can't parse fails the call instead
  of being guessed at.
- Signed packages only: the store installs a package only if a trusted key
  signed it, and checks the library's hash before loading it.
