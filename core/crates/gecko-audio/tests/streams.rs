//! HLS, DASH and package-resolved streams, end to end: real ffmpeg-made
//! fixtures served over local HTTP, decoded and sought.
#![cfg(test)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;

use std::sync::Arc;

use gecko_audio::{Decoder, Resolver, Stream, StreamKind};

/// Serves `tests/fixtures/streams` over HTTP. Paths under `/private/`
/// need the header `X-Token: sesame`.
fn serve() -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/streams");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let root = root.clone();
            std::thread::spawn(move || {
                let mut req = Vec::new();
                let mut b = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    let n = stream.read(&mut b).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    req.extend_from_slice(&b[..n]);
                }
                let req = String::from_utf8_lossy(&req).to_string();
                let path = req
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or("/")
                    .split('?')
                    .next()
                    .unwrap()
                    .to_string();
                let (path, private) = match path.strip_prefix("/private") {
                    Some(p) => (p.to_string(), true),
                    None => (path, false),
                };
                let authed = req
                    .lines()
                    .any(|l| l.eq_ignore_ascii_case("x-token: sesame"));
                let file = root.join(path.trim_start_matches('/'));
                let body = match std::fs::read(&file) {
                    Ok(b) if !private || authed => b,
                    Ok(_) => {
                        let _ = write!(stream, "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        return;
                    }
                    Err(_) => {
                        let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        return;
                    }
                };
                let range = req
                    .lines()
                    .find_map(|l| l.strip_prefix("Range: bytes="))
                    .map(|r| {
                        let (a, b) = r.trim().split_once('-').unwrap();
                        let a: usize = a.parse().unwrap();
                        let b: usize = b
                            .parse::<usize>()
                            .unwrap_or(body.len() - 1)
                            .min(body.len() - 1);
                        (a, b)
                    });
                if let Some((a, b)) = range {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {a}-{b}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len(),
                        b + 1 - a
                    );
                    let _ = stream.write_all(&body[a..=b]);
                } else {
                    let _ = write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(&body);
                }
            });
        }
    });
    format!("http://{addr}")
}

/// Decode to the end; returns frames.
fn frames(d: &mut Decoder) -> u64 {
    let ch = u64::from(d.spec().channels.max(1));
    let mut n = 0u64;
    let mut buf = Vec::new();
    while d.next_chunk(&mut buf).unwrap() {
        n += buf.len() as u64 / ch;
        buf.clear();
    }
    n
}

fn secs(f: u64) -> f64 {
    // Test streams are seconds long, far below where u32 frames would wrap.
    f64::from(u32::try_from(f).unwrap()) / 44100.0
}

#[test]
fn hls_ts_aac() {
    let base = serve();
    let mut d = Decoder::open(&format!("{base}/hls_ts/index.m3u8")).unwrap();
    assert_eq!(d.spec().sample_rate, 44100);
    let t = secs(frames(&mut d));
    assert!((3.8..4.4).contains(&t), "decoded {t} s");
}

#[test]
fn hls_fmp4_flac_is_lossless_and_seeks() {
    let base = serve();
    let url = format!("{base}/hls_fmp4/index.m3u8");
    let mut d = Decoder::open(&url).unwrap();
    assert_eq!(
        d.spec().bits_per_sample,
        16,
        "FLAC stays integer, bit-perfect"
    );
    let t = secs(frames(&mut d));
    assert!((3.9..4.1).contains(&t), "decoded {t} s");
    let mut d = Decoder::open(&url).unwrap();
    assert_eq!(d.seek(2500).unwrap(), 2500);
    let left = secs(frames(&mut d));
    assert!(
        (1.4..1.6).contains(&left),
        "{left} s left after seeking to 2.5 s"
    );
}

#[test]
fn hls_aes128() {
    let base = serve();
    let mut d = Decoder::open(&format!("{base}/hls_aes/index.m3u8")).unwrap();
    let t = secs(frames(&mut d));
    assert!((3.8..4.4).contains(&t), "decoded {t} s");
}

#[test]
fn dash_flac_timeline() {
    let base = serve();
    let url = format!("{base}/dash/manifest.mpd");
    let mut d = Decoder::open(&url).unwrap();
    let t = secs(frames(&mut d));
    assert!((3.9..4.1).contains(&t), "decoded {t} s");
    let mut d = Decoder::open(&url).unwrap();
    d.seek(1200).unwrap();
    let left = secs(frames(&mut d));
    assert!(
        (2.7..2.9).contains(&left),
        "{left} s left after seeking to 1.2 s"
    );
}

#[test]
fn package_streams_with_headers() {
    let base = serve();
    let b = base.clone();
    let resolver: Arc<Resolver> = Arc::new(move |uri: &str| {
        let id = uri
            .strip_prefix("gko://com.example.service/")
            .ok_or_else(|| std::io::Error::other("unknown"))?;
        Ok(Stream::new(format!("{b}/private/{id}/index.m3u8"))
            .with_kind(StreamKind::Hls)
            .with_headers(vec![("X-Token".into(), "sesame".into())]))
    });
    let mut d =
        Decoder::open_with("gko://com.example.service/hls_fmp4", Some(resolver.clone())).unwrap();
    assert!(secs(frames(&mut d)) > 3.9);
    // Seeking reopens through the same resolver.
    assert_eq!(d.seek(2500).unwrap(), 2500);
    // A decoder without a resolver can't open package URIs.
    assert!(Decoder::open("gko://com.example.service/hls_fmp4").is_err());
    // Without the header the server refuses.
    assert!(Decoder::open(&format!("{base}/private/hls_fmp4/index.m3u8")).is_err());
    assert!(Decoder::open_with("gko://com.other/x", Some(resolver)).is_err());
}
