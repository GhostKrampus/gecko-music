// Scanning the phone's music with the Local Library package, shared by
// every screen that offers a rescan.

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../src/rust/api/library.dart' as lib;
import '../store/store.dart';

const localLibraryId = 'app.gecko.local-library';

class LibraryScanner extends ChangeNotifier {
  LibraryScanner._();
  static final LibraryScanner instance = LibraryScanner._();
  static const _shell = MethodChannel('app.gecko/shell');

  bool scanning = false;

  /// What the last scan did, or why it couldn't run.
  String status = '';

  /// The scan stopped because Local Library isn't installed.
  bool needsPackage = false;

  void _set(String s) {
    status = s;
    notifyListeners();
  }

  Future<void> scan() async {
    if (scanning) return;
    scanning = true;
    needsPackage = false;
    _set('Asking for access to music…');
    try {
      final granted = await _shell.invokeMethod<bool>('requestAudioPermission') ?? false;
      if (!granted) {
        _set('Gecko needs access to your music files to scan them.');
        return;
      }
      final pkg = await GkoStore.find(localLibraryId);
      if (pkg == null) {
        needsPackage = true;
        _set('Install Local Library from the Store to scan this phone.');
        return;
      }
      final roots = (await _shell.invokeListMethod<String>('storageRoots')) ?? const [];
      _set('Scanning…');
      final s = await lib.libraryScan(packageDir: pkg.dir, officialKeyHex: trustedKeys, roots: roots);
      _set('${s.tracks} tracks · ${s.added} new, ${s.updated} changed, ${s.removed} removed');
    } on Object catch (e) {
      _set('Scan failed: $e');
    } finally {
      scanning = false;
      notifyListeners();
    }
  }
}
