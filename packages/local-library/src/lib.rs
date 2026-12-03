//! Official **Local Library** package (native .gko).
//!
//! Scans music folders on the device, reads tags, audio format and cover
//! art, and hands the host batches of tracks to store. The host keeps the
//! library; this package only finds and describes files, so the base app
//! carries no scanner of its own.
//!
//! Methods (JSON in, JSON out):
//!
//! * `scan_start` `{"roots": [path], "artwork_dir": path,
//!   "known": {path: [mtime, size]}}` → `{"session": n}`.
//!   `known` lets unchanged files be skipped (reported, not re-read).
//! * `scan_next` `{"session": n, "max": 200}` →
//!   `{"tracks": [TrackInput], "unchanged": [path], "done": bool,
//!   "files": n, "errors": n}`. Call until `done`.
//! * `scan_cancel` `{"session": n}`.
//! * `formats` → the file extensions it scans.
//!
//! Formats: FLAC, ALAC/AAC (M4A), MP3, Ogg Vorbis, WAV, AIFF, DSF, DFF.
//! Cover art: the embedded front cover, else `cover`/`folder`/`front`
//! `.jpg`/`.png` in the track's folder; stored once per image under
//! `artwork_dir` by content hash.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::UNIX_EPOCH;

use gko_abi::{level, status, GkoBuf, GkoHostTable, GkoPackageTable, GkoStr, GKO_ABI_VERSION};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{MimeType, PictureType};
use lofty::tag::{Accessor, ItemKey};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const ID: &str = "app.gecko.local-library";
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const EXTENSIONS: &[&str] = &[
    "flac", "m4a", "mp4", "aac", "mp3", "ogg", "oga", "wav", "aif", "aiff", "aifc", "dsf", "dff",
];

const COVER_NAMES: &[&str] = &["cover", "folder", "front", "albumart"];

/// One track, in the shape the host's library store takes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub source_id: String,
    pub uri: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_no: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc_no: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sample_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bits_per_sample: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dsd_rate: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    pub file_size: u64,
    pub mtime: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artwork: Option<String>,
}

/// A scan in progress: a depth-first walk that can stop and resume.
pub struct Scan {
    dirs: VecDeque<PathBuf>,
    files: VecDeque<PathBuf>,
    known: HashMap<String, (i64, u64)>,
    artwork_dir: PathBuf,
    /// Folder cover per directory (None = looked, nothing there).
    folder_art: HashMap<PathBuf, Option<String>>,
    pub files_seen: u64,
    pub errors: u64,
}

#[derive(Debug, Default, Serialize)]
pub struct Batch {
    pub tracks: Vec<Track>,
    pub unchanged: Vec<String>,
    pub done: bool,
    pub files: u64,
    pub errors: u64,
}

impl Scan {
    #[must_use]
    pub fn new(
        roots: Vec<PathBuf>,
        artwork_dir: PathBuf,
        known: HashMap<String, (i64, u64)>,
    ) -> Self {
        Scan {
            dirs: roots.into(),
            files: VecDeque::new(),
            known,
            artwork_dir,
            folder_art: HashMap::new(),
            files_seen: 0,
            errors: 0,
        }
    }

    /// Walk until `max` files are handled or the walk ends.
    pub fn next_batch(&mut self, max: usize) -> Batch {
        let mut batch = Batch::default();
        while batch.tracks.len() + batch.unchanged.len() < max {
            let Some(path) = self.next_file() else {
                batch.done = true;
                break;
            };
            self.files_seen += 1;
            let key = path.to_string_lossy().into_owned();
            let meta = if let Ok(m) = fs::metadata(&path) {
                m
            } else {
                self.errors += 1;
                continue;
            };
            let stamp = (mtime(&meta), meta.len());
            if self.known.get(&key) == Some(&stamp) {
                batch.unchanged.push(key);
                continue;
            }
            match self.read_track(&path, stamp) {
                Some(t) => batch.tracks.push(t),
                None => self.errors += 1,
            }
        }
        batch.files = self.files_seen;
        batch.errors = self.errors;
        batch
    }

    fn next_file(&mut self) -> Option<PathBuf> {
        loop {
            if let Some(f) = self.files.pop_front() {
                return Some(f);
            }
            let dir = self.dirs.pop_front()?;
            let Ok(rd) = fs::read_dir(&dir) else { continue };
            let mut subdirs = Vec::new();
            let mut files = Vec::new();
            for entry in rd.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Hidden folders (.thumbnails, .trash) and Android/data.
                if name.starts_with('.') || name == "Android" {
                    continue;
                }
                let Ok(ft) = entry.file_type() else { continue };
                let p = entry.path();
                if ft.is_dir() {
                    subdirs.push(p);
                } else if ft.is_file() && is_audio(&p) {
                    files.push(p);
                }
            }
            if dir.join(".nomedia").exists() {
                files.clear();
            }
            subdirs.sort();
            files.sort();
            // Depth-first: this folder's subfolders come next.
            for d in subdirs.into_iter().rev() {
                self.dirs.push_front(d);
            }
            self.files.extend(files);
        }
    }

    fn read_track(&mut self, path: &Path, (mtime, size): (i64, u64)) -> Option<Track> {
        let key = path.to_string_lossy().into_owned();
        let ext = ext_of(path);
        let mut t = Track {
            source_id: key.clone(),
            uri: key,
            title: String::new(),
            file_size: size,
            mtime,
            ..Default::default()
        };
        let embedded = match ext.as_str() {
            "dsf" | "dff" => read_dsd(path, &mut t)?,
            _ => read_lofty(path, &mut t)?,
        };
        if t.title.trim().is_empty() {
            t.title = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        t.artwork = match embedded {
            Some((data, ext)) => store_art(&self.artwork_dir, &data, ext),
            None => None,
        }
        .or_else(|| self.folder_cover(path.parent()?));
        Some(t)
    }

    fn folder_cover(&mut self, dir: &Path) -> Option<String> {
        if let Some(found) = self.folder_art.get(dir) {
            return found.clone();
        }
        let found = fs::read_dir(dir).ok().and_then(|rd| {
            let mut candidates: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let stem = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    let ext = ext_of(p);
                    COVER_NAMES.contains(&stem.as_str())
                        && matches!(ext.as_str(), "jpg" | "jpeg" | "png")
                })
                .collect();
            candidates.sort();
            let p = candidates.first()?;
            let data = fs::read(p).ok()?;
            let ext = if ext_of(p) == "png" { "png" } else { "jpg" };
            store_art(&self.artwork_dir, &data, ext)
        });
        self.folder_art.insert(dir.to_path_buf(), found.clone());
        found
    }
}

fn is_audio(p: &Path) -> bool {
    EXTENSIONS.contains(&ext_of(p).as_str())
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn mtime(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// Save image bytes once, named by content hash. Returns the file name.
#[must_use]
pub fn store_art(dir: &Path, data: &[u8], ext: &str) -> Option<String> {
    if data.len() < 16 {
        return None;
    }
    let name = format!("{}.{ext}", &blake3::hash(data).to_hex()[..32]);
    let path = dir.join(&name);
    if !path.exists() {
        fs::create_dir_all(dir).ok()?;
        let tmp = dir.join(format!(".{name}.tmp"));
        fs::write(&tmp, data).ok()?;
        fs::rename(&tmp, &path).ok()?;
    }
    Some(name)
}

fn image_ext(mime: Option<&MimeType>, data: &[u8]) -> &'static str {
    match mime {
        Some(MimeType::Png) => "png",
        Some(MimeType::Jpeg) => "jpg",
        _ if data.starts_with(&[0x89, b'P', b'N', b'G']) => "png",
        _ => "jpg",
    }
}

fn clean(s: Option<std::borrow::Cow<'_, str>>) -> Option<String> {
    s.map(|v| v.trim().trim_end_matches('\0').to_string())
        .filter(|v| !v.is_empty())
}

type Art = Option<(Vec<u8>, &'static str)>;

fn read_lofty(path: &Path, t: &mut Track) -> Option<Art> {
    let tagged = lofty::probe::Probe::open(path).ok()?.read().ok()?;
    let props = tagged.properties();
    t.duration_ms = Some(props.duration().as_millis() as u64).filter(|d| *d > 0);
    t.sample_rate = props.sample_rate();
    t.bits_per_sample = props.bit_depth().map(u32::from);
    t.channels = props.channels().map(u32::from);
    t.bitrate_kbps = props.audio_bitrate();
    t.codec = Some(
        match tagged.file_type() {
            FileType::Flac => "FLAC",
            FileType::Mpeg => "MP3",
            FileType::Mp4 if t.bits_per_sample.is_some() => "ALAC",
            FileType::Mp4 | FileType::Aac => "AAC",
            FileType::Vorbis => "Vorbis",
            FileType::Wav => "WAV",
            FileType::Aiff => "AIFF",
            _ => "",
        }
        .to_string(),
    )
    .filter(|c| !c.is_empty());
    // Lossy formats have no meaningful bit depth.
    if matches!(t.codec.as_deref(), Some("MP3" | "AAC" | "Vorbis")) {
        t.bits_per_sample = None;
    }
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return Some(None);
    };
    t.title = clean(tag.title()).unwrap_or_default();
    t.artist = clean(tag.artist());
    t.album = clean(tag.album());
    t.album_artist = tag
        .get_string(&ItemKey::AlbumArtist)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    t.genre = clean(tag.genre());
    t.track_no = tag.track();
    t.disc_no = tag.disk();
    t.year = tag.year().map(|y| y as i32);
    let pics = tag.pictures();
    let pic = pics
        .iter()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pics.first());
    Some(pic.map(|p| (p.data().to_vec(), image_ext(p.mime_type(), p.data()))))
}

/// DSF/DFF: format from the header, tags from the embedded `ID3v2`.
fn read_dsd(path: &Path, t: &mut Track) -> Option<Art> {
    let mut f = fs::File::open(path).ok()?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).ok()?;
    let id3_at = match &magic {
        b"DSD " => {
            let mut h = [0u8; 24];
            f.read_exact(&mut h).ok()?;
            let meta_ptr = u64::from_le_bytes(h[16..24].try_into().ok()?);
            let dsd_size = u64::from_le_bytes(h[0..8].try_into().ok()?);
            f.seek(SeekFrom::Start(dsd_size)).ok()?;
            let mut fmt = [0u8; 52];
            f.read_exact(&mut fmt).ok()?;
            let channels = u32::from_le_bytes(fmt[24..28].try_into().ok()?);
            let rate = u32::from_le_bytes(fmt[28..32].try_into().ok()?);
            let samples = u64::from_le_bytes(fmt[36..44].try_into().ok()?);
            t.codec = Some("DSF".into());
            t.channels = Some(channels);
            t.dsd_rate = Some(rate);
            t.duration_ms = Some(samples * 1000 / u64::from(rate.max(1)));
            (meta_ptr > 0).then_some(meta_ptr)
        }
        b"FRM8" => {
            let mut h = [0u8; 12];
            f.read_exact(&mut h).ok()?;
            let end = 12 + u64::from_be_bytes(h[0..8].try_into().ok()?);
            let mut at = 16u64;
            let (mut rate, mut channels, mut sound, mut id3) = (0u32, 0u32, 0u64, None);
            while at + 12 <= end {
                f.seek(SeekFrom::Start(at)).ok()?;
                let mut ck = [0u8; 12];
                if f.read_exact(&mut ck).is_err() {
                    break;
                }
                let size = u64::from_be_bytes(ck[4..12].try_into().ok()?);
                match &ck[0..4] {
                    b"PROP" => {
                        let mut sub = at + 16;
                        while sub + 12 <= at + 12 + size {
                            f.seek(SeekFrom::Start(sub)).ok()?;
                            let mut sc = [0u8; 12];
                            f.read_exact(&mut sc).ok()?;
                            let ss = u64::from_be_bytes(sc[4..12].try_into().ok()?);
                            let mut v = [0u8; 4];
                            match &sc[0..4] {
                                b"FS  " => {
                                    f.read_exact(&mut v).ok()?;
                                    rate = u32::from_be_bytes(v);
                                }
                                b"CHNL" => {
                                    f.read_exact(&mut v[..2]).ok()?;
                                    channels = u32::from(u16::from_be_bytes([v[0], v[1]]));
                                }
                                _ => {}
                            }
                            sub += 12 + ss + ss % 2;
                        }
                    }
                    b"DSD " => sound = size,
                    b"ID3 " => id3 = Some(at + 12),
                    _ => {}
                }
                at += 12 + size + size % 2;
            }
            t.codec = Some("DFF".into());
            t.channels = Some(channels);
            t.dsd_rate = Some(rate);
            if rate > 0 && channels > 0 {
                t.duration_ms = Some(sound / u64::from(channels) * 8 * 1000 / u64::from(rate));
            }
            id3
        }
        _ => return None,
    };
    let Some(at) = id3_at else { return Some(None) };
    f.seek(SeekFrom::Start(at)).ok()?;
    let Ok(tag) = id3::Tag::read_from2(&mut f) else {
        return Some(None);
    };
    use id3::TagLike;
    t.title = tag.title().unwrap_or_default().trim().to_string();
    t.artist = tag
        .artist()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    t.album = tag
        .album()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    t.album_artist = tag
        .album_artist()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    t.genre = tag.genre_parsed().map(std::borrow::Cow::into_owned);
    t.track_no = tag.track();
    t.disc_no = tag.disc();
    t.year = tag.year();
    let pic = tag
        .pictures()
        .find(|p| p.picture_type == id3::frame::PictureType::CoverFront)
        .or_else(|| tag.pictures().next());
    Some(pic.map(|p| {
        let ext = if p.mime_type.contains("png") {
            "png"
        } else {
            "jpg"
        };
        (p.data.clone(), ext)
    }))
}

// ---- The .gko native entry point -------------------------------------

struct Host(*const GkoHostTable);
unsafe impl Send for Host {}
unsafe impl Sync for Host {}

struct TableBox(GkoPackageTable);
unsafe impl Send for TableBox {}
unsafe impl Sync for TableBox {}

static HOST: OnceLock<Host> = OnceLock::new();
static TABLE: OnceLock<TableBox> = OnceLock::new();

struct Sessions {
    next: u64,
    scans: HashMap<u64, Scan>,
}

fn sessions() -> &'static Mutex<Sessions> {
    static S: OnceLock<Mutex<Sessions>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Sessions {
            next: 1,
            scans: HashMap::new(),
        })
    })
}

fn log(lvl: u32, msg: &str) {
    if let Some(h) = HOST.get() {
        let h = unsafe { &*h.0 };
        (h.log)(h.ctx, lvl, GkoStr::new(msg));
    }
}

/// Handle one call. Public so the host-side tests can drive the package
/// without loading the library.
///
/// # Errors
/// Unknown methods, bad input, or folders that can't be read.
pub fn handle(method: &str, input: &Value) -> Result<Value, (i32, String)> {
    let bad = |m: &str| (status::BAD_INPUT, m.to_string());
    match method {
        "formats" => Ok(json!({ "extensions": EXTENSIONS })),
        "scan_start" => {
            let roots: Vec<PathBuf> = input["roots"]
                .as_array()
                .ok_or_else(|| bad("roots must be a list"))?
                .iter()
                .filter_map(|v| v.as_str().map(PathBuf::from))
                .collect();
            let artwork_dir = PathBuf::from(
                input["artwork_dir"]
                    .as_str()
                    .ok_or_else(|| bad("artwork_dir is required"))?,
            );
            let known: HashMap<String, (i64, u64)> = match input.get("known") {
                Some(k) if !k.is_null() => {
                    serde_json::from_value(k.clone()).map_err(|e| bad(&e.to_string()))?
                }
                _ => HashMap::new(),
            };
            log(
                level::INFO,
                &format!("scan of {} folder(s) started", roots.len()),
            );
            let mut s = sessions().lock().unwrap();
            let id = s.next;
            s.next += 1;
            s.scans.insert(id, Scan::new(roots, artwork_dir, known));
            Ok(json!({ "session": id }))
        }
        "scan_next" => {
            let id = input["session"]
                .as_u64()
                .ok_or_else(|| bad("session is required"))?;
            let max = input["max"].as_u64().unwrap_or(200).clamp(1, 2000) as usize;
            let mut s = sessions().lock().unwrap();
            let scan = s
                .scans
                .get_mut(&id)
                .ok_or((status::FAILED, format!("no scan session {id}")))?;
            let batch = scan.next_batch(max);
            if batch.done {
                log(
                    level::INFO,
                    &format!(
                        "scan done: {} files, {} unreadable",
                        batch.files, batch.errors
                    ),
                );
                s.scans.remove(&id);
            }
            serde_json::to_value(batch).map_err(|e| (status::FAILED, e.to_string()))
        }
        "scan_cancel" => {
            if let Some(id) = input["session"].as_u64() {
                sessions().lock().unwrap().scans.remove(&id);
            }
            Ok(json!({}))
        }
        _ => Err((status::UNKNOWN_METHOD, format!("unknown method {method}"))),
    }
}

fn reply(out: *mut GkoBuf, code: i32, body: String) -> i32 {
    if !out.is_null() {
        unsafe { *out = GkoBuf::from_vec(body.into_bytes()) };
    }
    code
}

extern "C" fn call(method: GkoStr, input: GkoStr, out: *mut GkoBuf) -> i32 {
    let (Ok(method), Ok(input)) = (unsafe { method.as_str() }, unsafe { input.as_str() }) else {
        return reply(out, status::BAD_INPUT, "invalid utf-8".into());
    };
    let input: Value = match serde_json::from_str(if input.is_empty() { "{}" } else { input }) {
        Ok(v) => v,
        Err(e) => return reply(out, status::BAD_INPUT, e.to_string()),
    };
    // Never let a panic cross the C boundary.
    match std::panic::catch_unwind(|| handle(method, &input)) {
        Ok(Ok(v)) => reply(out, status::OK, v.to_string()),
        Ok(Err((code, msg))) => reply(out, code, msg),
        Err(_) => reply(out, status::FAILED, "package panicked".into()),
    }
}

extern "C" fn free_buf(buf: GkoBuf) {
    drop(unsafe { buf.into_vec() });
}

extern "C" fn shutdown() {
    if let Ok(mut s) = sessions().lock() {
        s.scans.clear();
    }
}

/// # Safety
/// `host` must stay valid until `shutdown` returns.
#[no_mangle]
pub unsafe extern "C" fn gko_entry(
    host: *const GkoHostTable,
    abi_version: u32,
) -> *const GkoPackageTable {
    if abi_version != GKO_ABI_VERSION || host.is_null() {
        return std::ptr::null();
    }
    let _ = HOST.set(Host(host));
    let table = TABLE.get_or_init(|| {
        TableBox(GkoPackageTable {
            abi_version: GKO_ABI_VERSION,
            id: GkoStr::new(ID),
            version: GkoStr::new(VERSION),
            call,
            free_buf,
            shutdown,
        })
    });
    &raw const table.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, rate: u32, bits: u16) {
        gecko_audio::testalbum::write_sine_wav_bits(path, rate, 2, bits, rate / 10, 0, 440.0)
            .unwrap();
    }

    #[test]
    fn scans_folders_formats_and_skips_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("Music");
        let album = music.join("Artist/Album");
        fs::create_dir_all(&album).unwrap();
        fs::create_dir_all(music.join(".hidden")).unwrap();
        wav(&album.join("01 One.wav"), 96_000, 24);
        wav(&album.join("02 Two.wav"), 44_100, 16);
        wav(&music.join(".hidden/x.wav"), 44_100, 16);
        fs::write(album.join("notes.txt"), "x").unwrap();
        fs::write(album.join("cover.jpg"), [0xFFu8; 64]).unwrap();
        gecko_audio::dsd::testfiles::write_dsf(
            &album.join("03 Deep.dsf"),
            2_822_400,
            35_280,
            1_000.0,
        )
        .unwrap();

        let art = dir.path().join("art");
        let start = handle(
            "scan_start",
            &json!({ "roots": [music], "artwork_dir": art }),
        )
        .unwrap();
        let session = start["session"].as_u64().unwrap();
        let mut tracks = Vec::new();
        loop {
            let b = handle("scan_next", &json!({ "session": session, "max": 2 })).unwrap();
            tracks.extend(serde_json::from_value::<Vec<Track>>(b["tracks"].clone()).unwrap());
            if b["done"].as_bool().unwrap() {
                assert_eq!(b["errors"], 0);
                break;
            }
        }
        assert_eq!(tracks.len(), 3, "{tracks:?}");
        let one = &tracks[0];
        assert_eq!(one.title, "01 One");
        assert_eq!(
            (one.codec.as_deref(), one.sample_rate, one.bits_per_sample),
            (Some("WAV"), Some(96_000), Some(24))
        );
        let deep = &tracks[2];
        assert_eq!(
            (deep.codec.as_deref(), deep.dsd_rate),
            (Some("DSF"), Some(2_822_400))
        );
        assert_eq!(deep.duration_ms, Some(100));
        // Folder cover found once, stored by hash.
        let cover = one.artwork.clone().unwrap();
        assert!(art.join(&cover).exists());
        assert!(tracks
            .iter()
            .all(|t| t.artwork.as_deref() == Some(cover.as_str())));

        // Second scan: everything known and unchanged.
        let known: HashMap<String, (i64, u64)> = tracks
            .iter()
            .map(|t| (t.source_id.clone(), (t.mtime, t.file_size)))
            .collect();
        let s = handle(
            "scan_start",
            &json!({ "roots": [music], "artwork_dir": art, "known": known }),
        )
        .unwrap()["session"]
            .as_u64()
            .unwrap();
        let b = handle("scan_next", &json!({ "session": s, "max": 100 })).unwrap();
        assert_eq!(b["tracks"].as_array().unwrap().len(), 0);
        assert_eq!(b["unchanged"].as_array().unwrap().len(), 3);
        assert!(b["done"].as_bool().unwrap());
    }

    #[test]
    fn unknown_method_and_bad_input() {
        assert_eq!(
            handle("nope", &json!({})).unwrap_err().0,
            status::UNKNOWN_METHOD
        );
        assert_eq!(
            handle("scan_start", &json!({})).unwrap_err().0,
            status::BAD_INPUT
        );
    }
}
