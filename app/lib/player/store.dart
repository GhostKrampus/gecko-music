// Which players are installed and what the user chose for each.

import 'dart:io';

import '../packages/capabilities.dart';
import '../packages/local_store.dart';
import 'model.dart';
import 'screen.dart' show PlayerEntry, PlayerPackage;
import '../store/store.dart';

class PlayerStore {
  static final _choices = JsonFileStore.support('players/choices.json');

  /// The folder people drop their own players into.
  static Future<Directory?> userFolder() => userPackageFolder('players');

  static Future<List<PlayerEntry>> list() async {
    final entries = <PlayerEntry>[];
    Future<void> add(String dir, String origin) async {
      try {
        entries.add(PlayerEntry(dir, origin, await PlayerPackage.load(dir, origin: origin), null));
      } on PlayerError catch (e) {
        entries.add(PlayerEntry(dir, origin, null, '$e'));
      } on Object catch (e) {
        entries.add(PlayerEntry(dir, origin, null, 'Could not load: $e'));
      }
    }

    // Players installed from the store (signed).
    try {
      for (final p in await GkoStore.installed()) {
        if (p.capabilities.contains(capPlayer)) await add(p.dir, 'store');
      }
    } on Object {
      // The core isn't running (tests); only folder players show.
    }
    // Every folder in the user's own, so a player with a mistake shows
    // what is wrong instead of disappearing.
    final user = await userFolder();
    if (user != null) {
      for (final d in user.listSync().whereType<Directory>()) {
        await add(d.path, 'folder');
      }
    }
    return entries;
  }

  static Future<PlayerChoices> choices(String id) async => PlayerChoices.fromJson((await _choices.read())[id]);

  static Future<void> saveChoices(String id, PlayerChoices c) => _choices.update((all) => all[id] = c.toJson());
}
