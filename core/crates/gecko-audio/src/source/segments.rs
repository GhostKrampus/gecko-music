//! Segmented streams (HLS and DASH) as one byte stream for the decoder.
//!
//! A [`Plan`] lists the segments (and an init segment, for fragmented MP4).
//! A background thread fetches them in order, a few ahead, decrypting
//! AES-128 segments and pulling the audio out of MPEG-TS, and the decoder
//! reads the joined bytes. Live playlists are refreshed as they grow.
//!
//! The joined stream is not seekable; the decoder seeks by opening the plan
//! again at the segment that holds the target time.

use crossbeam_channel::{bounded, Receiver};
use std::collections::HashMap;
use std::io::{self, Read};
use std::time::{Duration, Instant};

use symphonia::core::io::MediaSource;

use super::ts::TsDemux;
use super::{agent, fetch, redact};

/// AES-128 (CBC, PKCS#7) as HLS uses it. Keys are fetched from `uri`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Key {
    pub uri: String,
    /// Explicit IV; otherwise the segment's sequence number.
    pub iv: Option<[u8; 16]>,
}

/// One piece of the stream.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Part {
    pub url: String,
    /// Inclusive byte range of `url`, if only part of it.
    pub range: Option<(u64, u64)>,
    pub duration_ms: u64,
    /// Media sequence number (HLS), used for the default IV and to spot new
    /// live segments.
    pub seq: u64,
    pub key: Option<Key>,
    /// Init segment this part needs (fragmented MP4). Sent once, again
    /// only when it changes.
    pub init: Option<Box<Part>>,
}

impl Part {
    pub fn new(url: impl Into<String>, duration_ms: u64, seq: u64) -> Part {
        Part {
            url: url.into(),
            range: None,
            duration_ms,
            seq,
            key: None,
            init: None,
        }
    }
}

/// Fetches newer segments of a live stream.
pub type Refresh = Box<dyn FnMut() -> io::Result<Vec<Part>> + Send>;

/// What to play.
pub(crate) struct Plan {
    pub parts: Vec<Part>,
    /// Live: called every `refresh_every` for the playlist's newer parts.
    pub refresh: Option<Refresh>,
    pub refresh_every: Duration,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("parts", &self.parts)
            .field("live", &self.refresh.is_some())
            .field("refresh_every", &self.refresh_every)
            .finish()
    }
}

impl Plan {
    /// The length of every part together (tests check plans with it).
    #[cfg(test)]
    pub(crate) fn total_ms(&self) -> u64 {
        self.parts.iter().map(|p| p.duration_ms).sum()
    }

    /// The part holding `ms` and where it starts.
    #[must_use]
    pub fn find(&self, ms: u64) -> (usize, u64) {
        let mut at = 0;
        for (i, p) in self.parts.iter().enumerate() {
            if ms < at + p.duration_ms || i + 1 == self.parts.len() {
                return (i, at);
            }
            at += p.duration_ms;
        }
        (0, 0)
    }
}

/// Segments ready ahead of the decoder.
const AHEAD: usize = 3;

/// The joined stream.
pub struct SegmentSource {
    rx: Receiver<io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
}

impl SegmentSource {
    /// Start fetching `plan` from the part holding `start_ms`. Returns the
    /// source and the start of that part, in ms. A live stream starts near
    /// its live edge instead.
    ///
    /// # Errors
    /// If the first segment can't be fetched.
    pub fn start(
        plan: Plan,
        headers: Vec<(String, String)>,
        start_ms: u64,
    ) -> io::Result<(SegmentSource, u64)> {
        if plan.parts.is_empty() && plan.refresh.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the stream lists no segments",
            ));
        }
        let (first, at) = if plan.refresh.is_some() {
            (plan.parts.len().saturating_sub(3), 0)
        } else {
            plan.find(start_ms)
        };
        let (tx, rx) = bounded(AHEAD);
        std::thread::Builder::new()
            .name("gecko-segments".into())
            .spawn(move || {
                let mut w = Worker {
                    agent: agent(),
                    headers,
                    keys: HashMap::new(),
                    last_init: None,
                    ts: None,
                };
                let mut plan = plan;
                let mut i = first;
                let mut last_seq = None::<u64>;
                let mut quiet_since = Instant::now();
                loop {
                    if i < plan.parts.len() {
                        let part = plan.parts[i].clone();
                        i += 1;
                        last_seq = Some(part.seq);
                        let bytes = w.part(&part);
                        let failed = bytes.is_err();
                        if tx.send(bytes).is_err() || failed {
                            return;
                        }
                        quiet_since = Instant::now();
                        continue;
                    }
                    let Some(refresh) = plan.refresh.as_mut() else {
                        return;
                    };
                    std::thread::sleep(plan.refresh_every);
                    match refresh() {
                        Ok(newer) => {
                            let fresh: Vec<Part> = newer
                                .into_iter()
                                .filter(|p| last_seq.is_none_or(|s| p.seq > s))
                                .collect();
                            if fresh.is_empty() {
                                // A live stream that stopped growing has ended.
                                if quiet_since.elapsed() > Duration::from_mins(1) {
                                    return;
                                }
                            } else {
                                plan.parts.extend(fresh);
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(Err(e));
                            return;
                        }
                    }
                }
            })?;
        Ok((
            SegmentSource {
                rx,
                buf: Vec::new(),
                pos: 0,
                done: false,
            },
            at,
        ))
    }
}

struct Worker {
    agent: ureq::Agent,
    headers: Vec<(String, String)>,
    keys: HashMap<String, [u8; 16]>,
    last_init: Option<Part>,
    ts: Option<TsDemux>,
}

impl Worker {
    fn get(&self, p: &Part) -> io::Result<Vec<u8>> {
        let mut tries = 0;
        loop {
            match fetch(&self.agent, &p.url, &self.headers, p.range) {
                Ok(b) => return Ok(b),
                Err(e) if tries < 2 => {
                    log::warn!("segment {} failed, retrying: {e}", redact(&p.url));
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(400 * tries));
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn decrypt(&mut self, p: &Part, data: Vec<u8>) -> io::Result<Vec<u8>> {
        let Some(key) = &p.key else { return Ok(data) };
        let k = if let Some(k) = self.keys.get(&key.uri) {
            *k
        } else {
            let raw = fetch(&self.agent, &key.uri, &self.headers, None)?;
            let k: [u8; 16] = raw
                .get(..16)
                .and_then(|s| s.try_into().ok())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad AES-128 key"))?;
            self.keys.insert(key.uri.clone(), k);
            k
        };
        let iv = key.iv.unwrap_or_else(|| u128::from(p.seq).to_be_bytes());
        aes128_cbc_decrypt(&k, &iv, data)
    }

    fn part(&mut self, p: &Part) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        if let Some(init) = p.init.as_deref() {
            if self.last_init.as_ref() != Some(init) {
                let data = self.get(init)?;
                out.extend(self.decrypt(init, data)?);
                self.last_init = Some(init.clone());
            }
        }
        let data = self.get(p)?;
        let data = self.decrypt(p, data)?;
        if self.ts.is_some() || TsDemux::looks_like_ts(&data) {
            let ts = self.ts.get_or_insert_with(TsDemux::new);
            out.extend(ts.push(&data)?);
        } else {
            // Packed audio (.aac, .mp3) starts each segment with an ID3 tag.
            out.extend_from_slice(strip_id3(&data));
        }
        Ok(out)
    }
}

pub(crate) fn aes128_cbc_decrypt(
    key: &[u8; 16],
    iv: &[u8; 16],
    mut data: Vec<u8>,
) -> io::Result<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    let dec = cbc::Decryptor::<aes::Aes128>::new(key.into(), iv.into());
    let n = dec
        .decrypt_padded_mut::<Pkcs7>(&mut data)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "segment did not decrypt"))?
        .len();
    data.truncate(n);
    Ok(data)
}

/// Skip a leading `ID3v2` tag.
pub(crate) fn strip_id3(data: &[u8]) -> &[u8] {
    let mut d = data;
    while d.len() >= 10 && &d[..3] == b"ID3" {
        let size = d[6..10]
            .iter()
            .fold(0usize, |a, &b| (a << 7) | (b & 0x7f) as usize);
        let footer = if d[5] & 0x10 != 0 { 10 } else { 0 };
        let end = (10 + size + footer).min(d.len());
        d = &d[end..];
    }
    d
}

impl Read for SegmentSource {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.pos >= self.buf.len() {
            if self.done {
                return Ok(0);
            }
            match self.rx.recv() {
                Ok(Ok(b)) => {
                    self.buf = b;
                    self.pos = 0;
                }
                Ok(Err(e)) => {
                    self.done = true;
                    return Err(e);
                }
                Err(_) => {
                    self.done = true;
                    return Ok(0);
                }
            }
        }
        let n = (self.buf.len() - self.pos).min(out.len());
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

impl io::Seek for SegmentSource {
    fn seek(&mut self, _: io::SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "segmented stream",
        ))
    }
}

impl MediaSource for SegmentSource {
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_parts() {
        let plan = Plan {
            parts: (0..4)
                .map(|i| Part::new(format!("s{i}"), 6000, i))
                .collect(),
            refresh: None,
            refresh_every: Duration::from_secs(1),
        };
        assert_eq!(plan.total_ms(), 24000);
        assert_eq!(plan.find(0), (0, 0));
        assert_eq!(plan.find(6000), (1, 6000));
        assert_eq!(plan.find(13000), (2, 12000));
        assert_eq!(plan.find(99000), (3, 18000));
    }

    #[test]
    fn id3_is_skipped() {
        let mut d = b"ID3\x04\x00\x00\x00\x00\x00\x02ab".to_vec();
        d.extend_from_slice(&[0xff, 0xf1]);
        assert_eq!(strip_id3(&d), &[0xff, 0xf1]);
        assert_eq!(strip_id3(&[1, 2]), &[1, 2]);
    }

    #[test]
    fn aes_round_trip() {
        use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
        let key = [7u8; 16];
        let iv = 5u128.to_be_bytes();
        let plain = b"segment bytes that are not a multiple of sixteen".to_vec();
        let enc = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &iv.into())
            .encrypt_padded_vec_mut::<Pkcs7>(&plain);
        assert_eq!(aes128_cbc_decrypt(&key, &iv, enc).unwrap(), plain);
    }
}
