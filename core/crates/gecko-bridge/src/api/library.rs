//! The music library for Flutter: scanning through the official Local
//! Library package, browsing and playing.

use std::path::Path;
use std::sync::{Arc, Mutex};

use gecko_core::library::{BrowseNode, TrackInput};
use gecko_core::Core;
use gko_loader::NativePackage;

/// The Local Library package's id.
pub const LOCAL_LIBRARY: &str = "app.gecko.local-library";

/// Loaded once: reinstalling a library that is mapped would crash.
static LOCAL: Mutex<Option<Arc<NativePackage>>> = Mutex::new(None);

fn local_library(package_dir: &str, official_key_hex: &str) -> anyhow::Result<Arc<NativePackage>> {
    let mut slot = LOCAL.lock().unwrap();
    if let Some(p) = slot.as_ref() {
        return Ok(p.clone());
    }
    let core = Core::get()?;
    let keys = crate::api::store::trusted(official_key_hex)?;
    let pkg = Arc::new(NativePackage::load(
        Path::new(package_dir),
        &core.data_dir().join("packages/native"),
        &keys,
        crate::spike::crash_guard(core.data_dir())?,
    )?);
    *slot = Some(pkg.clone());
    Ok(pkg)
}

pub struct ScanSummary {
    pub added: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub removed: u64,
    pub files: u64,
    pub errors: u64,
    pub tracks: u64,
}

/// Scan `roots` with the Local Library package (an unpacked, signed .gko
/// in `package_dir`). Tracks land in the library batch by batch, with a
/// library-changed event after each, so screens fill in while it runs.
/// `official_key_hex`: trusted keys, hex, comma separated.
pub fn library_scan(
    package_dir: String,
    official_key_hex: String,
    roots: Vec<String>,
) -> anyhow::Result<ScanSummary> {
    let core = Core::get()?;
    let pkg = local_library(&package_dir, &official_key_hex)?;
    let (gen, known) = {
        let lib = core.library();
        (
            lib.begin_scan(LOCAL_LIBRARY)?,
            lib.known_files(LOCAL_LIBRARY)?,
        )
    };
    let start = pkg.call(
        "scan_start",
        &serde_json::json!({
            "roots": roots,
            "artwork_dir": artwork_dir_path(&core),
            "known": known,
        }),
    )?;
    let session = start["session"].as_u64().unwrap_or(0);
    let mut sum = ScanSummary {
        added: 0,
        updated: 0,
        unchanged: 0,
        removed: 0,
        files: 0,
        errors: 0,
        tracks: 0,
    };
    loop {
        let b = pkg.call(
            "scan_next",
            &serde_json::json!({ "session": session, "max": 250 }),
        )?;
        let tracks: Vec<TrackInput> = serde_json::from_value(b["tracks"].clone())?;
        let unchanged: Vec<String> = serde_json::from_value(b["unchanged"].clone())?;
        {
            let mut lib = core.library();
            let s = lib.upsert_tracks(LOCAL_LIBRARY, gen, &tracks)?;
            lib.touch(LOCAL_LIBRARY, gen, &unchanged)?;
            sum.added += s.added;
            sum.updated += s.updated;
            sum.unchanged += s.unchanged + unchanged.len() as u64;
        }
        sum.files = b["files"].as_u64().unwrap_or(0);
        sum.errors = b["errors"].as_u64().unwrap_or(0);
        if !tracks.is_empty() {
            core.library_changed();
        }
        if b["done"].as_bool().unwrap_or(true) {
            break;
        }
    }
    sum.removed = core.library().finish_scan(LOCAL_LIBRARY, gen)?;
    sum.tracks = core.library().track_count()?;
    core.library_changed();
    Ok(sum)
}

fn artwork_dir_path(core: &Core) -> String {
    core.data_dir()
        .join("artwork")
        .to_string_lossy()
        .into_owned()
}

/// Folder holding cover images; a node's `artwork` is a file name in it.
pub fn library_artwork_dir() -> anyhow::Result<String> {
    Ok(artwork_dir_path(&*Core::get()?))
}

pub struct LibraryNode {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub artwork: Option<String>,
    pub browsable: bool,
    pub playable: bool,
    pub quality: Option<String>,
    pub duration_ms: Option<u64>,
}

impl From<BrowseNode> for LibraryNode {
    fn from(n: BrowseNode) -> Self {
        LibraryNode {
            id: n.id,
            title: n.title,
            subtitle: n.subtitle,
            artwork: n.artwork,
            browsable: n.browsable,
            playable: n.playable,
            quality: n.quality,
            duration_ms: n.duration_ms,
        }
    }
}

pub struct LibraryPage {
    pub node: LibraryNode,
    pub children: Vec<LibraryNode>,
    pub total: u64,
}

/// Browse a node: `root`, `albums`, `artists`, `tracks`, `album:<id>`,
/// `artist:<id>`.
pub fn library_browse(node_id: String, offset: u64, limit: u64) -> anyhow::Result<LibraryPage> {
    let page = Core::get()?.library().browse(&node_id, offset, limit)?;
    Ok(LibraryPage {
        node: page.node.into(),
        children: page.children.into_iter().map(Into::into).collect(),
        total: page.total,
    })
}

pub fn library_search(query: String) -> anyhow::Result<Vec<LibraryNode>> {
    let found = Core::get()?.library().search(&query, 50)?;
    Ok(found.into_iter().map(Into::into).collect())
}

/// Play an album, artist or track node from its `start`-th track.
pub fn library_play(node_id: String, start: u32) -> anyhow::Result<()> {
    Ok(Core::get()?.play_node(&node_id, start as usize)?)
}

/// One song as the player screens show it.
pub struct SongInfo {
    /// The queue entry's id (`lib:<id>` for library tracks).
    pub id: String,
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    /// Absolute path of the cover, if any.
    pub artwork: Option<String>,
    /// "FLAC 24/96", "DSD128", or empty when unknown.
    pub quality: String,
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub bits_per_sample: Option<u32>,
    pub dsd_rate: Option<u32>,
    pub duration_ms: Option<u64>,
}

/// The song playing, the one before it and the next `ahead` in play order.
pub struct NowPlaying {
    pub current: Option<SongInfo>,
    pub previous: Option<SongInfo>,
    pub upcoming: Vec<SongInfo>,
}

fn song_info(core: &Core, art_dir: &str, t: &gecko_core::TrackRef) -> SongInfo {
    let row =
        t.id.strip_prefix("lib:")
            .and_then(|id| id.parse::<i64>().ok())
            .and_then(|id| core.library().track(id).ok().flatten());
    match row {
        Some(r) => SongInfo {
            id: t.id.clone(),
            quality: r.quality(),
            title: r.title,
            artist: r.artist,
            album: r.album,
            artwork: r.artwork.map(|a| format!("{art_dir}/{a}")),
            codec: r.codec,
            sample_rate: r.sample_rate,
            bits_per_sample: r.bits_per_sample,
            dsd_rate: r.dsd_rate,
            duration_ms: t.duration_ms.or(r.duration_ms),
        },
        None => SongInfo {
            id: t.id.clone(),
            title: t.id.rsplit(['/', ':']).next().unwrap_or(&t.id).to_string(),
            artist: None,
            album: None,
            artwork: None,
            quality: String::new(),
            codec: None,
            sample_rate: None,
            bits_per_sample: None,
            dsd_rate: None,
            duration_ms: t.duration_ms,
        },
    }
}

pub fn library_now_playing(ahead: u32) -> anyhow::Result<NowPlaying> {
    let core = Core::get()?;
    let art_dir = artwork_dir_path(&core);
    let (cur, prev, next) = {
        let p = core.player();
        let q = p.queue();
        match p.index() {
            Some(i) => (
                q.get(i).cloned(),
                i.checked_sub(1).and_then(|j| q.get(j).cloned()),
                q.iter()
                    .skip(i + 1)
                    .take(ahead as usize)
                    .cloned()
                    .collect::<Vec<_>>(),
            ),
            None => (None, None, Vec::new()),
        }
    };
    Ok(NowPlaying {
        current: cur.map(|t| song_info(&core, &art_dir, &t)),
        previous: prev.map(|t| song_info(&core, &art_dir, &t)),
        upcoming: next.iter().map(|t| song_info(&core, &art_dir, t)).collect(),
    })
}

/// Play a node shuffled, from a random track ("Shuffle all").
pub fn library_shuffle(node_id: String) -> anyhow::Result<()> {
    crate::kotlin::shell_play_node(node_id, 0, true).map_err(|e| anyhow::anyhow!("{e}"))
}

/// The whole queue in play order and the playing entry's place in it.
pub struct QueueInfo {
    pub songs: Vec<SongInfo>,
    pub index: Option<u32>,
}

pub fn library_queue() -> anyhow::Result<QueueInfo> {
    let core = Core::get()?;
    let art_dir = artwork_dir_path(&core);
    let (queue, index) = {
        let p = core.player();
        (p.queue().to_vec(), p.index())
    };
    Ok(QueueInfo {
        songs: queue
            .iter()
            .map(|t| song_info(&core, &art_dir, t))
            .collect(),
        index: index.map(|i| i as u32),
    })
}

/// How big the library is, for headers and stats.
pub struct LibraryCounts {
    pub tracks: u64,
    pub albums: u64,
    pub artists: u64,
    /// Tracks above CD quality (more than 16-bit or 48 kHz, or DSD).
    pub hires: u64,
}

pub fn library_counts() -> anyhow::Result<LibraryCounts> {
    let core = Core::get()?;
    let lib = core.library();
    Ok(LibraryCounts {
        tracks: lib.track_count()?,
        albums: lib.album_count()?,
        artists: lib.artist_count()?,
        hires: lib.hires_count()?,
    })
}
