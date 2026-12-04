//! Players for the tests.

use super::*;
use crate::events::Subscription;

pub(super) fn player_with(n: usize) -> (Player, Subscription) {
    let bus = EventBus::default();
    let sub = bus.subscribe();
    let mut p = Player::new(bus);
    let tracks = (0..n)
        .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
        .collect();
    p.set_queue(tracks, 0).unwrap();
    (p, sub)
}

pub(super) fn ids(p: &Player) -> Vec<String> {
    p.queue().iter().map(|t| t.id.clone()).collect()
}

pub(super) fn seeded(n: usize) -> Player {
    let mut p = Player::with_seed(EventBus::default(), 7);
    let tracks = (0..n)
        .map(|i| TrackRef::new(format!("t{i}"), Some(10_000)))
        .collect();
    p.set_queue(tracks, 0).unwrap();
    p
}
