// The .gko marketplace: the index of official packages, downloads, and
// what is installed. Rust checks every signature before installing.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:path_provider/path_provider.dart';

import '../src/rust/api/store.dart' as rs;
import '../packages/capabilities.dart';

/// Public key official packages are signed with, set by CI with
/// `--dart-define=GKO_OFFICIAL_KEY=<hex>`.
const officialKey = String.fromEnvironment('GKO_OFFICIAL_KEY');

/// The per-build key for the spike packages (and for official packages when
/// CI has no stable key).
const spikeKey = String.fromEnvironment('GKO_SPIKE_KEY');

/// Where the marketplace index lives.
const indexUrl = String.fromEnvironment(
  'GKO_INDEX_URL',
  defaultValue: 'https://raw.githubusercontent.com/GhostKrampus/gecko-music/store/index.json',
);

/// Keys whose packages install, comma separated.
String get trustedKeys => [officialKey, spikeKey].where((k) => k.isNotEmpty).toSet().join(',');

/// One package in the marketplace index.
class StoreEntry {
  final String id, name, version, description, url, file;
  final String? author;
  final List<String> capabilities;
  final int size;
  StoreEntry({
    required this.id,
    required this.name,
    required this.version,
    required this.description,
    required this.url,
    required this.file,
    required this.capabilities,
    required this.size,
    this.author,
  });

  static StoreEntry? fromJson(Object? j) {
    if (j is! Map) return null;
    final id = j['id'], url = j['url'];
    if (id is! String || url is! String) return null;
    return StoreEntry(
      id: id,
      name: (j['name'] ?? id).toString(),
      version: (j['version'] ?? '0').toString(),
      description: (j['description'] ?? '').toString(),
      url: url,
      file: (j['file'] ?? '$id.gko').toString(),
      capabilities: [for (final c in (j['capabilities'] as List? ?? const [])) '$c'],
      size: (j['size'] as num?)?.toInt() ?? 0,
      author: j['author']?.toString(),
    );
  }

  /// What kind of package it is, for grouping.
  String get kind {
    if (capabilities.contains(capPlayer)) return 'Players';
    if (capabilities.contains(capScreens) || capabilities.contains(capLook)) return 'Screens';
    if (capabilities.contains(capWidget)) return 'Widgets';
    if (capabilities.any((c) => c.startsWith('library'))) return 'Library';
    if (capabilities.any((c) => c.startsWith('source') || c.startsWith('catalog'))) return 'Sources';
    if (capabilities.any((c) => c.startsWith('lyrics'))) return 'Lyrics';
    return 'Other';
  }
}

/// Compare dotted versions numerically (`1.10.0` > `1.9.2`).
int compareVersions(String a, String b) {
  List<int> parts(String v) => v.split(RegExp(r'[.+-]')).map((p) => int.tryParse(p) ?? 0).toList();
  final x = parts(a), y = parts(b);
  for (var i = 0; i < x.length || i < y.length; i++) {
    final d = (i < x.length ? x[i] : 0) - (i < y.length ? y[i] : 0);
    if (d != 0) return d.sign;
  }
  return 0;
}

class GkoStore {
  static const _maxDownload = 256 * 1024 * 1024;

  /// The marketplace's packages.
  static Future<List<StoreEntry>> fetchIndex({String url = indexUrl}) async {
    final text = utf8.decode(await _get(Uri.parse(url), 4 * 1024 * 1024));
    final j = jsonDecode(text);
    if (j is! Map || j['packages'] is! List) throw const FormatException('Not a .gko index');
    return [for (final p in j['packages'] as List) ?StoreEntry.fromJson(p)];
  }

  static Future<List<int>> _get(Uri uri, int max) async {
    final client = HttpClient()..connectionTimeout = const Duration(seconds: 20);
    try {
      final req = await client.getUrl(uri);
      final res = await req.close();
      if (res.statusCode != 200) throw HttpException('HTTP ${res.statusCode}', uri: uri);
      final out = <int>[];
      await for (final chunk in res) {
        out.addAll(chunk);
        if (out.length > max) throw HttpException('Download is too large', uri: uri);
      }
      return out;
    } finally {
      client.close(force: true);
    }
  }

  /// Download and install [e]. Rust refuses it unless an official key
  /// signed it.
  static Future<rs.StorePackage> install(StoreEntry e) async {
    final bytes = await _get(Uri.parse(e.url), _maxDownload);
    if (e.size > 0 && bytes.length != e.size) throw const FormatException('Download was cut short; try again');
    final tmp = await getTemporaryDirectory();
    final f = File('${tmp.path}/dl-${DateTime.now().microsecondsSinceEpoch}.gko');
    await f.writeAsBytes(bytes, flush: true);
    try {
      return await installFile(f.path);
    } finally {
      if (await f.exists()) await f.delete();
    }
  }

  static Future<rs.StorePackage> installFile(String path) => rs.storeInstall(file: path, trustedKeys: trustedKeys);

  static Future<List<rs.StorePackage>> installed() async {
    if (trustedKeys.isEmpty) return const [];
    return rs.storeInstalled(trustedKeys: trustedKeys);
  }

  static Future<void> remove(String id) => rs.storeRemove(id: id);

  /// The installed package with [id], if any.
  static Future<rs.StorePackage?> find(String id) async {
    for (final p in await installed()) {
      if (p.id == id) return p;
    }
    return null;
  }
}
