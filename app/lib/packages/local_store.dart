// What the three package kinds kept on the phone (players, screens and
// looks, widgets) share: a JSON file of the user's choices, the unsigned
// folder people make their own packages in, and finding installed ones.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:path_provider/path_provider.dart';

import '../screens/model.dart' show readManifest;
import '../store/store.dart';

/// A JSON object kept in one file. A failed read is an empty object and a
/// failed write is logged: choices still apply until the app closes. Writes
/// run one at a time, so two quick changes can't undo each other.
class JsonFileStore {
  final Future<File> Function() _file;
  Future<void> _last = Future.value();

  JsonFileStore(this._file);

  /// A store at `path` under the app's private support folder.
  JsonFileStore.support(String path) : this(() async => File('${(await getApplicationSupportDirectory()).path}/$path'));

  Future<Map<String, Object?>> read() async {
    try {
      final f = await _file();
      if (!await f.exists()) return {};
      final j = jsonDecode(await f.readAsString());
      return j is Map ? j.cast() : {};
    } on Object catch (e) {
      debugPrint('could not read saved choices: $e');
      return {};
    }
  }

  /// Read, change with [edit] and write back, after any earlier update.
  Future<void> update(void Function(Map<String, Object?> all) edit) {
    final next = _last.then((_) async {
      final all = await read();
      edit(all);
      try {
        final f = await _file();
        await f.create(recursive: true);
        await f.writeAsString(jsonEncode(all));
      } on Object catch (e) {
        debugPrint('could not save choices: $e');
      }
    });
    _last = next;
    return next;
  }
}

/// The user's own packages of one kind, one folder each in
/// `Android/data/app.gecko/files/<name>/` (visible over USB and in file
/// managers), or null where there is no such storage.
///
/// Unsigned: anything loaded from here must stay data only (see
/// docs/packages.md, "Trust tiers"); never load code from it.
Future<Directory?> userPackageFolder(String name) async {
  try {
    final ext = await getExternalStorageDirectory();
    if (ext == null) return null;
    final d = Directory('${ext.path}/$name');
    if (!await d.exists()) await d.create(recursive: true);
    return d;
  } on Object {
    return null;
  }
}

/// A package of one kind found on the phone.
class Found {
  final String id;
  final String name;
  final String dir;

  /// "store" (installed, signed) or "folder" (the user's own).
  final String origin;
  const Found(this.id, this.name, this.dir, this.origin);
}

/// Installed packages with [capability]: from the store first, then the
/// user's own [folder] (see [userPackageFolder]).
Future<List<Found>> findPackages(String capability, String folder) async {
  final out = <Found>[];
  try {
    for (final p in await GkoStore.installed()) {
      if (p.capabilities.contains(capability)) out.add(Found(p.id, p.name, p.dir, 'store'));
    }
  } on Object {
    // The core isn't running (tests); only folder packages show.
  }
  final user = await userPackageFolder(folder);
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
