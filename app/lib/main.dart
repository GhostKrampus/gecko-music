import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import 'src/rust/api/core.dart' as core;
import 'src/rust/frb_generated.dart';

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

class GeckoDebugApp extends StatelessWidget {
  const GeckoDebugApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Gecko',
      debugShowCheckedModeBanner: false,
      theme: ThemeData(
        colorScheme: ColorScheme.fromSeed(
          seedColor: const Color(0xFF3FA37A),
          brightness: Brightness.dark,
        ),
      ),
      home: const DebugPlayerScreen(),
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
    super.dispose();
  }

  Future<void> _start() async {
    try {
      final dir = await getApplicationSupportDirectory();
      final status = await core.startCore(dataDir: '${dir.path}/core');
      _sub = core.coreEvents().listen((e) {
        setState(() {
          _events.insert(0, e);
          if (_events.length > 50) _events.removeLast();
        });
        _refresh();
      });
      // Debug clock until the phase 1 output clock drives position.
      _clock = Timer.periodic(const Duration(milliseconds: 500), (_) {
        if (_status?.state == 'playing') core.tick(elapsedMs: BigInt.from(500));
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

  /// Copy the bundled spike package into app-private storage (standing in
  /// for a download), then have Rust verify, install, load and call it.
  Future<void> _runSpike() async {
    setState(() => _spike = 'running…');
    try {
      if (spikeKey.isEmpty) {
        throw StateError('this build has no GKO_SPIKE_KEY; use a CI build');
      }
      final manifest = await AssetManifest.loadFromAssetBundle(rootBundle);
      const prefix = 'assets/spike/hello-native/';
      final assets = manifest.listAssets().where((a) => a.startsWith(prefix));
      final support = await getApplicationSupportDirectory();
      final target = Directory('${support.path}/downloads/hello-native');
      if (await target.exists()) await target.delete(recursive: true);
      await target.create(recursive: true);
      for (final asset in assets) {
        final data = await rootBundle.load(asset);
        final out = File('${target.path}/${asset.substring(prefix.length)}');
        await out.writeAsBytes(data.buffer.asUint8List(), flush: true);
      }
      final result = await core.nativeSpike(
        packageDir: target.path,
        officialKeyHex: spikeKey,
        method: 'hello',
        inputJson: jsonEncode({'name': 'Gecko'}),
      );
      setState(() => _spike = const JsonEncoder.withIndent('  ').convert(jsonDecode(result)));
    } catch (e) {
      setState(() => _spike = 'failed: $e');
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = _status;
    final text = Theme.of(context).textTheme;
    return Scaffold(
      appBar: AppBar(title: const Text('Gecko · phase 0')),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: [
          Text(core.ping(), style: text.titleMedium),
          const SizedBox(height: 8),
          if (s != null) ...[
            _row('Started by', s.startedBy),
            _row('Library schema', '${s.librarySchema} · ${s.trackCount} tracks'),
            _row('State', s.state),
            _row('Queue', s.index == null ? '${s.queueLen} tracks' : 'track ${s.index! + 1} of ${s.queueLen}'),
            _row('Shuffle · repeat', '${s.shuffle ? 'on' : 'off'} · ${s.repeat}'),
            _row('Position', '${(s.positionMs.toInt() / 1000).toStringAsFixed(1)} s'),
          ],
          if (_error != null)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 8),
              child: Text(_error!, style: TextStyle(color: Theme.of(context).colorScheme.error)),
            ),
          const SizedBox(height: 12),
          Wrap(spacing: 8, runSpacing: 8, children: [
            FilledButton(onPressed: () => _run(() => core.queueTestTracks(n: 10)), child: const Text('Queue 10 test tracks')),
            OutlinedButton(onPressed: () => _run(core.previous), child: const Text('Previous')),
            OutlinedButton(onPressed: () => _run(core.toggle), child: const Text('Play / pause')),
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
          Text('Native .gko spike', style: text.titleMedium),
          const SizedBox(height: 8),
          FilledButton.tonal(onPressed: _runSpike, child: const Text('Install and call hello-native')),
          if (_spike != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: SelectableText(_spike!, style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
            ),
          const Divider(height: 32),
          Text('Core events', style: text.titleMedium),
          for (final e in _events)
            Text(e, style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
        ],
      ),
    );
  }

  Widget _row(String label, String value) => Padding(
        padding: const EdgeInsets.symmetric(vertical: 2),
        child: Row(children: [
          SizedBox(width: 130, child: Text(label)),
          Expanded(child: Text(value)),
        ]),
      );
}
