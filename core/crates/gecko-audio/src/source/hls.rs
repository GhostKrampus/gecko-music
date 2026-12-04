//! HTTP Live Streaming: master and media playlists into a segment [`Plan`].
//!
//! * Master playlists: the best audio is picked. Audio-only renditions
//!   (`EXT-X-MEDIA TYPE=AUDIO`) win, then the highest-bandwidth variant
//!   without video, then the highest-bandwidth variant.
//! * Media playlists: `EXTINF`, `EXT-X-BYTERANGE`, `EXT-X-MAP` (fMP4 init),
//!   `EXT-X-KEY` with AES-128, `EXT-X-MEDIA-SEQUENCE`, live refresh until
//!   `EXT-X-ENDLIST`.
//! * `SAMPLE-AES` and key systems (`FairPlay` and the like) are DRM: Gecko
//!   doesn't implement them, and says so.

use std::io;
use std::time::Duration;

use super::segments::{Key, Part, Plan};
use super::{agent, fetch, join_url};
use crate::convert::ms_from_secs;

/// `KEY=value,KEY="quoted, value"` attribute lists.
pub(crate) fn attrs(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_ascii_uppercase();
        rest = &rest[eq + 1..];
        let value;
        if let Some(r) = rest.strip_prefix('"') {
            let end = r.find('"').unwrap_or(r.len());
            value = r[..end].to_string();
            rest = r.get(end + 1..).unwrap_or("");
            rest = rest.trim_start_matches(',');
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            value = rest[..end].trim().to_string();
            rest = rest.get(end + 1..).unwrap_or("");
        }
        out.push((key, value));
        rest = rest.trim_start();
    }
    out
}

fn attr<'a>(a: &'a [(String, String)], k: &str) -> Option<&'a str> {
    a.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
}

fn byterange(s: &str, next: u64) -> Option<(u64, u64)> {
    let (len, off) = match s.split_once('@') {
        Some((l, o)) => (l.trim().parse::<u64>().ok()?, o.trim().parse::<u64>().ok()?),
        None => (s.trim().parse::<u64>().ok()?, next),
    };
    (len > 0).then(|| (off, off + len - 1))
}

fn hex_iv(s: &str) -> Option<[u8; 16]> {
    let h = s.trim().trim_start_matches("0x").trim_start_matches("0X");
    let v = u128::from_str_radix(h, 16).ok()?;
    Some(v.to_be_bytes())
}

const VIDEO_CODECS: [&str; 6] = ["avc1", "avc3", "hvc1", "hev1", "vp09", "av01"];

/// The playlist to play from a master playlist, or None if `text` is a
/// media playlist already.
pub(crate) fn pick_variant(text: &str, base: &str) -> Option<String> {
    let mut variants: Vec<(u64, bool, Option<String>, String)> = Vec::new();
    let mut audio: Vec<(String, bool, String)> = Vec::new(); // group, default, uri
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        if let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let a = attrs(a);
            let bw = attr(&a, "AVERAGE-BANDWIDTH")
                .or(attr(&a, "BANDWIDTH"))
                .and_then(|b| b.parse().ok())
                .unwrap_or(0);
            let codecs = attr(&a, "CODECS").unwrap_or("").to_ascii_lowercase();
            let video =
                attr(&a, "RESOLUTION").is_some() || VIDEO_CODECS.iter().any(|c| codecs.contains(c));
            let group = attr(&a, "AUDIO").map(str::to_string);
            while let Some(next) = lines.peek() {
                if next.is_empty() || next.starts_with('#') {
                    lines.next();
                    continue;
                }
                break;
            }
            if let Some(uri) = lines.next() {
                variants.push((bw, video, group, join_url(base, uri)));
            }
        } else if let Some(a) = line.strip_prefix("#EXT-X-MEDIA:") {
            let a = attrs(a);
            if attr(&a, "TYPE") == Some("AUDIO") {
                if let Some(uri) = attr(&a, "URI") {
                    audio.push((
                        attr(&a, "GROUP-ID").unwrap_or("").to_string(),
                        attr(&a, "DEFAULT") == Some("YES"),
                        join_url(base, uri),
                    ));
                }
            }
        }
    }
    if variants.is_empty() {
        return None;
    }
    // Audio-only variants, best first; then any.
    let best_audio_only = variants.iter().filter(|v| !v.1).max_by_key(|v| v.0);
    if let Some(v) = best_audio_only {
        return Some(v.3.clone());
    }
    let best = variants.iter().max_by_key(|v| v.0)?;
    if let Some(group) = &best.2 {
        let in_group: Vec<_> = audio.iter().filter(|a| &a.0 == group).collect();
        if let Some(a) = in_group.iter().find(|a| a.1).or(in_group.first()) {
            return Some(a.2.clone());
        }
    }
    Some(best.3.clone())
}

/// A parsed media playlist.
#[derive(Debug)]
pub(crate) struct Media {
    pub parts: Vec<Part>,
    pub ended: bool,
    pub target_ms: u64,
}

/// Parse a media playlist; segment URLs are resolved against `base`.
///
/// # Errors
/// If the playlist is malformed or uses a refused (DRM) key method.
pub(crate) fn parse_media(text: &str, base: &str) -> io::Result<Media> {
    if !text.trim_start().starts_with("#EXTM3U") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not an HLS playlist",
        ));
    }
    let mut parts = Vec::new();
    let mut seq: u64 = 0;
    let mut duration_ms: Option<u64> = None;
    let mut range: Option<(u64, u64)> = None;
    let mut next_off: u64 = 0;
    let mut last_uri = String::new();
    let mut key: Option<Key> = None;
    let mut init: Option<Box<Part>> = None;
    let mut ended = false;
    let mut target_ms = 6000;
    for line in text.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            target_ms = ms_from_secs(v.trim().parse().unwrap_or(6.0));
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            let d = v.split(',').next().unwrap_or("0").trim();
            duration_ms = Some(ms_from_secs(d.parse().unwrap_or(0.0)));
        } else if let Some(v) = line.strip_prefix("#EXT-X-BYTERANGE:") {
            range = byterange(v, next_off);
        } else if let Some(v) = line.strip_prefix("#EXT-X-KEY:") {
            let a = attrs(v);
            key = match attr(&a, "METHOD").unwrap_or("NONE") {
                "NONE" => None,
                "AES-128" => {
                    let uri = attr(&a, "URI").ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "AES-128 key without a URI")
                    })?;
                    Some(Key {
                        uri: join_url(base, uri),
                        iv: attr(&a, "IV").and_then(hex_iv),
                    })
                }
                other => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!(
                        "this stream is DRM protected ({other}); play it in the service's own app"
                    ),
                    ))
                }
            };
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            let a = attrs(v);
            if let Some(uri) = attr(&a, "URI") {
                let mut p = Part::new(join_url(base, uri), 0, 0);
                p.range = attr(&a, "BYTERANGE").and_then(|r| byterange(r, 0));
                p.key.clone_from(&key);
                init = Some(Box::new(p));
            }
        } else if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if !line.starts_with('#') {
            let url = join_url(base, line);
            if url != last_uri {
                next_off = 0;
            }
            let mut p = Part::new(url.clone(), duration_ms.take().unwrap_or(target_ms), seq);
            if let Some(r) = range.take() {
                next_off = r.1 + 1;
                p.range = Some(r);
            }
            p.key.clone_from(&key);
            p.init.clone_from(&init);
            parts.push(p);
            last_uri = url;
            seq += 1;
        }
    }
    Ok(Media {
        parts,
        ended,
        target_ms,
    })
}

fn get_text(url: &str, headers: &[(String, String)]) -> io::Result<String> {
    let body = fetch(&agent(), url, headers, None)?;
    String::from_utf8(body)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "playlist is not text"))
}

/// Load `url` (master or media playlist) into a plan.
///
/// # Errors
/// If a playlist can't be fetched or parsed.
pub(crate) fn plan(url: &str, headers: &[(String, String)]) -> io::Result<Plan> {
    let mut url = url.to_string();
    let mut text = get_text(&url, headers)?;
    if let Some(v) = pick_variant(&text, &url) {
        url = v;
        text = get_text(&url, headers)?;
    }
    let media = parse_media(&text, &url)?;
    let refresh_every = Duration::from_millis((media.target_ms / 2).clamp(1000, 10_000));
    let refresh: Option<super::segments::Refresh> = if media.ended {
        None
    } else {
        let headers = headers.to_vec();
        let url = url.clone();
        Some(Box::new(move || {
            Ok(parse_media(&get_text(&url, &headers)?, &url)?.parts)
        }))
    };
    Ok(Plan {
        parts: media.parts,
        refresh,
        refresh_every,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_lists() {
        let a = attrs(r#"BANDWIDTH=128000,CODECS="mp4a.40.2,flac",AUDIO="aud""#);
        assert_eq!(attr(&a, "BANDWIDTH"), Some("128000"));
        assert_eq!(attr(&a, "CODECS"), Some("mp4a.40.2,flac"));
        assert_eq!(attr(&a, "AUDIO"), Some("aud"));
    }

    #[test]
    fn picks_audio() {
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900000,CODECS=\"avc1.4d401f,mp4a.40.2\",RESOLUTION=640x360,AUDIO=\"a\"\nvideo.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.5\"\nlow.m3u8\n\
            #EXT-X-STREAM-INF:BANDWIDTH=1400000,CODECS=\"flac\"\nlossless/index.m3u8\n";
        assert_eq!(
            pick_variant(master, "https://h/x/master.m3u8").unwrap(),
            "https://h/x/lossless/index.m3u8"
        );
        let video_only = "#EXTM3U\n\
            #EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"en\",DEFAULT=YES,URI=\"audio/en.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=640x360,AUDIO=\"a\"\nvideo.m3u8\n";
        assert_eq!(
            pick_variant(video_only, "https://h/m.m3u8").unwrap(),
            "https://h/audio/en.m3u8"
        );
        assert!(pick_variant("#EXTM3U\n#EXTINF:6,\na.ts\n", "https://h/").is_none());
    }

    #[test]
    fn media_playlists() {
        let text = "#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:7\n\
            #EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"700@0\"\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\",IV=0x0000000000000000000000000000000A\n\
            #EXTINF:5.5,\n#EXT-X-BYTERANGE:1000@700\nall.mp4\n\
            #EXTINF:6.0,\n#EXT-X-BYTERANGE:500\nall.mp4\n\
            #EXT-X-KEY:METHOD=NONE\n#EXTINF:2,\nlast.mp4\n#EXT-X-ENDLIST\n";
        let m = parse_media(text, "https://h/a/index.m3u8").unwrap();
        assert!(m.ended);
        assert_eq!(m.parts.len(), 3);
        assert_eq!(m.parts[0].seq, 7);
        assert_eq!(m.parts[0].duration_ms, 5500);
        assert_eq!(m.parts[0].range, Some((700, 1699)));
        assert_eq!(m.parts[1].range, Some((1700, 2199)));
        assert_eq!(m.parts[0].key.as_ref().unwrap().iv.unwrap()[15], 10);
        assert_eq!(m.parts[0].init.as_ref().unwrap().range, Some((0, 699)));
        assert!(m.parts[2].key.is_none());
        let drm = "#EXTM3U\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://x\"\n#EXTINF:6,\na.ts\n";
        assert_eq!(
            parse_media(drm, "https://h/").unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
    }
}
