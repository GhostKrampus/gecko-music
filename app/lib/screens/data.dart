// Screen rows from the Rust core's library and queue.

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';

import '../player/data.dart';
import '../player/live.dart';
import '../src/rust/api/core.dart' as core;
import '../src/rust/api/library.dart' as lib;

/// Fields every row has, whatever the source.
Map<String, Object?> nodeRow(lib.LibraryNode n, String artDir, {int? index}) {
  final kind = n.id.contains(':') ? n.id.substring(0, n.id.indexOf(':')) : 'folder';
  final q = n.quality ?? '';
  return {
    'id': n.id,
    'kind': kind,
    // The queue entry id a track plays as, to compare with `songId`.
    'entry': kind == 'track' ? 'lib:${n.id.substring(6)}' : null,
    'title': n.title,
    'subtitle': n.subtitle ?? '',
    'artwork': n.artwork == null ? null : '$artDir/${n.artwork}',
    'quality': q,
    'hires': isHires(q),
    'dsd': q.startsWith('DSD'),
    'duration': n.durationMs == null ? '' : PlayerLive.clock(n.durationMs!.toDouble()),
    'browsable': n.browsable,
    'playable': n.playable,
    'index': ?index,
  };
}

Map<String, Object?> songRow(lib.SongInfo s, int index, bool current) => {
      'id': s.id,
      'kind': 'track',
      'title': s.title,
      'subtitle': s.artist ?? '',
      'artist': s.artist ?? '',
      'album': s.album ?? '',
      'artwork': s.artworkPath,
      'quality': s.quality,
      'hires': isHires(s.quality),
      'dsd': s.quality.startsWith('DSD'),
      'duration': s.durationMs == null ? '' : PlayerLive.clock(s.durationMs!.toDouble()),
      'index': index,
      'current': current,
      'playable': true,
      'browsable': false,
    };

/// Above CD quality: "DSD…", or more than 16-bit or 48 kHz in "FLAC 24/96".
bool isHires(String quality) {
  if (quality.startsWith('DSD')) return true;
  final m = RegExp(r'(\d+)/(\d+(?:\.\d+)?)').firstMatch(quality);
  if (m == null) return false;
  return (int.tryParse(m[1]!) ?? 0) > 16 || (double.tryParse(m[2]!) ?? 0) > 48;
}

class CoreScreenData implements ScreenData {
  final ValueNotifier<int> _changes = ValueNotifier(0);
  StreamSubscription<String>? _events;
  Timer? _settle;
  String? _artDir;

  CoreScreenData() {
    _events = core.coreEvents().listen((e) {
      if (e.contains('library-changed') || e.contains('queue-changed') || e.contains('track-changed')) {
        // Scans send a burst of updates; redraw at most twice a second.
        _settle ??= Timer(const Duration(milliseconds: 500), () {
          _settle = null;
          _changes.value++;
        });
      }
    });
  }

  @override
  Listenable get changes => _changes;

  Future<String> _art() async => _artDir ??= await lib.libraryArtworkDir();

  @override
  Future<DataPage> load(String source, int offset, int limit) async {
    final colon = source.indexOf(':');
    final kind = colon < 0 ? source : source.substring(0, colon);
    final arg = colon < 0 ? '' : source.substring(colon + 1);
    switch (kind) {
      case 'library':
        final art = await _art();
        final p = await lib.libraryBrowse(nodeId: arg.isEmpty ? 'root' : arg, offset: BigInt.from(offset), limit: BigInt.from(limit));
        return DataPage([for (final (i, n) in p.children.indexed) nodeRow(n, art, index: offset + i)], p.total.toInt());
      case 'node':
        // One node itself (a screen's `data`), with its child count as total.
        final art = await _art();
        final p = await lib.libraryBrowse(nodeId: arg, offset: BigInt.zero, limit: BigInt.one);
        return DataPage([nodeRow(p.node, art)], p.total.toInt());
      case 'search':
        if (arg.trim().isEmpty) return DataPage.empty;
        final art = await _art();
        final all = await lib.librarySearch(query: arg.trim(), limit: 50);
        return DataPage([for (final (i, n) in all.skip(offset).take(limit).indexed) nodeRow(n, art, index: offset + i)], all.length);
      case 'queue' || 'upnext':
        final q = await lib.libraryQueue();
        final cur = q.index ?? -1;
        final from = kind == 'upnext' ? cur + 1 : 0;
        final rows = <Map<String, Object?>>[];
        for (var i = from + offset; i < q.songs.length && rows.length < limit; i++) {
          rows.add(songRow(q.songs[i], i, i == cur));
        }
        return DataPage(rows, (q.songs.length - from).clamp(0, 1 << 30));
    }
    return DataPage.empty;
  }

  @override
  String? artworkPath(Object? artwork) {
    if (artwork is! String || artwork.isEmpty) return null;
    final dir = _artDir;
    // Only covers from the library's own folder.
    if (dir == null || !artwork.startsWith('$dir/') || artwork.contains('..')) return null;
    return File(artwork).existsSync() ? artwork : null;
  }

  /// Load the covers folder before the first rows draw.
  Future<void> ready() => _art();

  void dispose() {
    _settle?.cancel();
    _events?.cancel();
    _changes.dispose();
  }
}
