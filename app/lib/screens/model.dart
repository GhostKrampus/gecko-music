// Gecko screens format (gecko.screens/1): every main screen of the app as
// data, drawn by the same block engine as players. A screens .gko holds
// one screens.json; a look .gko (gecko.look/1) recolours it.

import 'dart:convert';
import 'dart:io';

import '../player/blocks.dart';
import '../player/model.dart';
import '../packages/capabilities.dart';

const screensFormat = 'gecko.screens/1';
const lookFormat = 'gecko.look/1';

/// One screen: its blocks, an optional backdrop, and the library node it
/// shows (`data`, a template such as `library:{param.id}`), read as
/// `page.*`.
class ScreenDef {
  final String name;
  final String title;
  final Map<String, Object?> root;
  final Map<String, Object?>? background;
  final String? data;

  /// Draw the `bottom` block (navigation, mini player) under it.
  final bool bottom;

  /// How the screen arrives when opened: `zoom` (default), `slide`,
  /// `rise` or `fade`.
  final String transition;
  ScreenDef(this.name, this.title, this.root, this.background, this.data, this.bottom, [this.transition = 'zoom']);
}

/// A tab of the navigation bar.
class NavTab {
  final String screen;
  final String label;
  final String icon;
  NavTab(this.screen, this.label, this.icon);
}

class ScreensDoc {
  final String name;

  /// The block document all screens share: colours, styles, components,
  /// keyframes, settings and variants. Screens are built from it part by
  /// part.
  final PlayerDoc doc;
  final Map<String, ScreenDef> screens;
  final String start;
  final List<NavTab> tabs;
  final Map<String, Object?>? bottomRaw;

  /// Drawn behind every screen, and stays put while screens change (a
  /// living backdrop). Screens with their own `background` cover it.
  final Map<String, Object?>? backgroundRaw;

  /// The bottom block floats over the screens (they scroll under it)
  /// instead of sitting below them.
  final bool bottomFloats;
  final Map<String, Object?> raw;

  ScreensDoc._(this.name, this.doc, this.screens, this.start, this.tabs, this.bottomRaw, this.backgroundRaw, this.bottomFloats, this.raw);

  List<String> get warnings => doc.warnings;

  /// Parse screens.json. [look] colours and fonts (from a look package)
  /// win over the file's own.
  static ScreensDoc parse(String text, {Map<String, Object?> lookColors = const {}}) {
    if (text.length > PlayerLimits.maxFileBytes) throw PlayerError('screens.json is larger than 2 MB');
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException catch (e) {
      throw PlayerError('screens.json is not valid JSON: ${e.message} (offset ${e.offset})');
    }
    if (json is! Map<String, Object?>) throw PlayerError('screens.json must be an object');
    if (json['format'] != screensFormat) throw PlayerError('"format" must be "$screensFormat" (found ${jsonEncode(json['format'])})');
    final rawScreens = json['screens'];
    if (rawScreens is! Map || rawScreens.isEmpty) throw PlayerError('"screens" must name at least one screen');

    final screens = <String, ScreenDef>{};
    for (final e in rawScreens.entries) {
      final name = e.key.toString();
      final v = e.value;
      if (v is! Map || v['root'] is! Map) throw PlayerError('needs a "root" block', 'screens.$name');
      final m = v.cast<String, Object?>();
      screens[name] = ScreenDef(
        name,
        (m['title'] ?? name).toString(),
        (m['root'] as Map).cast<String, Object?>(),
        m['background'] is Map ? (m['background'] as Map).cast<String, Object?>() : null,
        m['data']?.toString(),
        m['bottom'] != false,
        (m['transition'] ?? 'zoom').toString(),
      );
    }
    final start = (json['start'] ?? screens.keys.first).toString();
    if (!screens.containsKey(start)) throw PlayerError('"start" names no screen ("$start")');
    final tabs = <NavTab>[];
    final rawTabs = json['tabs'];
    if (rawTabs is List) {
      for (final (i, t) in rawTabs.indexed) {
        if (t is! Map || !screens.containsKey(t['screen'])) throw PlayerError('must name a screen', 'tabs[$i]');
        tabs.add(NavTab(t['screen'].toString(), (t['label'] ?? t['screen']).toString(), (t['icon'] ?? 'circle').toString()));
      }
    }
    final bottom = json['bottom'] is Map ? (json['bottom'] as Map).cast<String, Object?>() : null;
    final backdrop = json['background'] is Map ? (json['background'] as Map).cast<String, Object?>() : null;

    // One block document for everything, so styles and components are
    // shared and every screen is checked when the file loads.
    final synthetic = <String, Object?>{
      for (final k in const ['name', 'author', 'description', 'colors', 'fonts', 'styles', 'components', 'keyframes', 'settings', 'variants'])
        if (json.containsKey(k)) k: json[k],
      'format': playerFormat,
      'colors': {...?(json['colors'] as Map?)?.cast<String, Object?>(), ...lookColors},
      'root': {
        'type': 'column',
        'children': [
          for (final s in screens.values) ...[s.root, ?s.background],
          ?bottom,
          ?backdrop,
        ],
      },
    };
    final doc = PlayerDoc.parse(jsonEncode(synthetic));
    return ScreensDoc._((json['name'] ?? 'Screens').toString(), doc, screens, start, tabs, bottom, backdrop, json['bottomFloats'] == true, json);
  }
}

/// A look: colours and fonts laid over the screens.
class LookDoc {
  final String name;
  final Map<String, Object?> colors;
  final Map<String, Object?> fonts;
  LookDoc(this.name, this.colors, this.fonts);

  static LookDoc parse(String text) {
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException catch (e) {
      throw PlayerError('look.json is not valid JSON: ${e.message}');
    }
    if (json is! Map || json['format'] != lookFormat) throw PlayerError('"format" must be "$lookFormat"');
    Map<String, Object?> m(Object? v) => v is Map ? v.cast<String, Object?>() : const {};
    return LookDoc((json['name'] ?? 'Look').toString(), m(json['colors']), m(json['fonts']));
  }
}

/// Read gko.json and check it declares [capability].
Future<Map<String, Object?>> readManifest(String dir, String capability) async {
  final f = File('$dir/gko.json');
  if (!await f.exists()) throw PlayerError('gko.json is missing');
  final Object? m;
  try {
    m = jsonDecode(await f.readAsString());
  } on FormatException catch (e) {
    throw PlayerError('gko.json is not valid JSON: ${e.message}');
  }
  if (m is! Map) throw PlayerError('gko.json must be an object');
  final caps = m['capabilities'];
  if (caps is! List || !caps.contains(capability)) throw PlayerError('gko.json must list the "$capability" capability');
  return m.cast<String, Object?>();
}

/// A screens package, with the look applied.
class ScreensPackage {
  final String dir;
  final String id;
  final String name;
  final String version;
  final ScreensDoc doc;

  /// Font name to file, from the screens package and then the look.
  final Map<String, String> fontFiles;
  final String? lookId;
  ScreensPackage._(this.dir, this.id, this.name, this.version, this.doc, this.fontFiles, this.lookId);

  static Future<ScreensPackage> load(String dir, {String? lookDir}) async {
    final m = await readManifest(dir, capScreens);
    final files = PlayerFiles(dir);
    final rel = (m['screens'] ?? 'screens.json').toString();
    final path = files.path(rel);
    if (path == null) throw PlayerError('$rel is missing');

    LookDoc? look;
    String? lookId;
    final fonts = <String, String>{};
    void addFonts(Object? raw, PlayerFiles from) {
      if (raw is! Map) return;
      raw.forEach((k, v) {
        final p = from.path(v.toString());
        if (p != null) fonts[k.toString()] = p;
      });
    }

    final text = await File(path).readAsString();
    final json = jsonDecode(text);
    addFonts(json is Map ? json['fonts'] : null, files);
    if (lookDir != null) {
      try {
        final lm = await readManifest(lookDir, capLook);
        final lf = PlayerFiles(lookDir);
        final lp = lf.path((lm['look'] ?? 'look.json').toString());
        if (lp != null) {
          look = LookDoc.parse(await File(lp).readAsString());
          lookId = lm['id']?.toString();
          addFonts(look.fonts, lf);
        }
      } on Object {
        // A broken look leaves the screens' own colours.
      }
    }
    final doc = ScreensDoc.parse(text, lookColors: look?.colors ?? const {});
    return ScreensPackage._(dir, (m['id'] ?? '').toString(), (m['name'] ?? doc.name).toString(), (m['version'] ?? '0').toString(), doc, fonts, lookId);
  }
}
