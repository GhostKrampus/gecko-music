//! A lyrics source: answer `lyrics` with gkl/1. Word-synced lyrics fill
//! letter by letter in the lyrics view; line-synced and plain text work
//! too. The SDK parses LRC, enhanced (word) LRC and TTML for you.
//! Full contract: docs/lyrics.md.

use gko_sdk::http::Client;
use gko_sdk::lyrics::parse_any;
use gko_sdk::{gko_package, opt_str, CallError, CallResult, Value};

pub const ID: &str = "com.example.lyrics";
const API: &str = "https://lyrics.example.com/api";

/// Every call into the package lands here.
///
/// # Errors
/// Unknown methods and bad input.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "lyrics" => {
            let (Some(title), Some(artist)) = (opt_str(input, "title"), opt_str(input, "artist"))
            else {
                return Ok(Value::Null);
            };
            let api = Client::new(opt_str(input, "api_base").unwrap_or(API));
            let text = match api
                .get("lyrics")
                .query("title", title)
                .query("artist", artist)
                .text()
            {
                Ok(t) => t,
                Err(e) if e.message.starts_with("HTTP 404") => return Ok(Value::Null),
                Err(e) => return Err(e),
            };
            match parse_any(&text) {
                Some(l) => l.source("Example Lyrics").into_value(),
                None => Ok(Value::Null),
            }
        }
        _ => Err(CallError::unknown(method)),
    }
}

gko_package!(ID, handle);

#[cfg(test)]
mod tests {
    use super::*;
    use gko_sdk::json;
    use gko_sdk::testing::{call, MockServer};

    #[test]
    fn word_synced_lrc_comes_back_as_gkl() {
        let srv = MockServer::start(|req| match req.param("title") {
            Some("Song") => (
                200,
                "[00:01.00]<00:01.00>Hel<00:01.30>lo <00:01.60>world<00:02.20>".into(),
            ),
            _ => (404, String::new()),
        })
        .unwrap();
        let l = call(
            handle,
            "lyrics",
            &json!({"api_base": srv.url(), "title": "Song", "artist": "A"}),
        )
        .unwrap();
        assert_eq!(l["format"], "gkl/1");
        assert_eq!(l["lines"][0]["words"][0]["text"], "Hel");
        let none = call(
            handle,
            "lyrics",
            &json!({"api_base": srv.url(), "title": "Other", "artist": "A"}),
        )
        .unwrap();
        assert!(none.is_null());
    }
}
