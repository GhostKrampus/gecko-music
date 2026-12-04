import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'library_screen.dart';
import 'packages/packages.dart';
import 'packages/services.dart';
import 'player/lyrics.dart';
import 'player/screen.dart';
import 'screens/home.dart';
import 'shell/android_auto_card.dart';
import 'store/store_screen.dart';
import 'src/rust/api/core.dart' as core;
import 'src/rust/api/packages.dart' as rs_packages;
import 'src/rust/frb_generated.dart';
import 'ui/theme.dart';
import 'widgets/host.dart';

/// Public key of the key that signed the spike package, set by CI with
/// `--dart-define=GKO_SPIKE_KEY=<hex>`.
const spikeKey = String.fromEnvironment('GKO_SPIKE_KEY');

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // One native library, loaded once: Kotlin (JNA) and Dart share it.
  await GeckoCore.init(
    externalLibrary: ExternalLibrary.open('libgecko_bridge.so'),
  );
  runApp(const GeckoDebugApp());
}

/// Android's home-screen widgets: a background engine with no screen that
/// draws widget pictures when asked (see widgets/host.dart).
@pragma('vm:entry-point')
Future<void> widgetMain() async {
  WidgetsFlutterBinding.ensureInitialized();
  await GeckoCore.init(externalLibrary: ExternalLibrary.open('libgecko_bridge.so'));
  WidgetService.start();
}

/// The screen that opens when a widget is added to the home screen.
@pragma('vm:entry-point')
Future<void> widgetSetupMain() async {
  WidgetsFlutterBinding.ensureInitialized();
  await GeckoCore.init(externalLibrary: ExternalLibrary.open('libgecko_bridge.so'));
  const channel = MethodChannel('app.gecko/widgetSetup');
  final a = ((await channel.invokeMethod<Map<Object?, Object?>>('args')) ?? const {}).cast<String, Object?>();
  runApp(WidgetSetupApp(
    args: WidgetSetupArgs(
      (a['id'] as num? ?? 0).toInt(),
      a['root'] as String? ?? '',
      Size((a['width'] as num? ?? 320).toDouble(), (a['height'] as num? ?? 160).toDouble()),
      (a['density'] as num? ?? 2).toDouble(),
    ),
    onDone: (ok) => channel.invokeMethod<void>('done', ok),
  ));
}

class GeckoDebugApp extends StatelessWidget {
  const GeckoDebugApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Gecko',
      debugShowCheckedModeBanner: false,
      theme: geckoTheme(),
      home: GeckoHome(debug: (_) => const DebugPlayerScreen()),
    );
  }
}

/// Phase 0/1 debug screen: proves both bridges, the shared headless core,
/// the event stream and the native package spike. Not a product screen;
/// real screens arrive as the official Screens .gko.
class DebugPlayerScreen extends StatefulWidget {
  const DebugPlayerScreen({super.key});

  @override
  State<DebugPlayerScreen> createState() => _DebugPlayerScreenState();
}

class _DebugPlayerScreenState extends State<DebugPlayerScreen> {
  core.CoreStatus? _status;
  String? _error;
  String? _spike;
  String? _dex;
  static const _packages = MethodChannel('app.gecko/packages');
  core.OutputInfo? _output;
  String _dsdMode = 'auto';
  double? _dragMs;
  final _url = TextEditingController();
  final List<String> _events = [];
  StreamSubscription<String>? _sub;
  Timer? _clock;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void dispose() {
    _sub?.cancel();
    _clock?.cancel();
    _url.dispose();
    super.dispose();
  }

  Future<void> _start() async {
    try {
      final dir = await getApplicationSupportDirectory();
      final status = await core.startCore(dataDir: '${dir.path}/core');
      // Packages: tell the core where they are (the player asks them for
      // their streams), and let them supply lyrics.
      LyricsService.instance.fetcher = packageLyrics;
      unawaited(Packages.instance.refresh());
      _sub = core.coreEvents().listen((e) {
        if (e.contains('"position"')) return; // shown by the slider instead
        setState(() {
          _events.insert(0, e);
          if (_events.length > 50) _events.removeLast();
        });
        _refresh();
      });
      // Refresh position and output info; also clocks simulated test tracks
      // (real tracks follow the audio output and ignore tick).
      _clock = Timer.periodic(const Duration(milliseconds: 250), (_) async {
        if (_status?.state == 'playing') await core.tick(elapsedMs: BigInt.from(250));
        if (_dragMs == null) await _refresh();
        try {
          final o = await core.outputInfo();
          if (mounted) setState(() => _output = o);
        } catch (_) {}
      });
      setState(() => _status = status);
    } catch (e) {
      setState(() => _error = '$e');
    }
  }

  Future<void> _refresh() async {
    try {
      final s = await core.coreStatus();
      if (mounted) setState(() => _status = s);
    } catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  Future<void> _run(Future<void> Function() action) async {
    try {
      await action();
      setState(() => _error = null);
    } catch (e) {
      setState(() => _error = '$e');
    }
    await _refresh();
  }

  /// Copy a bundled spike package into app-private storage (standing in for
  /// a download) and return its folder.
  Future<String> _stagePackage(String name) => _stageAssets('assets/spike/$name/');

  /// Copy a bundled package's asset folder into app-private storage.
  Future<String> _stageAssets(String prefix) async {
    if (spikeKey.isEmpty) {
      throw StateError('this build has no GKO_SPIKE_KEY; use a CI build');
    }
    final manifest = await AssetManifest.loadFromAssetBundle(rootBundle);
    final assets = manifest.listAssets().where((a) => a.startsWith(prefix));
    final name = prefix.split('/').where((p) => p.isNotEmpty).last;
    final support = await getApplicationSupportDirectory();
    final target = Directory('${support.path}/downloads/$name');
    if (await target.exists()) await target.delete(recursive: true);
    await target.create(recursive: true);
    for (final asset in assets) {
      final data = await rootBundle.load(asset);
      final out = File('${target.path}/${asset.substring(prefix.length)}');
      await out.create(recursive: true);
      await out.writeAsBytes(data.buffer.asUint8List(), flush: true);
    }
    return target.path;
  }

  static String _pretty(Object? json) =>
      const JsonEncoder.withIndent('  ').convert(json);

  static String _describe(Object e) =>
      e is PlatformException ? '${e.code}: ${e.message}' : '$e';

  /// Rust verifies, installs, loads and calls the native test package.
  Future<void> _runSpike() async {
    setState(() => _spike = 'running…');
    try {
      final dir = await _stagePackage('hello-native');
      final result = await rs_packages.packageCall(
        dir: dir,
        trustedKeys: spikeKey,
        method: 'hello',
        inputJson: jsonEncode({'name': 'Gecko'}),
      );
      setState(() => _spike = _pretty(jsonDecode(result)));
    } catch (e) {
      setState(() => _spike = 'failed: $e');
    }
  }

  /// Rust verifies and installs the dex; Kotlin loads it in an isolated class
  /// loader and calls it.
  Future<void> _runDexSpike() async {
    setState(() => _dex = 'running…');
    try {
      final dir = await _stagePackage('hello-dex');
      final info = await _packages.invokeMapMethod<String, Object?>(
        'load',
        {'dir': dir, 'key': spikeKey},
      );
      Future<Object?> call(String method) async => jsonDecode((await _packages
          .invokeMethod<String>('call', {'id': 'hello-dex', 'method': method, 'input': '{}'}))!);
      final hello = await call('hello');
      final isolation = await call('isolation');
      setState(() => _dex = _pretty({'loaded': info, 'hello': hello, 'isolation': isolation}));
    } catch (e) {
      setState(() => _dex = 'failed: ${_describe(e)}');
    }
  }

  /// Make hello-dex throw. The second crash in a row disables it.
  Future<void> _crashDex() async {
    try {
      await _packages.invokeMethod<String>(
        'call',
        {'id': 'hello-dex', 'method': 'crash', 'input': '{}'},
      );
    } catch (e) {
      setState(() => _dex = 'crash reported: ${_describe(e)}');
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = _status;
    final text = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Gecko · players'),
        actions: [
          TextButton.icon(
            icon: const Icon(Icons.library_music_outlined),
            label: const Text('Library'),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(
              builder: (_) => const LibraryScreen(),
            )),
          ),
          TextButton.icon(
            icon: const Icon(Icons.storefront_outlined),
            label: const Text('Store'),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const StoreScreen())),
          ),
          TextButton.icon(
            icon: const Icon(Icons.graphic_eq),
            label: const Text('Players'),
            onPressed: () => Navigator.of(context).push(MaterialPageRoute(builder: (_) => const PlayerPicker())),
          ),
        ],
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          const AndroidAutoCard(),
          Text(core.ping(), style: text.titleMedium),
          const SizedBox(height: 8),
          if (s != null) ...[
            _row('Started by', s.startedBy),
            _row('State', s.state),
            _row('Queue', s.index == null ? '${s.queueLen} tracks' : 'track ${s.index! + 1} of ${s.queueLen}'),
            _row('Shuffle · repeat', '${s.shuffle ? 'on' : 'off'} · ${s.repeat}'),
            _seekBar(s),
          ],
          if (_error != null)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
            ),
          const SizedBox(height: 8),
          Wrap(spacing: 8, runSpacing: 8, children: [
            FilledButton(onPressed: () => _run(core.playTestAlbum), child: const Text('Play gapless test album')),
            for (final (rate, bits) in const [(96000, 24), (192000, 24), (384000, 32), (768000, 32)])
              OutlinedButton(
                onPressed: () => _run(() => core.playTestTone(sampleRate: rate, bits: bits)),
                child: Text('$bits-bit ${rate ~/ 1000} kHz tone'),
              ),
            OutlinedButton(onPressed: () => _run(() => core.queueTestTracks(n: 10)), child: const Text('10 silent test tracks')),
          ]),
          const SizedBox(height: 8),
          Row(children: [
            Expanded(
              child: TextField(
                controller: _url,
                decoration: const InputDecoration(
                  isDense: true,
                  hintText: 'https://… or /sdcard/Music/song.flac',
                ),
              ),
            ),
            const SizedBox(width: 8),
            OutlinedButton(
              onPressed: () => _run(() => core.playUri(uri: _url.text.trim())),
              child: const Text('Play'),
            ),
          ]),
          const SizedBox(height: 8),
          Wrap(spacing: 8, runSpacing: 8, children: [
            OutlinedButton(onPressed: () => _run(core.previous), child: const Text('Previous')),
            FilledButton.tonal(onPressed: () => _run(core.toggle), child: const Text('Play / pause')),
            OutlinedButton(onPressed: () => _run(core.next), child: const Text('Next')),
            OutlinedButton(
              onPressed: () => _run(() => core.setShuffle(enabled: !(s?.shuffle ?? false))),
              child: const Text('Shuffle'),
            ),
            OutlinedButton(
              onPressed: () => _run(() => core.setRepeat(
                    mode: const {'off': 'all', 'all': 'one', 'one': 'off'}[s?.repeat] ?? 'off',
                  )),
              child: const Text('Repeat'),
            ),
          ]),
          const Divider(height: 32),
          Text('Audio output', style: text.titleMedium),
          const SizedBox(height: 4),
          if (_output case final o?) ...[
            _row('Route', o.route.isEmpty ? 'not open yet' : '${o.route} · ${o.backend}'),
            if (o.device.isNotEmpty) _row('Device', o.device),
            _row('Mode', o.bitPerfect ? 'Bit-perfect' : (o.reason?.startsWith('Hi-res') ?? false) ? 'Hi-res mixer' : 'Mixer'),
            if (!o.bitPerfect && o.reason != null) _row('Note', o.reason!),
            _row('Source', o.dsd.isNotEmpty ? o.dsd : '${o.sourceRate} Hz${o.sourceBits > 0 ? ' · ${o.sourceBits}-bit' : ''}'),
            _row('Output', '${o.sampleRate} Hz · ${o.channels} ch · ${o.format}'),
            _row('Burst', o.burstFrames == null ? '?' : '${o.burstFrames} frames'),
            _row('Buffered', '${o.bufferedMs} ms'),
            _row('Underruns', '${o.underruns}'),
          ],
          const SizedBox(height: 8),
          Row(children: [
            const SizedBox(width: 130, child: Text('DSD playback')),
            SegmentedButton<String>(
              segments: const [
                ButtonSegment(value: 'auto', label: Text('Auto')),
                ButtonSegment(value: 'dop', label: Text('DoP')),
                ButtonSegment(value: 'pcm', label: Text('PCM')),
              ],
              selected: {_dsdMode},
              onSelectionChanged: (v) => _run(() async {
                await core.setDsdMode(mode: v.first);
                setState(() => _dsdMode = v.first);
              }),
            ),
          ]),
          const Divider(height: 32),
          Text('Native .gko spike', style: text.titleMedium),
          const SizedBox(height: 8),
          FilledButton.tonal(onPressed: _runSpike, child: const Text('Install and call hello-native')),
          if (_spike != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: SelectableText(_spike!, style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
            ),
          const Divider(height: 32),
          Text('Android code .gko spike', style: text.titleMedium),
          const SizedBox(height: 8),
          Wrap(spacing: 8, runSpacing: 8, children: [
            FilledButton.tonal(onPressed: _runDexSpike, child: const Text('Install and call hello-dex')),
            OutlinedButton(onPressed: _crashDex, child: const Text('Crash hello-dex')),
          ]),
          if (_dex != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: SelectableText(_dex!, style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
            ),
          const Divider(height: 32),
          Text('Core events', style: text.titleMedium),
          for (final e in _events)
            Text(e, style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
        ],
      ),
    );
  }

  String _fmt(num ms) {
    final t = ms ~/ 1000;
    return '${t ~/ 60}:${(t % 60).toString().padLeft(2, '0')}';
  }

  Widget _seekBar(core.CoreStatus s) {
    final duration = s.durationMs?.toDouble() ?? 0;
    final pos = (_dragMs ?? s.positionMs.toDouble()).clamp(0, duration > 0 ? duration : 0).toDouble();
    return Row(children: [
      SizedBox(width: 44, child: Text(_fmt(pos))),
      Expanded(
        child: Slider(
          value: pos,
          max: duration > 0 ? duration : 1,
          onChanged: duration > 0 ? (v) => setState(() => _dragMs = v) : null,
          onChangeEnd: (v) async {
            await _run(() => core.seek(positionMs: BigInt.from(v.round())));
            setState(() => _dragMs = null);
          },
        ),
      ),
      SizedBox(width: 44, child: Text(duration > 0 ? _fmt(duration) : '--:--')),
    ]);
  }

  Widget _row(String label, String value) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 2),
        child: Row(children: [
          SizedBox(width: 130, child: Text(label)),
          Expanded(child: Text(value)),
        ]),
      );
}
