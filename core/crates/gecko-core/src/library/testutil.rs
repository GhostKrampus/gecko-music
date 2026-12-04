//! Libraries for the tests.

use super::{Library, TrackInput};

pub(super) fn track(path: &str, title: &str, artist: &str, album: &str, no: u32) -> TrackInput {
    let mut t = TrackInput::new(path, path, title);
    t.artist = Some(artist.into());
    t.album = Some(album.into());
    t.track_no = Some(no);
    t.codec = Some("FLAC".into());
    t.sample_rate = Some(96_000);
    t.bits_per_sample = Some(24);
    t.mtime = Some(1);
    t.file_size = Some(100);
    t.artwork = Some("c.jpg".into());
    t
}

/// A library holding two albums by two artists, three tracks in all.
pub(super) fn filled() -> Library {
    let mut lib = Library::open_in_memory().unwrap();
    let gen = lib.begin_scan("local").unwrap();
    lib.upsert_tracks(
        "local",
        gen,
        &[
            track("/m/a/02.flac", "Two", "Band", "First", 2),
            track("/m/a/01.flac", "One", "Band", "First", 1),
            track("/m/b/01.flac", "Solo", "Other", "Second", 1),
        ],
    )
    .unwrap();
    lib
}
