// Home-screen widgets on the phone: which design each widget shows, the
// background renderer Android asks for pictures, and the screen that opens
// when a widget is added (pick a design, customise it, see it live).

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../player/blocks.dart' show CoverPalette;
import '../player/live.dart';
import '../player/model.dart';
import '../player/screen.dart' show CoreSource, CustomiseSheet, coverPalette;
import '../screens/model.dart' show readManifest;
import '../store/store.dart';
import '../ui/theme.dart';
import 'model.dart';
import 'render.dart';

const widgetCapability = 'ui.widget';

/// One widget on the home screen: the design and the user's choices for it.
class WidgetChoice {
  final String dir;
  final String id;
  final PlayerChoices choices;
  const WidgetChoice(this.dir, this.id, this.choices);

  Map<String, Object?> toJson() => {'dir': dir, 'id': id, ...choices.toJson()};
  static WidgetChoice? fromJson(Object? j) {
    if (j is! Map || j['dir'] is! String) return null;
    return WidgetChoice(j['dir'] as String, (j['id'] ?? '').toString(), PlayerChoices.fromJson(j));
  }
}

/// A widget package found on the phone.
class FoundWidget {
  final String id, name, dir, origin;
  const FoundWidget(this.id, this.name, this.dir, this.origin);
}

class WidgetStore {
  /// `files/widgets` in the app's private folder.
  final String root;
  WidgetStore(this.root);

  File get _file => File('$root/config.json');

  Future<Map<String, Object?>> _read() async {
    try {
      if (!await _file.exists()) return {};
      final j = jsonDecode(await _file.readAsString());
      return j is Map ? j.cast() : {};
    } on Object {
      return {};
    }
  }

  Future<WidgetChoice?> get(int widgetId) async => WidgetChoice.fromJson((await _read())['$widgetId']);

  Future<void> set(int widgetId, WidgetChoice c) async {
    final all = await _read();
    all['$widgetId'] = c.toJson();
    await _file.parent.create(recursive: true);
    await _file.writeAsString(jsonEncode(all));
  }

  Future<void> forget(Iterable<int> ids) async {
    final all = await _read();
    for (final id in ids) {
      all.remove('$id');
    }
    await _file.parent.create(recursive: true);
    await _file.writeAsString(jsonEncode(all));
  }

  /// Your own widget packages, one folder each in
  /// `Android/data/app.gecko/files/widgets/` (for making widgets).
  static Future<Directory?> userFolder() async {
    try {
      final ext = await getExternalStorageDirectory();
      if (ext == null) return null;
      final d = Directory('${ext.path}/widgets');
      if (!await d.exists()) await d.create(recursive: true);
      return d;
    } on Object {
      return null;
    }
  }

  /// Installed widget packages: from the store first, then your own folder.
  static Future<List<FoundWidget>> find() async {
    final out = <FoundWidget>[];
    try {
      for (final p in await GkoStore.installed()) {
        if (p.capabilities.contains(widgetCapability)) out.add(FoundWidget(p.id, p.name, p.dir, 'store'));
      }
    } on Object {
      // The core isn't running.
    }
    final user = await userFolder();
    if (user != null) {
      for (final d in user.listSync().whereType<Directory>()) {
        try {
          final m = await readManifest(d.path, widgetCapability);
          out.add(FoundWidget((m['id'] ?? d.path).toString(), (m['name'] ?? d.path.split('/').last).toString(), d.path, 'folder'));
        } on Object {
          // Not a widget package.
        }
      }
    }
    return out;
  }
}

/// Loaded packages, reloaded when widget.json changes (so a widget you are
/// making updates on the home screen as you save).
final Map<String, (DateTime, WidgetPackage)> _packages = {};

Future<WidgetPackage> loadWidget(String dir) async {
  final m = await readManifest(dir, widgetCapability);
  final f = File('$dir/${(m['widget'] ?? 'widget.json')}');
  final stamp = f.existsSync() ? f.lastModifiedSync() : DateTime(0);
  final hit = _packages[dir];
  if (hit != null && hit.$1 == stamp) return hit.$2;
  final pkg = await WidgetPackage.load(dir);
  _packages[dir] = (stamp, pkg);
  return pkg;
}

/// The background renderer: Android sends `render` with a widget's id and
/// size, and gets back the picture files, the frame interval and the tap
/// areas.
class WidgetService {
  static const channel = MethodChannel('app.gecko/widgets');

  static void start() {
    channel.setMethodCallHandler((call) async {
      switch (call.method) {
        case 'render':
          return jsonEncode(await render((call.arguments as Map).cast<String, Object?>()));
        case 'forget':
          final a = (call.arguments as Map).cast<String, Object?>();
          await WidgetStore(a['root']! as String).forget([for (final i in a['ids']! as List) (i as num).toInt()]);
          return null;
      }
      throw MissingPluginException(call.method);
    });
    channel.invokeMethod<void>('ready');
  }

  static Future<Map<String, Object?>> render(Map<String, Object?> a) async {
    final id = (a['id']! as num).toInt();
    final root = a['root']! as String;
    final store = WidgetStore(root);
    var choice = await store.get(id);
    if (choice == null || !Directory(choice.dir).existsSync()) {
      // Not chosen yet (or its package was removed): the first installed one.
      final found = await WidgetStore.find();
      if (found.isEmpty) return {'empty': true};
      choice = WidgetChoice(found.first.dir, found.first.id, const PlayerChoices());
    }
    final pkg = await loadWidget(choice.dir);
    PlayerSnapshot snap;
    try {
      snap = await CoreSource.once();
    } on Object {
      snap = const PlayerSnapshot();
    }
    final palette = await coverPalette(snap.song?.artwork);
    final out = '$root/frames';
    final pic = await renderWidget(
      pkg: pkg,
      snapshot: snap,
      palette: palette,
      size: Size((a['width']! as num).toDouble(), (a['height']! as num).toDouble()),
      density: (a['density']! as num).toDouble(),
      outDir: out,
      stem: 'w$id-${DateTime.now().millisecondsSinceEpoch}',
      settings: choice.choices.settings,
      variant: choice.choices.variant,
      nativeProgress: a['nativeProgress'] == true,
    );
    return {
      ...pic.toJson(),
      'package': pkg.id,
      'playing': snap.playing,
      'positionMs': snap.positionMs,
      'durationMs': snap.durationMs,
    };
  }
}

// ---------------------------------------------------------------- setup screen

/// What Android tells the setup screen: which widget, its size, where files go.
class WidgetSetupArgs {
  final int id;
  final String root;
  final Size size;
  final double density;
  const WidgetSetupArgs(this.id, this.root, this.size, this.density);
}

class WidgetSetupApp extends StatelessWidget {
  final WidgetSetupArgs args;
  final ValueChanged<bool> onDone;
  const WidgetSetupApp({super.key, required this.args, required this.onDone});

  @override
  Widget build(BuildContext context) => MaterialApp(
    title: 'Gecko widget',
    debugShowCheckedModeBanner: false,
    theme: geckoTheme(),
    home: WidgetSetupScreen(args: args, onDone: onDone),
  );
}

class WidgetSetupScreen extends StatefulWidget {
  final WidgetSetupArgs args;
  final ValueChanged<bool> onDone;
  const WidgetSetupScreen({super.key, required this.args, required this.onDone});

  @override
  State<WidgetSetupScreen> createState() => _WidgetSetupScreenState();
}

class _WidgetSetupScreenState extends State<WidgetSetupScreen> {
  List<FoundWidget>? _found;
  List<StoreEntry> _more = const [];
  final Set<String> _installing = {};
  FoundWidget? _pick;
  WidgetPackage? _pkg;
  PlayerChoices _choices = const PlayerChoices();
  PlayerSnapshot _snap = const PlayerSnapshot();
  CoverPalette _palette = CoverPalette.empty;
  List<String> _frames = const [];
  int _shown = 0;
  Timer? _flip;
  String? _error;
  int _renders = 0;
  bool _drawing = false, _again = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _flip?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    try {
      _snap = await CoreSource.once();
    } on Object {
      // Nothing playing.
    }
    _palette = await coverPalette(_snap.song?.artwork);
    final found = await WidgetStore.find();
    final current = await WidgetStore(widget.args.root).get(widget.args.id);
    if (!mounted) return;
    setState(() => _found = found);
    final first = found.where((f) => f.dir == current?.dir).firstOrNull ?? found.firstOrNull;
    if (first != null) await _choose(first, first.dir == current?.dir ? current!.choices : const PlayerChoices());
    try {
      final idx = await GkoStore.fetchIndex();
      final have = {for (final f in found) f.id};
      if (mounted) setState(() => _more = [for (final e in idx) if (e.capabilities.contains(widgetCapability) && !have.contains(e.id)) e]);
    } on Object {
      // Offline: only installed widgets are shown.
    }
  }

  Future<void> _choose(FoundWidget f, PlayerChoices c) async {
    try {
      final pkg = await loadWidget(f.dir);
      setState(() {
        _pick = f;
        _pkg = pkg;
        _choices = c;
        _error = null;
      });
      await _draw();
    } on Object catch (e) {
      setState(() => _error = '$e');
    }
  }

  Future<void> _install(StoreEntry e) async {
    setState(() => _installing.add(e.id));
    try {
      final p = await GkoStore.install(e);
      final f = FoundWidget(p.id, p.name, p.dir, 'store');
      setState(() {
        _found = [...?_found, f];
        _more = _more.where((m) => m.id != e.id).toList();
      });
      await _choose(f, const PlayerChoices());
    } on Object catch (err) {
      if (mounted) ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text('Could not install ${e.name}: $err')));
    } finally {
      if (mounted) setState(() => _installing.remove(e.id));
    }
  }

  /// Draw the widget exactly as the home screen will show it.
  Future<void> _draw() async {
    final pkg = _pkg;
    if (pkg == null) return;
    if (_drawing) {
      _again = true;
      return;
    }
    _drawing = true;
    try {
      final old = _frames;
      final pic = await renderWidget(
        pkg: pkg,
        snapshot: _snap,
        palette: _palette,
        size: widget.args.size,
        density: widget.args.density,
        outDir: '${widget.args.root}/preview',
        stem: 'p${_renders++}',
        settings: _choices.settings,
        variant: _choices.variant,
      );
      if (!mounted) return;
      setState(() {
        _frames = pic.frames;
        _shown = 0;
        _error = null;
      });
      _flip?.cancel();
      if (pic.frames.length > 1) {
        _flip = Timer.periodic(Duration(milliseconds: pic.interval), (_) {
          if (mounted) setState(() => _shown = (_shown + 1) % _frames.length);
        });
      }
      for (final f in old) {
        if (!pic.frames.contains(f)) {
          FileImage(File(f)).evict();
          File(f).delete().ignore();
        }
      }
    } on Object catch (e) {
      if (mounted) setState(() => _error = '$e');
    } finally {
      _drawing = false;
      if (_again) {
        _again = false;
        unawaited(_draw());
      }
    }
  }

  void _customise() {
    final pkg = _pkg;
    if (pkg == null) return;
    final live = PlayerLive(StillSource(_snap));
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => CustomiseSheet(
        doc: pkg.doc.doc,
        choices: _choices,
        look: live.lookup,
        onChanged: (c) {
          _choices = c;
          _draw();
        },
      ),
    ).whenComplete(live.dispose);
  }

  Future<void> _save() async {
    final f = _pick;
    if (f == null) return;
    await WidgetStore(widget.args.root).set(widget.args.id, WidgetChoice(f.dir, f.id, _choices));
    widget.onDone(true);
  }

  @override
  Widget build(BuildContext context) {
    final found = _found;
    final size = widget.args.size;
    return Scaffold(
      backgroundColor: GeckoColors.background,
      body: GeckoBackdrop(
        child: SafeArea(
          child: found == null
              ? const Center(child: CircularProgressIndicator())
              : ListView(
                  padding: const EdgeInsets.fromLTRB(20, 12, 20, 32),
                  children: [
                    Row(children: [
                      IconButton(onPressed: () => widget.onDone(false), icon: const Icon(Icons.close_rounded)),
                      const SizedBox(width: 4),
                      Expanded(child: Text('Home-screen widget', style: Theme.of(context).textTheme.titleLarge)),
                    ]),
                    const SizedBox(height: 18),
                    // The preview, at the widget's real size.
                    Center(
                      child: SizedBox(
                        width: size.width,
                        height: size.height,
                        child: _frames.isEmpty
                            ? DecoratedBox(
                                decoration: BoxDecoration(color: GeckoColors.panel, borderRadius: BorderRadius.circular(24)),
                                child: Center(child: Text(_error ?? (found.isEmpty ? 'No widgets installed yet' : 'Drawing…'), textAlign: TextAlign.center)),
                              )
                            : Image.file(File(_frames[_shown.clamp(0, _frames.length - 1)]), gaplessPlayback: true, fit: BoxFit.contain),
                      ),
                    ),
                    if (_error != null && _frames.isNotEmpty) ...[
                      const SizedBox(height: 8),
                      Text(_error!, style: const TextStyle(color: GeckoColors.danger, fontSize: 12)),
                    ],
                    const SizedBox(height: 22),
                    if (found.isNotEmpty) ...[
                      const _Label('DESIGN'),
                      Wrap(spacing: 8, runSpacing: 8, children: [
                        for (final f in found)
                          ChoiceChip(
                            label: Text(f.origin == 'folder' ? '${f.name} (yours)' : f.name),
                            selected: _pick?.dir == f.dir,
                            onSelected: (_) => _choose(f, const PlayerChoices()),
                          ),
                      ]),
                      const SizedBox(height: 14),
                      if (_pkg != null && (_pkg!.doc.doc.settings.isNotEmpty || _pkg!.doc.doc.variants.isNotEmpty))
                        OutlinedButton.icon(onPressed: _customise, icon: const Icon(Icons.tune_rounded), label: const Text('Customise')),
                      const SizedBox(height: 22),
                    ],
                    if (_more.isNotEmpty) ...[
                      const _Label('GET MORE'),
                      for (final e in _more)
                        GlassPanel(
                          padding: const EdgeInsets.symmetric(vertical: 4),
                          radius: 20,
                          child: ListTile(
                            leading: const Icon(Icons.widgets_rounded),
                            title: Text(e.name),
                            subtitle: Text(e.description, maxLines: 2, overflow: TextOverflow.ellipsis),
                            trailing: _installing.contains(e.id)
                                ? const SizedBox.square(dimension: 22, child: CircularProgressIndicator(strokeWidth: 2.5))
                                : TextButton(onPressed: () => _install(e), child: const Text('Install')),
                          ),
                        ),
                      const SizedBox(height: 22),
                    ],
                    GradientButton(label: 'Add widget', icon: Icons.check_rounded, onPressed: _pick == null ? null : _save),
                    const SizedBox(height: 14),
                    Text(
                      'Making your own? Put a widget package folder in Android/data/app.gecko/files/widgets/ and it shows up here, '
                      'and on your home screen it redraws when you save.',
                      style: const TextStyle(color: GeckoColors.muted, fontSize: 12),
                    ),
                  ],
                ),
        ),
      ),
    );
  }
}

class _Label extends StatelessWidget {
  final String text;
  const _Label(this.text);

  @override
  Widget build(BuildContext context) => Padding(
    padding: const EdgeInsets.only(bottom: 8),
    child: Text(text, style: const TextStyle(color: GeckoColors.muted, fontSize: 11, letterSpacing: 1.4, fontWeight: FontWeight.w700)),
  );
}
