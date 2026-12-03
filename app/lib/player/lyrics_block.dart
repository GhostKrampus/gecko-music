// The `lyrics` block: synced lyrics that follow the singer.
//
// Word-synced lines fill letter by letter as each word is sung, with a soft
// glow on the word being sung and a gentle swell on held notes. Duets put
// the second voice on the other side; background vocals sit smaller under
// their line. Line-synced lyrics light up line by line; unsynced lyrics
// scroll as text. The view follows the song and pauses following for a
// moment when you scroll; tapping a line seeks to it.

import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';

import 'blocks.dart';
import 'lyrics.dart';
import 'model.dart';

class LyricsBlock extends StatefulWidget {
  final PNode n;
  final PScope s;
  final TextStyle style;
  const LyricsBlock({super.key, required this.n, required this.s, required this.style});

  @override
  State<LyricsBlock> createState() => _LyricsBlockState();
}

class _LyricsBlockState extends State<LyricsBlock> {
  final _scroll = ScrollController();
  List<GlobalKey> _keys = const [];
  GklLyrics? _lyrics;
  int _index = -1;
  DateTime _userUntil = DateTime(0);
  String? _songKey;

  PNode get n => widget.n;
  PScope get s => widget.s;

  /// Lines light up this much before they're sung.
  double get _lead => n.num('lead', -2000, 2000) ?? 120;

  @override
  void initState() {
    super.initState();
    LyricsService.instance.addListener(_onLyrics);
    s.live.frame.addListener(_onFrame);
  }

  @override
  void didUpdateWidget(LyricsBlock old) {
    super.didUpdateWidget(old);
    if (old.s.live != s.live) {
      old.s.live.frame.removeListener(_onFrame);
      s.live.frame.addListener(_onFrame);
    }
  }

  @override
  void dispose() {
    LyricsService.instance.removeListener(_onLyrics);
    s.live.frame.removeListener(_onFrame);
    _scroll.dispose();
    super.dispose();
  }

  void _onLyrics() {
    if (mounted) setState(() {});
  }

  void _onFrame() {
    final l = _lyrics;
    if (l == null || !l.synced) return;
    final i = l.indexAt(s.live.clocks.positionMs + _lead);
    if (i != _index) {
      setState(() => _index = i);
      _follow();
    }
  }

  void _follow({bool jump = false}) {
    if (s.live.still || DateTime.now().isBefore(_userUntil)) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _index < 0 || _index >= _keys.length) return;
      final ctx = _keys[_index].currentContext;
      if (ctx == null) return;
      Scrollable.ensureVisible(
        ctx,
        alignment: n.num('anchor', 0, 1) ?? 0.32,
        duration: jump ? Duration.zero : const Duration(milliseconds: 650),
        curve: Curves.easeOutCubic,
      );
    });
  }

  Color get _bright => s.color(n['color']) ?? s.ink();
  Color get _dim => s.color(n['dim']) ?? _bright.withValues(alpha: 0.30);

  @override
  Widget build(BuildContext context) {
    final song = s.live.snap.song;
    final key = song == null ? null : '${song.id}|${song.title}';
    final lyrics = LyricsService.instance.lyricsFor(song);
    if (key != _songKey || !identical(lyrics, _lyrics)) {
      _songKey = key;
      _lyrics = lyrics;
      _keys = [for (final _ in lyrics?.lines ?? const []) GlobalKey()];
      _index = lyrics == null || !lyrics.synced ? -1 : lyrics.indexAt(s.live.clocks.positionMs + _lead);
      if (_scroll.hasClients) _scroll.jumpTo(0);
      _follow(jump: true);
    }
    final align = switch (n.str('align')) { 'center' => TextAlign.center, 'end' || 'right' => TextAlign.right, _ => TextAlign.left };
    if (lyrics == null) {
      final msg = LyricsService.instance.loading(song) ? (n.str('loading') ?? '') : (n.str('empty') ?? (song == null ? '' : 'No lyrics for this song'));
      return Align(
        alignment: Alignment.center,
        child: Text(msg, textAlign: TextAlign.center, style: widget.style.copyWith(fontSize: (widget.style.fontSize ?? 26) * 0.6, color: _dim)),
      );
    }
    if (s.live.still) return _compact(lyrics, align);
    final lines = <Widget>[];
    for (var i = 0; i < lyrics.lines.length; i++) {
      lines.add(KeyedSubtree(key: _keys[i], child: _line(lyrics, i, align)));
    }
    return LayoutBuilder(builder: (context, c) {
      final pad = c.maxHeight.isFinite ? c.maxHeight * 0.4 : 120.0;
      return NotificationListener<ScrollStartNotification>(
        onNotification: (e) {
          if (e.dragDetails != null) _userUntil = DateTime.now().add(const Duration(seconds: 3));
          return false;
        },
        child: ShaderMask(
          // Fade the top and bottom edges.
          blendMode: BlendMode.dstIn,
          shaderCallback: (r) => const LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            colors: [Color(0x00000000), Color(0xFF000000), Color(0xFF000000), Color(0x00000000)],
            stops: [0, 0.12, 0.85, 1],
          ).createShader(r),
          child: SingleChildScrollView(
            controller: _scroll,
            padding: EdgeInsets.symmetric(vertical: pad),
            child: Column(crossAxisAlignment: _cross(align), children: lines),
          ),
        ),
      );
    });
  }

  CrossAxisAlignment _cross(TextAlign a) => switch (a) { TextAlign.center => CrossAxisAlignment.center, TextAlign.right => CrossAxisAlignment.end, _ => CrossAxisAlignment.start };

  /// Home-screen widgets: the line being sung and the next few, still.
  Widget _compact(GklLyrics l, TextAlign align) {
    final count = (n.num('lines', 1, 8) ?? 3).round();
    final at = math.max(0, l.synced ? _index : 0);
    final shown = <Widget>[];
    for (var i = at; i < l.lines.length && shown.length < count; i++) {
      shown.add(_line(l, i, align));
    }
    return Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: _cross(align), children: shown);
  }

  Widget _line(GklLyrics l, int i, TextAlign align) {
    final line = l.lines[i];
    final base = widget.style.copyWith(height: widget.style.height ?? 1.22);
    final bg = line.background;
    final style = bg ? base.copyWith(fontSize: (base.fontSize ?? 26) * 0.64, fontStyle: FontStyle.italic, fontWeight: FontWeight.w600) : base;
    // Duets: the other voice on the other side.
    var a = align;
    if (line.otherSide) a = align == TextAlign.right ? TextAlign.left : (align == TextAlign.center ? TextAlign.center : TextAlign.right);
    final main = bg ? _mainIndexBefore(l, i) : i;
    final distance = !l.synced || _index < 0 ? 1 : (main - _index).abs();
    final isActive = l.synced && (main == _index || (bg && line.active(s.live.clocks.positionMs)));
    final past = l.synced && main < _index;

    Widget body;
    if (!l.synced) {
      body = Text(line.text, textAlign: a, style: style.copyWith(color: s.inkSoft()));
    } else if (isActive && line.words.isNotEmpty) {
      body = ValueListenableBuilder<int>(
        valueListenable: s.live.frame,
        builder: (context, _, _) => _words(line, style, a, s.live.clocks.positionMs),
      );
    } else {
      body = AnimatedDefaultTextStyle(
        duration: const Duration(milliseconds: 280),
        curve: Curves.easeOut,
        style: style.copyWith(
          color: isActive ? _bright : (past ? _dim.withValues(alpha: _dim.a * 0.8) : _dim),
          shadows: isActive && n.flag('glow', true) ? [Shadow(color: _bright.withValues(alpha: 0.35), blurRadius: 18)] : const [],
        ),
        child: Text(line.text, textAlign: a),
      );
    }
    // Blur lines away from the one being sung.
    if (l.synced && n.flag('blur') && !isActive && distance > 0) {
      final sigma = math.min(distance, 4) * 0.9;
      body = ImageFiltered(imageFilter: ui.ImageFilter.blur(sigmaX: sigma, sigmaY: sigma), child: body);
    }
    // The pause before a line after a long gap: three breathing dots.
    final dots = l.synced && !bg ? _gapDots(l, i, a) : null;
    final gap = n.num('gap', 0, 80) ?? (bg ? 2 : 14);
    Widget out = Padding(
      padding: EdgeInsets.only(bottom: gap, left: line.otherSide ? 24 : 0, right: line.otherSide ? 0 : (a == TextAlign.left ? 24 : 0)),
      child: SizedBox(
        width: double.infinity,
        child: Column(crossAxisAlignment: _cross(a), mainAxisSize: MainAxisSize.min, children: [?dots, body]),
      ),
    );
    if (l.synced && line.start != null && n.flag('seek', true) && !s.live.still) {
      out = GestureDetector(behavior: HitTestBehavior.opaque, onTap: () => s.live.run('seekTo:${line.start}'), child: out);
    }
    return AnimatedScale(
      scale: isActive && !bg ? 1.0 : (n.num('shrink', 0.5, 1) ?? 0.96),
      alignment: switch (a) { TextAlign.right => Alignment.centerRight, TextAlign.center => Alignment.center, _ => Alignment.centerLeft },
      duration: const Duration(milliseconds: 380),
      curve: Curves.easeOutCubic,
      child: out,
    );
  }

  int _mainIndexBefore(GklLyrics l, int i) {
    for (var j = i - 1; j >= 0; j--) {
      if (!l.lines[j].background) return j;
    }
    return i;
  }

  Widget? _gapDots(GklLyrics l, int i, TextAlign a) {
    final line = l.lines[i];
    if (line.start == null) return null;
    var prevEnd = 0;
    for (var j = i - 1; j >= 0; j--) {
      if (!l.lines[j].background) {
        prevEnd = l.lines[j].end ?? l.lines[j].start ?? 0;
        break;
      }
    }
    if (line.start! - prevEnd < 4500) return null;
    return ValueListenableBuilder<int>(
      valueListenable: s.live.frame,
      builder: (context, _, _) {
        final ms = s.live.clocks.positionMs;
        if (ms < prevEnd || ms >= line.start! - 150) return const SizedBox.shrink();
        final p = ((ms - prevEnd) / (line.start! - prevEnd)).clamp(0.0, 1.0);
        final size = (widget.style.fontSize ?? 26) * 0.32;
        return Padding(
          padding: const EdgeInsets.only(bottom: 10),
          child: Row(mainAxisSize: MainAxisSize.min, children: [
            for (var k = 0; k < 3; k++)
              Builder(builder: (_) {
                final lit = ((p * 3) - k).clamp(0.0, 1.0);
                final breathe = 1 + 0.18 * math.sin(s.live.clocks.time * 3 + k);
                return Container(
                  width: size * breathe,
                  height: size * breathe,
                  margin: EdgeInsets.only(right: size * 0.7),
                  decoration: BoxDecoration(shape: BoxShape.circle, color: Color.lerp(_dim, _bright, lit)),
                );
              }),
          ]),
        );
      },
    );
  }

  /// A word-synced line: groups of syllables (a word) wrap together; each
  /// syllable fills letter by letter.
  Widget _words(GklLine line, TextStyle style, TextAlign a, double ms) {
    final groups = <List<GklWord>>[[]];
    for (final w in line.words) {
      groups.last.add(w);
      if (w.text.endsWith(' ')) groups.add([]);
    }
    if (groups.last.isEmpty) groups.removeLast();
    final glow = n.flag('glow', true);
    final soft = n.num('softness', 0, 0.5) ?? 0.12;
    return Wrap(
      alignment: switch (a) { TextAlign.right => WrapAlignment.end, TextAlign.center => WrapAlignment.center, _ => WrapAlignment.start },
      spacing: (style.fontSize ?? 26) * 0.26,
      runSpacing: 2,
      children: [
        for (final g in groups)
          Row(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.baseline, textBaseline: TextBaseline.alphabetic, children: [
            for (final w in g) _piece(w, style, ms, glow, soft),
          ]),
      ],
    );
  }

  Widget _piece(GklWord w, TextStyle style, double ms, bool glow, double soft) {
    final p = w.progress(ms);
    final text = w.text.trimRight();
    if (p <= 0) return Text(text, style: style.copyWith(color: _dim));
    final held = w.end - w.start > 900;
    // Glow while sung, fading out over half a second after.
    final after = ((ms - w.end) / 500).clamp(0.0, 1.0);
    final glowA = glow ? (p < 1 ? 0.55 : 0.55 * (1 - after)) : 0.0;
    final lit = style.copyWith(
      color: const Color(0xFFFFFFFF),
      shadows: glowA > 0.01 ? [Shadow(color: _bright.withValues(alpha: glowA), blurRadius: (style.fontSize ?? 26) * 0.5)] : null,
    );
    Widget child = p >= 1
        ? Text(text, style: lit.copyWith(color: _bright))
        : ShaderMask(
            blendMode: BlendMode.srcIn,
            shaderCallback: (r) => LinearGradient(
              colors: [_bright, _bright, _dim, _dim],
              stops: [0, (p - soft / 2).clamp(0.0, 1.0), (p + soft / 2).clamp(0.0, 1.0), 1],
            ).createShader(r),
            child: Text(text, style: lit),
          );
    // A little lift as it's sung; held notes swell.
    final arc = p < 1 ? math.sin(math.pi * p) : 0.0;
    final lift = -(style.fontSize ?? 26) * 0.06 * (p < 1 ? Curves.easeOut.transform(p) : 1 - after);
    child = Transform.translate(offset: Offset(0, lift), child: child);
    if (held) child = Transform.scale(scale: 1 + 0.07 * arc, child: child);
    return child;
  }
}
