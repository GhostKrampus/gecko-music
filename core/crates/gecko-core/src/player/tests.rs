use super::*;

#[test]
fn names_match_events_and_parse_back() {
    for st in [
        PlaybackState::Idle,
        PlaybackState::Loading,
        PlaybackState::Playing,
        PlaybackState::Paused,
        PlaybackState::Ended,
    ] {
        assert_eq!(serde_json::to_value(st).unwrap(), st.as_str());
    }
    for m in [RepeatMode::Off, RepeatMode::One, RepeatMode::All] {
        assert_eq!(serde_json::to_value(m).unwrap(), m.as_str());
        assert_eq!(m.as_str().parse::<RepeatMode>().unwrap(), m);
    }
    assert!("sometimes".parse::<RepeatMode>().is_err());
}

#[test]
fn library_entries_round_trip() {
    let t = TrackRef::library(42, Some(1000), "/music/a.flac");
    assert_eq!(t.id, "lib:42");
    assert_eq!(t.library_id(), Some(42));
    assert_eq!(TrackRef::new("http://x/song.mp3", None).library_id(), None);
    assert_eq!(
        TrackRef::new("http://x/song.mp3", None).fallback_title(),
        "song.mp3"
    );
}

fn player_with(n: usize) -> (Player, crate::events::Subscription) {
    let bus = EventBus::default();
    let sub = bus.subscribe();
    let mut p = Player::new(bus);
    let tracks = (0..n)
        .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
        .collect();
    p.set_queue(tracks, 0).unwrap();
    (p, sub)
}

#[test]
fn idle_cannot_play_or_pause() {
    let mut p = Player::new(EventBus::default());
    assert_eq!(p.play(), Err(PlayerError::EmptyQueue));
    assert!(matches!(
        p.pause(),
        Err(PlayerError::InvalidTransition { .. })
    ));
}

#[test]
fn rejects_bad_queues() {
    let mut p = Player::new(EventBus::default());
    assert_eq!(p.set_queue(vec![], 0), Err(PlayerError::EmptyQueue));
    assert_eq!(
        p.set_queue(vec![TrackRef::new("a", None)], 1),
        Err(PlayerError::OutOfRange(1))
    );
}

#[test]
fn loading_ready_pause_play() {
    let (mut p, _s) = player_with(2);
    assert_eq!(p.state(), PlaybackState::Loading);
    p.on_ready().unwrap();
    assert_eq!(p.state(), PlaybackState::Playing);
    p.pause().unwrap();
    assert_eq!(p.state(), PlaybackState::Paused);
    p.toggle().unwrap();
    assert_eq!(p.state(), PlaybackState::Playing);
    assert!(p.on_ready().is_err());
}

#[test]
fn plays_through_queue_and_ends() {
    let (mut p, _s) = player_with(2);
    p.on_ready().unwrap();
    p.tick(10_000);
    assert_eq!(p.index(), Some(1));
    assert_eq!(p.state(), PlaybackState::Loading);
    p.on_ready().unwrap();
    p.tick(10_000);
    assert_eq!(p.state(), PlaybackState::Ended);
    assert_eq!(p.position_ms(), 10_000);
    p.play().unwrap();
    assert_eq!(p.index(), Some(0));
    assert_eq!(p.state(), PlaybackState::Loading);
}

#[test]
fn removing_the_current_entry_keeps_an_ended_queue_ended() {
    let (mut p, _s) = player_with(3);
    p.play_index(1).unwrap();
    p.on_ready().unwrap();
    p.finish();
    assert_eq!(p.state(), PlaybackState::Ended);
    p.remove(1).unwrap();
    assert_eq!(p.state(), PlaybackState::Ended);
    assert_eq!(p.current().unwrap().id, "t2");
}

#[test]
fn repeat_modes() {
    let (mut p, _s) = player_with(2);
    p.set_repeat(RepeatMode::One);
    p.on_ready().unwrap();
    p.tick(10_000);
    assert_eq!((p.index(), p.position_ms()), (Some(0), 0));
    p.set_repeat(RepeatMode::All);
    p.skip_next().unwrap();
    p.skip_next().unwrap();
    assert_eq!(p.index(), Some(0));
}

#[test]
fn previous_restarts_after_three_seconds() {
    let (mut p, _s) = player_with(3);
    p.on_ready().unwrap();
    p.skip_next().unwrap();
    p.on_ready().unwrap();
    p.tick(4_000);
    p.skip_previous().unwrap();
    assert_eq!((p.index(), p.position_ms()), (Some(1), 0));
    p.skip_previous().unwrap();
    assert_eq!(p.index(), Some(0));
}

#[test]
fn seek_clamps_to_duration() {
    let (mut p, _s) = player_with(1);
    p.seek(99_000).unwrap();
    assert_eq!(p.position_ms(), 10_000);
}

#[test]
fn emits_events_in_order() {
    let (mut p, s) = player_with(1);
    p.on_ready().unwrap();
    let events: Vec<_> = std::iter::from_fn(|| s.try_recv()).collect();
    assert_eq!(
        events,
        vec![
            CoreEvent::QueueChanged { len: 1 },
            CoreEvent::TrackChanged {
                index: Some(0),
                track_id: Some("t0".into())
            },
            CoreEvent::State {
                state: PlaybackState::Loading
            },
            CoreEvent::State {
                state: PlaybackState::Playing
            },
        ]
    );
}

#[test]
fn stop_clears() {
    let (mut p, _s) = player_with(2);
    p.stop();
    assert_eq!(p.state(), PlaybackState::Idle);
    assert!(p.queue().is_empty());
    assert_eq!(p.current(), None);
}

fn ids(p: &Player) -> Vec<String> {
    p.queue().iter().map(|t| t.id.clone()).collect()
}

fn seeded(n: usize) -> Player {
    let mut p = Player::with_seed(EventBus::default(), 7);
    let tracks = (0..n)
        .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
        .collect();
    p.set_queue(tracks, 0).unwrap();
    p
}

/// Every (state, command) pair: the resulting state or the error kind.
#[test]
fn transition_table() {
    use PlaybackState::*;
    type Cmd = fn(&mut Player) -> Result<(), PlayerError>;
    // Build a player in each state with a 2-track queue at index 0.
    let make = |state: PlaybackState| {
        let mut p = seeded(2);
        match state {
            Idle => p.stop(),
            Loading => {}
            Playing => p.on_ready().unwrap(),
            Paused => {
                p.on_ready().unwrap();
                p.pause().unwrap();
            }
            Ended => {
                p.on_ready().unwrap();
                p.skip_next().unwrap();
                p.on_ready().unwrap();
                p.skip_next().unwrap();
            }
        }
        assert_eq!(p.state(), state);
        p
    };
    let cmds: [(&str, Cmd); 5] = [
        ("play", Player::play),
        ("pause", Player::pause),
        ("toggle", Player::toggle),
        ("ready", Player::on_ready),
        ("seek", |p| p.seek(1_000)),
    ];
    // Expected state after each command, or None for an error.
    let expect: [(PlaybackState, [Option<PlaybackState>; 5]); 5] = [
        (Idle, [None, None, None, None, None]),
        (
            Loading,
            [
                Some(Loading),
                Some(Paused),
                Some(Loading),
                Some(Playing),
                Some(Loading),
            ],
        ),
        (
            Playing,
            [
                Some(Playing),
                Some(Paused),
                Some(Paused),
                None,
                Some(Playing),
            ],
        ),
        (
            Paused,
            [
                Some(Playing),
                Some(Paused),
                Some(Playing),
                None,
                Some(Paused),
            ],
        ),
        (
            Ended,
            [Some(Loading), None, Some(Loading), None, Some(Ended)],
        ),
    ];
    for (state, outcomes) in expect {
        for ((name, cmd), want) in cmds.iter().zip(outcomes) {
            let mut p = make(state);
            let got = cmd(&mut p).ok().map(|()| p.state());
            assert_eq!(got, want, "{name} from {state:?}");
        }
    }
}

#[test]
fn shuffle_keeps_current_first_and_all_tracks() {
    let mut p = seeded(20);
    p.skip_next().unwrap();
    p.skip_next().unwrap();
    assert_eq!(p.current().unwrap().id, "t2");
    p.set_shuffle(true);
    assert!(p.is_shuffled());
    assert_eq!(p.index(), Some(0));
    assert_eq!(p.current().unwrap().id, "t2");
    let mut sorted = ids(&p);
    assert_ne!(sorted, (0..20).map(|i| format!("t{i}")).collect::<Vec<_>>());
    sorted.sort_by_key(|s| s[1..].parse::<u32>().unwrap());
    assert_eq!(sorted, (0..20).map(|i| format!("t{i}")).collect::<Vec<_>>());
}

#[test]
fn unshuffle_restores_order_and_follows_current() {
    let mut p = seeded(10);
    p.set_shuffle(true);
    p.skip_next().unwrap();
    p.skip_next().unwrap();
    let playing = p.current().unwrap().id.clone();
    p.set_shuffle(false);
    assert_eq!(
        ids(&p),
        (0..10).map(|i| format!("t{i}")).collect::<Vec<_>>()
    );
    assert_eq!(p.current().unwrap().id, playing);
}

#[test]
fn additions_while_shuffled_survive_unshuffle() {
    let mut p = seeded(4);
    p.set_shuffle(true);
    p.enqueue(TrackRef::new("end", None));
    p.play_next(TrackRef::new("soon", None));
    assert_eq!(p.queue()[1].id, "soon");
    p.set_shuffle(false);
    // "soon" goes right after the track that was current (t0); "end" last.
    assert_eq!(ids(&p), ["t0", "soon", "t1", "t2", "t3", "end"]);
}

#[test]
fn same_track_twice_is_kept_apart() {
    let mut p = Player::with_seed(EventBus::default(), 1);
    let a = TrackRef::new("a", None);
    p.set_queue(vec![a.clone(), TrackRef::new("b", None), a], 2)
        .unwrap();
    p.set_shuffle(true);
    p.set_shuffle(false);
    assert_eq!(ids(&p), ["a", "b", "a"]);
    assert_eq!(p.index(), Some(2), "still on the second copy");
}

#[test]
fn set_queue_while_shuffled_starts_with_choice() {
    let mut p = seeded(3);
    p.set_shuffle(true);
    let tracks = (0..8)
        .map(|i| TrackRef::new(format!("n{i}"), None))
        .collect();
    p.set_queue(tracks, 5).unwrap();
    assert_eq!(
        (p.index(), p.current().unwrap().id.as_str()),
        (Some(0), "n5")
    );
    p.set_shuffle(false);
    assert_eq!(p.index(), Some(5));
}

#[test]
fn remove_entries() {
    let mut p = seeded(4);
    p.on_ready().unwrap();
    p.skip_next().unwrap(); // t1, loading
    p.on_ready().unwrap();
    p.remove(0).unwrap(); // before current
    assert_eq!(
        (p.index(), p.current().unwrap().id.as_str()),
        (Some(0), "t1")
    );
    assert_eq!(p.state(), PlaybackState::Playing);
    p.remove(2).unwrap(); // after current (t3)
    assert_eq!(ids(&p), ["t1", "t2"]);
    p.pause().unwrap();
    p.remove(0).unwrap(); // current: moves on, stays paused
    assert_eq!(
        (p.current().unwrap().id.as_str(), p.state()),
        ("t2", PlaybackState::Paused)
    );
    p.enqueue(TrackRef::new("x", None));
    p.skip_next().unwrap();
    p.remove(1).unwrap(); // current and last: ends on the new last
    assert_eq!((p.index(), p.state()), (Some(0), PlaybackState::Ended));
    p.remove(0).unwrap(); // only entry: back to idle
    assert_eq!(p.state(), PlaybackState::Idle);
    assert_eq!(p.remove(0), Err(PlayerError::OutOfRange(0)));
}

#[test]
fn move_entry_tracks_current() {
    let mut p = seeded(5);
    p.skip_next().unwrap();
    p.skip_next().unwrap(); // index 2 = t2
    p.move_entry(2, 4).unwrap();
    assert_eq!(
        (p.index(), ids(&p)),
        (
            Some(4),
            vec!["t0", "t1", "t3", "t4", "t2"]
                .into_iter()
                .map(String::from)
                .collect()
        )
    );
    p.move_entry(0, 4).unwrap(); // from before current to after it
    assert_eq!(p.index(), Some(3));
    p.move_entry(4, 0).unwrap(); // from after current to before it
    assert_eq!(p.index(), Some(4));
    assert_eq!(p.current().unwrap().id, "t2");
    assert_eq!(p.move_entry(5, 0), Err(PlayerError::OutOfRange(5)));
}

#[test]
fn frame_clock_has_no_drift() {
    let mut p = seeded(1);
    p.on_ready().unwrap();
    // 1 s at 44.1 kHz in 100 buffers of 441 frames: exactly 1000 ms.
    for _ in 0..100 {
        p.on_frames_played(441, 44_100);
    }
    assert_eq!(p.position_ms(), 1_000);
    // Buffers smaller than a millisecond still add up.
    for _ in 0..48 {
        p.on_frames_played(1, 48_000);
    }
    assert_eq!(p.position_ms(), 1_001);
    p.pause().unwrap();
    p.on_frames_played(48_000, 48_000);
    assert_eq!(p.position_ms(), 1_001, "paused output does not move");
    p.on_frames_played(1, 0);
}

#[test]
fn frame_clock_ends_track() {
    let mut p = seeded(2);
    p.on_ready().unwrap();
    p.on_frames_played(441_000, 44_100);
    assert_eq!((p.index(), p.state()), (Some(1), PlaybackState::Loading));
}

#[test]
fn mode_events() {
    let bus = EventBus::default();
    let mut p = Player::with_seed(bus.clone(), 3);
    let s = bus.subscribe();
    p.set_repeat(RepeatMode::All);
    p.set_repeat(RepeatMode::All); // no change, no event
    p.set_shuffle(true);
    let modes: Vec<_> = std::iter::from_fn(|| s.try_recv())
        .filter(|e| matches!(e, CoreEvent::ModesChanged { .. }))
        .collect();
    assert_eq!(
        modes,
        vec![
            CoreEvent::ModesChanged {
                shuffle: false,
                repeat: RepeatMode::All
            },
            CoreEvent::ModesChanged {
                shuffle: true,
                repeat: RepeatMode::All
            },
        ]
    );
}

#[test]
fn user_skip_on_last_track_with_repeat_one_wraps() {
    let mut p = seeded(2);
    p.set_repeat(RepeatMode::One);
    p.skip_next().unwrap();
    p.skip_next().unwrap();
    assert_eq!(p.index(), Some(0));
}

#[test]
fn shuffle_is_fair() {
    // Each track lands in second place roughly equally often.
    let mut counts = [0u32; 4];
    for seed in 0..4_000 {
        let mut p = Player::with_seed(EventBus::default(), seed);
        let tracks = (0..5).map(|i| TrackRef::new(i.to_string(), None)).collect();
        p.set_queue(tracks, 0).unwrap();
        p.set_shuffle(true);
        let second: usize = p.queue()[1].id.parse().unwrap();
        counts[second - 1] += 1;
    }
    for c in counts {
        assert!((850..1150).contains(&c), "{counts:?}");
    }
}

#[test]
fn play_index_jumps() {
    let mut p = seeded(4);
    p.on_ready().unwrap();
    p.play_index(3).unwrap();
    assert_eq!((p.index(), p.state()), (Some(3), PlaybackState::Loading));
    assert_eq!(p.play_index(4), Err(PlayerError::OutOfRange(4)));
}
