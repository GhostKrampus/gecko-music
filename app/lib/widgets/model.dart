// Gecko widget format (gecko.widget/1): a home-screen widget as data,
// drawn by the same block engine as players and screens. A widget .gko
// holds one widget.json.

import 'dart:convert';
import 'dart:io';
import 'dart:ui' show Size;

import '../player/blocks.dart' show PlayerFiles;
import '../player/model.dart';
import '../screens/model.dart' show readManifest;
import '../packages/capabilities.dart';

const widgetFormat = 'gecko.widget/1';

/// How a widget moves: [count] pictures shown one after another, [interval]
/// ms apart, looping. Drawn only while [when] holds (by default while
/// playing), so a paused widget is a single still picture.
class WidgetFrames {
  final int count;
  final int interval;
  final String when;
  const WidgetFrames(this.count, this.interval, this.when);
  static const still = WidgetFrames(1, 1000, 'false');

  /// Most pictures a widget may have: each one is a full picture the
  /// launcher holds.
  static const maxCount = 16;
}

class WidgetDoc {
  final String name;

  /// Home-screen cells it takes when added, and the smallest it can be.
  final int cellsWide, cellsHigh, minCellsWide, minCellsHigh;
  final WidgetFrames frames;
  final PlayerDoc doc;
  final Map<String, Object?> raw;

  /// The size the widget is designed at, when it has one: it is scaled to
  /// fit the real widget and centred.
  final Size? canvas;
  WidgetDoc._(this.name, this.cellsWide, this.cellsHigh, this.minCellsWide, this.minCellsHigh, this.frames, this.doc, this.raw, this.canvas);

  static WidgetDoc parse(String text) {
    if (text.length > PlayerLimits.maxFileBytes) throw PlayerError('widget.json is larger than 2 MB');
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException catch (e) {
      throw PlayerError('widget.json is not valid JSON: ${e.message} (offset ${e.offset})');
    }
    if (json is! Map<String, Object?>) throw PlayerError('widget.json must be an object');
    if (json['format'] != widgetFormat) throw PlayerError('"format" must be "$widgetFormat" (found ${jsonEncode(json['format'])})');
    if (json['root'] is! Map) throw PlayerError('"root" must be a block object');
    int cells(Object? v, int d) => (v is num ? v.round() : d).clamp(1, 8);
    final size = json['size'] is Map ? (json['size'] as Map).cast<String, Object?>() : const <String, Object?>{};
    final w = cells(size['width'], 4), h = cells(size['height'], 2);
    final f = json['frames'];
    var frames = WidgetFrames.still;
    if (f is Map) {
      final count = (f['count'] is num ? (f['count'] as num).round() : 1).clamp(1, WidgetFrames.maxCount);
      final interval = (f['interval'] is num ? (f['interval'] as num).round() : 100).clamp(30, 10000);
      frames = WidgetFrames(count, interval, (f['when'] ?? 'playing').toString());
    }
    // The block document a player would have: everything but the widget's
    // own fields.
    final player = <String, Object?>{
      for (final e in json.entries)
        if (!const {'format', 'size', 'frames', 'canvas'}.contains(e.key)) e.key: e.value,
      'format': playerFormat,
    };
    final doc = PlayerDoc.parse(jsonEncode(player));
    Size? canvas;
    final cv = json['canvas'];
    if (cv is List && cv.length == 2 && cv[0] is num && cv[1] is num) {
      final cw = (cv[0] as num).toDouble(), ch = (cv[1] as num).toDouble();
      if (cw < 1 || ch < 1 || cw > 4000 || ch > 4000) throw PlayerError('"canvas" must be [width, height] between 1 and 4000');
      canvas = Size(cw, ch);
    } else if (cv != null) {
      throw PlayerError('"canvas" must be [width, height]');
    }
    return WidgetDoc._(
      (json['name'] ?? 'Widget').toString(),
      w,
      h,
      cells(size['minWidth'], w).clamp(1, w),
      cells(size['minHeight'], h).clamp(1, h),
      frames,
      doc,
      json,
      canvas,
    );
  }
}

/// A widget package on disk.
class WidgetPackage {
  final String dir;
  final String id;
  final String name;
  final String version;
  final WidgetDoc doc;

  /// Font name to file.
  final Map<String, String> fontFiles;
  WidgetPackage._(this.dir, this.id, this.name, this.version, this.doc, this.fontFiles);

  static Future<WidgetPackage> load(String dir) async {
    final m = await readManifest(dir, capWidget);
    final files = PlayerFiles(dir);
    final rel = (m['widget'] ?? 'widget.json').toString();
    final path = files.path(rel);
    if (path == null) throw PlayerError('$rel is missing');
    final text = await File(path).readAsString();
    final doc = WidgetDoc.parse(text);
    final fonts = <String, String>{};
    final raw = doc.raw['fonts'];
    if (raw is Map) {
      raw.forEach((k, v) {
        final p = files.path(v.toString());
        if (p != null) fonts[k.toString()] = p;
      });
    }
    return WidgetPackage._(dir, (m['id'] ?? dir).toString(), (m['name'] ?? doc.name).toString(), (m['version'] ?? '0').toString(), doc, fonts);
  }
}
