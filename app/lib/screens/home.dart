// What the app opens to: the installed screens package, or a small
// built-in home that sets Gecko up when none is installed (and stays as
// the recovery screen if a package breaks).

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../library_screen.dart' show LibraryScreen;
import '../player/model.dart';
import '../player/screen.dart';
import '../shell/android_auto_card.dart';
import '../src/rust/api/core.dart' as core;
import '../src/rust/api/library.dart' as lib;
import '../store/store.dart';
import '../store/store_screen.dart';
import 'data.dart';
import 'host.dart';
import 'model.dart';
import 'scanner.dart';
import 'store.dart';

/// The packages "Set up Gecko" installs, in order.
const recommendedPackages = [officialScreensId, officialLookId, localLibraryId, 'app.gecko.player-signal'];

class GeckoHome extends StatefulWidget {
  /// Opens the developer screen (output panel, test tones, spikes).
  final WidgetBuilder? debug;
  const GeckoHome({super.key, this.debug});

  @override
  State<GeckoHome> createState() => _GeckoHomeState();
}

class _GeckoHomeState extends State<GeckoHome> {
  ScreensPackage? _pkg;
  CoreScreenData? _data;
  String? _error;
  bool _loading = true;
  int _gen = 0;

  @override
  void initState() {
    super.initState();
    _start();
  }

  Future<void> _start() async {
    try {
      final dir = await getApplicationSupportDirectory();
      await core.startCore(dataDir: '${dir.path}/core');
      _data = CoreScreenData();
      await _data!.ready();
    } on Object catch (e) {
      _error = 'The core did not start: $e';
    }
    await _reload();
  }

  Future<void> _reload() async {
    setState(() => _loading = true);
    ScreensPackage? pkg;
    String? error;
    try {
      pkg = await ScreensStore.active();
    } on PlayerError catch (e) {
      error = 'The screens package has a mistake, so Gecko opened its built-in home.\n$e';
    } on Object catch (e) {
      error = 'Could not open the screens package: $e';
    }
    if (!mounted) return;
    setState(() {
      _pkg = pkg;
      _error = error ?? _error;
      _loading = false;
      _gen++;
    });
  }

  Future<Map<String, Object?>> _facts() async {
    final scanner = LibraryScanner.instance;
    final out = <String, Object?>{
      'scanning': scanner.scanning,
      'scanStatus': scanner.status,
    };
    try {
      final c = await lib.libraryCounts();
      out['library.tracks'] = c.tracks.toInt();
      out['library.albums'] = c.albums.toInt();
      out['library.artists'] = c.artists.toInt();
      out['library.hires'] = c.hires.toInt();
      out['library.empty'] = c.tracks == BigInt.zero;
    } on Object {
      out['library.empty'] = true;
    }
    out['hasLocalLibrary'] = await GkoStore.find(localLibraryId) != null;
    return out;
  }

  Future<bool> _play(String verb, String arg) async {
    try {
      switch (verb) {
        case 'playNode':
          final at = arg.lastIndexOf('@');
          final node = at < 0 ? arg : arg.substring(0, at);
          final start = at < 0 ? 0 : int.tryParse(arg.substring(at + 1)) ?? 0;
          await lib.libraryPlay(nodeId: node, start: start);
        case 'shuffleNode':
          await lib.libraryShuffle(nodeId: arg.isEmpty ? 'tracks' : arg);
        case 'playQueue':
          await core.playIndex(index: int.tryParse(arg) ?? 0);
        default:
          return false;
      }
    } on Object catch (e) {
      _toast('Could not play: $e');
    }
    return true;
  }

  void _toast(String text) {
    if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  Future<void> _push(Widget page) => Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => page));

  /// Now Playing: the player chosen for it, else the first one installed.
  Future<void> _openPlayer() async {
    final entries = (await PlayerStore.list()).where((e) => e.package != null).toList();
    if (entries.isEmpty) {
      await _push(const PlayerPicker());
      return;
    }
    final chosen = await ScreensStore.player();
    final entry = entries.where((e) => e.package!.id == chosen).firstOrNull ?? entries.first;
    await _push(PlayerScreen(package: entry.package!, source: CoreSource.new));
  }

  Future<bool> _app(String verb, String arg) async {
    switch (verb) {
      case 'player' || 'nowPlaying':
        await _openPlayer();
      case 'players':
        await _push(const PlayerPicker());
      case 'store':
        await _push(StoreScreen(kind: arg.isEmpty ? null : arg));
        await _reload();
      case 'scan':
        unawaited(_scan());
      case 'looks':
        await _chooseLook();
      case 'setup':
        await _setup();
      case 'debug':
        if (widget.debug != null) await _push(Builder(builder: widget.debug!));
      case 'libraryClassic':
        await _push(const LibraryScreen());
      default:
        return false;
    }
    return true;
  }

  Future<void> _scan() async {
    final s = LibraryScanner.instance;
    await s.scan();
    if (s.needsPackage && mounted) {
      ScaffoldMessenger.of(context).showSnackBar(SnackBar(
        content: const Text('Scanning uses the Local Library package.'),
        action: SnackBarAction(label: 'Get it', onPressed: () => _app('store', 'Library')),
      ));
    } else if (s.status.isNotEmpty) {
      _toast(s.status);
    }
  }

  // ------------------------------------------------------------ setup

  String _setupStatus = '';
  bool _settingUp = false;

  /// Install the recommended packages that aren't installed yet, then scan.
  Future<void> _setup() async {
    if (_settingUp) return;
    setState(() {
      _settingUp = true;
      _setupStatus = 'Reading the store…';
    });
    try {
      final index = await GkoStore.fetchIndex();
      for (final id in recommendedPackages) {
        if (await GkoStore.find(id) != null) continue;
        final e = index.where((x) => x.id == id).firstOrNull;
        if (e == null) continue;
        setState(() => _setupStatus = 'Installing ${e.name}…');
        await GkoStore.install(e);
      }
      setState(() => _setupStatus = 'Done');
      await _reload();
      unawaited(_scan());
    } on Object catch (e) {
      setState(() => _setupStatus = 'Setup stopped: $e');
    } finally {
      if (mounted) setState(() => _settingUp = false);
    }
  }

  Future<void> _chooseLook() async {
    final screens = await ScreensStore.find('ui.screens');
    final looks = await ScreensStore.find('ui.look');
    if (!mounted) return;
    await showModalBottomSheet<void>(
      context: context,
      showDragHandle: true,
      builder: (context) => ListView(shrinkWrap: true, children: [
        const ListTile(title: Text('Screens')),
        for (final s in screens)
          ListTile(
            leading: Icon(s.id == _pkg?.id ? Icons.radio_button_checked : Icons.radio_button_off),
            title: Text(s.name),
            subtitle: Text(s.origin == 'folder' ? 'Your own · ${s.dir}' : s.id),
            onTap: () async {
              Navigator.pop(context);
              await ScreensStore.use(screens: s.id);
              await _reload();
            },
          ),
        const ListTile(title: Text('Look')),
        ListTile(
          leading: Icon(_pkg?.lookId == null ? Icons.radio_button_checked : Icons.radio_button_off),
          title: const Text('The screens\' own colours'),
          onTap: () async {
            Navigator.pop(context);
            await ScreensStore.use(look: 'none');
            await _reload();
          },
        ),
        for (final l in looks)
          ListTile(
            leading: Icon(l.id == _pkg?.lookId ? Icons.radio_button_checked : Icons.radio_button_off),
            title: Text(l.name),
            onTap: () async {
              Navigator.pop(context);
              await ScreensStore.use(look: l.id);
              await _reload();
            },
          ),
        ListTile(
          leading: const Icon(Icons.storefront_outlined),
          title: const Text('More in the store'),
          onTap: () {
            Navigator.pop(context);
            _app('store', 'Screens');
          },
        ),
      ]),
    );
  }

  @override
  void dispose() {
    _data?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final pkg = _pkg, data = _data;
    if (_loading && pkg == null) {
      return const Scaffold(backgroundColor: Color(0xFF0B0D0C), body: Center(child: CircularProgressIndicator()));
    }
    if (pkg != null && data != null) {
      return ScreensView(
        key: ValueKey('${pkg.id}/${pkg.lookId}/$_gen'),
        package: pkg,
        source: CoreSource.new,
        data: data,
        facts: _facts,
        onAction: _app,
        onPlay: _play,
      );
    }
    return _RecoveryHome(
      error: _error,
      settingUp: _settingUp,
      setupStatus: _setupStatus,
      onAction: (verb) => _app(verb, ''),
    );
  }
}

/// Built in, so the app always works: set up, the store, players, the
/// classic library list and the developer screen.
class _RecoveryHome extends StatelessWidget {
  final String? error;
  final bool settingUp;
  final String setupStatus;
  final void Function(String verb) onAction;
  const _RecoveryHome({required this.error, required this.settingUp, required this.setupStatus, required this.onAction});

  @override
  Widget build(BuildContext context) {
    const lime = Color(0xFFC8F25A);
    final text = Theme.of(context).textTheme;
    return Scaffold(
      backgroundColor: const Color(0xFF0B0D0C),
      body: SafeArea(
        child: ListView(padding: const EdgeInsets.all(20), children: [
          const AndroidAutoCard(),
          Text('Gecko', style: text.displaySmall?.copyWith(fontWeight: FontWeight.w700, color: const Color(0xFFECEFEA))),
          const SizedBox(height: 6),
          Text('The player for audiophiles. Everything beyond playback is a package you choose.', style: text.bodyLarge?.copyWith(color: const Color(0xFFA9B1A7))),
          const SizedBox(height: 24),
          if (error != null)
            Card(
              color: const Color(0xFF2A1414),
              child: Padding(padding: const EdgeInsets.all(14), child: Text(error!, style: const TextStyle(color: Color(0xFFFFB4AB), fontSize: 13))),
            ),
          Card(
            color: const Color(0xFF121513),
            child: Padding(
              padding: const EdgeInsets.all(18),
              child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
                Text('Set up Gecko', style: text.titleLarge?.copyWith(color: const Color(0xFFECEFEA))),
                const SizedBox(height: 6),
                const Text(
                  'Installs the Gecko screens and look, Local Library to find the music on this phone, and the Signal player. '
                  'You can swap any of them later.',
                  style: TextStyle(color: Color(0xFFA9B1A7)),
                ),
                const SizedBox(height: 14),
                Row(children: [
                  FilledButton(
                    style: FilledButton.styleFrom(backgroundColor: lime, foregroundColor: const Color(0xFF0B0D0C)),
                    onPressed: settingUp || trustedKeys.isEmpty ? null : () => onAction('setup'),
                    child: Text(settingUp ? 'Setting up…' : 'Set up in one tap'),
                  ),
                  const SizedBox(width: 12),
                  if (settingUp) const SizedBox.square(dimension: 18, child: CircularProgressIndicator(strokeWidth: 2)),
                ]),
                if (setupStatus.isNotEmpty) Padding(padding: const EdgeInsets.only(top: 10), child: Text(setupStatus, style: const TextStyle(color: Color(0xFF6E766D)))),
                if (trustedKeys.isEmpty)
                  const Padding(
                    padding: EdgeInsets.only(top: 10),
                    child: Text('This build has no signing key, so it can\'t install packages. Use a CI build.', style: TextStyle(color: Color(0xFFFFB454))),
                  ),
              ]),
            ),
          ),
          const SizedBox(height: 8),
          for (final (icon, title, verb) in const [
            (Icons.storefront_outlined, 'Store', 'store'),
            (Icons.graphic_eq, 'Players', 'players'),
            (Icons.library_music_outlined, 'Library list', 'libraryClassic'),
            (Icons.tune, 'Output and developer tools', 'debug'),
          ])
            ListTile(
              leading: Icon(icon, color: const Color(0xFFA9B1A7)),
              title: Text(title, style: const TextStyle(color: Color(0xFFECEFEA))),
              onTap: () => onAction(verb),
            ),
        ]),
      ),
    );
  }
}
