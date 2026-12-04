// Package capabilities: what a package declares in gko.json's
// "capabilities". They decide where Gecko loads a package and what it may
// do, so every check goes through these names.

/// A player layout (player.json).
const capPlayer = 'ui.player';

/// App screens (screens.json).
const capScreens = 'ui.screens';

/// A look: colors, type and shapes for the screens.
const capLook = 'ui.look';

/// A home-screen widget.
const capWidget = 'ui.widget';

/// Fills the library (files, a server, a service).
const capLibrarySource = 'library.source';

/// Supplies lyrics.
const capLyricsSource = 'lyrics.source';

/// Receives plays (scrobbles).
const capScrobble = 'scrobble';
