// What the app opens to: the installed screens package, or a small
// built-in home that sets Gecko up when none is installed (and stays as
// the recovery screen if a package breaks).

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../library_screen.dart' show LibraryScreen;
import '../packages/packages.dart';
import '../packages/services.dart';
import '../player/lyrics.dart';
import '../player/model.dart';
import '../player/screen.dart';
import '../player/store.dart';
import '../shell/android_auto_card.dart';
import '../src/rust/api/core.dart' as core;
import '../src/rust/api/library.dart' as lib;
import '../store/store.dart';
import '../store/store_screen.dart';
import '../ui/theme.dart';
import 'data.dart';
import 'host.dart';
import 'model.dart';
import 'scanner.dart';
import 'store.dart';
import '../packages/capabilities.dart';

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
      await core.startCore(dataDir: '${dir.path}/core', trustedKeys: trustedKeys);
      // Tell the core where packages are (the player asks them for their
      // streams), and let them supply lyrics.
      LyricsService.instance.fetcher = packageLyrics;
      unawaited(Packages.instance.refresh());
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
    final out = <String, Object?>{'scanning': scanner.scanning, 'scanStatus': scanner.status};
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
      ScaffoldMessenger.of(context).showSnackBar(
        SnackBar(
          content: const Text('Scanning uses the Local Library package.'),
          action: SnackBarAction(label: 'Get it', onPressed: () => _app('store', 'Library')),
        ),
      );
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
    final screens = await ScreensStore.find(capScreens);
    final looks = await ScreensStore.find(capLook);
    if (!mounted) return;
    await showModalBottomSheet<void>(
      context: context,
      showDragHandle: true,
      builder: (context) => ListView(
        shrinkWrap: true,
        children: [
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
        ],
      ),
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
      return const Scaffold(
        body: GeckoBackdrop(child: Center(child: CircularProgressIndicator())),
      );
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
    return RecoveryHome(error: _error, settingUp: _settingUp, setupStatus: _setupStatus, onAction: (verb) => _app(verb, ''));
  }
}

/// Built in, so the app always works: set up, the store, players, the
/// classic library list and the developer screen.
class RecoveryHome extends StatelessWidget {
  final String? error;
  final bool settingUp;
  final String setupStatus;
  final void Function(String verb) onAction;
  const RecoveryHome({super.key, required this.error, required this.settingUp, required this.setupStatus, required this.onAction});

  @override
  Widget build(BuildContext context) {
    final text = Theme.of(context).textTheme;
    return Scaffold(
      body: GeckoBackdrop(
        child: SafeArea(
          child: ListView(
            padding: const EdgeInsets.fromLTRB(20, 28, 20, 28),
            children: [
              const AndroidAutoCard(),
              Row(
                children: [
                  Container(
                    width: 8,
                    height: 8,
                    decoration: const BoxDecoration(color: GeckoColors.iris, shape: BoxShape.circle),
                  ),
                  const SizedBox(width: 8),
                  const Text(
                    'WELCOME',
                    style: TextStyle(fontFamily: 'monospace', fontSize: 11, letterSpacing: 2.4, fontWeight: FontWeight.w700, color: GeckoColors.iris),
                  ),
                ],
              ),
              const SizedBox(height: 10),
              ShaderMask(
                blendMode: BlendMode.srcIn,
                shaderCallback: const LinearGradient(
                  colors: [GeckoColors.ink, GeckoColors.ink, GeckoColors.iris, GeckoColors.rose],
                  stops: [0, 0.4, 0.8, 1],
                ).createShader,
                child: Text('Gecko', style: text.displayLarge?.copyWith(fontSize: 64, height: 1, color: Colors.white)),
              ),
              const SizedBox(height: 12),
              Text(
                'The player for audiophiles. Bit-perfect at its core, and everything beyond playback is a package you choose.',
                style: text.bodyLarge?.copyWith(color: GeckoColors.inkSoft, height: 1.45),
              ),
              const SizedBox(height: 28),
              if (error != null) ...[
                GlassPanel(
                  padding: const EdgeInsets.all(14),
                  child: Text(error!, style: const TextStyle(color: GeckoColors.danger, fontSize: 13)),
                ),
                const SizedBox(height: 12),
              ],
              GlassPanel(
                padding: const EdgeInsets.all(22),
                radius: 30,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: [
                    Container(
                      width: 52,
                      height: 52,
                      decoration: BoxDecoration(gradient: GeckoColors.gradient, borderRadius: BorderRadius.circular(17)),
                      child: const Icon(Icons.auto_awesome_rounded, color: GeckoColors.onAccent, size: 26),
                    ),
                    const SizedBox(height: 16),
                    Text('Set up Gecko', style: text.headlineSmall),
                    const SizedBox(height: 8),
                    const Text(
                      'Installs the Gecko screens and look, Local Library to find the music on this phone, and the Signal player. '
                      'You can swap any of them later.',
                      style: TextStyle(color: GeckoColors.inkSoft, height: 1.45),
                    ),
                    const SizedBox(height: 20),
                    Row(
                      children: [
                        Flexible(
                          child: GradientButton(
                            label: settingUp ? 'Setting up…' : 'Set up in one tap',
                            icon: Icons.bolt_rounded,
                            onPressed: settingUp || trustedKeys.isEmpty ? null : () => onAction('setup'),
                          ),
                        ),
                        const SizedBox(width: 14),
                        if (settingUp) const SizedBox.square(dimension: 20, child: CircularProgressIndicator(strokeWidth: 2.5)),
                      ],
                    ),
                    if (setupStatus.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 12),
                        child: Text(
                          setupStatus,
                          style: const TextStyle(color: GeckoColors.muted, fontFamily: 'monospace', fontSize: 12),
                        ),
                      ),
                    if (trustedKeys.isEmpty)
                      const Padding(
                        padding: EdgeInsets.only(top: 12),
                        child: Text('This build has no signing key, so it can\'t install packages. Use a CI build.', style: TextStyle(color: GeckoColors.warn)),
                      ),
                  ],
                ),
              ),
              const SizedBox(height: 14),
              GlassPanel(
                padding: const EdgeInsets.symmetric(vertical: 6),
                child: Column(
                  children: [
                    for (final (icon, title, verb) in const [
                      (Icons.storefront_rounded, 'Store', 'store'),
                      (Icons.graphic_eq_rounded, 'Players', 'players'),
                      (Icons.library_music_rounded, 'Library list', 'libraryClassic'),
                      (Icons.tune_rounded, 'Output and developer tools', 'debug'),
                    ])
                      ListTile(
                        leading: Icon(icon),
                        title: Text(title, style: const TextStyle(fontWeight: FontWeight.w600)),
                        trailing: const Icon(Icons.chevron_right_rounded, color: GeckoColors.muted),
                        onTap: () => onAction(verb),
                      ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
