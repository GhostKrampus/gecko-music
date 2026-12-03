// Draws a screens package: navigation between its screens, the bottom bar
// and mini player, row data, and the actions screens can take.

import 'dart:async';
import 'dart:io';

import 'package:flutter/scheduler.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../player/blocks.dart';
import '../player/data.dart';
import '../player/expr.dart';
import '../player/live.dart';
import '../player/model.dart';
import '../player/screen.dart';
import 'model.dart';
import 'store.dart';

/// Load a package's fonts under families unique to it.
Future<Map<String, String>> loadPackageFonts(String id, Map<String, String> files) async {
  final out = <String, String>{};
  for (final e in files.entries) {
    final family = 'gko-$id-${e.key}';
    try {
      final loader = FontLoader(family)..addFont(File(e.value).readAsBytes().then(ByteData.sublistView));
      await loader.load();
      out[e.key] = family;
    } on Object {
      // A broken font falls back to the system one.
    }
  }
  return out;
}

/// One open screen and what it was opened with.
class _Page {
  final String screen;
  final Map<String, String> params;
  final int key;
  Map<String, Object?>? row;
  int total = 0;
  _Page(this.screen, this.params, this.key);
}

/// Parse `album?id=album:5&from=home` into a screen and its parameters.
(String, Map<String, String>) parseOpen(String arg) {
  final q = arg.indexOf('?');
  final name = (q < 0 ? arg : arg.substring(0, q)).trim();
  final params = <String, String>{};
  if (q >= 0) {
    for (final part in arg.substring(q + 1).split('&')) {
      if (part.isEmpty) continue;
      final eq = part.indexOf('=');
      final k = eq < 0 ? part : part.substring(0, eq);
      final v = eq < 0 ? '' : part.substring(eq + 1);
      params[Uri.decodeComponent(k)] = Uri.decodeComponent(v);
    }
  }
  return (name, params);
}

class ScreensView extends StatefulWidget {
  final ScreensPackage package;
  final PlayerSource Function() source;
  final ScreenData data;

  /// Library and app facts screens can read (`library.tracks`,
  /// `scanning`…), refreshed when the data changes.
  final Future<Map<String, Object?>> Function()? facts;

  /// Actions the app handles (opening the player, the store, scanning…).
  final Future<bool> Function(String verb, String arg)? onAction;

  /// Library actions (playing a node, a queue entry).
  final Future<bool> Function(String verb, String arg)? onPlay;
  final bool dev;

  const ScreensView({
    super.key,
    required this.package,
    required this.source,
    required this.data,
    this.facts,
    this.onAction,
    this.onPlay,
    this.dev = false,
  });

  @override
  State<ScreensView> createState() => ScreensViewState();
}

class ScreensViewState extends State<ScreensView> with SingleTickerProviderStateMixin {
  late final PlayerSource _source = widget.source();
  late final PlayerLive _live = PlayerLive(_source);
  late final Ticker _ticker;
  ResolvedPlayer? _resolved;
  PlayerChoices _choices = const PlayerChoices();
  Map<String, String> _fonts = {};
  CoverPalette _palette = CoverPalette.empty;
  String? _paletteFor;
  String? _error;
  String _liveKey = '';
  int _nextKey = 0;
  late String _tab = _doc.start;
  late final List<_Page> _pages = [_page(_doc.start, const {})];
  final Map<String, Object?> _vars = {};
  Map<String, Object?> _facts = const {};

  ScreensDoc get _doc => widget.package.doc;

  /// The screen on top, for tests.
  String get current => _pages.last.screen;

  @override
  void initState() {
    super.initState();
    _ticker = createTicker((d) => _live.onFrame(d.inMicroseconds / 1e6))..start();
    _live.addListener(_onLive);
    _live.hooks = PlayerHooks(
      open: (arg) => open(arg),
      customise: _customise,
      setSetting: _setSetting,
      action: _action,
      close: back,
    );
    widget.data.changes.addListener(_onData);
    _init();
  }

  Future<void> _init() async {
    _choices = await ScreensStore.choices(widget.package.id);
    _fonts = await loadPackageFonts(widget.package.id, widget.package.fontFiles);
    _resolve();
    _onData();
  }

  void _resolve() {
    try {
      final r = _doc.doc.resolve(_choices);
      _live.settings = r.settings;
      _live.variant = r.variant;
      if (mounted) setState(() => _resolved = r);
    } on PlayerError catch (e) {
      if (mounted) setState(() => _error = '$e');
    }
  }

  _Page _page(String screen, Map<String, String> params) {
    final p = _Page(screen, params, _nextKey++);
    _loadRow(p);
    return p;
  }

  /// A screen's `data`: the library node it shows, as `page.*`.
  Future<void> _loadRow(_Page p) async {
    final tpl = _doc.screens[p.screen]?.data;
    if (tpl == null) return;
    final src = fillTemplate(tpl, (n) => n.startsWith('param.') ? p.params[n.substring(6)] : null);
    try {
      final d = await widget.data.load(src.startsWith('library:') ? 'node:${src.substring(8)}' : src, 0, 1);
      if (!mounted) return;
      setState(() {
        p.row = d.items.firstOrNull;
        p.total = d.total;
      });
    } on Object {
      // The page draws without it.
    }
  }

  void _onData() async {
    for (final p in _pages) {
      _loadRow(p);
    }
    final f = widget.facts;
    if (f == null) return;
    try {
      final facts = await f();
      if (mounted) setState(() => _facts = facts);
    } on Object {
      // Facts stay as they were.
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
    // Screens redraw for facts (what plays, playing or not), not for time:
    // progress bars and clocks move by themselves.
    final s = _live.snap;
    final key = '${s.song?.id}|${s.playing}|${s.shuffle}|${s.repeat}|${s.output.bitPerfect}|${s.output.format}|${s.upcoming.length}';
    if (key != _liveKey) {
      _liveKey = key;
      if (mounted) setState(() {});
    }
  }

  // ------------------------------------------------------------ navigation

  /// Run an action as a tap would (tests, deep links).
  Future<bool> run(String action) => _live.run(fillTemplate(action, _look));

  /// Open a screen: `album?id=album:5`.
  void open(String arg) {
    final (name, params) = parseOpen(arg);
    if (!_doc.screens.containsKey(name)) return;
    if (_doc.tabs.any((t) => t.screen == name) && params.isEmpty) {
      tab(name);
      return;
    }
    setState(() => _pages.add(_page(name, params)));
  }

  void back() {
    if (_pages.length > 1) {
      setState(() => _pages.removeLast());
    } else if (_tab != _doc.start) {
      tab(_doc.start);
    }
  }

  void tab(String name) {
    if (!_doc.screens.containsKey(name)) return;
    setState(() {
      _tab = name;
      _pages
        ..clear()
        ..add(_page(name, const {}));
    });
  }

  Future<bool> _action(String verb, String arg) async {
    switch (verb) {
      case 'tab':
        tab(arg);
        return true;
      case 'var':
        final eq = arg.indexOf('=');
        if (eq > 0) setState(() => _vars[arg.substring(0, eq)] = arg.substring(eq + 1));
        return true;
      case 'playNode' || 'shuffleNode' || 'playQueue':
        return await widget.onPlay?.call(verb, arg) ?? false;
    }
    return await widget.onAction?.call(verb, arg) ?? false;
  }

  void _input(String name, String value) => setState(() => _vars[name] = value);

  void _setSetting(String id, Object? value) {
    final s = _doc.doc.settings.where((x) => x.id == id).firstOrNull;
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
    unawaited(ScreensStore.saveChoices(widget.package.id, c));
    _resolve();
  }

  void _customise() {
    showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      showDragHandle: true,
      backgroundColor: const Color(0xFF121513),
      builder: (_) => CustomiseSheet(doc: _doc.doc, choices: _choices, look: _look, onChanged: _choose),
    );
  }

  // ------------------------------------------------------------ lookup

  Object? _look(String name) {
    final p = _pages.last;
    if (name.startsWith('page.')) {
      final f = name.substring(5);
      if (f == 'total') return p.total;
      return p.row?[f];
    }
    if (name.startsWith('param.')) return p.params[name.substring(6)];
    if (name.startsWith('var.')) return _vars[name.substring(4)];
    if (_vars.containsKey(name)) return _vars[name];
    if (_facts.containsKey(name)) return _facts[name];
    switch (name) {
      case 'tab':
        return _tab;
      case 'screen':
        return p.screen;
      case 'canBack':
        return _pages.length > 1;
      case 'hasPage':
        return p.row != null;
    }
    return _live.lookup(name);
  }

  @override
  void dispose() {
    widget.data.changes.removeListener(_onData);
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
        backgroundColor: const Color(0xFF0B0D0C),
        body: Center(child: _error == null ? const CircularProgressIndicator() : _Problem(_error!)),
      );
    }
    final page = _pages.last;
    final def = _doc.screens[page.screen]!;
    final scope = PScope(
      live: _live,
      player: r,
      files: PlayerFiles(widget.package.dir),
      palette: _palette,
      dev: widget.dev,
      fonts: _fonts,
      data: widget.data,
      onInput: _input,
      look: _look,
    );
    Widget body;
    try {
      final root = r.buildPart(def.root, _look, 'screens.${def.name}');
      final bg = def.background == null ? null : r.buildPart(def.background!, _look, 'screens.${def.name}.background');
      final bottomRaw = def.bottom ? _doc.bottomRaw : null;
      final bottom = bottomRaw == null ? null : r.buildPart(bottomRaw, _look, 'bottom');
      body = Stack(fit: StackFit.expand, children: [
        if (bg != null) Positioned.fill(child: buildBlock(bg, scope, PAxis.stack)),
        Column(children: [
          Expanded(
            child: SafeArea(
              bottom: bottom == null,
              child: AnimatedSwitcher(
                duration: const Duration(milliseconds: 220),
                switchInCurve: Curves.easeOutCubic,
                transitionBuilder: (child, a) => FadeTransition(
                  opacity: a,
                  child: SlideTransition(position: Tween(begin: const Offset(0.04, 0), end: Offset.zero).animate(a), child: child),
                ),
                child: KeyedSubtree(key: ValueKey(page.key), child: buildBlock(root, scope, PAxis.column)),
              ),
            ),
          ),
          if (bottom != null) SafeArea(top: false, child: buildBlock(bottom, scope, PAxis.column, bounded: false)),
        ]),
      ]);
    } on PlayerError catch (e) {
      body = Center(child: _Problem('$e'));
    }
    final background = scope.color(r.colors['background']) ?? const Color(0xFF0B0D0C);
    return PopScope(
      canPop: _pages.length == 1 && _tab == _doc.start,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) back();
      },
      child: AnnotatedRegion<SystemUiOverlayStyle>(
        value: background.computeLuminance() > 0.5 ? SystemUiOverlayStyle.dark : SystemUiOverlayStyle.light,
        child: Scaffold(
          backgroundColor: background,
          body: DefaultTextStyle(style: TextStyle(color: scope.ink(), fontFamily: scope.font('body')), child: body),
        ),
      ),
    );
  }
}

class _Problem extends StatelessWidget {
  final String text;
  const _Problem(this.text);
  @override
  Widget build(BuildContext context) => Container(
        margin: const EdgeInsets.all(16),
        padding: const EdgeInsets.all(14),
        decoration: BoxDecoration(color: const Color(0xEE2A1414), borderRadius: BorderRadius.circular(12)),
        child: Text(text, style: const TextStyle(color: Color(0xFFFFB4AB), fontFamily: 'monospace', fontSize: 12)),
      );
}
