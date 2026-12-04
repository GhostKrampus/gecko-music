//! Byte sources for the decoder: local files, ranged HTTP/HTTPS, HLS and
//! MPEG-DASH, and package-resolved streams.
//!
//! * HTTP streams are read in chunks with `Range` requests, so seeking a
//!   long stream fetches only what is needed instead of downloading it.
//! * HLS (`.m3u8`) and DASH (`.mpd`) are played as a sequence of segments
//!   (the `hls`, `dash` and `segments` modules). Seeking
//!   reopens at the segment holding the target.
//! * Any other scheme (`gko://package/id`) goes to the resolver the
//!   host installs on the engine (`AudioEngine::set_resolver`): it asks the package that owns the track for the real
//!   stream, with any headers it needs.

pub(crate) mod dash;
pub(crate) mod hls;
pub(crate) mod segments;
mod ts;

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use symphonia::core::io::MediaSource;

/// Bytes fetched per HTTP request.
const CHUNK: u64 = 256 * 1024;

/// How a stream is delivered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StreamKind {
    /// Work it out from the address and the server's answer.
    #[default]
    Auto,
    /// One file (progressive download, seekable with ranges).
    File,
    /// HTTP Live Streaming playlist.
    Hls,
    /// MPEG-DASH manifest.
    Dash,
}

impl StreamKind {
    #[must_use]
    pub fn parse(s: &str) -> StreamKind {
        match s.to_ascii_lowercase().as_str() {
            "file" | "progressive" | "http" => StreamKind::File,
            "hls" | "m3u8" => StreamKind::Hls,
            "dash" | "mpd" => StreamKind::Dash,
            _ => StreamKind::Auto,
        }
    }
}

/// A playable stream: where it is, how it's delivered and the request
/// headers it needs (a package's `resolve` answer).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Stream {
    pub url: String,
    pub kind: StreamKind,
    pub headers: Vec<(String, String)>,
}

impl Stream {
    /// A stream at `url`, of a kind told by its extension or content.
    pub fn new(url: impl Into<String>) -> Stream {
        Stream {
            url: url.into(),
            ..Default::default()
        }
    }

    #[must_use]
    pub fn with_kind(mut self, kind: StreamKind) -> Stream {
        self.kind = kind;
        self
    }

    /// Request headers every fetch of it sends (a package's auth, say).
    #[must_use]
    pub fn with_headers(mut self, headers: Vec<(String, String)>) -> Stream {
        self.headers = headers;
        self
    }
}

/// Turns a URI the engine can't open itself (`gko://…`) into a stream.
/// Each [`crate::AudioEngine`] has its own (see
/// [`crate::AudioEngine::set_resolver`]).
pub type Resolver = dyn Fn(&str) -> io::Result<Stream> + Send + Sync;

/// An opened source.
pub(crate) struct Opened {
    pub source: Box<dyn MediaSource>,
    /// File-extension hint for the format probe.
    pub hint: Option<String>,
    /// Segmented (HLS/DASH): seek by reopening with [`open_at`].
    pub segmented: bool,
    /// Where the source actually starts, in ms (a segment boundary at or
    /// before the asked position; 0 for files).
    pub start_ms: u64,
}

/// Open `uri` for decoding: `http://`, `https://`, `file://`, plain paths
/// and package (`gko://`) URIs, which go through `resolver`. Segmented
/// streams start at the segment holding `start_ms`.
///
/// # Errors
/// If the file or URL can't be opened, or a `gko://` URI can't be resolved.
pub(crate) fn open_at(uri: &str, start_ms: u64, resolver: Option<&Resolver>) -> io::Result<Opened> {
    if is_http(uri) {
        return open_stream(&Stream::new(uri), start_ms);
    }
    if let Some(path) = local_path(uri) {
        return Ok(Opened {
            source: Box::new(File::open(path)?),
            hint: extension(uri),
            segmented: false,
            start_ms: 0,
        });
    }
    let resolver = resolver.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            format!("no package can open {uri}"),
        )
    })?;
    let stream = resolver(uri)?;
    if !is_http(&stream.url) {
        if let Some(path) = local_path(&stream.url) {
            return Ok(Opened {
                source: Box::new(File::open(path)?),
                hint: extension(&stream.url),
                segmented: false,
                start_ms: 0,
            });
        }
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("cannot play {}", stream.url),
        ));
    }
    open_stream(&stream, start_ms)
}

fn is_http(uri: &str) -> bool {
    uri.starts_with("http://") || uri.starts_with("https://")
}

/// A local file path, or None for a URI with another scheme.
fn local_path(uri: &str) -> Option<&str> {
    if let Some(p) = uri.strip_prefix("file://") {
        return Some(p);
    }
    match uri.find("://") {
        Some(_) => None,
        None => Some(uri),
    }
}

/// Open an HTTP(S) stream of any kind.
///
/// # Errors
/// If the stream or its playlist can't be fetched or parsed.
pub(crate) fn open_stream(stream: &Stream, start_ms: u64) -> io::Result<Opened> {
    let kind = match stream.kind {
        StreamKind::Auto => match extension(&stream.url).as_deref() {
            Some("m3u8" | "m3u") => StreamKind::Hls,
            Some("mpd") => StreamKind::Dash,
            _ => StreamKind::Auto,
        },
        k => k,
    };
    let segmented = |plan: segments::Plan| -> io::Result<Opened> {
        let (source, start) =
            segments::SegmentSource::start(plan, stream.headers.clone(), start_ms)?;
        Ok(Opened {
            source: Box::new(source),
            hint: None,
            segmented: true,
            start_ms: start,
        })
    };
    match kind {
        StreamKind::Hls => segmented(hls::plan(&stream.url, &stream.headers)?),
        StreamKind::Dash => match dash::plan(&stream.url, &stream.headers)? {
            dash::Plan::Segments(p) => segmented(p),
            dash::Plan::Single(url) => open_stream(
                &Stream {
                    url,
                    kind: StreamKind::File,
                    headers: stream.headers.clone(),
                },
                0,
            ),
        },
        StreamKind::File | StreamKind::Auto => {
            let src = HttpSource::open_with(&stream.url, stream.headers.clone())?;
            if kind == StreamKind::Auto {
                // Playlists served without a telling extension.
                let ct = src
                    .content_type
                    .clone()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                let head = &src.buf[..src.buf.len().min(1024)];
                let text = String::from_utf8_lossy(head);
                if ct.contains("mpegurl") || text.trim_start().starts_with("#EXTM3U") {
                    return open_stream(
                        &Stream {
                            kind: StreamKind::Hls,
                            ..stream.clone()
                        },
                        start_ms,
                    );
                }
                if ct.contains("dash+xml") || text.contains("<MPD") {
                    return open_stream(
                        &Stream {
                            kind: StreamKind::Dash,
                            ..stream.clone()
                        },
                        start_ms,
                    );
                }
            }
            let hint = extension(&stream.url)
                .or_else(|| src.content_type.as_deref().and_then(mime_extension));
            Ok(Opened {
                source: Box::new(src),
                hint,
                segmented: false,
                start_ms: 0,
            })
        }
    }
}

fn mime_extension(ct: &str) -> Option<String> {
    let ct = ct.split(';').next()?.trim().to_ascii_lowercase();
    Some(
        match ct.as_str() {
            "audio/flac" | "audio/x-flac" => "flac",
            "audio/mpeg" | "audio/mp3" => "mp3",
            "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
            "audio/aac" | "audio/aacp" => "aac",
            "audio/ogg" | "application/ogg" => "ogg",
            "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
            "audio/webm" => "webm",
            _ => return None,
        }
        .to_string(),
    )
}

pub(crate) fn extension(uri: &str) -> Option<String> {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    let name = path.rsplit('/').next()?;
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5).then(|| ext.to_ascii_lowercase())
}

/// The HTTP agent every stream request uses.
pub(crate) fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .user_agent(concat!("gecko/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Send a GET for `url` (a byte range of it, inclusive, if given) with
/// `headers`.
fn request(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    range: Option<(u64, u64)>,
) -> io::Result<ureq::Response> {
    let mut req = agent.get(url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    if let Some((a, b)) = range {
        req = req.set("Range", &format!("bytes={a}-{b}"));
    }
    req.call()
        .map_err(|e| io::Error::other(format!("{}: {e}", redact(url))))
}

/// GET `url` (a byte range of it, inclusive, if given) with `headers`.
pub(crate) fn fetch(
    agent: &ureq::Agent,
    url: &str,
    headers: &[(String, String)],
    range: Option<(u64, u64)>,
) -> io::Result<Vec<u8>> {
    let resp = request(agent, url, headers, range)?;
    let mut body = Vec::new();
    let limit = range.map_or(512 << 20, |(a, b)| b - a + 1);
    resp.into_reader().take(limit).read_to_end(&mut body)?;
    Ok(body)
}

/// A URL without its query (which may hold tokens), for errors and logs.
pub(crate) fn redact(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

/// Resolve `href` against `base` (absolute, root-relative or relative).
pub(crate) fn join_url(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.contains("://") {
        return href.to_string();
    }
    let base_no_query = base.split(['?', '#']).next().unwrap_or(base);
    let origin_end = base_no_query.find("://").map_or(0, |i| {
        base_no_query[i + 3..]
            .find('/')
            .map_or(base_no_query.len(), |j| i + 3 + j)
    });
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base_no_query.split("://").next().unwrap_or("https");
        return format!("{scheme}://{rest}");
    }
    if href.starts_with('/') {
        return format!("{}{href}", &base_no_query[..origin_end]);
    }
    let dir_end = base_no_query
        .rfind('/')
        .filter(|&i| i >= origin_end)
        .map(|i| i + 1);
    let dir = match dir_end {
        Some(i) => base_no_query[..i].to_string(),
        None => format!("{base_no_query}/"),
    };
    // Fold "../" and "./".
    let mut parts: Vec<&str> = dir[origin_end..].split('/').collect();
    parts.pop();
    for seg in href.split('/') {
        match seg {
            "." => {}
            ".." => {
                if parts.len() > 1 {
                    parts.pop();
                }
            }
            s => parts.push(s),
        }
    }
    format!("{}{}", &dir[..origin_end], parts.join("/"))
}

/// A seekable HTTP resource read with `Range` requests.
pub struct HttpSource {
    agent: ureq::Agent,
    url: String,
    headers: Vec<(String, String)>,
    /// The server's Content-Type, if it sent one.
    pub content_type: Option<String>,
    len: Option<u64>,
    seekable: bool,
    pos: u64,
    /// Bytes starting at `buf_start`.
    buf: Vec<u8>,
    buf_start: u64,
}

impl HttpSource {
    /// Open `url` with no extra headers.
    ///
    /// # Errors
    /// If the request fails or the server answers with an error status.
    pub fn open(url: &str) -> io::Result<Self> {
        Self::open_with(url, Vec::new())
    }

    /// Open with extra request headers (a package's auth, say).
    ///
    /// # Errors
    /// If the request fails or the server answers with an error status.
    pub fn open_with(url: &str, headers: Vec<(String, String)>) -> io::Result<Self> {
        let mut src = HttpSource {
            agent: agent(),
            url: url.to_string(),
            headers,
            content_type: None,
            len: None,
            seekable: false,
            pos: 0,
            buf: Vec::new(),
            buf_start: 0,
        };
        // The first chunk also tells us the length and whether ranges work.
        src.fill(0)?;
        Ok(src)
    }

    fn fill(&mut self, at: u64) -> io::Result<()> {
        let resp = request(
            &self.agent,
            &self.url,
            &self.headers,
            Some((at, at + CHUNK - 1)),
        )?;
        let status = resp.status();
        if self.content_type.is_none() {
            self.content_type = resp.header("Content-Type").map(str::to_string);
        }
        if status == 206 {
            self.seekable = true;
            // Content-Range: bytes 0-262143/12345678
            if let Some(total) = resp
                .header("Content-Range")
                .and_then(|v| v.rsplit('/').next())
                .and_then(|v| v.trim().parse().ok())
            {
                self.len = Some(total);
            }
            let mut body = Vec::with_capacity(crate::convert::usize_from(CHUNK));
            resp.into_reader().take(CHUNK).read_to_end(&mut body)?;
            self.buf = body;
            self.buf_start = at;
        } else if status == 200 {
            // No range support: read the whole body once, sequentially.
            if at != 0 && !self.buf.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "server does not support seeking",
                ));
            }
            let mut body = Vec::new();
            resp.into_reader().read_to_end(&mut body)?;
            self.len = Some(body.len() as u64);
            // Holding the whole body makes every later seek a buffer hit.
            self.seekable = true;
            self.buf = body;
            self.buf_start = 0;
        } else {
            return Err(io::Error::other(format!(
                "{}: HTTP {status}",
                redact(&self.url)
            )));
        }
        Ok(())
    }
}

impl Read for HttpSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.len.is_some_and(|l| self.pos >= l) {
            return Ok(0);
        }
        let buf_end = self.buf_start + self.buf.len() as u64;
        if self.pos < self.buf_start || self.pos >= buf_end {
            self.fill(self.pos)?;
        }
        let offset = crate::convert::usize_from(self.pos - self.buf_start);
        let available = &self.buf[offset.min(self.buf.len())..];
        if available.is_empty() {
            return Ok(0);
        }
        let n = available.len().min(out.len());
        out[..n].copy_from_slice(&available[..n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for HttpSource {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let target = match to {
            SeekFrom::Start(p) => i128::from(p),
            SeekFrom::Current(d) => i128::from(self.pos) + i128::from(d),
            SeekFrom::End(d) => match self.len {
                Some(l) => i128::from(l) + i128::from(d),
                None => return Err(io::Error::new(io::ErrorKind::Unsupported, "length unknown")),
            },
        };
        self.pos = u64::try_from(target)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}

impl MediaSource for HttpSource {
    fn is_seekable(&self) -> bool {
        self.seekable
    }
    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn extensions() {
        assert_eq!(
            extension("https://x/a/song.FLAC?sig=1").as_deref(),
            Some("flac")
        );
        assert_eq!(extension("/sdcard/Music/a.m4a").as_deref(), Some("m4a"));
        assert_eq!(extension("https://x/stream").as_deref(), None);
    }

    /// Tiny HTTP server that honours `Range`, for testing seeks.
    fn serve(body: Vec<u8>, requests: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(requests) {
                let mut stream = stream.unwrap();
                let mut req = [0u8; 2048];
                let n = stream.read(&mut req).unwrap();
                let req = String::from_utf8_lossy(&req[..n]).to_string();
                let range = req
                    .lines()
                    .find_map(|l| l.strip_prefix("Range: bytes="))
                    .map(|r| {
                        let (a, b) = r.trim().split_once('-').unwrap();
                        let a: usize = a.parse().unwrap();
                        let b: usize = b.parse::<usize>().unwrap().min(body.len() - 1);
                        (a, b)
                    })
                    .unwrap();
                let part = &body[range.0..=range.1];
                write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    range.0,
                    range.1,
                    body.len(),
                    part.len()
                )
                .unwrap();
                stream.write_all(part).unwrap();
            }
        });
        format!("http://{addr}/track.bin")
    }

    #[test]
    fn urls_join() {
        let b = "https://cdn.example.com/a/b/master.m3u8?tok=1";
        assert_eq!(
            join_url(b, "v1/index.m3u8"),
            "https://cdn.example.com/a/b/v1/index.m3u8"
        );
        assert_eq!(join_url(b, "../c/x.ts"), "https://cdn.example.com/a/c/x.ts");
        assert_eq!(join_url(b, "/root.ts"), "https://cdn.example.com/root.ts");
        assert_eq!(join_url(b, "//other.net/x.ts"), "https://other.net/x.ts");
        assert_eq!(join_url(b, "http://h/x"), "http://h/x");
        assert_eq!(join_url("https://h", "x.mp4"), "https://h/x.mp4");
        assert_eq!(redact(b), "https://cdn.example.com/a/b/master.m3u8");
        assert_eq!(StreamKind::parse("HLS"), StreamKind::Hls);
    }

    #[test]
    fn package_uris_need_a_resolver() {
        // Without the engine's resolver a package track fails cleanly; the
        // engine tests cover playing one through a resolver.
        assert!(open_at("gko://app.x/1", 0, None).is_err());
        assert!(local_path("gko://app.x/1").is_none());
        assert_eq!(local_path("/sdcard/a.flac"), Some("/sdcard/a.flac"));
        assert_eq!(local_path("file:///sdcard/a.flac"), Some("/sdcard/a.flac"));
    }

    #[test]
    fn http_ranges_and_seeks() {
        let body: Vec<u8> = (0..CHUNK * 3 + 100)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let url = serve(body.clone(), 3);
        let mut src = HttpSource::open(&url).unwrap();
        assert!(src.is_seekable());
        assert_eq!(src.byte_len(), Some(body.len() as u64));
        // Jump near the end: one request, not a full download.
        src.seek(SeekFrom::End(-50)).unwrap();
        let mut tail = Vec::new();
        src.read_to_end(&mut tail).unwrap();
        assert_eq!(tail, body[body.len() - 50..]);
        // Back to the start: the first chunk is fetched again.
        src.seek(SeekFrom::Start(10)).unwrap();
        let mut head = [0u8; 20];
        src.read_exact(&mut head).unwrap();
        assert_eq!(head, body[10..30]);
    }
}
