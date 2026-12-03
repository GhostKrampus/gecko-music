// Which screens and look packages are installed, and which are in use.

import 'dart:convert';
import 'dart:io';

import 'package:path_provider/path_provider.dart';

import '../player/model.dart';
import '../store/store.dart';
import 'model.dart';

const officialScreensId = 'app.gecko.screens';
const officialLookId = 'app.gecko.look';

/// A package of one kind found on the phone.
class Found {
  final String id;
  final String name;
  final String dir;

  /// "store" (installed, signed) or "folder" (the user's own).
  final String origin;
  Found(this.id, this.name, this.dir, this.origin);
}

class ScreensStore {
  static Future<File> _file() async => File('${(await getApplicationSupportDirectory()).path}/screens/choices.json');

  static Future<Map<String, Object?>> _read() async {
    try {
      final f = await _file();
      if (!await f.exists()) return {};
      final j = jsonDecode(await f.readAsString());
      return j is Map ? j.cast() : {};
    } on Object {
      return {};
    }
  }

  static Future<void> _write(Map<String, Object?> all) async {
    try {
      final f = await _file();
      await f.create(recursive: true);
      await f.writeAsString(jsonEncode(all));
    } on Object {
      // Not saved; it still applies until the app closes.
    }
  }

  /// The user's own packages, one folder each in `Android/data/app.gecko/files/screens/`.
  static Future<Directory?> userFolder() async {
    try {
      final ext = await getExternalStorageDirectory();
      if (ext == null) return null;
      final d = Directory('${ext.path}/screens');
      if (!await d.exists()) await d.create(recursive: true);
      return d;
    } on Object {
      return null;
    }
  }

  /// Installed packages with [capability], store ones first.
  static Future<List<Found>> find(String capability) async {
    final out = <Found>[];
    try {
      for (final p in await GkoStore.installed()) {
        if (p.capabilities.contains(capability)) out.add(Found(p.id, p.name, p.dir, 'store'));
      }
    } on Object {
      // The core isn't running (tests).
    }
    final user = await userFolder();
    if (user != null) {
      for (final d in user.listSync().whereType<Directory>()) {
        try {
          final m = await readManifest(d.path, capability);
          out.add(Found((m['id'] ?? d.path).toString(), (m['name'] ?? d.path.split('/').last).toString(), d.path, 'folder'));
        } on Object {
          // Not this kind of package.
        }
      }
    }
    return out;
  }

  static Found? _pick(List<Found> all, String? chosen, String official) =>
      all.where((f) => f.id == chosen).firstOrNull ?? all.where((f) => f.id == official).firstOrNull ?? all.firstOrNull;

  /// The screens package in use with its look, or null when none is
  /// installed (the app then shows its built-in recovery screen).
  static Future<ScreensPackage?> active() async {
    final c = await _read();
    final screens = _pick(await find('ui.screens'), c['screens'] as String?, officialScreensId);
    if (screens == null) return null;
    final look = c['look'] == 'none' ? null : _pick(await find('ui.look'), c['look'] as String?, officialLookId);
    return ScreensPackage.load(screens.dir, lookDir: look?.dir);
  }

  static Future<void> use({String? screens, String? look}) async {
    final c = await _read();
    if (screens != null) c['screens'] = screens;
    if (look != null) c['look'] = look;
    await _write(c);
  }

  static Future<PlayerChoices> choices(String id) async => PlayerChoices.fromJson(((await _read())['settings'] as Map?)?[id]);

  static Future<void> saveChoices(String id, PlayerChoices choices) async {
    final c = await _read();
    final all = (c['settings'] as Map?)?.cast<String, Object?>() ?? {};
    all[id] = choices.toJson();
    c['settings'] = all;
    await _write(c);
  }

  /// The player Now Playing opens, by package id.
  static Future<String?> player() async => (await _read())['player'] as String?;
  static Future<void> usePlayer(String id) async {
    final c = await _read();
    c['player'] = id;
    await _write(c);
  }
}
