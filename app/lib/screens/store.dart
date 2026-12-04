// Which screens and look packages are installed, and which are in use.

import 'dart:io';

import '../packages/capabilities.dart';
import '../packages/local_store.dart';
import '../player/model.dart';
import 'model.dart';

export '../packages/local_store.dart' show Found;

const officialScreensId = 'app.gecko.screens';
const officialLookId = 'app.gecko.look';

class ScreensStore {
  static final _choices = JsonFileStore.support('screens/choices.json');
  static Future<Map<String, Object?>> _read() => _choices.read();

  /// The user's own packages, one folder each in `Android/data/app.gecko/files/screens/`.
  static Future<Directory?> userFolder() => userPackageFolder('screens');

  /// Installed packages with [capability], store ones first.
  static Future<List<Found>> find(String capability) => findPackages(capability, 'screens');

  static Found? _pick(List<Found> all, String? chosen, String official) =>
      all.where((f) => f.id == chosen).firstOrNull ?? all.where((f) => f.id == official).firstOrNull ?? all.firstOrNull;

  /// The screens package in use with its look, or null when none is
  /// installed (the app then shows its built-in recovery screen).
  static Future<ScreensPackage?> active() async {
    final c = await _read();
    final screens = _pick(await find(capScreens), c['screens'] as String?, officialScreensId);
    if (screens == null) return null;
    final look = c['look'] == 'none' ? null : _pick(await find(capLook), c['look'] as String?, officialLookId);
    return ScreensPackage.load(screens.dir, lookDir: look?.dir);
  }

  static Future<void> use({String? screens, String? look}) => _choices.update((c) {
        if (screens != null) c['screens'] = screens;
        if (look != null) c['look'] = look;
      });

  static Future<PlayerChoices> choices(String id) async => PlayerChoices.fromJson(((await _read())['settings'] as Map?)?[id]);

  static Future<void> saveChoices(String id, PlayerChoices choices) => _choices.update((c) {
        final all = (c['settings'] as Map?)?.cast<String, Object?>() ?? {};
        all[id] = choices.toJson();
        c['settings'] = all;
      });

  /// The player Now Playing opens, by package id.
  static Future<String?> player() async => (await _read())['player'] as String?;
  static Future<void> usePlayer(String id) => _choices.update((c) => c['player'] = id);
}
