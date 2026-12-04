//! Streaming services (`stream.resolve`): turn a track into something the
//! player can open, at the moment it plays.
//!
//! Give tracks a package URI, `gko://<your package id>/<your track id>`
//! (see [`package_uri`]). When one plays, the host calls your `resolve`
//! method with `{settings, uri, id, quality}` and you answer with a
//! [`Resolved`]: a URL, how it's delivered, and any headers it needs. The
//! engine plays:
//!
//! * single files over HTTP or HTTPS (ranged, so seeking is instant): FLAC,
//!   ALAC, WAV, AIFF, MP3, AAC/M4A, Ogg Vorbis, Opus, DSF/DFF;
//! * HLS (`.m3u8`): MPEG-TS or fragmented-MP4 segments, AES-128 encryption,
//!   byte ranges, live playlists;
//! * MPEG-DASH (`.mpd`): segment templates (`$Number$`, `$Time$`),
//!   timelines, segment lists and single-file representations.
//!
//! Headers you return go on every request for that stream (manifest,
//! segments and keys), so signed or token-protected CDNs work.
//!
//! DRM (Widevine, `FairPlay`, `PlayReady`, `SAMPLE-AES`) is not part of Gecko:
//! for protected content, hand playback to the service's official app or
//! SDK instead of returning a stream.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{url_encode, CallResult};

/// How a stream is delivered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// The engine works it out (extension, Content-Type, first bytes).
    #[default]
    Auto,
    File,
    Hls,
    Dash,
}

/// A `resolve` answer.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct Resolved {
    pub url: String,
    #[serde(default)]
    pub kind: Kind,
    /// Request headers for every request of this stream.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub headers: Vec<(String, String)>,
    /// What the person gets, for the "now playing" quality line: codec,
    /// sample rate, bit depth. Optional; the engine reports what it decodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<u32>,
    /// Seconds the URL stays valid (the host resolves again after).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in: Option<u64>,
}

impl Resolved {
    pub fn file(url: impl Into<String>) -> Resolved {
        Resolved {
            url: url.into(),
            kind: Kind::File,
            ..Default::default()
        }
    }
    pub fn hls(url: impl Into<String>) -> Resolved {
        Resolved {
            url: url.into(),
            kind: Kind::Hls,
            ..Default::default()
        }
    }
    pub fn dash(url: impl Into<String>) -> Resolved {
        Resolved {
            url: url.into(),
            kind: Kind::Dash,
            ..Default::default()
        }
    }
    pub fn auto(url: impl Into<String>) -> Resolved {
        Resolved {
            url: url.into(),
            ..Default::default()
        }
    }
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Resolved {
        self.headers.push((name.into(), value.into()));
        self
    }
    #[must_use]
    pub fn bearer(self, token: &str) -> Resolved {
        self.header("Authorization", &format!("Bearer {token}"))
    }
    #[must_use]
    pub fn quality(mut self, codec: &str, sample_rate: u32, bits: u32) -> Resolved {
        self.codec = Some(codec.into());
        self.sample_rate = (sample_rate > 0).then_some(sample_rate);
        self.bits_per_sample = (bits > 0).then_some(bits);
        self
    }
    /// The JSON a `resolve` call returns.
    ///
    /// # Errors
    /// If the answer can't be serialized.
    pub fn into_value(self) -> CallResult {
        crate::to_value(self)
    }
}

/// `gko://<package>/<id>`; the id is URL-encoded.
#[must_use]
pub fn package_uri(package: &str, id: &str) -> String {
    format!("gko://{package}/{}", url_encode(id))
}

/// The id from a package URI (decoded), as `resolve` receives it in `uri`.
/// The host also passes it decoded as `id`.
#[must_use]
pub fn id_from_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("gko://")?;
    let (_, id) = rest.split_once('/')?;
    Some(url_decode(id))
}

#[must_use]
pub fn url_decode(s: &str) -> String {
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if let (Some(hi), Some(lo)) = (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) {
                out.push(hi << 4 | lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// What `resolve` gets.
#[derive(Debug, Clone, Default, Deserialize)]
#[non_exhaustive]
pub struct ResolveInput {
    #[serde(default)]
    pub settings: Value,
    pub uri: String,
    #[serde(default)]
    pub id: String,
    /// The quality the person picked for this kind of network
    /// ("lossless", "high", "data-saver"), if the package declares one.
    #[serde(default)]
    pub quality: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn url_decode_handles_edges() {
        assert_eq!(url_decode("%41%42"), "AB");
        assert_eq!(url_decode("a%2"), "a%2");
        assert_eq!(url_decode("%zz"), "%zz");
        // A `%` before a multi-byte character must not split it.
        assert_eq!(url_decode("%é1"), "%é1");
        assert_eq!(url_decode("caf%C3%A9"), "café");
    }

    #[test]
    fn uris_round_trip() {
        let u = package_uri("com.example.music", "track/42 b");
        assert_eq!(u, "gko://com.example.music/track%2F42%20b");
        assert_eq!(id_from_uri(&u).unwrap(), "track/42 b");
        assert!(id_from_uri("https://x").is_none());
    }

    #[test]
    fn resolved_json() {
        let r = Resolved::hls("https://cdn/x.m3u8")
            .bearer("t")
            .quality("FLAC", 96000, 24);
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["kind"], "hls");
        assert_eq!(v["headers"], json!([["Authorization", "Bearer t"]]));
        assert_eq!(v["sample_rate"], 96000);
        let back: Resolved = serde_json::from_value(json!({"url": "https://a/b.flac"})).unwrap();
        assert_eq!(back.kind, Kind::Auto);
    }
}
