// A package's settings, actions and login, as its gko.json declares them.
// The app draws the settings page from this (see settings_page.dart).

import 'dart:convert';
import 'dart:io';

/// One setting.
class SettingField {
  final String id;

  /// text, url, password, toggle, select, number.
  final String type;
  final String label;
  final String? help;
  final String? placeholder;

  /// Kept in the phone's keystore, never in files.
  final bool secret;
  final bool required;
  final Object? defaultValue;
  final List<(String value, String label)> options;
  final double? min, max;

  const SettingField({
    required this.id,
    required this.type,
    required this.label,
    this.help,
    this.placeholder,
    this.secret = false,
    this.required = false,
    this.defaultValue,
    this.options = const [],
    this.min,
    this.max,
  });

  static SettingField? fromJson(Object? j) {
    if (j is! Map) return null;
    final id = j['id'];
    if (id is! String || id.isEmpty) return null;
    final type = (j['type'] ?? 'text').toString();
    return SettingField(
      id: id,
      type: type,
      label: (j['label'] ?? id).toString(),
      help: j['help']?.toString(),
      placeholder: j['placeholder']?.toString(),
      secret: j['secret'] == true || type == 'password',
      required: j['required'] == true,
      defaultValue: j['default'],
      options: [
        for (final o in (j['options'] as List? ?? const []))
          if (o is Map) ('${o['value']}', '${o['label'] ?? o['value']}') else ('$o', '$o'),
      ],
      min: (j['min'] as num?)?.toDouble(),
      max: (j['max'] as num?)?.toDouble(),
    );
  }
}

/// A button on the settings page ("Test connection", "Sync library").
class PackageAction {
  final String id, label;
  const PackageAction(this.id, this.label);
}

/// What a package declares about itself.
class PackageManifest {
  final String id, name, version, description, dir;
  final List<String> capabilities, permissions;
  final List<SettingField> settings;
  final List<PackageAction> actions;

  /// "browser" for OAuth in a browser tab, or null.
  final String? login;
  final bool native;

  const PackageManifest({
    required this.id,
    required this.name,
    required this.version,
    required this.description,
    required this.dir,
    this.capabilities = const [],
    this.permissions = const [],
    this.settings = const [],
    this.actions = const [],
    this.login,
    this.native = false,
  });

  bool can(String capability) => capabilities.contains(capability);
  bool get hasSettings => settings.isNotEmpty || actions.isNotEmpty || login != null;
  Set<String> get secretIds => {for (final s in settings) if (s.secret) s.id};

  static PackageManifest parse(String text, String dir) {
    final j = jsonDecode(text);
    if (j is! Map) throw const FormatException('gko.json is not an object');
    final id = j['id'];
    if (id is! String) throw const FormatException('gko.json has no id');
    final login = j['login'];
    return PackageManifest(
      id: id,
      name: (j['name'] ?? id).toString(),
      version: (j['version'] ?? '0').toString(),
      description: (j['description'] ?? '').toString(),
      dir: dir,
      capabilities: [for (final c in (j['capabilities'] as List? ?? const [])) '$c'],
      permissions: [for (final c in (j['permissions'] as List? ?? const [])) '$c'],
      settings: [for (final s in (j['settings'] as List? ?? const [])) ?SettingField.fromJson(s)],
      actions: switch (j['actions']) {
        final Map m => [for (final e in m.entries) PackageAction('${e.key}', '${e.value}')],
        final List l => [for (final a in l) if (a is Map) PackageAction('${a['id']}', '${a['label'] ?? a['id']}')],
        _ => const [],
      },
      login: login is Map ? login['type']?.toString() : (login is String ? login : null),
      native: j['native'] is Map && (j['native'] as Map).isNotEmpty,
    );
  }

  static Future<PackageManifest?> load(String dir) async {
    final f = File('$dir/gko.json');
    if (!await f.exists()) return null;
    try {
      return parse(await f.readAsString(), dir);
    } catch (_) {
      return null;
    }
  }
}
