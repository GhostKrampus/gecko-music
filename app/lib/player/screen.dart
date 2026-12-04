// Gecko player format: player packages, the player screen, the customise
// sheet and the core-backed data source.

import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

import '../src/rust/api/core.dart' as core;
import '../src/rust/api/library.dart' as lib;
import '../ui/theme.dart';
import 'blocks.dart';
import 'expr.dart';
import 'live.dart';
import 'model.dart';
import '../store/store.dart';
import '../store/store_screen.dart';

// ---------------------------------------------------------------- packages

/// A player .gko: a folder with gko.json (capability `ui.player`), the
/// player file and its pictures, shaders and fonts.
class PlayerPackage {
  final String dir;
  final String id;
  final String name;
  final String version;

  /// "store" (installed, signed) or "folder" (dropped into the players
  /// folder by the user).
  final String origin;
  final PlayerDoc doc;
  final Map<String, String> fontFiles;

  PlayerPackage._(this.dir, this.id, this.name, this.version, this.origin, this.doc, this.fontFiles);

  static Future<PlayerPackage> load(String dir, {String origin = 'folder'}) async {
    final manifestFile = File('$dir/gko.json');
    if (!await manifestFile.exists()) throw PlayerError('gko.json is missing');
    final Object? m;
    try {
      m = jsonDecode(await manifestFile.readAsString());
    } on FormatException catch (e) {
      throw PlayerError('gko.json is not valid JSON: ${e.message}');
    }
    if (m is! Map) throw PlayerError('gko.json must be an object');
    final caps = m['capabilities'];
    if (caps is! List || !caps.contains('ui.player')) throw PlayerError('gko.json must list the "ui.player" capability');
    final id = m['id']?.toString() ?? '';
    if (!RegExp(r'^[a-z0-9]+(\.[a-z0-9-]+)+$').hasMatch(id)) throw PlayerError('gko.json "id" must look like "com.you.my-player"');
    final playerPath = (m['player'] ?? 'player.json').toString();
    final files = PlayerFiles(dir);
    final path = files.path(playerPath);
    if (path == null) throw PlayerError('$playerPath is missing');
    final doc = PlayerDoc.parse(await File(path).readAsString());
    final fonts = <String, String>{};
    final rawFonts = doc.raw['fonts'];
    if (rawFonts is Map) {
      rawFonts.forEach((k, v) {
        final p = files.path(v.toString());
        if (p != null) fonts[k.toString()] = p;
      });
    }
    return PlayerPackage._(dir, id, (m['name'] ?? doc.name).toString(), (m['version'] ?? '0').toString(), origin, doc, fonts);
  }

  DateTime modified() {
    var latest = DateTime.fromMillisecondsSinceEpoch(0);
    try {
      for (final f in Directory(dir).listSync(recursive: true)) {
        if (f is File) {
          final t = f.lastModifiedSync();
          if (t.isAfter(latest)) latest = t;
        }
      }
    } on FileSystemException {
      // Folder went away; the reload will report it.
    }
    return latest;
  }
}

/// A package found on the phone, loaded or with the reason it failed.
class PlayerEntry {
  final String dir;
  final String origin;
  final PlayerPackage? package;
  final String? error;
  PlayerEntry(this.dir, this.origin, this.package, this.error);
}

/// Where players live and what the user chose for each.
class PlayerStore {
  /// The folder people drop their own players into (visible over USB and
  /// in file managers): Android/data/app.gecko/files/players.
  static Future<Directory?> userFolder() async {
    try {
      final ext = await getExternalStorageDirectory();
      if (ext == null) return null;
      final d = Directory('${ext.path}/players');
      if (!await d.exists()) await d.create(recursive: true);
      return d;
    } on Object {
      return null;
    }
  }

  static Future<File> _choicesFile() async => File('${(await getApplicationSupportDirectory()).path}/players/choices.json');

  static Future<List<PlayerEntry>> list() async {
    final entries = <PlayerEntry>[];
    Future<void> add(String dir, String origin) async {
      try {
        entries.add(PlayerEntry(dir, origin, await PlayerPackage.load(dir, origin: origin), null));
      } on PlayerError catch (e) {
        entries.add(PlayerEntry(dir, origin, null, '$e'));
      } on Object catch (e) {
        entries.add(PlayerEntry(dir, origin, null, 'Could not load: $e'));
      }
    }

    // Players installed from the store (signed).
    try {
      for (final p in await GkoStore.installed()) {
        if (p.capabilities.contains('ui.player')) await add(p.dir, 'store');
      }
    } on Object {
      // The core isn't running (tests); only folder players show.
    }
    final user = await userFolder();
    if (user != null) {
      for (final d in user.listSync().whereType<Directory>()) {
        await add(d.path, 'folder');
      }
    }
    return entries;
  }

  static Future<Map<String, Object?>> _readAll() async {
    try {
      final f = await _choicesFile();
      if (!await f.exists()) return {};
      final j = jsonDecode(await f.readAsString());
      return j is Map ? j.cast() : {};
    } on Object {
      return {};
    }
  }

  static Future<PlayerChoices> choices(String id) async => PlayerChoices.fromJson((await _readAll())[id]);

  static Future<void> saveChoices(String id, PlayerChoices c) async {
    try {
      final all = await _readAll();
      all[id] = c.toJson();
      final f = await _choicesFile();
      await f.create(recursive: true);
      await f.writeAsString(jsonEncode(all));
    } on Object {
      // Not saved; the choice still applies until the player closes.
    }
  }
}

// ---------------------------------------------------------------- the core

/// The player's data from the Rust core.
class CoreSource implements PlayerSource {
  final ValueNotifier<int> _changes = ValueNotifier(0);
  PlayerSnapshot _snap = const PlayerSnapshot();
  Timer? _status, _output;
  StreamSubscription<String>? _events;
  String? _songKey;
  bool _disposed = false;

  CoreSource() {
    _events = core.coreEvents().listen((e) {
      if (e.contains('track-changed') || e.contains('queue') || e.contains('library-changed')) _refreshSongs();
      _refreshStatus();
    });
    _status = Timer.periodic(const Duration(milliseconds: 500), (_) => _refreshStatus());
    _output = Timer.periodic(const Duration(seconds: 1), (_) => _refreshOutput());
    _refreshStatus();
    _refreshSongs();
    _refreshOutput();
  }

  @override
  PlayerSnapshot get snapshot => _snap;
  @override
  Listenable get changes => _changes;

  void _set(PlayerSnapshot s) {
    if (_disposed) return;
    _snap = s;
    _changes.value++;
  }

  PlayerSnapshot _copy({
    PSong? song,
    bool keepSong = true,
    PSong? previous,
    List<PSong>? upcoming,
    bool? playing,
    bool? shuffle,
    String? repeat,
    int? positionMs,
    int? durationMs,
    POutput? output,
  }) =>
      PlayerSnapshot(
        song: keepSong ? (song ?? _snap.song) : song,
        previous: keepSong ? (previous ?? _snap.previous) : previous,
        upcoming: upcoming ?? _snap.upcoming,
        playing: playing ?? _snap.playing,
        shuffle: shuffle ?? _snap.shuffle,
        repeat: repeat ?? _snap.repeat,
        positionMs: positionMs ?? _snap.positionMs,
        durationMs: durationMs ?? _snap.durationMs,
        output: output ?? _snap.output,
      );

  Future<void> _refreshStatus() async {
    try {
      final st = await core.coreStatus();
      // Simulated test tracks need the clock pushed.
      final playing = st.state == 'playing';
      final key = '${st.index}/${st.queueLen}';
      if (key != _songKey) {
        _songKey = key;
        unawaited(_refreshSongs());
      }
      final changed = playing != _snap.playing ||
          st.shuffle != _snap.shuffle ||
          st.repeat != _snap.repeat ||
          (st.positionMs.toInt() - _snap.positionMs).abs() > 300 ||
          (st.durationMs?.toInt() ?? 0) != _snap.durationMs;
      if (changed || playing) {
        _set(_copy(
          playing: playing,
          shuffle: st.shuffle,
          repeat: st.repeat,
          positionMs: st.positionMs.toInt(),
          durationMs: st.durationMs?.toInt() ?? 0,
        ));
      }
    } on Object {
      // The core isn't running yet.
    }
  }

  /// The player as it is now, read once (for pictures drawn away from the
  /// app, like home-screen widgets).
  static Future<PlayerSnapshot> once() async {
    final st = await core.coreStatus();
    lib.NowPlaying? np;
    try {
      np = await lib.libraryNowPlaying(ahead: 1);
    } on Object {
      // No library package: the song is unknown.
    }
    var out = const POutput();
    try {
      final o = await core.outputInfo();
      out = POutput(
        bitPerfect: o.bitPerfect,
        route: o.route,
        device: o.device,
        format: o.format,
        sampleRate: o.sampleRate,
        sourceRate: o.sourceRate,
        sourceBits: o.sourceBits,
        dsd: o.dsd,
        reason: o.reason,
        bufferedMs: o.bufferedMs.toInt(),
        underruns: o.underruns.toInt(),
      );
    } on Object {
      // Not open yet.
    }
    return PlayerSnapshot(
      song: np?.current == null ? null : _song(np!.current!),
      previous: np?.previous == null ? null : _song(np!.previous!),
      upcoming: [for (final x in np?.upcoming ?? const <lib.SongInfo>[]) _song(x)],
      playing: st.state == 'playing',
      shuffle: st.shuffle,
      repeat: st.repeat,
      positionMs: st.positionMs.toInt(),
      durationMs: st.durationMs?.toInt() ?? 0,
      output: out,
    );
  }

  static PSong _song(lib.SongInfo s) => PSong(
        id: s.id,
        title: s.title,
        artist: s.artist,
        album: s.album,
        artwork: s.artworkPath,
        quality: s.quality,
        codec: s.codec,
        sampleRate: s.sampleRate,
        bits: s.bitsPerSample,
        dsdRate: s.dsdRate,
        durationMs: s.durationMs?.toInt(),
        uri: s.uri,
        source: s.source,
        sourceId: s.sourceId,
      );

  Future<void> _refreshSongs() async {
    try {
      final np = await lib.libraryNowPlaying(ahead: 20);
      _set(_copy(
        keepSong: false,
        song: np.current == null ? null : _song(np.current!),
        previous: np.previous == null ? null : _song(np.previous!),
        upcoming: [for (final s in np.upcoming) _song(s)],
      ));
    } on Object {
      // The core isn't running yet.
    }
  }

  Future<void> _refreshOutput() async {
    try {
      final o = await core.outputInfo();
      final out = POutput(
        bitPerfect: o.bitPerfect,
        route: o.route,
        device: o.device,
        format: o.format,
        sampleRate: o.sampleRate,
        sourceRate: o.sourceRate,
        sourceBits: o.sourceBits,
        dsd: o.dsd,
        reason: o.reason,
        bufferedMs: o.bufferedMs.toInt(),
        underruns: o.underruns.toInt(),
      );
      final old = _snap.output;
      if (old.bitPerfect != out.bitPerfect || old.route != out.route || old.format != out.format || old.sampleRate != out.sampleRate || old.dsd != out.dsd || old.device != out.device) {
        _set(_copy(output: out));
      }
    } on Object {
      // Not open yet.
    }
  }

  @override
  PLevels levels() {
    try {
      final l = core.audioLevels();
      return PLevels(peakL: l.peakLeft, peakR: l.peakRight, rmsL: l.rmsLeft, rmsR: l.rmsRight, bass: l.bass, mid: l.mid, treble: l.treble);
    } on Object {
      return const PLevels();
    }
  }

  Future<void> _then(Future<void> Function() f) async {
    try {
      await f();
    } on Object {
      // Shown by the debug screen; a player button just does nothing.
    }
    await _refreshStatus();
  }

  @override
  Future<void> playPause() => _then(core.toggle);
  @override
  Future<void> next() => _then(core.next);
  @override
  Future<void> previous() => _then(core.previous);
  @override
  Future<void> seek(int positionMs) => _then(() => core.seek(positionMs: BigInt.from(positionMs)));
  @override
  Future<void> setShuffle(bool on) => _then(() => core.setShuffle(enabled: on));
  @override
  Future<void> setRepeat(String mode) => _then(() => core.setRepeat(mode: mode));

  @override
  void dispose() {
    _disposed = true;
    _status?.cancel();
    _output?.cancel();
    _events?.cancel();
    _changes.dispose();
  }
}

// ---------------------------------------------------------------- palette

final Map<String, CoverPalette> _paletteCache = {};

/// Colours of a cover: the average, darker, lighter and the most vivid.
Future<CoverPalette> coverPalette(String? path) async {
  if (path == null) return CoverPalette.empty;
  final hit = _paletteCache[path];
  if (hit != null) return hit;
  try {
    final bytes = await File(path).readAsBytes();
    final codec = await ui.instantiateImageCodec(bytes, targetWidth: 24, targetHeight: 24);
    final frame = await codec.getNextFrame();
    final data = await frame.image.toByteData(format: ui.ImageByteFormat.rawRgba);
    frame.image.dispose();
    if (data == null) return CoverPalette.empty;
    double r = 0, g = 0, b = 0;
    var n = 0;
    Color vivid = CoverPalette.empty.vibrant;
    var best = -1.0;
    final scored = <(Color, double, double)>[];
    for (var i = 0; i + 3 < data.lengthInBytes; i += 4) {
      final c = Color.fromARGB(255, data.getUint8(i), data.getUint8(i + 1), data.getUint8(i + 2));
      r += c.r;
      g += c.g;
      b += c.b;
      n++;
      final hsv = HSVColor.fromColor(c);
      final score = hsv.saturation * (1 - (hsv.value - 0.75).abs());
      scored.add((c, hsv.hue, score));
      if (score > best) {
        best = score;
        vivid = c;
      }
    }
    final base = Color.from(alpha: 1, red: r / n, green: g / n, blue: b / n);
    final hv = HSVColor.fromColor(vivid);
    // A second colour: the most vivid one at least 40 degrees of hue away.
    Color? alt;
    var altBest = 0.18;
    for (final (c, hue, score) in scored) {
      final d = (hue - hv.hue).abs();
      if (math.min(d, 360 - d) >= 40 && score > altBest) {
        altBest = score;
        alt = c;
      }
    }
    if (hv.saturation < 0.25) {
      vivid = CoverPalette.empty.vibrant;
      alt = CoverPalette.empty.alt;
    }
    final p = CoverPalette(base, Color.lerp(base, const Color(0xFF000000), 0.62)!, Color.lerp(base, const Color(0xFFFFFFFF), 0.28)!, vivid, alt);
    if (_paletteCache.length > 64) _paletteCache.clear();
    return _paletteCache[path] = p;
  } on Object {
    return CoverPalette.empty;
  }
}

// ---------------------------------------------------------------- the screen

/// Draws one player package full screen, live.
class PlayerScreen extends StatefulWidget {
  final PlayerPackage package;
  final PlayerSource Function() source;

  /// Authoring: reload when the package's files change, show warnings.
  final bool dev;
  const PlayerScreen({super.key, required this.package, required this.source, this.dev = false});

  @override
  State<PlayerScreen> createState() => _PlayerScreenState();
}

class _PlayerScreenState extends State<PlayerScreen> with SingleTickerProviderStateMixin {
  late PlayerPackage _pkg = widget.package;
  late final PlayerSource _source = widget.source();
  late final PlayerLive _live = PlayerLive(_source);
  late final Ticker _ticker;
  PlayerChoices _choices = const PlayerChoices();
  ResolvedPlayer? _resolved;
  CoverPalette _palette = CoverPalette.empty;
  String? _paletteFor;
  Map<String, String> _fonts = {};
  String? _error;
  Timer? _watch;
  DateTime? _stamp;

  @override
  void initState() {
    super.initState();
    _ticker = createTicker((d) => _live.onFrame(d.inMicroseconds / 1e6))..start();
    _live.addListener(_onLive);
    _live.hooks = PlayerHooks(
      close: () => Navigator.of(context).maybePop(),
      customise: _openCustomise,
      setSetting: _setSetting,
    );
    _init();
  }

  Future<void> _init() async {
    _choices = await PlayerStore.choices(_pkg.id);
    await _loadFonts();
    _resolve();
    if (widget.dev) {
      _stamp = _pkg.modified();
      _watch = Timer.periodic(const Duration(seconds: 1), (_) => _checkReload());
    }
  }

  Future<void> _loadFonts() async {
    final out = <String, String>{};
    for (final e in _pkg.fontFiles.entries) {
      final family = 'gko-${_pkg.id}-${e.key}';
      try {
        final loader = FontLoader(family)..addFont(File(e.value).readAsBytes().then(ByteData.sublistView));
        await loader.load();
        out[e.key] = family;
      } on Object {
        // A broken font falls back to the system one.
      }
    }
    _fonts = out;
  }

  Future<void> _checkReload() async {
    final t = _pkg.modified();
    if (_stamp != null && !t.isAfter(_stamp!)) return;
    _stamp = t;
    try {
      _pkg = await PlayerPackage.load(_pkg.dir, origin: _pkg.origin);
      await _loadFonts();
      _error = null;
      _resolve();
    } on Object catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  void _resolve() {
    try {
      final r = _pkg.doc.resolve(_choices);
      _live.settings = r.settings;
      _live.variant = r.variant;
      if (mounted) setState(() => _resolved = r);
    } on PlayerError catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  void _onLive() {
    final art = _live.song?.artwork;
    if (art != _paletteFor) {
      _paletteFor = art;
      coverPalette(art).then((p) {
        if (mounted && _paletteFor == art) setState(() => _palette = p);
      });
    }
    if (mounted) setState(() {});
  }

  void _setSetting(String id, Object? value) {
    final s = _pkg.doc.settings.where((x) => x.id == id).firstOrNull;
    if (s == null) return;
    var v = value;
    if (identical(value, cycleMarker)) {
      if (s.type == 'toggle') {
        v = !truthy(_live.settings[id]);
      } else if (s.options.isNotEmpty) {
        final i = s.options.indexWhere((o) => o.value == _live.settings[id]);
        v = s.options[(i + 1) % s.options.length].value;
      }
    }
    _choose(_choices.copyWith(settings: {..._choices.settings, id: s.coerce(v)}));
  }

  void _choose(PlayerChoices c) {
    _choices = c;
    unawaited(PlayerStore.saveChoices(_pkg.id, c));
    _resolve();
  }

  void _openCustomise() {
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      builder: (_) => CustomiseSheet(doc: _pkg.doc, choices: _choices, look: _live.lookup, onChanged: _choose),
    );
  }

  @override
  void dispose() {
    _watch?.cancel();
    _ticker.dispose();
    _live.removeListener(_onLive);
    _live.dispose();
    _source.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final r = _resolved;
    _live.landscape = MediaQuery.orientationOf(context) == Orientation.landscape;
    if (r == null) {
      return Scaffold(
        backgroundColor: Colors.black,
        body: Center(child: _error == null ? const CircularProgressIndicator() : _ErrorView(error: _error!)),
      );
    }
    final scope = PScope(live: _live, player: r, files: PlayerFiles(_pkg.dir), palette: _palette, dev: widget.dev, fonts: _fonts);
    Widget body;
    try {
      final tree = r.build(_live.lookup);
      final root = buildBlock(tree.root, scope, PAxis.column);
      body = Stack(fit: StackFit.expand, children: [
        if (tree.background != null) Positioned.fill(child: buildBlock(tree.background!, scope, PAxis.stack)),
        r.rootRaw['safeArea'] == false ? root : SafeArea(child: root),
        if (widget.dev && _error != null) Positioned(left: 8, right: 8, bottom: 8, child: _ErrorView(error: _error!)),
      ]);
    } on PlayerError catch (e) {
      body = Center(child: _ErrorView(error: '$e'));
    }
    final bg = scope.color(r.colors['background']) ?? _palette.dark;
    return AnnotatedRegion<SystemUiOverlayStyle>(
      value: SystemUiOverlayStyle.light,
      child: Scaffold(
        backgroundColor: bg,
        body: DefaultTextStyle(style: TextStyle(color: scope.ink(), fontFamily: scope.font('body')), child: body),
      ),
    );
  }
}

class _ErrorView extends StatelessWidget {
  final String error;
  const _ErrorView({required this.error});
  @override
  Widget build(BuildContext context) => Container(
        margin: const EdgeInsets.all(16),
        padding: const EdgeInsets.all(14),
        decoration: BoxDecoration(color: const Color(0xEE2A1414), borderRadius: BorderRadius.circular(12)),
        child: Text(error, style: const TextStyle(color: Color(0xFFFFB4AB), fontFamily: 'monospace', fontSize: 12)),
      );
}

// ---------------------------------------------------------------- customise

/// The settings and variants a player declares, as controls.
class CustomiseSheet extends StatefulWidget {
  final PlayerDoc doc;
  final PlayerChoices choices;
  final Lookup look;
  final ValueChanged<PlayerChoices> onChanged;
  const CustomiseSheet({super.key, required this.doc, required this.choices, required this.look, required this.onChanged});

  @override
  State<CustomiseSheet> createState() => _CustomiseSheetState();
}

class _CustomiseSheetState extends State<CustomiseSheet> {
  late PlayerChoices _c = widget.choices;

  void _set(PlayerChoices c) {
    setState(() => _c = c);
    widget.onChanged(c);
  }

  Object? _value(PlayerSetting s) => s.coerce(_c.settings[s.id]);

  Object? _look(String name) {
    if (name.startsWith('setting.')) {
      final id = name.substring(8);
      final s = widget.doc.settings.where((x) => x.id == id).firstOrNull;
      return s == null ? null : _value(s);
    }
    return widget.look(name);
  }

  @override
  Widget build(BuildContext context) {
    const ink = Color(0xFFECEFEA);
    const soft = Color(0xFF8B938A);
    const accent = Color(0xFFC8F25A);
    final doc = widget.doc;
    final groups = <String?, List<PlayerSetting>>{};
    for (final s in doc.settings) {
      if (s.when != null) {
        try {
          if (!Expr.holds(s.when, _look)) continue;
        } on FormatException {
          continue;
        }
      }
      groups.putIfAbsent(s.group, () => []).add(s);
    }
    Widget chip(String label, bool on, VoidCallback tap, {Color? swatch}) => ChoiceChip(
          label: Text(label),
          selected: on,
          onSelected: (_) => tap(),
          avatar: swatch == null ? null : CircleAvatar(backgroundColor: swatch, radius: 8),
          selectedColor: accent.withValues(alpha: 0.2),
          labelStyle: TextStyle(color: on ? accent : ink),
          side: BorderSide(color: on ? accent : const Color(0xFF2A302B)),
          backgroundColor: GeckoColors.raised,
          showCheckmark: false,
        );

    return DraggableScrollableSheet(
      expand: false,
      initialChildSize: 0.6,
      maxChildSize: 0.92,
      builder: (context, scroll) => ListView(
        controller: scroll,
        padding: const EdgeInsets.fromLTRB(20, 0, 20, 32),
        children: [
          Text(doc.name, style: const TextStyle(color: ink, fontSize: 22, fontWeight: FontWeight.w700)),
          if (doc.author != null) Text('by ${doc.author}', style: const TextStyle(color: soft)),
          const SizedBox(height: 16),
          if (doc.variants.isNotEmpty) ...[
            const Text('STYLE', style: TextStyle(color: soft, fontSize: 11, letterSpacing: 1.4, fontFamily: 'monospace')),
            const SizedBox(height: 8),
            Wrap(spacing: 8, runSpacing: 8, children: [
              chip('Default', _c.variant == null, () => _set(_c.copyWith(clearVariant: true))),
              for (final v in doc.variants) chip(v.label, _c.variant == v.id, () => _set(_c.copyWith(variant: v.id))),
            ]),
            const SizedBox(height: 20),
          ],
          for (final g in groups.entries) ...[
            if (g.key != null) ...[
              Text(g.key!.toUpperCase(), style: const TextStyle(color: soft, fontSize: 11, letterSpacing: 1.4, fontFamily: 'monospace')),
              const SizedBox(height: 4),
            ],
            for (final s in g.value) _setting(s, chip, ink, soft, accent),
            const SizedBox(height: 12),
          ],
          if (doc.settings.isEmpty && doc.variants.isEmpty) const Text('This player has nothing to customise.', style: TextStyle(color: soft)),
          const SizedBox(height: 8),
          TextButton(
            onPressed: () => _set(const PlayerChoices()),
            child: const Text('Reset to defaults', style: TextStyle(color: soft)),
          ),
        ],
      ),
    );
  }

  Widget _setting(PlayerSetting s, Widget Function(String, bool, VoidCallback, {Color? swatch}) chip, Color ink, Color soft, Color accent) {
    final v = _value(s);
    void put(Object? x) => _set(_c.copyWith(settings: {..._c.settings, s.id: x}));
    switch (s.type) {
      case 'toggle':
        return SwitchListTile(
          contentPadding: EdgeInsets.zero,
          title: Text(s.label, style: TextStyle(color: ink)),
          value: truthy(v),
          activeThumbColor: accent,
          onChanged: put,
        );
      case 'slider':
        final d = (toNumber(v) ?? s.min).toDouble();
        return Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Text(s.label, style: TextStyle(color: ink)),
          Slider(
            value: d.clamp(s.min, s.max),
            min: s.min,
            max: s.max <= s.min ? s.min + 1 : s.max,
            divisions: s.step > 0 ? ((s.max - s.min) / s.step).round().clamp(1, 1000) : null,
            activeColor: accent,
            onChanged: put,
          ),
        ]);
      default:
        return Padding(
          padding: const EdgeInsets.symmetric(vertical: 8),
          child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
            Text(s.label, style: TextStyle(color: ink)),
            const SizedBox(height: 8),
            Wrap(spacing: 8, runSpacing: 8, children: [
              for (final o in s.options)
                chip(o.label, v == o.value, () => put(o.value),
                    swatch: s.type == 'color' ? parseColor(o.color, (_) => null) : null),
            ]),
          ]),
        );
    }
  }
}

// ---------------------------------------------------------------- picker

/// The installed players, to open one (and see why one didn't load).
class PlayerPicker extends StatefulWidget {
  const PlayerPicker({super.key});
  @override
  State<PlayerPicker> createState() => _PlayerPickerState();
}

class _PlayerPickerState extends State<PlayerPicker> {
  List<PlayerEntry>? _entries;
  String? _folder;
  bool _dev = false;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final entries = await PlayerStore.list();
    final folder = await PlayerStore.userFolder();
    if (!mounted) return;
    setState(() {
      _entries = entries;
      _folder = folder?.path;
    });
  }

  @override
  Widget build(BuildContext context) {
    final e = _entries;
    return Scaffold(
      appBar: AppBar(title: const Text('Players'), actions: [
        IconButton(onPressed: _load, icon: const Icon(Icons.refresh), tooltip: 'Look again'),
      ]),
      body: e == null
          ? const Center(child: CircularProgressIndicator())
          : ListView(children: [
              SwitchListTile(
                title: const Text('Authoring mode'),
                subtitle: const Text('Reload the player when its files change and show its mistakes'),
                value: _dev,
                onChanged: (v) => setState(() => _dev = v),
              ),
              if (_folder != null)
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 4, 16, 12),
                  child: SelectableText('Your own players go in:\n$_folder/<name>/', style: const TextStyle(fontFamily: 'monospace', fontSize: 12)),
                ),
              ListTile(
                leading: const Icon(Icons.storefront_outlined),
                title: const Text('Get players'),
                subtitle: Text(e.isEmpty ? 'No players installed yet' : 'More from the store'),
                onTap: () async {
                  await Navigator.of(context).push(MaterialPageRoute<void>(builder: (_) => const StoreScreen(kind: 'Players')));
                  _load();
                },
              ),
              for (final entry in e)
                ListTile(
                  leading: Icon(entry.package == null ? Icons.error_outline : Icons.graphic_eq),
                  title: Text(entry.package?.name ?? entry.dir.split('/').last),
                  subtitle: Text(entry.error ?? '${entry.package!.id} · ${entry.origin}${entry.package!.doc.warnings.isEmpty ? '' : ' · ${entry.package!.doc.warnings.length} warnings'}'),
                  onTap: entry.package == null
                      ? null
                      : () => Navigator.of(context).push(MaterialPageRoute<void>(
                            builder: (_) => PlayerScreen(package: entry.package!, source: CoreSource.new, dev: _dev),
                          )),
                ),
            ]),
    );
  }
}
