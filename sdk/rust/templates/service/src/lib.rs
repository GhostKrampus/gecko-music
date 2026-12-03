//! A streaming service: browse and search its catalog, log in with the
//! person's own account in the browser (OAuth with PKCE), and hand the
//! player HLS, DASH or file streams. Full contract: docs/sdk.md.
//!
//! DRM-protected streams (Widevine, `FairPlay`) are not played by Gecko: for
//! those, hand off to the service's own app instead of returning a stream.

use gko_sdk::auth::{authorize_url, query_param, LoginDone, LoginStart, Pkce};
use gko_sdk::catalog::{BrowseInput, Item, ItemKind, Page, SearchInput};
use gko_sdk::http::Client;
use gko_sdk::stream::{package_uri, Resolved};
use gko_sdk::{
    from_input, gko_package, json, opt_str, to_value, CallError, CallResult, Settings, Value,
};

pub const ID: &str = "com.example.service";
const AUTH: &str = "https://accounts.example.com/authorize";
const TOKEN: &str = "https://accounts.example.com/token";
const API: &str = "https://api.example.com/v1";
const CLIENT_ID: &str = "your-client-id";

fn api(input: &Value) -> CallResult<Client> {
    let token = Settings::of(input).secret("access_token")?;
    Ok(Client::new(opt_str(input, "api_base").unwrap_or(API)).bearer(token))
}

fn track(t: &Value) -> Option<Item> {
    let id = t["id"].as_str()?;
    let mut item = Item::track(id, t["name"].as_str().unwrap_or(""), package_uri(ID, id));
    item.artist = opt_str(t, "artist").map(str::to_string);
    item.image = opt_str(t, "image").map(str::to_string);
    item.duration_ms = t["duration_ms"].as_u64();
    Some(item)
}

/// Every call into the package lands here.
///
/// # Errors
/// Unknown methods, bad input and failed requests.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "login_start" => {
            let pkce = Pkce::new();
            let redirect =
                opt_str(input, "redirect_uri").unwrap_or("gecko://auth/com.example.service");
            to_value(LoginStart {
                url: authorize_url(
                    AUTH,
                    CLIENT_ID,
                    redirect,
                    &["streaming", "library-read"],
                    &pkce,
                    "gecko",
                ),
                state: json!({ "verifier": pkce.verifier }),
            })
        }
        "login_finish" => {
            let callback = opt_str(input, "callback_url").unwrap_or("");
            let code = query_param(callback, "code")
                .ok_or_else(|| CallError::failed("The login was cancelled"))?;
            let verifier = input["state"]["verifier"].as_str().unwrap_or("");
            let redirect = opt_str(input, "redirect_uri").unwrap_or("");
            let tok: Value = Client::new("")
                .post(TOKEN)
                .form(&[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("redirect_uri", redirect),
                    ("client_id", CLIENT_ID),
                    ("code_verifier", verifier),
                ])
                .json()?;
            let access = tok["access_token"]
                .as_str()
                .ok_or_else(|| CallError::failed("No token in the answer"))?;
            let me: Value = Client::new(API)
                .bearer(access)
                .get("me")
                .json()
                .unwrap_or(Value::Null);
            let mut done = LoginDone::new(opt_str(&me, "display_name").map(str::to_string))
                .keep("access_token", access);
            if let Some(r) = tok["refresh_token"].as_str() {
                done = done.keep("refresh_token", r);
            }
            to_value(done)
        }
        "search" => {
            let q: SearchInput = from_input(input)?;
            let r: Value = api(input)?
                .get("search")
                .query("q", &q.query)
                .query("limit", q.limit)
                .query("offset", q.offset)
                .json()?;
            let items = r["tracks"]
                .as_array()
                .map(|a| a.iter().filter_map(track).collect())
                .unwrap_or_default();
            to_value(Page {
                items,
                ..Default::default()
            })
        }
        "browse" => {
            let b: BrowseInput = from_input(input)?;
            let r: Value = api(input)?.get(&format!("albums/{}", b.id)).json()?;
            let header = Item::container(
                ItemKind::Album,
                b.id.clone(),
                r["name"].as_str().unwrap_or(""),
            );
            let items = r["tracks"]
                .as_array()
                .map(|a| a.iter().filter_map(track).collect())
                .unwrap_or_default();
            to_value(Page {
                header: Some(header),
                items,
                ..Default::default()
            })
        }
        "resolve" => {
            let id = opt_str(input, "id").ok_or_else(|| CallError::bad_input("no track id"))?;
            let r: Value = api(input)?.get(&format!("tracks/{id}/stream")).json()?;
            if r["drm"].as_bool() == Some(true) {
                return Err(CallError::failed(
                    "This track is protected; play it in the service's own app",
                ));
            }
            let url = r["url"]
                .as_str()
                .ok_or_else(|| CallError::failed("No stream for this track"))?;
            let stream = match r["type"].as_str() {
                Some("hls") => Resolved::hls(url),
                Some("dash") => Resolved::dash(url),
                _ => Resolved::file(url),
            };
            stream.into_value()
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
    fn login_search_and_resolve() {
        let start = call(handle, "login_start", json!({})).unwrap();
        assert!(start["url"]
            .as_str()
            .unwrap()
            .contains("code_challenge_method=S256"));
        let srv = MockServer::start(|req| match req.path.as_str() {
            "/search" => (
                200,
                json!({"tracks": [{"id": "t1", "name": "Song"}]}).to_string(),
            ),
            "/tracks/t1/stream" => (
                200,
                json!({"url": "https://cdn.example.com/t1.m3u8", "type": "hls"}).to_string(),
            ),
            _ => (404, String::new()),
        });
        let settings = json!({"access_token": "tok"});
        let page = call(
            handle,
            "search",
            json!({"settings": settings, "api_base": srv.url(), "query": "song"}),
        )
        .unwrap();
        assert_eq!(page["items"][0]["uri"], "gko://com.example.service/t1");
        let r = call(
            handle,
            "resolve",
            json!({"settings": settings, "api_base": srv.url(), "id": "t1"}),
        )
        .unwrap();
        assert_eq!(r["kind"], "hls");
        let e = call(handle, "search", json!({"settings": {}, "query": "x"})).unwrap_err();
        assert_eq!(e.code, gko_sdk::gko_abi::status::AUTH_REQUIRED);
    }
}
