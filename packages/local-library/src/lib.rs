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
use std::time::UNIX_EPOCH;

use gko_sdk::source::{Batch, Known, ScanStart, Sessions, Started, Track};
use gko_sdk::{from_input, gko_package, json, to_value, CallError, CallResult, Value};
use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::picture::{MimeType, PictureType};
use lofty::tag::{Accessor, ItemKey};

pub const ID: &str = "app.gecko.local-library";

gko_package!(ID, handle, || SCANS.clear());

pub const EXTENSIONS: &[&str] = &[
    "flac", "m4a", "mp4", "aac", "mp3", "ogg", "oga", "wav", "aif", "aiff", "aifc", "dsf", "dff",
];

const COVER_NAMES: &[&str] = &["cover", "folder", "front", "albumart"];

/// A scan in progress: a depth-first walk that can stop and resume.
pub struct Scan {
    dirs: VecDeque<PathBuf>,
    files: VecDeque<PathBuf>,
    known: HashMap<String, Known>,
    artwork_dir: PathBuf,
    /// Folder cover per directory (None = looked, nothing there).
    folder_art: HashMap<PathBuf, Option<String>>,
    pub files_seen: u64,
    pub errors: u64,
}

impl Scan {
    #[must_use]
    pub fn new(roots: Vec<PathBuf>, artwork_dir: PathBuf, known: HashMap<String, Known>) -> Self {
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
            let Ok(meta) = fs::metadata(&path) else {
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

    fn read_track(&mut self, path: &Path, (mtime, size): Known) -> Option<Track> {
        let key = path.to_string_lossy().into_owned();
        let ext = ext_of(path);
        let mut t = Track::new(key.clone(), key, String::new());
        t.file_size = Some(size);
        t.mtime = Some(mtime);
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
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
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
    t.duration_ms = u64::try_from(props.duration().as_millis())
        .ok()
        .filter(|d| *d > 0);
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
    t.year = tag.year().and_then(|y| i32::try_from(y).ok());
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
    let at = match &magic {
        b"DSD " => read_dsf_header(&mut f, t)?,
        b"FRM8" => read_dff_header(&mut f, t)?,
        _ => return None,
    };
    if at == 0 {
        return Some(None);
    }
    f.seek(SeekFrom::Start(at)).ok()?;
    let Ok(tag) = id3::Tag::read_from2(&mut f) else {
        return Some(None);
    };
    Some(read_id3(&tag, t))
}

/// DSF header: fills the format fields; returns where the `ID3v2` tag is,
/// 0 for none (as DSF itself stores it). `None` for an unreadable header.
fn read_dsf_header(f: &mut fs::File, t: &mut Track) -> Option<u64> {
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
    Some(meta_ptr)
}

/// DFF (IFF) header: fills the format fields; returns where the `ID3 `
/// chunk's data is, 0 for none. `None` for an unreadable header.
fn read_dff_header(f: &mut fs::File, t: &mut Track) -> Option<u64> {
    let mut h = [0u8; 12];
    f.read_exact(&mut h).ok()?;
    let end = 12 + u64::from_be_bytes(h[0..8].try_into().ok()?);
    let mut at = 16u64;
    let (mut rate, mut channels, mut sound, mut id3) = (0u32, 0u32, 0u64, 0u64);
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
            b"ID3 " => id3 = at + 12,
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
    Some(id3)
}

/// Tags and cover from an `ID3v2` tag.
fn read_id3(tag: &id3::Tag, t: &mut Track) -> Art {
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
    pic.map(|p| {
        let ext = if p.mime_type.contains("png") {
            "png"
        } else {
            "jpg"
        };
        (p.data.clone(), ext)
    })
}

// ---- Calls -----------------------------------------------------------

/// Scans in progress, by session.
static SCANS: Sessions<Scan> = Sessions::new();

/// Handle one call. Public so the host-side tests can drive the package
/// without loading the library.
///
/// # Errors
/// Unknown methods, bad input (no `artwork_dir`), or an unknown session.
pub fn handle(method: &str, input: &Value) -> CallResult {
    match method {
        "formats" => Ok(json!({ "extensions": EXTENSIONS })),
        "scan_start" => {
            let start: ScanStart = from_input(input)?;
            let artwork_dir = start
                .artwork_dir
                .ok_or_else(|| CallError::bad_input("artwork_dir is required"))?;
            let roots: Vec<PathBuf> = start.roots.into_iter().map(PathBuf::from).collect();
            gko_sdk::info(&format!("scan of {} folder(s) started", roots.len()));
            let session = SCANS.open(Scan::new(roots, artwork_dir.into(), start.known));
            to_value(Started { session })
        }
        "scan_next" => {
            let (session, mut scan) = SCANS.take(input)?;
            let max = input["max"].as_u64().unwrap_or(200).clamp(1, 2000);
            let batch = scan.next_batch(usize::try_from(max).unwrap_or(2000));
            if batch.done {
                gko_sdk::info(&format!(
                    "scan done: {} files, {} unreadable",
                    batch.files, batch.errors
                ));
            } else {
                SCANS.put(session, scan);
            }
            to_value(batch)
        }
        "scan_cancel" => {
            SCANS.close(input);
            Ok(json!({}))
        }
        _ => Err(CallError::unknown(method)),
    }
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
            tracks.extend(
                gko_sdk::serde_json::from_value::<Vec<Track>>(b["tracks"].clone()).unwrap(),
            );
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
        let known: HashMap<String, Known> = tracks
            .iter()
            .map(|t| {
                (
                    t.source_id.clone(),
                    (t.mtime.unwrap(), t.file_size.unwrap()),
                )
            })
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
            handle("nope", &json!({})).unwrap_err().code,
            gko_sdk::gko_abi::status::UNKNOWN_METHOD
        );
        assert_eq!(
            handle("scan_start", &json!({})).unwrap_err().code,
            gko_sdk::gko_abi::status::BAD_INPUT
        );
        assert_eq!(
            handle("scan_start", &json!({"roots": "x", "artwork_dir": "/a"}))
                .unwrap_err()
                .code,
            gko_sdk::gko_abi::status::BAD_INPUT
        );
    }
}
