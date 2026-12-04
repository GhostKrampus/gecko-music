// What installed packages do while music plays: lyrics lookups and
// scrobbling.

import 'dart:async';

import 'package:flutter/foundation.dart';

import '../player/live.dart';
import '../player/lyrics.dart';
import 'packages.dart';
import 'schema.dart';
import 'capabilities.dart';

/// The official lyrics package's id.
const lyricsPackageId = 'app.gecko.lyrics';

Map<String, Object?> songInput(PSong s) => {
      'title': s.title,
      if (s.artist != null) 'artist': s.artist,
      if (s.album != null) 'album': s.album,
      if (s.durationMs != null) 'duration_ms': s.durationMs,
      if (s.uri != null) 'uri': s.uri,
      if (s.uri != null && !s.uri!.contains('://')) 'path': s.uri,
      if (s.uri != null && s.uri!.startsWith('file://')) 'path': s.uri!.substring(7),
      if (s.source != null) 'source': s.source,
      if (s.sourceId != null) 'source_id': s.sourceId,
    };

int _rank(GklLyrics l) => l.wordSynced ? 2 : (l.synced ? 1 : 0);

/// Ask lyrics packages: the song's own source first (a server may have
/// lyrics for it), then the official Lyrics package, then any other. Stops
/// at the first word-synced result, otherwise keeps the best.
Future<GklLyrics?> packageLyrics(PSong song) async {
  final all = Packages.instance.withCapability(capLyricsSource);
  int order(PackageManifest p) => p.id == song.source ? 0 : (p.id == lyricsPackageId ? 1 : 2);
  all.sort((a, b) => order(a).compareTo(order(b)));
  GklLyrics? best;
  for (final p in all) {
    try {
      final out = GklLyrics.parse(await Packages.instance.call(p, 'lyrics', songInput(song)));
      if (out == null) continue;
      if (best == null || _rank(out) > _rank(best)) best = out;
      if (out.wordSynced) break;
    } catch (e) {
      debugPrint('lyrics from ${p.id}: $e');
    }
  }
  return best;
}

/// Sends plays to `scrobble` packages: `now_playing` when a song starts,
/// `scrobble` once it played half its length or 4 minutes.
class ScrobbleService {
  ScrobbleService._();
  static final ScrobbleService instance = ScrobbleService._();

  Timer? _timer;
  PSong? _song;
  int _startedAt = 0;
  double _played = 0;
  bool _sent = false;
  final List<(PackageManifest, Map<String, Object?>)> _retry = [];

  /// Follow [snapshot] every second.
  void start(PlayerSnapshot Function() snapshot) {
    _timer?.cancel();
    _timer = Timer.periodic(const Duration(seconds: 1), (_) => _tick(snapshot()));
  }

  void stop() => _timer?.cancel();

  static bool counts(double playedMs, int? durationMs) {
    final d = durationMs ?? 0;
    if (d > 0 && d < 30000) return false;
    return playedMs >= 240000 || (d > 0 && playedMs * 2 >= d);
  }

  void _tick(PlayerSnapshot s) {
    final song = s.song;
    if (song?.id != _song?.id || song?.title != _song?.title) {
      _song = song;
      _played = 0;
      _sent = false;
      _startedAt = DateTime.now().millisecondsSinceEpoch ~/ 1000;
      if (song != null) _send('now_playing', song);
    }
    if (song == null || !s.playing) return;
    _played += 1000;
    if (!_sent && counts(_played, song.durationMs ?? s.durationMs)) {
      _sent = true;
      _send('scrobble', song);
    }
  }

  Future<void> _send(String method, PSong song) async {
    // Plays that failed before (offline) go first, oldest first.
    if (method == 'scrobble' && _retry.isNotEmpty) {
      final pending = List.of(_retry);
      _retry.clear();
      for (final (p, i) in pending.take(50)) {
        try {
          await Packages.instance.call(p, 'scrobble', i);
        } catch (_) {
          _retry.add((p, i));
        }
      }
    }
    final input = {...songInput(song), 'time': _startedAt};
    for (final p in Packages.instance.withCapability(capScrobble)) {
      try {
        await Packages.instance.call(p, method, input);
      } on PackageError catch (e) {
        if (method == 'scrobble' && !e.loginNeeded && _retry.length < 500) _retry.add((p, input));
      } catch (_) {}
    }
  }
}
