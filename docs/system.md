# System integration

How Gecko plays with the rest of Android: the notification, lockscreen,
headset and Bluetooth buttons, and Android Auto. The Rust core is the only
thing that plays; the Kotlin shell mirrors it.

## Pieces

| Piece | File | Job |
| --- | --- | --- |
| `CorePlayer` | `app/android/.../shell/CorePlayer.kt` | A Media3 player that plays nothing: it shows the core's queue, state, position, shuffle and repeat, and forwards every command to the core |
| `PlaybackService` | `.../shell/PlaybackService.kt` | A `MediaLibraryService`: keeps playback alive, owns the media session, answers Android Auto's browse, search and voice requests, and resumes playback |
| `LibraryTree` | `.../shell/LibraryTree.kt` | Builds the browse tree from the core's library |
| `MediaIds` | `.../shell/MediaIds.kt` | Media ids and what playing each one means (unit tested) |
| `ArtworkProvider` | `.../shell/ArtworkProvider.kt` | Serves covers at `content://app.gecko.artwork/<file>`, read-only, so the car and lockscreen can show them |
| Session file | `core/crates/gecko-core/src/session.rs` | Saves the queue to `session.json` and brings it back paused at the next start |

The service starts the core itself, so everything here works with the app's
screens never opened.

## What the car shows

The root has four tabs: **Recently added** and **Albums** (grids),
**Artists** and **Tracks** (lists). Tracks starts with **Shuffle all**.
Every track shows its quality badge ("FLAC 24/192", "DSD128") next to the
artist, and the now playing screen shows it under the title.

Tapping a track plays its whole album, artist or the full track list from
that track, so next and previous work as expected.

## Media ids

| Id | Means |
| --- | --- |
| `root`, `recent`, `albums`, `artists`, `tracks` | Folders |
| `album:<id>`, `artist:<id>`, `track:<id>` | Library nodes; playing one plays it from the top |
| `play\|<context>\|<index>` | A track inside a context; plays the context from `index` |
| `shuffle:<node>` | Plays a node shuffled (`shuffle:tracks` is Shuffle all) |
| `queue\|<index>\|<entry>` | An entry already in the core's queue (session items and resumption) |

## Voice

"Play Radiohead on Gecko" arrives as a search query. The library is searched
and the best match plays: an exact title wins, then the kind Android says
the request is about (artist, album or song), then artists before albums
before songs. "Play music on Gecko" with no name shuffles everything.

## Resuming

The core saves the queue (with the shuffled and original orders, the
position and repeat) when it changes, when playback pauses, and every ten
seconds while playing. At the next start it comes back **paused**, and
nothing is opened until play is pressed. A Bluetooth or headset play button,
the lockscreen's resume card and Android Auto all resume through Media3's
playback resumption, which hands back that queue.

## Android Auto on a sideloaded install

Android Auto only lists apps from the Play Store until **Unknown sources**
is on. Gecko shows a one-time card (only when Android Auto is installed)
with the steps and a button that opens Android Auto's settings:

1. Open Android Auto's settings.
2. Tap **Version** ten times to turn on developer mode.
3. Open the menu, then **Developer settings**, and turn on **Unknown sources**.

## Contract tests

- Rust, `gecko-bridge`: `shell_reflects_core_state_within_one_event` drives
  the core through the shell API (play, pause, next, jump, shuffle, repeat,
  seek) and checks that, after each command, the last event of every kind
  agrees with what the shell reads back.
- Kotlin, `app/android/app/src/test`: media id parsing, voice picks and the
  state mapping. CI runs them with `./gradlew :app:testReleaseUnitTest`.
- Rust, `gecko-core`: `queue_survives_a_restart_paused`.

Still to check on real hardware: the Desktop Head Unit with the phone
locked, and a Bluetooth play button after Android killed the app.
