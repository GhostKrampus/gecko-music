// gkl/1 lyrics (see docs/lyrics.md) and where players get them: the app
// plugs in a lookup through lyrics packages; tests and previews plug in
// their own.

import 'package:flutter/foundation.dart';

import 'live.dart';

class GklWord {
  final int start, end;
  final String text;
  const GklWord(this.start, this.end, this.text);

  /// How far through this word the singer is, 0..1.
  double progress(double ms) {
    if (ms <= start) return 0;
    if (ms >= end || end <= start) return 1;
    return (ms - start) / (end - start);
  }
}

class GklLine {
  final int? start, end;
  final String text;
  final List<GklWord> words;

  /// "v1", "v2", "v3" or a singer's name; null for the main voice.
  final String? voice;
  final bool background;
  const GklLine({this.start, this.end, required this.text, this.words = const [], this.voice, this.background = false});

  bool active(double ms) => start != null && ms >= start! && ms < (end ?? start! + 5000);

  /// The second voice of a duet sits on the other side.
  bool get otherSide => voice != null && voice != 'v1' && voice != 'v3';
}

class GklLyrics {
  final bool synced;
  final String? source;
  final List<GklLine> lines;
  const GklLyrics({required this.synced, required this.lines, this.source});

  bool get wordSynced => lines.any((l) => l.words.isNotEmpty);

  static GklLyrics? parse(Object? j) {
    if (j is! Map || j['lines'] is! List) return null;
    int? n(Object? v) => v is num ? v.round() : null;
    final lines = <GklLine>[];
    for (final l in j['lines'] as List) {
      if (l is! Map) continue;
      lines.add(GklLine(
        start: n(l['start']),
        end: n(l['end']),
        text: '${l['text'] ?? ''}',
        voice: l['voice']?.toString(),
        background: l['background'] == true,
        words: [
          for (final w in (l['words'] as List? ?? const []))
            if (w is Map && n(w['start']) != null) GklWord(n(w['start'])!, n(w['end']) ?? n(w['start'])!, '${w['text'] ?? ''}'),
        ],
      ));
    }
    if (lines.isEmpty) return null;
    return GklLyrics(synced: j['synced'] == true || lines.any((l) => l.start != null), lines: lines, source: j['source']?.toString());
  }

  /// The main (not background) line being sung at [ms], or the last one
  /// that started; -1 before the first.
  int indexAt(double ms) {
    var at = -1;
    for (var i = 0; i < lines.length; i++) {
      final l = lines[i];
      if (l.background || l.start == null) continue;
      if (l.start! <= ms) {
        at = i;
      } else {
        break;
      }
    }
    return at;
  }
}

/// Lyrics for the songs players show, fetched once per song.
class LyricsService extends ChangeNotifier {
  LyricsService._();
  static final LyricsService instance = LyricsService._();

  /// Finds lyrics for a song; the app sets this to ask lyrics packages.
  Future<GklLyrics?> Function(PSong song)? fetcher;

  final Map<String, GklLyrics?> _cache = {};
  final Set<String> _loading = {};

  static String _key(PSong s) => '${s.id}|${s.title}|${s.artist}';

  /// Lyrics for [song] if known; starts a lookup otherwise and notifies
  /// when it finishes.
  GklLyrics? lyricsFor(PSong? song) {
    if (song == null) return null;
    final k = _key(song);
    if (_cache.containsKey(k)) return _cache[k];
    final f = fetcher;
    if (f != null && _loading.add(k)) {
      f(song).then((l) => l, onError: (Object e) {
        debugPrint('lyrics: $e');
        return null;
      }).then((l) {
        _loading.remove(k);
        _cache[k] = l;
        if (_cache.length > 64) _cache.remove(_cache.keys.first);
        notifyListeners();
      });
    }
    return null;
  }

  bool loading(PSong? song) => song != null && _loading.contains(_key(song));

  /// Set lyrics directly (previews, tests, an editor).
  void put(PSong song, GklLyrics? lyrics) {
    _cache[_key(song)] = lyrics;
    notifyListeners();
  }

  void clear() {
    _cache.clear();
    notifyListeners();
  }
}
