// Draws a screens package: navigation between its screens, the bottom bar
// and mini player, row data, and the actions screens can take.

import 'dart:async';
import 'dart:io';

import 'package:flutter/rendering.dart';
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

  /// Opened as a tab (fades through) rather than on top of one.
  final bool asTab;
  Map<String, Object?>? row;
  int total = 0;

  /// How far its main list has scrolled (`scroll`).
  double scroll = 0;

  /// Colours of its own cover (`pageCover`, `pageVibrant`…).
  CoverPalette? palette;
  String? paletteFor;
  _Page(this.screen, this.params, this.key, this.asTab);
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
  final HeroController _heroes = HeroController(
    createRectTween: (a, b) => MaterialRectCenterArcTween(begin: a, end: b),
  );
  double _bottomHeight = 0;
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
  late final List<_Page> _pages = [_page(_doc.start, const {}, asTab: true)];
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

  _Page _page(String screen, Map<String, String> params, {bool asTab = false}) {
    final p = _Page(screen, params, _nextKey++, asTab);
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
      final art = widget.data.artworkPath(p.row?['artwork']);
      if (art != p.paletteFor) {
        p.paletteFor = art;
        final pal = await coverPalette(art);
        if (mounted && p.paletteFor == art) setState(() => p.palette = pal);
      }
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

  void _scrolled(_Page p, double v) => p.scroll = v;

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
        ..add(_page(name, const {}, asTab: true));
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
      builder: (_) => CustomiseSheet(doc: _doc.doc, choices: _choices, look: _look, onChanged: _choose),
    );
  }

  // ------------------------------------------------------------ lookup

  Object? _look(String name) => _lookFor(_pages.last, name);

  Object? _lookFor(_Page p, String name) {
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
      case 'scroll':
        return p.scroll;
      case 'hour':
        return DateTime.now().hour;
      case 'greeting':
        final h = DateTime.now().hour;
        return h < 5
            ? 'Late night'
            : h < 12
            ? 'Good morning'
            : h < 18
            ? 'Good afternoon'
            : 'Good evening';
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
    PScope scopeFor(_Page? p) => PScope(
      live: _live,
      player: r,
      files: PlayerFiles(widget.package.dir),
      palette: _palette,
      dev: widget.dev,
      fonts: _fonts,
      data: widget.data,
      onInput: _input,
      pagePalette: p?.palette,
      onScroll: p == null ? null : (v) => _scrolled(p, v),
      press: 0.96,
      look: p == null ? _look : (n) => _lookFor(p, n),
    );
    final scope = scopeFor(null);
    Widget body;
    try {
      final bottomRaw = _doc.screens[_pages.last.screen]!.bottom ? _doc.bottomRaw : null;
      final bottom = bottomRaw == null ? null : r.buildPart(bottomRaw, _look, 'bottom');
      final backdrop = _doc.backgroundRaw == null ? null : r.buildPart(_doc.backgroundRaw!, _look, 'background');
      final floats = _doc.bottomFloats && bottom != null;
      final media = MediaQuery.of(context);

      Widget pageOf(_Page p) {
        final def = _doc.screens[p.screen]!;
        final ps = scopeFor(p);
        final look = ps.look;
        final root = r.buildPart(def.root, look, 'screens.${def.name}');
        final bg = def.background == null ? null : r.buildPart(def.background!, look, 'screens.${def.name}.background');
        return Stack(
          fit: StackFit.expand,
          children: [
            if (bg != null) Positioned.fill(child: buildBlock(bg, ps, PAxis.stack)),
            SafeArea(bottom: bottom == null, child: buildBlock(root, ps, PAxis.column)),
          ],
        );
      }

      Widget nav = Navigator(
        observers: [_heroes],
        onDidRemovePage: (page) {
          final k = page.key;
          if (_pages.length > 1 && k is ValueKey<int> && _pages.last.key == k.value) setState(_pages.removeLast);
        },
        pages: [
          for (final p in _pages)
            _ScreenPage(key: ValueKey(p.key), transition: p.asTab ? 'tab' : _doc.screens[p.screen]!.transition, builder: (_) => pageOf(p)),
        ],
      );
      if (floats) {
        // Screens scroll under the floating bar: their lists end above it.
        nav = MediaQuery(
          data: media.copyWith(padding: media.padding.copyWith(bottom: media.padding.bottom + _bottomHeight)),
          child: nav,
        );
      }
      final bar = bottom == null
          ? null
          : SafeArea(
              top: false,
              child: _Measured(
                onSize: (sz) {
                  if (floats && (sz.height - _bottomHeight).abs() > 0.5) setState(() => _bottomHeight = sz.height);
                },
                child: buildBlock(bottom, scope, PAxis.column, bounded: false),
              ),
            );
      body = Stack(
        fit: StackFit.expand,
        children: [
          if (backdrop != null) Positioned.fill(child: buildBlock(backdrop, scope, PAxis.stack)),
          if (floats) ...[
            Positioned.fill(child: nav),
            Positioned(left: 0, right: 0, bottom: 0, child: bar!),
          ] else
            Column(
              children: [
                Expanded(child: nav),
                ?bar,
              ],
            ),
        ],
      );
    } on PlayerError catch (e) {
      body = Center(child: _Problem('$e'));
    }
    final background = scope.color(r.colors['background']) ?? const Color(0xFF0B0D0C);
    return PopScope(
      canPop: _pages.length == 1 && _tab == _doc.start,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) back();
      },
      // One shared backdrop read for every frosted panel (the floating bar,
      // top bars): much cheaper than each blurring on its own.
      child: BackdropGroup(
        child: AnnotatedRegion<SystemUiOverlayStyle>(
        value: background.computeLuminance() > 0.5 ? SystemUiOverlayStyle.dark : SystemUiOverlayStyle.light,
        child: Scaffold(
          backgroundColor: background,
          body: DefaultTextStyle(style: TextStyle(color: scope.ink(), fontFamily: scope.font('body')), child: body),
        ),
      ),
      ),
    );
  }
}

/// A screen in the navigation stack, drawn fresh whenever the view
/// rebuilds.
class _ScreenPage extends Page<void> {
  final WidgetBuilder builder;
  final String transition;
  const _ScreenPage({required LocalKey super.key, required this.builder, required this.transition});

  @override
  Route<void> createRoute(BuildContext context) => _ScreenRoute(this);
}

class _ScreenRoute extends PageRoute<void> {
  _ScreenRoute(_ScreenPage page) : super(settings: page);

  _ScreenPage get _page => settings as _ScreenPage;

  @override
  Color? get barrierColor => null;
  @override
  String? get barrierLabel => null;
  @override
  bool get maintainState => true;
  // Opaque: once a screen has arrived, the ones under it stop building,
  // painting and ticking. Its transparent parts show the shared backdrop,
  // which sits outside the navigator.
  @override
  bool get opaque => true;
  @override
  Duration get transitionDuration => Duration(milliseconds: _page.transition == 'tab' ? 200 : 340);
  @override
  Duration get reverseTransitionDuration => const Duration(milliseconds: 260);

  @override
  Widget buildPage(BuildContext context, Animation<double> animation, Animation<double> secondaryAnimation) => _page.builder(context);

  @override
  Widget buildTransitions(BuildContext context, Animation<double> a, Animation<double> b, Widget child) {
    return screenTransition(_page.transition, a, b, child);
  }
}

/// How a screen comes in ([a]) and steps back when another covers it ([b]).
Widget screenTransition(String kind, Animation<double> a, Animation<double> b, Widget child) {
  final enter = CurvedAnimation(parent: a, curve: Curves.easeOutQuart, reverseCurve: Curves.easeInCubic);
  final fadeIn = CurvedAnimation(
    parent: a,
    curve: const Interval(0, 0.5, curve: Curves.easeOut),
  );
  // Covered screens recede: fade back and grow slightly, as if left behind.
  final out = CurvedAnimation(parent: b, curve: Curves.easeInOutCubic);
  Widget covered(Widget w) => AnimatedBuilder(
    animation: out,
    child: w,
    builder: (_, w) {
      final t = out.value;
      if (t == 0) return w!;
      return Opacity(
        opacity: (1 - t).clamp(0.0, 1.0),
        child: Transform.scale(scale: 1 + 0.05 * t, child: w),
      );
    },
  );
  switch (kind) {
    case 'tab':
      return FadeTransition(
        opacity: fadeIn,
        child: ScaleTransition(scale: Tween(begin: 0.985, end: 1.0).animate(enter), child: covered(child)),
      );
    case 'slide':
      return SlideTransition(
        position: Tween(begin: const Offset(1, 0), end: Offset.zero).animate(enter),
        child: covered(child),
      );
    case 'rise':
      return FadeTransition(
        opacity: fadeIn,
        child: SlideTransition(
          position: Tween(begin: const Offset(0, 0.12), end: Offset.zero).animate(enter),
          child: covered(child),
        ),
      );
    case 'fade':
      return FadeTransition(opacity: fadeIn, child: covered(child));
  }
  return FadeTransition(
    opacity: fadeIn,
    child: ScaleTransition(scale: Tween(begin: 0.94, end: 1.0).animate(enter), child: covered(child)),
  );
}

/// Tells its parent the size its child laid out at.
class _Measured extends SingleChildRenderObjectWidget {
  final ValueChanged<Size> onSize;
  const _Measured({required this.onSize, super.child});

  @override
  RenderObject createRenderObject(BuildContext context) => _RenderMeasured(onSize);

  @override
  void updateRenderObject(BuildContext context, _RenderMeasured r) => r.onSize = onSize;
}

class _RenderMeasured extends RenderProxyBox {
  ValueChanged<Size> onSize;
  Size? _last;
  _RenderMeasured(this.onSize);

  @override
  void performLayout() {
    super.performLayout();
    if (size != _last) {
      _last = size;
      final s = size;
      SchedulerBinding.instance.addPostFrameCallback((_) => onSize(s));
    }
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
