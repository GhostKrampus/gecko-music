use super::*;

fn track(path: &str, title: &str, artist: &str, album: &str, no: u32) -> TrackInput {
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

#[test]
fn upsert_browse_and_rescan() {
    let mut lib = Library::open_in_memory().unwrap();
    assert_eq!(lib.schema_version().unwrap(), SCHEMA_VERSION);
    let gen = lib.begin_scan("local").unwrap();
    let stats = lib
        .upsert_tracks(
            "local",
            gen,
            &[
                track("/m/a/02.flac", "Two", "Band", "First", 2),
                track("/m/a/01.flac", "One", "Band", "First", 1),
                track("/m/b/01.flac", "Solo", "Other", "Second", 1),
            ],
        )
        .unwrap();
    assert_eq!(stats.added, 3);
    assert_eq!(
        (
            lib.track_count().unwrap(),
            lib.album_count().unwrap(),
            lib.artist_count().unwrap()
        ),
        (3, 2, 2)
    );

    let root = lib.browse("root", 0, 50).unwrap();
    assert_eq!(root.children.len(), 3);
    let albums = lib.browse("albums", 0, 50).unwrap();
    assert_eq!(albums.total, 2);
    assert_eq!(albums.children[0].title, "First");
    assert_eq!(albums.children[0].quality.as_deref(), Some("FLAC 24/96"));
    let album = lib.browse(&albums.children[0].id, 0, 50).unwrap();
    let titles: Vec<_> = album.children.iter().map(|c| c.title.as_str()).collect();
    assert_eq!(titles, ["One", "Two"]);
    assert_eq!(lib.tracks_for(&albums.children[0].id).unwrap().len(), 2);
    // Recently added: newest album first.
    let recent = lib.browse("recent", 0, 50).unwrap();
    assert_eq!(recent.total, 2);
    let newest = albums
        .children
        .iter()
        .map(|a| a.id.clone())
        .max_by_key(|id| id.trim_start_matches("album:").parse::<i64>().unwrap());
    assert_eq!(Some(recent.children[0].id.clone()), newest);

    let artists = lib.browse("artists", 0, 50).unwrap();
    let band = artists.children.iter().find(|a| a.title == "Band").unwrap();
    assert_eq!(lib.browse(&band.id, 0, 50).unwrap().children.len(), 1);

    assert_eq!(lib.search("sol", 10).unwrap().len(), 1);

    // Rescan: one file unchanged, one gone, one new.
    let gen = lib.begin_scan("local").unwrap();
    lib.touch("local", gen, &["/m/a/01.flac".into()]).unwrap();
    lib.upsert_tracks(
        "local",
        gen,
        &[track("/m/c/01.dsf", "Deep", "Band", "Third", 1)],
    )
    .unwrap();
    let removed = lib.finish_scan("local", gen).unwrap();
    assert_eq!(removed, 2);
    assert_eq!(lib.track_count().unwrap(), 2);
    // "Second" and "Other" went with their only track.
    assert_eq!(
        (lib.album_count().unwrap(), lib.artist_count().unwrap()),
        (2, 1)
    );
}

#[test]
fn quality_badges() {
    let mut t = lib_track();
    assert_eq!(t.quality(), "FLAC 24/44.1");
    t.dsd_rate = Some(5_644_800);
    assert_eq!(t.quality(), "DSD128");
    t.dsd_rate = None;
    t.bits_per_sample = None;
    t.codec = Some("MP3".into());
    assert_eq!(t.quality(), "MP3");
}

fn lib_track() -> TrackRow {
    TrackRow {
        id: 1,
        source_package: "p".into(),
        source_id: "s".into(),
        uri: "u".into(),
        title: "t".into(),
        artist: None,
        album: None,
        album_id: None,
        track_no: None,
        disc_no: None,
        duration_ms: None,
        codec: Some("FLAC".into()),
        sample_rate: Some(44_100),
        bits_per_sample: Some(24),
        dsd_rate: None,
        artwork: None,
    }
}

#[test]
fn reopening_keeps_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.db");
    {
        let mut lib = Library::open(&path).unwrap();
        let gen = lib.begin_scan("p").unwrap();
        lib.upsert_tracks("p", gen, &[track("/x.flac", "X", "A", "B", 1)])
            .unwrap();
    }
    let lib = Library::open(&path).unwrap();
    assert_eq!(lib.track_count().unwrap(), 1);
    assert_eq!(lib.known_files("p").unwrap()["/x.flac"], (1, 100));
}
