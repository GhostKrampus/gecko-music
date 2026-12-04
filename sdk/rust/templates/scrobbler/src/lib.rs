//! A scrobbler: the host calls `now_playing` when a song starts and
//! `scrobble` once it has played half its length or four minutes. Fail
//! with a network or rate-limit error and the host retries later.
//! Full contract: docs/sdk.md.

use gko_sdk::http::Client;
use gko_sdk::scrobble::Play;
use gko_sdk::{from_input, gko_package, json, opt_str, CallError, CallResult, Settings, Value};

pub const ID: &str = "com.example.scrobbler";
const API: &str = "https://scrobbles.example.com/1";

/// Every call into the package lands here.
///
/// # Errors
/// Unknown methods, bad input and failed requests.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "now_playing" | "scrobble" => {
            let token = Settings::of(input).secret("token")?;
            let play: Play = from_input(input)?;
            let kind = if method == "scrobble" {
                "single"
            } else {
                "playing_now"
            };
            Client::new(opt_str(input, "api_base").unwrap_or(API))
                .post("submit-listens")
                .header("Authorization", &format!("Token {token}"))
                .json_body(&json!({
                    "listen_type": kind,
                    "payload": [{
                        "listened_at": play.time,
                        "track_metadata": { "track_name": play.title, "artist_name": play.artist, "release_name": play.album }
                    }]
                }))
                .send()?;
            Ok(json!({ "ok": true }))
        }
        "test" => {
            let token = Settings::of(input).secret("token")?;
            Client::new(API)
                .get("validate-token")
                .header("Authorization", &format!("Token {token}"))
                .send()?;
            Ok(json!({ "ok": true, "message": "Token works" }))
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
    fn submits_a_listen() {
        let srv = MockServer::start(|req| match req.path.as_str() {
            "/submit-listens" if req.header("authorization") == Some("Token t") => {
                (200, "{}".into())
            }
            _ => (401, String::new()),
        })
        .unwrap();
        let ok = call(
            handle,
            "scrobble",
            &json!({"settings": {"token": "t"}, "api_base": srv.url(), "title": "Song", "artist": "A", "time": 1}),
        );
        assert_eq!(ok.unwrap()["ok"], true);
        let body = &srv.requests()[0].body;
        assert!(body.contains("\"listen_type\":\"single\""));
    }
}
