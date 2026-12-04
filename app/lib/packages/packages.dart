// Installed packages at run time: their settings and logins, calls into
// native packages, and keeping the core told (so the player can ask a
// package for its streams).

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:path_provider/path_provider.dart';

import '../src/rust/api/packages.dart' as rs;
import '../store/store.dart';
import 'schema.dart';
import 'vault.dart';

/// A failed package call. [loginNeeded] means the person has to log in
/// (again) before it can work.
class PackageError implements Exception {
  final String message;
  final bool loginNeeded;
  final bool rateLimited;
  const PackageError(this.message, {this.loginNeeded = false, this.rateLimited = false});

  static PackageError from(Object e) {
    var m = e.toString();
    // "AnyhowException(login needed: Wrong user name or password)" → the reason.
    final inner = RegExp(r'^\w+Exception\((.*)\)$', dotAll: true).firstMatch(m);
    if (inner != null) m = inner.group(1)!;
    for (final (prefix, login, rate) in const [('login needed: ', true, false), ('rate limited: ', false, true), ('package error: ', false, false), ('bad input: ', false, false)]) {
      final i = m.indexOf(prefix);
      if (i >= 0) return PackageError(m.substring(i + prefix.length).trim(), loginNeeded: login, rateLimited: rate);
    }
    return PackageError(m);
  }

  @override
  String toString() => message;
}

class Packages extends ChangeNotifier {
  Packages._();
  static final Packages instance = Packages._();

  List<PackageManifest> _installed = const [];
  List<PackageManifest> get installed => _installed;

  Directory? _settingsDir;
  Future<Directory> _dir() async {
    final d = _settingsDir ??= Directory('${(await getApplicationSupportDirectory()).path}/package-settings');
    if (!await d.exists()) await d.create(recursive: true);
    return d;
  }

  /// Installed packages with [capability].
  List<PackageManifest> withCapability(String capability) => [for (final p in _installed) if (p.can(capability)) p];

  PackageManifest? byId(String id) => _installed.where((p) => p.id == id).firstOrNull;

  /// Read what's installed and tell the core about every native package.
  Future<void> refresh() async {
    final out = <PackageManifest>[];
    try {
      for (final p in await GkoStore.installed()) {
        final m = await PackageManifest.load(p.dir);
        if (m != null) out.add(m);
      }
    } catch (e) {
      debugPrint('packages: $e');
    }
    _installed = out;
    for (final p in out.where((p) => p.native)) {
      await register(p);
    }
    notifyListeners();
  }

  /// Settings without secrets, defaults filled in.
  Future<Map<String, Object?>> settings(PackageManifest p) async {
    final values = <String, Object?>{
      for (final f in p.settings)
        if (!f.secret && f.defaultValue != null) f.id: f.defaultValue,
    };
    final f = File('${(await _dir()).path}/${p.id}.json');
    if (await f.exists()) {
      try {
        final j = jsonDecode(await f.readAsString());
        if (j is Map) values.addAll(j.cast<String, Object?>());
      } catch (_) {}
    }
    return values;
  }

  /// Which secrets are set (never their values), for the settings page.
  Future<Set<String>> secretsSet(PackageManifest p) async {
    final out = <String>{};
    for (final id in {...p.secretIds, ..._extraSecrets(p)}) {
      if ((await SecretVault.read(p.id, id))?.isNotEmpty ?? false) out.add(id);
    }
    return out;
  }

  /// Values a package asked to keep that its manifest doesn't list
  /// (OAuth tokens): always secret.
  Set<String> _extraSecrets(PackageManifest p) => {'access_token', 'refresh_token', 'token', 'session', 'cookie'};

  /// The secrets that are set, with their values: handed to the core for
  /// this run only.
  Future<Map<String, Object?>> _secrets(PackageManifest p) async {
    final out = <String, Object?>{};
    for (final id in {...p.secretIds, ..._extraSecrets(p)}) {
      final v = await SecretVault.read(p.id, id);
      if (v != null && v.isNotEmpty) out[id] = v;
    }
    return out;
  }

  /// Save [values]; secrets go to the keystore. A secret left null keeps
  /// the one stored; an empty string clears it.
  Future<void> save(PackageManifest p, Map<String, Object?> values) async {
    final secrets = p.secretIds;
    final plain = await settings(p);
    for (final e in values.entries) {
      if (secrets.contains(e.key) || _extraSecrets(p).contains(e.key)) {
        if (e.value != null) await SecretVault.write(p.id, e.key, '${e.value}');
      } else {
        plain[e.key] = e.value;
      }
    }
    final f = File('${(await _dir()).path}/${p.id}.json');
    await f.writeAsString(jsonEncode(plain));
    if (p.native) await register(p);
    notifyListeners();
  }

  /// Keep what a call's answer asked to keep (`"store": {...}`).
  Future<void> keep(PackageManifest p, Object? answer) async {
    if (answer is Map && answer['store'] is Map) {
      await save(p, (answer['store'] as Map).cast<String, Object?>());
    }
  }

  Future<void> forget(PackageManifest p) async {
    await SecretVault.clear(p.id);
    final f = File('${(await _dir()).path}/${p.id}.json');
    if (await f.exists()) await f.delete();
    if (p.native) await register(p);
    notifyListeners();
  }

  /// Packages the core has been told about this run.
  final Set<String> _registered = {};

  Future<void> register(PackageManifest p) async {
    try {
      await rs.packageRegister(
        id: p.id,
        dir: p.dir,
        trustedKeys: trustedKeys,
        settingsJson: jsonEncode(await settings(p)),
        secretsJson: jsonEncode(await _secrets(p)),
      );
      _registered.add(p.id);
    } catch (e) {
      debugPrint('packages: could not register ${p.id}: $e');
    }
  }

  /// Call [method] on a native package. Throws [PackageError].
  Future<Object?> call(PackageManifest p, String method, [Map<String, Object?> input = const {}]) async {
    if (!p.native) throw PackageError('${p.name} has no native code');
    // The core adds the package's settings to every call.
    if (!_registered.contains(p.id)) await register(p);
    try {
      final out = await rs.packageCall(
        dir: p.dir,
        trustedKeys: trustedKeys,
        method: method,
        inputJson: jsonEncode(input),
      );
      final answer = jsonDecode(out);
      await keep(p, answer);
      return answer;
    } catch (e) {
      if (e is PackageError) rethrow;
      throw PackageError.from(e);
    }
  }

  /// Sync a `library.source` package into the library.
  Future<rs.SyncSummary> sync(PackageManifest p, {Map<String, Object?> extra = const {}}) async {
    await register(p);
    try {
      return await rs.sourceSync(dir: p.dir, trustedKeys: trustedKeys, extraJson: jsonEncode(extra));
    } catch (e) {
      throw PackageError.from(e);
    }
  }

  /// OAuth in a browser tab: `login_start`, the browser, `login_finish`.
  /// Returns the account name to show.
  Future<String?> login(PackageManifest p) async {
    final redirect = 'gecko://auth/${p.id}';
    final start = await call(p, 'login_start', {'redirect_uri': redirect});
    if (start is! Map || start['url'] is! String) throw const PackageError('The package did not start a login');
    final callback = await _browser.invokeMethod<String>('login', {'url': start['url'], 'redirect': redirect});
    if (callback == null) throw const PackageError('Login was cancelled');
    final done = await call(p, 'login_finish', {'redirect_uri': redirect, 'callback_url': callback, 'state': start['state']});
    final account = done is Map ? done['account']?.toString() : null;
    if (account != null) await save(p, {'account': account});
    return account;
  }

  Future<void> logout(PackageManifest p) async {
    try {
      await call(p, 'logout');
    } catch (_) {}
    await forget(p);
  }

  static const _browser = MethodChannel('app.gecko/auth');
}
