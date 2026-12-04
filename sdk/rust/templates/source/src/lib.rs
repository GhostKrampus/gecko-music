//! A library source: puts a server's (or a folder's, or a cloud drive's)
//! music into the Gecko library. Rename things, then fill in `fetch_page`.
//!
//! The host calls `test` from the settings page, then `scan_start` and
//! `scan_next` until done. Tracks get `gko://` URIs, so `resolve` hands the
//! player a fresh stream each time one plays. Full contract: docs/sdk.md.

use gko_sdk::http::Client;
use gko_sdk::source::{Batch, Sessions, Track};
use gko_sdk::stream::{id_from_uri, package_uri, Resolved};
use gko_sdk::{gko_package, json, opt_str, CallError, CallResult, Settings, Value};

pub const ID: &str = "com.example.source";

/// The service, from the settings the person entered.
fn api(input: &Value) -> CallResult<Client> {
    let s = Settings::of(input);
    let server = s.url("server", "server address")?;
    let token = s.secret("token")?;
    Ok(Client::new(&server).bearer(token))
}

/// One sync in progress.
struct Sync {
    api: Client,
    next_page: Option<u64>,
    seen: u64,
}

static SYNCS: Sessions<Sync> = Sessions::new();

/// One page of songs from the service. Replace with its real API.
fn fetch_page(api: &Client, page: u64) -> CallResult<(Vec<Track>, Option<u64>)> {
    let r: Value = api.get("songs").query("page", page).json()?;
    let tracks = r["songs"]
        .as_array()
        .map(|songs| {
            songs
                .iter()
                .filter_map(|s| {
                    let id = s["id"].as_str()?;
                    let mut t = Track::new(
                        id,
                        package_uri(ID, id),
                        s["title"].as_str().unwrap_or("Untitled"),
                    );
                    t.artist = opt_str(s, "artist").map(str::to_string);
                    t.album = opt_str(s, "album").map(str::to_string);
                    t.duration_ms = s["duration_ms"].as_u64();
                    t.codec = opt_str(s, "codec").map(str::to_string);
                    t.sample_rate = s["sample_rate"]
                        .as_u64()
                        .and_then(|v| u32::try_from(v).ok());
                    t.bits_per_sample = s["bits"].as_u64().and_then(|v| u32::try_from(v).ok());
                    Some(t)
                })
                .collect()
        })
        .unwrap_or_default();
    let next = r["next_page"].as_u64();
    Ok((tracks, next))
}

/// Every call into the package lands here.
///
/// # Errors
/// Unknown methods, bad input and failed requests.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "test" => {
            api(input)?.get("ping").send()?;
            Ok(json!({ "ok": true, "message": "Connected" }))
        }
        "scan_start" => {
            let session = SYNCS.open(Sync {
                api: api(input)?,
                next_page: Some(1),
                seen: 0,
            });
            Ok(json!({ "session": session }))
        }
        "scan_next" => {
            let (id, mut sync) = SYNCS.take(input)?;
            let mut batch = Batch::default();
            if let Some(page) = sync.next_page {
                let (tracks, next) = fetch_page(&sync.api, page)?;
                sync.seen += tracks.len() as u64;
                sync.next_page = next;
                batch.tracks = tracks;
            }
            batch.files = sync.seen;
            batch.done = sync.next_page.is_none();
            if !batch.done {
                SYNCS.put(id, sync);
            }
            gko_sdk::to_value(batch)
        }
        "scan_cancel" => {
            SYNCS.close(input);
            Ok(json!({}))
        }
        "resolve" => {
            let id = opt_str(input, "id")
                .map(str::to_string)
                .or_else(|| opt_str(input, "uri").and_then(id_from_uri));
            let id = id.ok_or_else(|| CallError::bad_input("no track id"))?;
            let s = Settings::of(input);
            let server = s.url("server", "server address")?;
            Resolved::file(format!("{server}/songs/{id}/stream"))
                .bearer(s.secret("token")?)
                .into_value()
        }
        _ => Err(CallError::unknown(method)),
    }
}

gko_package!(ID, handle);

#[cfg(test)]
mod tests {
    use super::*;
    use gko_sdk::testing::{call, MockServer};

    #[test]
    fn syncs_two_pages() {
        let srv = MockServer::start(|req| match (req.path.as_str(), req.param("page")) {
            ("/songs", Some("1")) => (
                200,
                json!({"songs": [{"id": "a", "title": "One"}], "next_page": 2}).to_string(),
            ),
            ("/songs", Some("2")) => (
                200,
                json!({"songs": [{"id": "b", "title": "Two"}]}).to_string(),
            ),
            _ => (404, String::new()),
        })
        .unwrap();
        let settings = json!({"server": srv.url(), "token": "t"});
        let s = call(handle, "scan_start", &json!({ "settings": settings })).unwrap();
        let b1 = call(handle, "scan_next", &json!({"session": s["session"]})).unwrap();
        assert_eq!(b1["tracks"][0]["uri"], "gko://com.example.source/a");
        let b2 = call(handle, "scan_next", &json!({"session": s["session"]})).unwrap();
        assert_eq!(b2["done"], true);
        let r = call(handle, "resolve", &json!({"settings": settings, "id": "a"})).unwrap();
        assert_eq!(r["headers"][0][1], "Bearer t");
    }
}
