//! Byte sources for the decoder: local files and ranged HTTP.
//!
//! HTTP streams are read in chunks with `Range` requests, so seeking a long
//! stream fetches only what is needed instead of downloading from the start.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use symphonia::core::io::MediaSource;

/// Bytes fetched per HTTP request.
const CHUNK: u64 = 256 * 1024;

/// Open `uri` for decoding. Accepts `http://`, `https://`, `file://` and
/// plain paths. Returns the source and a file-extension hint, if any.
pub fn open(uri: &str) -> io::Result<(Box<dyn MediaSource>, Option<String>)> {
    let hint = extension(uri);
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return Ok((Box::new(HttpSource::open(uri)?), hint));
    }
    let path = uri.strip_prefix("file://").unwrap_or(uri);
    Ok((Box::new(File::open(path)?), hint))
}

fn extension(uri: &str) -> Option<String> {
    let path = uri.split(['?', '#']).next().unwrap_or(uri);
    let name = path.rsplit('/').next()?;
    let (_, ext) = name.rsplit_once('.')?;
    (!ext.is_empty() && ext.len() <= 5).then(|| ext.to_ascii_lowercase())
}

/// A seekable HTTP resource read with `Range` requests.
pub struct HttpSource {
    agent: ureq::Agent,
    url: String,
    len: Option<u64>,
    seekable: bool,
    pos: u64,
    /// Bytes starting at `buf_start`.
    buf: Vec<u8>,
    buf_start: u64,
}

impl HttpSource {
    pub fn open(url: &str) -> io::Result<Self> {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .user_agent(concat!("gecko/", env!("CARGO_PKG_VERSION")))
            .build();
        let mut src = HttpSource {
            agent,
            url: url.to_string(),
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
        let end = at + CHUNK - 1;
        let resp = self
            .agent
            .get(&self.url)
            .set("Range", &format!("bytes={at}-{end}"))
            .call()
            .map_err(|e| io::Error::other(format!("{}: {e}", self.url)))?;
        let status = resp.status();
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
            let mut body = Vec::with_capacity(CHUNK as usize);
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
            self.len = resp.header("Content-Length").and_then(|v| v.parse().ok());
            let mut body = Vec::new();
            resp.into_reader().read_to_end(&mut body)?;
            self.len = Some(body.len() as u64);
            // Holding the whole body makes every later seek a buffer hit.
            self.seekable = true;
            self.buf = body;
            self.buf_start = 0;
        } else {
            return Err(io::Error::other(format!("{}: HTTP {status}", self.url)));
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
        let offset = (self.pos - self.buf_start) as usize;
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
            SeekFrom::Start(p) => p as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
            SeekFrom::End(d) => match self.len {
                Some(l) => l as i128 + d as i128,
                None => return Err(io::Error::new(io::ErrorKind::Unsupported, "length unknown")),
            },
        };
        if target < 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "seek before start",
            ));
        }
        self.pos = target as u64;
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
    fn http_ranges_and_seeks() {
        let body: Vec<u8> = (0..(CHUNK as usize * 3 + 100))
            .map(|i| (i % 251) as u8)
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
