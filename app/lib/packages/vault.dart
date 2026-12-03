// Secrets (passwords, tokens) for packages, kept by Android's keystore:
// encrypted with a key that never leaves the phone's secure hardware.

import 'package:flutter/services.dart';

class SecretVault {
  static const _channel = MethodChannel('app.gecko/secrets');

  /// Used where the platform has no keystore (tests, desktop debug).
  static final Map<String, String> _memory = {};

  static String _key(String package, String id) => '$package/$id';

  static Future<String?> read(String package, String id) async {
    try {
      return await _channel.invokeMethod<String>('read', {'key': _key(package, id)});
    } on MissingPluginException {
      return _memory[_key(package, id)];
    }
  }

  static Future<void> write(String package, String id, String? value) async {
    final key = _key(package, id);
    try {
      if (value == null || value.isEmpty) {
        await _channel.invokeMethod('delete', {'key': key});
      } else {
        await _channel.invokeMethod('write', {'key': key, 'value': value});
      }
    } on MissingPluginException {
      if (value == null || value.isEmpty) {
        _memory.remove(key);
      } else {
        _memory[key] = value;
      }
    }
  }

  /// Forget every secret of [package] (on removal or logout).
  static Future<void> clear(String package) async {
    try {
      await _channel.invokeMethod('clear', {'prefix': '$package/'});
    } on MissingPluginException {
      _memory.removeWhere((k, _) => k.startsWith('$package/'));
    }
  }
}
