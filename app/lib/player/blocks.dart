// Gecko player format: the blocks. Every block type a player can use is
// drawn here. Layout follows the parent (column, row or stack); every block
// can have a background, border, shadow, glass, padding, margin, a tap
// action and motion (see motion.dart).

import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import 'data.dart';
import 'effect.dart';
import 'expr.dart';
import 'live.dart';
import 'lyrics_block.dart';
import 'model.dart';
import 'motion.dart';
import 'shader.dart';
import 'svg_path.dart';

/// Colours taken from the cover: the average, a darker and lighter
/// version, and the most vivid colour.
class CoverPalette {
  final Color base, dark, light, vibrant;

  /// A second vivid colour, a different hue from [vibrant] when the cover
  /// has one (`coverAlt`).
  final Color alt;
  const CoverPalette(this.base, this.dark, this.light, this.vibrant, [Color? alt]) : alt = alt ?? vibrant;

  /// Without a cover: Gecko's own iris and rose.
  static const empty = CoverPalette(Color(0xFF17142A), Color(0xFF07060C), Color(0xFF2F2A48), Color(0xFF9D8CFF), Color(0xFFFF6FAE));
}

/// Files inside the player's package folder. Paths can't leave it.
class PlayerFiles {
  final String dir;
  final Map<String, String> _text = {};
  PlayerFiles(this.dir);

  String? path(String rel) {
    final clean = rel.replaceAll('\\', '/');
    if (clean.startsWith('/') || clean.split('/').contains('..') || clean.contains('://')) return null;
    final f = File('$dir/$clean');
    return f.existsSync() ? f.path : null;
  }

  String? text(String rel, int maxBytes) {
    final hit = _text[rel];
    if (hit != null) return hit;
    final p = path(rel);
    if (p == null) return null;
    final f = File(p);
    if (f.lengthSync() > maxBytes) return null;
    return _text[rel] = f.readAsStringSync();
  }
}

/// Everything a block needs to draw.
class PScope {
  final PlayerLive live;
  final ResolvedPlayer player;
  final PlayerFiles files;
  final CoverPalette palette;
  final bool dev;
  final Map<String, String> fonts;

  /// Rows for `list` blocks (screens only).
  final ScreenData? data;

  /// Text typed in `field` blocks, by their `bind` name (screens only).
  final void Function(String name, String value)? onInput;
  final Lookup? _look;

  /// Colours of the open page's own cover (an album's), as `pageCover`,
  /// `pageDark`, `pageLight` and `pageVibrant` (screens only).
  final CoverPalette? pagePalette;

  /// Told how far the screen's main list has scrolled, read back as
  /// `scroll` (screens only).
  final ValueChanged<double>? onScroll;

  /// How far tappable blocks shrink while pressed, unless they set `press`
  /// themselves (screens use 0.96; players default to none).
  final double? press;

  /// Drawing a home-screen widget: mark where taps and live progress go
  /// (see [BlockZone]), since the picture itself can't be tapped.
  final bool zones;

  /// The widget host draws progress bars itself (they move without a new
  /// picture), so they are left out of the picture.
  final bool nativeProgress;

  PScope({
    required this.live,
    required this.player,
    required this.files,
    required this.palette,
    this.dev = false,
    this.fonts = const {},
    this.data,
    this.onInput,
    this.pagePalette,
    this.onScroll,
    this.press,
    this.zones = false,
    this.nativeProgress = false,
    Lookup? look,
    // A named parameter can't be private, so it can't initialise `_look` itself.
    // ignore: prefer_initializing_formals
  }) : _look = look;

  /// The same scope with another lookup (a list row's `item.*` in front).
  PScope withLook(Lookup look) => PScope(
    live: live,
    player: player,
    files: files,
    palette: palette,
    dev: dev,
    fonts: fonts,
    data: data,
    onInput: onInput,
    pagePalette: pagePalette,
    onScroll: onScroll,
    press: press,
    zones: zones,
    nativeProgress: nativeProgress,
    look: look,
  );

  /// The same scope for blocks inside a list: rows don't report scrolling.
  PScope get nested => onScroll == null
      ? this
      : PScope(
          live: live,
          player: player,
          files: files,
          palette: palette,
          dev: dev,
          fonts: fonts,
          data: data,
          onInput: onInput,
          pagePalette: pagePalette,
          press: press,
          look: _look,
        );

  Lookup get look => _look ?? live.lookup;

  /// Run a tap action, with `{name}` templates filled from this scope.
  Future<bool> run(String action) => live.run(fillTemplate(action, look));
  Map<String, Object?> get keyframes => player.keyframes;

  Color? token(String name) => _token(name, 0);

  Color? _token(String name, int depth) {
    final own = player.colors[name];
    if (own != null && depth < 6) {
      final c = parseColor(own, (t) => _token(t, depth + 1));
      if (c != null) return c;
    }
    switch (name) {
      case 'ink':
        return const Color(0xFFF2F4F0);
      case 'inkSoft':
        return const Color(0xB3F2F4F0);
      case 'inkFaint':
        return const Color(0x59F2F4F0);
      case 'accent':
        return palette.vibrant;
      case 'cover':
        return palette.base;
      case 'coverDark':
        return palette.dark;
      case 'coverLight':
        return palette.light;
      case 'coverVibrant':
        return palette.vibrant;
      case 'coverAlt':
        return palette.alt;
      case 'pageAlt':
        return (pagePalette ?? palette).alt;
      case 'pageCover':
        return (pagePalette ?? palette).base;
      case 'pageDark':
        return (pagePalette ?? palette).dark;
      case 'pageLight':
        return (pagePalette ?? palette).light;
      case 'pageVibrant':
        return (pagePalette ?? palette).vibrant;
      case 'surface':
        return const Color(0x1FFFFFFF);
      case 'background':
        return palette.dark;
      case 'good':
        return const Color(0xFF8BE28B);
      case 'warn':
        return const Color(0xFFFFB454);
    }
    return null;
  }

  Color? color(Object? v) => parseColor(v, token);
  Color ink() => token('ink')!;
  Color inkSoft() => token('inkSoft')!;
  String? font(String? name) => name == null ? null : (fonts[name] ?? name);
}

/// The axis a block sits in, which decides how it sizes.
enum PAxis { column, row, stack }

// ---------------------------------------------------------------- sizes

/// `120`, `"50%"`, `"40vw"`, `"30vh"` or `"fill"`.
double? sizeOf(Object? v, BuildContext context) {
  if (v is num) return v.toDouble();
  if (v is! String) return null;
  final s = v.trim();
  if (s == 'fill') return double.infinity;
  final screen = MediaQuery.sizeOf(context);
  if (s.endsWith('vw')) return (double.tryParse(s.substring(0, s.length - 2)) ?? 0) * screen.width / 100;
  if (s.endsWith('vh')) return (double.tryParse(s.substring(0, s.length - 2)) ?? 0) * screen.height / 100;
  if (s.endsWith('%')) return null; // handled with FractionallySizedBox
  return double.tryParse(s);
}

double? _fraction(Object? v) {
  if (v is String && v.trim().endsWith('%')) {
    final d = double.tryParse(v.trim().replaceAll('%', ''));
    if (d != null) return (d / 100).clamp(0.0, 1.0);
  }
  return null;
}

EdgeInsets? insetsOf(Object? v) {
  if (v is num) return EdgeInsets.all(v.toDouble().clamp(0, 400));
  if (v is List) {
    final n = [for (final x in v) (toNumber(x) ?? 0).clamp(0, 400).toDouble()];
    if (n.length == 2) return EdgeInsets.symmetric(vertical: n[0], horizontal: n[1]);
    if (n.length == 4) return EdgeInsets.fromLTRB(n[3], n[0], n[1], n[2]);
    if (n.length == 1) return EdgeInsets.all(n[0]);
  }
  if (v is Map) {
    double g(String k) => (toNumber(v[k]) ?? 0).clamp(0, 400).toDouble();
    final h = toNumber(v['x']) ?? toNumber(v['horizontal']);
    final vv = toNumber(v['y']) ?? toNumber(v['vertical']);
    return EdgeInsets.fromLTRB(
      v.containsKey('left') ? g('left') : (h ?? 0),
      v.containsKey('top') ? g('top') : (vv ?? 0),
      v.containsKey('right') ? g('right') : (h ?? 0),
      v.containsKey('bottom') ? g('bottom') : (vv ?? 0),
    );
  }
  return null;
}

Alignment? alignOf(String? a) {
  switch (a?.trim()) {
    case 'center':
      return Alignment.center;
    case 'top':
      return Alignment.topCenter;
    case 'bottom':
      return Alignment.bottomCenter;
    case 'start' || 'left':
      return Alignment.centerLeft;
    case 'end' || 'right':
      return Alignment.centerRight;
    case 'top start' || 'top left' || 'topStart':
      return Alignment.topLeft;
    case 'top end' || 'top right' || 'topEnd':
      return Alignment.topRight;
    case 'bottom start' || 'bottom left' || 'bottomStart':
      return Alignment.bottomLeft;
    case 'bottom end' || 'bottom right' || 'bottomEnd':
      return Alignment.bottomRight;
  }
  return null;
}

CrossAxisAlignment _cross(String? a, CrossAxisAlignment d) => switch (a) {
      'start' || 'left' || 'top' => CrossAxisAlignment.start,
      'end' || 'right' || 'bottom' => CrossAxisAlignment.end,
      'center' => CrossAxisAlignment.center,
      'stretch' => CrossAxisAlignment.stretch,
      _ => d,
    };

MainAxisAlignment _main(String? j) => switch (j) {
      'center' => MainAxisAlignment.center,
      'end' => MainAxisAlignment.end,
      'between' || 'spaceBetween' => MainAxisAlignment.spaceBetween,
      'around' || 'spaceAround' => MainAxisAlignment.spaceAround,
      'evenly' || 'spaceEvenly' => MainAxisAlignment.spaceEvenly,
      _ => MainAxisAlignment.start,
    };

FontWeight _weight(Object? w, FontWeight d) {
  final n = toNumber(w);
  if (n != null) return FontWeight.values[((n / 100).round() - 1).clamp(0, 8)];
  return switch (w) {
    'thin' => FontWeight.w100,
    'light' => FontWeight.w300,
    'normal' || 'regular' => FontWeight.w400,
    'medium' => FontWeight.w500,
    'semibold' => FontWeight.w600,
    'bold' => FontWeight.w700,
    'heavy' || 'black' => FontWeight.w900,
    _ => d,
  };
}

TextAlign _textAlign(String? a) => switch (a) {
      'start' || 'left' => TextAlign.left,
      'end' || 'right' => TextAlign.right,
      'center' => TextAlign.center,
      _ => TextAlign.start,
    };

// ---------------------------------------------------------------- the tree

/// Draw [n] for a parent laid out along [axis]. [bounded]: the parent has a
/// fixed size along its axis, so blocks may grow into it.
Widget buildBlock(PNode n, PScope s, PAxis axis, {bool bounded = true}) {
  if (n.has('when') && !_holds(n.str('when'), s)) return const SizedBox.shrink();
  if (!blockTypes.contains(n.type) || n.type == 'use') return const SizedBox.shrink();
  return Builder(builder: (context) => _Block(n: n, s: s, axis: axis, bounded: bounded));
}

bool _holds(String? cond, PScope s) {
  try {
    return Expr.holds(cond, s.look);
  } on FormatException {
    return false;
  }
}

/// Lay out a parent's children, giving `flex`/`grow` blocks a share of the
/// room when there is room to share.
List<Widget> _kids(List<PNode> kids, PScope s, PAxis axis, bool bounded, double gap) {
  final out = <Widget>[];
  for (final c in kids) {
    if (c.has('when') && !_holds(c.str('when'), s)) continue;
    if (out.isNotEmpty && gap > 0 && axis != PAxis.stack) {
      out.add(SizedBox(width: axis == PAxis.row ? gap : null, height: axis == PAxis.column ? gap : null));
    }
    out.add(_placed(c, s, axis, bounded));
  }
  return out;
}

Widget _placed(PNode c, PScope s, PAxis axis, bool bounded) {
  final flex = c.num('flex', 0, 100) ?? (c.flag('grow') ? 1 : null);
  if (axis == PAxis.stack) {
    final child = buildBlock(c, s, axis);
    final l = toNumber(c['left']), t = toNumber(c['top']), r = toNumber(c['right']), b = toNumber(c['bottom']);
    if (c.flag('inset') || c['inset'] == 0) return Positioned.fill(child: child);
    if (l != null || t != null || r != null || b != null) {
      return Positioned(left: l, top: t, right: r, bottom: b, child: child);
    }
    final a = alignOf(c.str('align'));
    return a == null ? child : Align(alignment: a, child: child);
  }
  if (bounded && flex != null && flex > 0) {
    return Expanded(flex: flex.round().clamp(1, 100), child: buildBlock(c, s, axis, bounded: true));
  }
  final child = buildBlock(c, s, axis, bounded: false);
  // Words in a row shrink (with an ellipsis) instead of overflowing.
  if (axis == PAxis.row && !c.has('width') && _shrinks(c)) return Flexible(child: child);
  return child;
}

bool _shrinks(PNode c) => const {'text', 'title', 'artist', 'album', 'quality', 'column', 'progress', 'spectrum', 'queue', 'box', 'field', 'lyrics'}.contains(c.type);

class _Block extends StatelessWidget {
  final PNode n;
  final PScope s;
  final PAxis axis;
  final bool bounded;
  const _Block({required this.n, required this.s, required this.axis, required this.bounded});

  @override
  Widget build(BuildContext context) {
    Widget w = switch (n.type) {
      'column' || 'box' => _flex(context, Axis.vertical),
      'row' => _flex(context, Axis.horizontal),
      'stack' => _stack(context),
      'scroll' => _scroll(context),
      'space' => _space(),
      'text' => _text(context, n.str('text') ?? '', 15, FontWeight.w500, s.inkSoft()),
      'title' => _text(context, n.str('text') ?? '{title}', 24, FontWeight.w700, s.ink(), lines: 2),
      'artist' => _text(context, n.str('text') ?? '{artist}', 16, FontWeight.w500, s.inkSoft()),
      'album' => _text(context, n.str('text') ?? '{album}', 14, FontWeight.w500, s.inkSoft()),
      'time' => _TimeText(n: n, s: s, style: _style(context, 13, FontWeight.w500, s.inkSoft())),
      'quality' => _quality(context),
      'cover' => _cover(context),
      'image' => _image(context),
      'shape' => _shape(context),
      'path' => _path(context),
      'icon' => _icon(context),
      'button' => _button(context),
      'controls' => _controls(context),
      'progress' => s.zones ? _progressZone() : _ProgressBar(n: n, s: s),
      'meter' => _meter(context),
      'spectrum' => _spectrum(context),
      'queue' => _queue(context),
      'lyrics' => LyricsBlock(n: n, s: s, style: _style(context, 26, FontWeight.w800, s.ink())),
      'shader' => _shader(context),
      'blur' => _blur(context),
      'effect' => _effect(context),
      'list' => ListBlock(n: n, s: s, axis: axis),
      'field' => _FieldBlock(n: n, s: s, style: _style(context, 16, FontWeight.w500, s.ink())),
      _ => const SizedBox.shrink(),
    };
    w = _decorate(context, w);
    w = _sized(context, w);
    final tap = n.str('tap');
    final long = n.str('longPress');
    final tappable = tap != null || long != null || (n.type == 'button' && n.str('action') != null);
    if ((tap != null || long != null) && n.type != 'button') {
      final haptic = n.flag('haptic');
      w = GestureDetector(
        behavior: HitTestBehavior.opaque,
        onTap: tap == null
            ? null
            : () {
                if (haptic) HapticFeedback.selectionClick();
                s.run(tap);
              },
        onLongPress: long == null
            ? null
            : () {
                HapticFeedback.mediumImpact();
                s.run(long);
              },
        child: w,
      );
    }
    if (tappable) {
      final press = n['press'] == false ? null : (n.num('press', 0.5, 1.2) ?? s.press);
      if (press != null && press != 1) w = _Pressable(scale: press, child: w);
    }
    if (s.zones && tappable) {
      final action = tap ?? n.str('action');
      if (action != null) w = MetaData(metaData: BlockZone('tap', action: fillTemplate(action, s.look)), behavior: HitTestBehavior.opaque, child: w);
    }
    final hero = n.str('hero');
    if (hero != null && hero.isNotEmpty) {
      final tag = fillTemplate(hero, s.look);
      if (tag.isNotEmpty) w = Hero(tag: 'gko:$tag', transitionOnUserGestures: true, child: w);
    }
    final margin = insetsOf(n['margin']);
    if (margin != null) w = Padding(padding: margin, child: w);
    return Motion(node: n, live: s.live, keyframes: s.keyframes, lookup: s.look, child: w);
  }

  /// A progress bar in a home-screen widget: marked so the host can lay a
  /// live bar over it, and left out of the picture when it does.
  Widget _progressZone() {
    final color = s.color(n['color']) ?? s.ink();
    final zone = BlockZone(
      'progress',
      color: color,
      track: s.color(n['track']) ?? color.withValues(alpha: 0.22),
      thickness: n.num('thickness', 1, 60) ?? 4,
    );
    final bar = _ProgressBar(n: n, s: s);
    return MetaData(metaData: zone, child: s.nativeProgress ? Opacity(opacity: 0, child: bar) : bar);
  }

  // ------------------------------------------------ decoration and size

  Widget _sized(BuildContext context, Widget w) {
    if (n.type == 'cover' || n.type == 'space' || n.type == 'icon' || n.type == 'button' || n.type == 'path') return w;
    final aspect = _aspect(n['aspect']);
    // Centred so a block with a fixed area (a `flex` block) keeps its shape.
    if (aspect != null) w = Center(child: AspectRatio(aspectRatio: aspect, child: w));
    final width = sizeOf(n['width'], context), height = sizeOf(n['height'], context);
    final fw = _fraction(n['width']), fh = _fraction(n['height']);
    if (fw != null || fh != null) w = FractionallySizedBox(widthFactor: fw, heightFactor: fh, child: w);
    if (width != null || height != null) {
      w = SizedBox(
        width: width == double.infinity && axis == PAxis.row ? null : width,
        height: height == double.infinity && axis == PAxis.column && !bounded ? null : height,
        child: w,
      );
    }
    final minW = n.num('minWidth', 0), maxW = n.num('maxWidth', 0), minH = n.num('minHeight', 0), maxH = n.num('maxHeight', 0);
    if (minW != null || maxW != null || minH != null || maxH != null) {
      w = ConstrainedBox(
        constraints: BoxConstraints(minWidth: minW ?? 0, maxWidth: maxW ?? double.infinity, minHeight: minH ?? 0, maxHeight: maxH ?? double.infinity),
        child: w,
      );
    }
    return w;
  }

  BorderRadius? _radius() {
    final c = n['corner'];
    if (c is num) return BorderRadius.circular(c.toDouble().clamp(0, 1000));
    if (c is List && c.length == 4) {
      Radius r(int i) => Radius.circular((toNumber(c[i]) ?? 0).clamp(0, 1000).toDouble());
      return BorderRadius.only(topLeft: r(0), topRight: r(1), bottomRight: r(2), bottomLeft: r(3));
    }
    return null;
  }

  /// background / gradient / cover-art / picture, border, shadow, glass, padding.
  Widget _decorate(BuildContext context, Widget w) {
    // A button's padding sits inside its own background (see _button).
    final padding = n.type == 'button' ? null : insetsOf(n['padding']);
    final glassV = n['glass'];
    // Buttons paint their own background (with the tap ripple), unless glass.
    final bg = n.type == 'button' && (glassV == null || glassV == false) ? null : n['background'];
    final border = n.num('border', 0, 40);
    final shadow = n['shadow'];
    final glass = n['glass'];
    final radius = _radius() ??
        ((n.str('shape') == 'circle' && n.type != 'cover') || n.type == 'button' ? BorderRadius.circular(9999) : null);
    if (padding == null && bg == null && border == null && (shadow == null || shadow == false) && glass == null && !n.flag('clip')) return w;

    if (padding != null) w = Padding(padding: padding, child: w);
    Gradient? gradient;
    Color? fill;
    Widget? under;
    if (bg is Map) {
      final m = bg.cast<String, Object?>();
      if (m['colors'] is List) {
        gradient = _gradient(m);
      } else if (m['cover'] != null || m['image'] != null) {
        under = _pictureLayer(context, m);
      }
      fill ??= s.color(m['color']);
    } else {
      fill = s.color(bg);
    }
    final shadows = _shadows(shadow);
    final deco = BoxDecoration(
      color: glass == null ? fill : null,
      gradient: glass == null ? gradient : null,
      borderRadius: radius,
      border: border == null ? null : Border.all(width: border, color: s.color(n['borderColor']) ?? const Color(0x2EFFFFFF)),
    );
    if (glass != null && glass != false) {
      final blur = glass is num ? glass.toDouble() : (glass is Map ? (toNumber(glass['blur']) ?? 24) : 24.0);
      final tint = fill ?? (glass is Map ? s.color(glass['tint']) : null) ?? const Color(0x1AFFFFFF);
      w = ClipRRect(
        borderRadius: radius ?? BorderRadius.zero,
        child: BackdropFilter.grouped(
          filter: ui.ImageFilter.blur(sigmaX: blur.clamp(0, 80) / 2, sigmaY: blur.clamp(0, 80) / 2),
          child: DecoratedBox(
            decoration: BoxDecoration(color: tint, gradient: gradient, borderRadius: radius),
            child: w,
          ),
        ),
      );
      if (border != null) {
        w = DecoratedBox(
          decoration: BoxDecoration(borderRadius: radius, border: Border.all(width: border, color: s.color(n['borderColor']) ?? const Color(0x2EFFFFFF))),
          position: DecorationPosition.foreground,
          child: w,
        );
      }
      if (shadows != null) w = shadowed(w, shadows, radius, BoxShape.rectangle);
      return w;
    }
    if (under != null) {
      w = Stack(fit: StackFit.passthrough, children: [Positioned.fill(child: under), w]);
    }
    if (radius != null && (under != null || n.flag('clip') || _clipsKids())) {
      w = ClipRRect(borderRadius: radius, child: w);
    }
    w = DecoratedBox(decoration: deco, child: w);
    return shadows == null ? w : shadowed(w, shadows, radius, BoxShape.rectangle);
  }

  bool _clipsKids() => const {'stack', 'column', 'row', 'box', 'scroll', 'shader', 'image'}.contains(n.type);

  List<BoxShadow>? _shadows(Object? v) {
    if (v == null || v == false) return null;
    if (v == true) return const [BoxShadow(color: Color(0x66000000), blurRadius: 30, offset: Offset(0, 14))];
    if (v is Map) {
      return [
        BoxShadow(
          color: s.color(v['color']) ?? const Color(0x66000000),
          blurRadius: (toNumber(v['blur']) ?? 30).clamp(0, 200).toDouble(),
          spreadRadius: (toNumber(v['spread']) ?? 0).clamp(-100, 100).toDouble(),
          offset: Offset((toNumber(v['x']) ?? 0).toDouble(), (toNumber(v['y']) ?? 14).toDouble()),
        )
      ];
    }
    return null;
  }

  Gradient _gradient(Map<String, Object?> m, {double slide = 0}) {
    final colors = [for (final c in m['colors'] as List) s.color(c) ?? const Color(0x00000000)];
    if (colors.length < 2) colors.add(colors.isEmpty ? const Color(0x00000000) : colors.first);
    final stopsRaw = m['stops'];
    final stops = stopsRaw is List && stopsRaw.length == colors.length ? [for (final x in stopsRaw) (toNumber(x) ?? 0).clamp(0.0, 1.0).toDouble()] : null;
    switch (m['type'] ?? m['gradient']) {
      case 'radial':
        return RadialGradient(colors: colors, stops: stops, radius: (toNumber(m['radius']) ?? 0.8).toDouble(), center: alignOf(m['center']?.toString()) ?? Alignment.center);
      case 'sweep':
        return SweepGradient(colors: colors, stops: stops);
    }
    final angle = (toNumber(m['angle']) ?? 180) * math.pi / 180;
    // CSS-style angle: 0 points up, 90 right, 180 down.
    final dx = math.sin(angle), dy = -math.cos(angle);
    if (slide != 0) {
      // A sliding gradient repeats, so the colours flow through the words.
      final o = slide * 2 - 2;
      return LinearGradient(
        colors: [...colors, colors.first],
        begin: Alignment(-dx + o * dx, -dy + o * dy),
        end: Alignment(dx + o * dx, dy + o * dy),
        tileMode: TileMode.repeated,
      );
    }
    return LinearGradient(colors: colors, stops: stops, begin: Alignment(-dx, -dy), end: Alignment(dx, dy));
  }

  /// A full-bleed picture behind a block: the cover (blurred, dimmed) or a
  /// picture from the package.
  Widget _pictureLayer(BuildContext context, Map<String, Object?> m) {
    final blur = (toNumber(m['blur']) ?? 0).clamp(0, 120).toDouble();
    final dim = (toNumber(m['dim']) ?? 0).clamp(0.0, 1.0).toDouble();
    final scale = (toNumber(m['scale']) ?? (blur > 0 ? 1.3 : 1)).clamp(1, 4).toDouble();
    final path = m['cover'] != null ? _songFor(m['cover'])?.artwork : s.files.path(m['image'].toString());
    Widget pic = path == null
        ? DecoratedBox(decoration: BoxDecoration(color: s.palette.dark))
        : Image.file(File(path), fit: BoxFit.cover, cacheWidth: blur > 20 ? 200 : 900, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox());
    if (scale != 1) pic = Transform.scale(scale: scale, child: pic);
    if (blur > 0) pic = ImageFiltered(imageFilter: ui.ImageFilter.blur(sigmaX: blur / 2, sigmaY: blur / 2, tileMode: TileMode.clamp), child: pic);
    return Stack(fit: StackFit.expand, children: [
      ClipRect(child: pic),
      if (dim > 0) ColoredBox(color: Color.fromRGBO(0, 0, 0, dim)),
    ]);
  }

  PSong? _songFor(Object? which) {
    if (which == 'item' || which == 'page') {
      final art = s.data?.artworkPath(s.look('$which.artwork'));
      return PSong(id: '', title: '', artwork: art);
    }
    final snap = s.live.snap;
    return switch (which) {
      'next' => snap.upcoming.firstOrNull,
      'prev' || 'previous' => snap.previous,
      _ => snap.song,
    };
  }

  double? _aspect(Object? v) {
    if (v is num) return v.toDouble().clamp(0.1, 10);
    if (v is String) {
      final p = v.split(RegExp('[:/x]'));
      if (p.length == 2) {
        final a = double.tryParse(p[0]), b = double.tryParse(p[1]);
        if (a != null && b != null && b > 0) return (a / b).clamp(0.1, 10);
      }
      return double.tryParse(v)?.clamp(0.1, 10);
    }
    return null;
  }

  // ------------------------------------------------ groups

  Widget _flex(BuildContext context, Axis dir) {
    final isRow = dir == Axis.horizontal;
    final gap = n.num('gap', 0, 400) ?? (isRow ? 12 : 12);
    // A block with a height (or that grows) gives its column room to share.
    final hasMain = isRow ? n.has('width') || axis == PAxis.column || bounded : n.has('height') || bounded;
    final kids = _kids(n.children, s, isRow ? PAxis.row : PAxis.column, hasMain, gap);
    final justify = _main(n.str('justify'));
    final cross = _cross(n.str('align'), isRow ? CrossAxisAlignment.center : CrossAxisAlignment.center);
    return Flex(
      direction: dir,
      mainAxisAlignment: justify,
      crossAxisAlignment: cross,
      mainAxisSize: hasMain && (justify != MainAxisAlignment.start || kids.any((k) => k is Expanded)) ? MainAxisSize.max : MainAxisSize.min,
      children: kids,
    );
  }

  Widget _stack(BuildContext context) {
    return Stack(
      alignment: alignOf(n.str('align')) ?? Alignment.center,
      fit: n.flag('expand') ? StackFit.expand : StackFit.loose,
      clipBehavior: n.flag('clip') ? Clip.hardEdge : Clip.none,
      children: _kids(n.children, s, PAxis.stack, true, 0),
    );
  }

  Widget _scroll(BuildContext context) {
    final row = n.str('direction') == 'row';
    final gap = n.num('gap', 0, 400) ?? 12;
    final report = row ? null : s.onScroll;
    final kids = _kids(n.children, report == null ? s : s.nested, row ? PAxis.row : PAxis.column, false, gap);
    final pad = report == null ? EdgeInsets.zero : EdgeInsets.only(bottom: MediaQuery.paddingOf(context).bottom);
    Widget view = SingleChildScrollView(
      scrollDirection: row ? Axis.horizontal : Axis.vertical,
      physics: const BouncingScrollPhysics(parent: AlwaysScrollableScrollPhysics()),
      padding: pad,
      child: Flex(
        direction: row ? Axis.horizontal : Axis.vertical,
        crossAxisAlignment: _cross(n.str('align'), row ? CrossAxisAlignment.center : CrossAxisAlignment.stretch),
        mainAxisSize: MainAxisSize.min,
        children: kids,
      ),
    );
    if (report != null) view = ScrollReporter(onScroll: report, child: view);
    return view;
  }

  Widget _space() {
    final size = n.num('size', 0, 2000) ?? 16;
    if (n.flag('grow') || n.has('flex')) return const SizedBox.shrink();
    return switch (axis) {
      PAxis.row => SizedBox(width: size),
      PAxis.column => SizedBox(height: size),
      PAxis.stack => SizedBox.square(dimension: size),
    };
  }

  // ------------------------------------------------ words

  TextStyle _style(BuildContext context, double size, FontWeight weight, Color color) {
    final sz = n.num('size', 4, 200) ?? size;
    final sh = n['textShadow'];
    return TextStyle(
      fontSize: sz,
      fontWeight: _weight(n['weight'], weight),
      color: s.color(n['color']) ?? color,
      letterSpacing: n.num('spacing', -10, 40),
      height: n.num('lineHeight', 0.5, 4),
      fontStyle: n.flag('italic') ? FontStyle.italic : FontStyle.normal,
      // Without a font of its own, text uses the package's `body` font.
      fontFamily: s.font(n.str('font') ?? (s.fonts.containsKey('body') ? 'body' : null)),
      // Package fonts are often variable fonts: pick the weight on the axis.
      fontVariations: (s.font(n.str('font') ?? 'body') ?? '').startsWith('gko-') ? [ui.FontVariation.weight(_weight(n['weight'], weight).value.toDouble())] : null,
      fontFeatures: n.flag('tabular') ? const [ui.FontFeature.tabularFigures()] : null,
      shadows: sh == null || sh == false
          ? null
          : [Shadow(color: s.color(sh is Map ? sh['color'] : null) ?? const Color(0x99000000), blurRadius: (sh is Map ? toNumber(sh['blur']) : null)?.toDouble() ?? 12)],
    );
  }

  Widget _text(BuildContext context, String template, double size, FontWeight weight, Color color, {int lines = 1}) {
    var value = fillTemplate(template, s.look);
    if (n.flag('upper')) value = value.toUpperCase();
    final style = _style(context, size, weight, color);
    final maxLines = n.num('lines', 1, 40)?.round() ?? lines;
    final gradient = n['gradient'];
    if (gradient is Map && gradient['colors'] is List) {
      // Words filled with a gradient; `shimmer` slides it along.
      final g = gradient.cast<String, Object?>();
      final shimmer = toNumber(g['shimmer']) ?? (g['shimmer'] == true ? 1 : 0);
      Widget text = Text(
        value,
        style: style.copyWith(color: const Color(0xFFFFFFFF)),
        maxLines: maxLines,
        textAlign: _textAlign(n.str('textAlign') ?? n.str('align')),
        overflow: TextOverflow.ellipsis,
        softWrap: maxLines > 1,
      );
      if (shimmer == 0) {
        final grad = _gradient(g);
        return ShaderMask(blendMode: BlendMode.srcIn, shaderCallback: grad.createShader, child: text);
      }
      final live = s.live;
      return AnimatedBuilder(
        animation: live.frame,
        child: text,
        builder: (_, child) {
          final shift = (live.clocks.time * 0.25 * shimmer) % 2.0;
          final grad = _gradient(g, slide: shift);
          return ShaderMask(blendMode: BlendMode.srcIn, shaderCallback: grad.createShader, child: child);
        },
      );
    }
    if (n.flag('marquee')) return _Marquee(text: value, style: style, live: s.live);
    if (MotionSpec.clocky(template) || template.contains('{elapsed}') || template.contains('{remaining}')) {
      // Words that follow the clocks (levels, time) redraw every frame.
      final live = s.live;
      return AnimatedBuilder(
        animation: live.frame,
        builder: (_, _) {
          var v = fillTemplate(template, s.look);
          if (n.flag('upper')) v = v.toUpperCase();
          return Text(v, style: style, maxLines: maxLines, textAlign: _textAlign(n.str('textAlign') ?? n.str('align')), overflow: TextOverflow.ellipsis);
        },
      );
    }
    return Text(
      value,
      style: style,
      maxLines: maxLines,
      textAlign: _textAlign(n.str('textAlign') ?? n.str('align')),
      overflow: TextOverflow.ellipsis,
      softWrap: maxLines > 1,
    );
  }

  Widget _quality(BuildContext context) {
    final snap = s.live.snap;
    final song = snap.song;
    final hires = song?.hires ?? false;
    final template = n.str('text') ?? (n.str('show') == 'signal' ? '{signal}' : '{quality}');
    final value = fillTemplate(template, s.look);
    if (value.trim().isEmpty) return const SizedBox.shrink();
    final color = (hires ? s.color(n['hiresColor']) : null) ?? s.color(n['color']) ?? (hires ? s.token('accent')! : s.inkSoft());
    final style = _style(context, 11, FontWeight.w500, color).copyWith(fontFamily: s.font(n.str('font')) ?? 'monospace', letterSpacing: n.num('spacing', -10, 40) ?? 0.6);
    final dot = n.flag('dot', true) && snap.output.bitPerfect;
    final chip = n.str('style') != 'text';
    final row = Row(mainAxisSize: MainAxisSize.min, children: [
      if (dot) ...[
        Container(width: 6, height: 6, decoration: BoxDecoration(color: s.color(n['dotColor']) ?? s.token('good'), shape: BoxShape.circle)),
        const SizedBox(width: 6),
      ],
      Flexible(child: Text(n.flag('upper', true) ? value.toUpperCase() : value, style: style, maxLines: 1, overflow: TextOverflow.ellipsis)),
    ]);
    if (!chip || n.has('background') || n.has('border')) return row;
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 4),
      decoration: BoxDecoration(border: Border.all(color: color.withValues(alpha: 0.6)), borderRadius: BorderRadius.circular(6)),
      child: row,
    );
  }

  // ------------------------------------------------ pictures

  Widget _cover(BuildContext context) {
    final song = _songFor(n['source']);
    final circle = n.str('shape') == 'circle';
    final radius = circle ? null : (_radius() ?? BorderRadius.circular(n.has('corner') ? 0 : 16));
    final fit = n.str('fit') == 'contain' ? BoxFit.contain : BoxFit.cover;
    Widget img = _CoverImage(path: song?.artwork, fit: fit, palette: s.palette, ink: s.inkSoft());
    final spin = n['spin'];
    if (spin != null && spin != false) {
      final speed = (spin is num ? spin.toDouble() : 1.0).clamp(0.05, 20.0);
      final live = s.live;
      img = AnimatedBuilder(
        animation: live.frame,
        child: img,
        builder: (_, child) => Transform.rotate(angle: (live.clocks.playTime * speed * math.pi / 4) % (2 * math.pi), child: child),
      );
    }
    img = circle ? ClipOval(child: img) : ClipRRect(borderRadius: radius!, child: img);
    final shadows = _shadows(n['shadow'] ?? true);
    if (shadows != null && n['shadow'] != false) {
      img = shadowed(img, shadows, circle ? null : radius, circle ? BoxShape.circle : BoxShape.rectangle);
    }
    final frame = n.str('frame');
    if (frame != null) {
      final p = s.files.path(frame);
      if (p != null) img = Stack(fit: StackFit.passthrough, children: [img, Positioned.fill(child: Image.file(File(p), fit: BoxFit.fill))]);
    }
    final aspect = _aspect(n['aspect']) ?? 1;
    final w = sizeOf(n['width'], context), h = sizeOf(n['height'], context);
    if (w != null && h != null) return SizedBox(width: w, height: h, child: img);
    if (w != null) return SizedBox(width: w, child: AspectRatio(aspectRatio: aspect, child: img));
    if (h != null) return SizedBox(height: h, child: AspectRatio(aspectRatio: aspect, child: img));
    final frac = n.num('size', 0.05, 1) ?? 0.82;
    return LayoutBuilder(builder: (context, c) {
      var side = (c.maxWidth.isFinite ? c.maxWidth : MediaQuery.sizeOf(context).width) * frac;
      if (c.maxHeight.isFinite) side = math.min(side, c.maxHeight * aspect);
      final box = SizedBox(width: side, height: side / aspect, child: img);
      // Given a fixed area (a `flex` cover), sit in its middle.
      return c.hasBoundedHeight && c.hasBoundedWidth ? Center(child: box) : box;
    });
  }

  Widget _image(BuildContext context) {
    final src = n.str('src') ?? n.str('image');
    if (src == null) return const SizedBox.shrink();
    String? path;
    if (src.startsWith('{') && src.endsWith('}')) {
      final k = src.substring(1, src.length - 1);
      path = _songFor(k == 'nextCover' ? 'next' : k == 'prevCover' ? 'prev' : 'current')?.artwork;
    } else {
      path = s.files.path(src);
    }
    final fallback = n.str('fallback');
    path ??= fallback == null ? null : s.files.path(fallback);
    if (path == null) return const SizedBox.shrink();
    final fit = switch (n.str('fit')) { 'contain' => BoxFit.contain, 'fill' => BoxFit.fill, 'none' => BoxFit.none, _ => BoxFit.cover };
    final tint = s.color(n['tint']);
    Widget img = Image.file(File(path), fit: fit, color: tint, colorBlendMode: tint == null ? null : BlendMode.srcIn, gaplessPlayback: true, errorBuilder: (_, _, _) => const SizedBox());
    final r = _radius();
    if (r != null) img = ClipRRect(borderRadius: r, child: img);
    return img;
  }

  Widget _shape(BuildContext context) {
    final kind = n.str('shape') ?? 'rect';
    final fill = n['fill'] ?? n['color'];
    Gradient? gradient;
    Color? color;
    if (fill is Map && fill['colors'] is List) {
      gradient = _gradient(fill.cast());
    } else {
      color = s.color(fill) ?? (n.has('stroke') ? null : s.ink());
    }
    final stroke = n.num('stroke', 0.1, 100);
    final strokeColor = s.color(n['strokeColor']) ?? color ?? s.ink();
    final size = n.num('size', 0, 4000);
    final defaultH = kind == 'line' ? 2.0 : (size ?? 24);
    final shape = switch (kind) {
      'circle' || 'ring' => BoxShape.circle,
      _ => BoxShape.rectangle,
    };
    final radius = shape == BoxShape.circle ? null : (kind == 'pill' || kind == 'line' ? BorderRadius.circular(999) : _radius());
    final box = DecoratedBox(
      decoration: BoxDecoration(
        shape: shape,
        borderRadius: radius,
        color: kind == 'ring' ? null : color,
        gradient: kind == 'ring' ? null : gradient,
        border: stroke == null && kind != 'ring' ? null : Border.all(width: stroke ?? 2, color: strokeColor),
      ),
    );
    final w = sizeOf(n['width'], context), h = sizeOf(n['height'], context);
    if (w == null && h == null) {
      if (shape == BoxShape.circle || size != null) return SizedBox.square(dimension: size ?? 24, child: box);
      return SizedBox(height: defaultH, width: axis == PAxis.row ? 24 : double.infinity, child: box);
    }
    return SizedBox(width: w ?? (shape == BoxShape.circle ? h : null), height: h ?? (shape == BoxShape.circle ? w : defaultH), child: box);
  }

  Widget _path(BuildContext context) {
    final d = n.str('d');
    if (d == null || d.length > 20000) return const SizedBox.shrink();
    final path = parseSvgPath(d);
    if (path == null) return const SizedBox.shrink();
    final vb = (n.str('viewBox') ?? '0 0 24 24').split(RegExp(r'[\s,]+')).map(double.tryParse).whereType<double>().toList();
    final box = vb.length == 4 ? Rect.fromLTWH(vb[0], vb[1], math.max(vb[2], 0.01), math.max(vb[3], 0.01)) : const Rect.fromLTWH(0, 0, 24, 24);
    final h = sizeOf(n['height'], context) ?? n.num('size', 1, 4000) ?? 24;
    final w = sizeOf(n['width'], context) ?? h * box.width / box.height;
    final stroke = n.num('stroke', 0.1, 100);
    final fillV = n['fill'];
    final fill = fillV == 'none' ? null : (s.color(fillV) ?? (stroke == null ? (s.color(n['color']) ?? s.ink()) : null));
    return SizedBox(
      width: w,
      height: h,
      child: CustomPaint(painter: _PathPainter(path, box, fill, stroke, s.color(n['strokeColor']) ?? s.color(n['color']) ?? s.ink())),
    );
  }

  Widget _icon(BuildContext context) {
    final size = n.num('size', 4, 400) ?? 24;
    final color = s.color(n['color']) ?? s.ink();
    final img = n.str('image');
    if (img != null) {
      final p = s.files.path(img);
      if (p != null) return SizedBox.square(dimension: size, child: Image.file(File(p), color: s.color(n['tint']), fit: BoxFit.contain));
    }
    return Icon(iconNamed(n.str('icon') ?? n.str('name')) ?? Icons.circle_outlined, size: size, color: color);
  }

  // ------------------------------------------------ controls

  bool _active(String? action) {
    final snap = s.live.snap;
    if (action == null) return false;
    if (n.has('active')) return _holds(n.str('active'), s);
    return switch (action) {
      'playPause' || 'play' || 'pause' => snap.playing,
      'shuffle' => snap.shuffle,
      'repeat' => snap.repeat != 'off',
      _ => action.startsWith('toggle:') ? truthy(s.live.settings[action.substring(7)]) : false,
    };
  }

  IconData _autoIcon(String? action) {
    final snap = s.live.snap;
    final a = action ?? '';
    return switch (a.split(':').first) {
      'playPause' => snap.playing ? Icons.pause_rounded : Icons.play_arrow_rounded,
      'play' => Icons.play_arrow_rounded,
      'pause' => Icons.pause_rounded,
      'next' => Icons.skip_next_rounded,
      'previous' => Icons.skip_previous_rounded,
      'shuffle' => Icons.shuffle_rounded,
      'repeat' => snap.repeat == 'one' ? Icons.repeat_one_rounded : Icons.repeat_rounded,
      'forward' => Icons.forward_10_rounded,
      'back' || 'rewind' => Icons.replay_10_rounded,
      'close' => Icons.keyboard_arrow_down_rounded,
      'customise' || 'customize' => Icons.tune_rounded,
      'open' => Icons.open_in_new_rounded,
      _ => Icons.circle_outlined,
    };
  }

  String _label(String? action) {
    final a = (action ?? '').split(':').first;
    return n.str('label') ??
        switch (a) {
          'playPause' => s.live.snap.playing ? 'Pause' : 'Play',
          'next' => 'Next',
          'previous' => 'Previous',
          'shuffle' => 'Shuffle',
          'repeat' => 'Repeat',
          'close' => 'Close',
          'customise' || 'customize' => 'Customise player',
          _ => a,
        };
  }

  Widget _button(BuildContext context) {
    final action = n.str('action') ?? n.str('tap');
    final on = _active(action);
    final size = n.num('size', 16, 400) ?? 48;
    final color = (on ? s.color(n['activeColor']) : null) ?? s.color(n['color']) ?? s.ink();
    final dim = (action == 'shuffle' || action == 'repeat') && !on && !n.has('activeColor');
    Widget content;
    if (n.children.isNotEmpty) {
      content = Flex(
        direction: n.str('direction') == 'column' ? Axis.vertical : Axis.horizontal,
        mainAxisSize: MainAxisSize.min,
        children: _kids(n.children, s, n.str('direction') == 'column' ? PAxis.column : PAxis.row, false, n.num('gap', 0, 200) ?? 8),
      );
    } else {
      final img = (on ? n.str('imageOn') : null) ?? n.str('image');
      final p = img == null ? null : s.files.path(img);
      final named = iconNamed((on ? n.str('iconOn') : null) ?? n.str('icon'));
      final iconSize = n.num('iconSize', 4, 400) ?? size * 0.5;
      content = p != null
          ? Image.file(File(p), width: iconSize, height: iconSize, fit: BoxFit.contain)
          : Icon(named ?? _autoIcon(action), size: iconSize, color: dim ? color.withValues(alpha: color.a * 0.45) : color);
      if (n.has('text')) {
        content = Row(mainAxisSize: MainAxisSize.min, children: [
          content,
          SizedBox(width: n.num('gap', 0, 100) ?? 8),
          Text(fillTemplate(n.str('text')!, s.look), style: _style(context, 14, FontWeight.w600, color)),
        ]);
      }
    }
    final inner = insetsOf(n['padding']);
    if (inner != null) content = Padding(padding: inner, child: content);
    final hasBox = n.children.isNotEmpty || n.has('text') || n.has('width') || n.has('height');
    final w = sizeOf(n['width'], context), h = sizeOf(n['height'], context);
    final circle = !n.has('corner');
    final bg = on ? (s.color(n['activeBackground']) ?? s.color(n['background'])) : s.color(n['background']);
    final radius = circle ? BorderRadius.circular(9999) : _radius();
    return Semantics(
      button: true,
      label: _label(action),
      child: Material(
        type: MaterialType.transparency,
        child: InkWell(
          customBorder: RoundedRectangleBorder(borderRadius: radius ?? BorderRadius.zero),
          onTap: action == null ? null : () => s.run(action),
          onLongPress: n.has('longPress') ? () => s.run(n.str('longPress')!) : null,
          child: Ink(
            decoration: BoxDecoration(
              color: n.has('background') && !n.has('glass') ? bg : null,
              gradient: !n.has('glass') && n['background'] is Map && (n['background'] as Map)['colors'] is List
                  ? _gradient((n['background'] as Map).cast())
                  : null,
              borderRadius: radius,
            ),
            child: SizedBox(
              width: hasBox ? w : size,
              height: hasBox ? h : size,
              child: Center(widthFactor: hasBox ? 1 : null, heightFactor: hasBox ? 1 : null, child: content),
            ),
          ),
        ),
      ),
    );
  }

  Widget _controls(BuildContext context) {
    final size = n.num('size', 24, 200) ?? 64;
    final color = s.color(n['color']) ?? s.ink();
    final playBg = s.color(n['playBackground']) ?? s.ink();
    final playColor = s.color(n['playColor']) ?? s.palette.dark;
    final gap = n.num('gap', 0, 200) ?? 24;
    final extras = n.flag('extras');
    Widget btn(String action, double sz, {Color? bg, Color? fg}) => _MiniButton(
          icon: _autoIcon(action),
          size: sz,
          color: fg ?? color,
          background: bg,
          dim: (action == 'shuffle' && !s.live.snap.shuffle) || (action == 'repeat' && s.live.snap.repeat == 'off'),
          label: _label(action),
          onTap: () => s.live.run(action),
        );
    return Row(
      mainAxisAlignment: extras ? MainAxisAlignment.spaceBetween : MainAxisAlignment.center,
      mainAxisSize: extras ? MainAxisSize.max : MainAxisSize.min,
      children: [
        if (extras) btn('shuffle', size * 0.6),
        btn('previous', size * 0.75),
        if (!extras) SizedBox(width: gap),
        btn('playPause', size, bg: n.str('style') == 'plain' ? null : playBg, fg: n.str('style') == 'plain' ? color : playColor),
        if (!extras) SizedBox(width: gap),
        btn('next', size * 0.75),
        if (extras) btn('repeat', size * 0.6),
      ],
    );
  }

  // ------------------------------------------------ meters

  Widget _meter(BuildContext context) {
    final style = n.str('style') ?? 'bar';
    final h = sizeOf(n['height'], context) ?? (style == 'vu' ? 150.0 : style == 'bar' ? 10.0 : 40.0);
    final p = _MeterPainter(
      live: s.live,
      style: style,
      channel: n.str('channel') ?? 'both',
      color: s.color(n['color']) ?? s.token('accent')!,
      hot: s.color(n['hotColor']) ?? const Color(0xFFE5484D),
      track: s.color(n['track']) ?? const Color(0x22FFFFFF),
      ink: s.color(n['labelColor']) ?? s.inkSoft(),
      floorDb: n.num('floor', -90, -6) ?? -48,
      useRms: n.str('measure') == 'rms',
      showScale: n.flag('scale', style == 'vu'),
    );
    return SizedBox(height: h, width: style == 'vu' ? (sizeOf(n['width'], context) ?? double.infinity) : null, child: CustomPaint(painter: p));
  }

  Widget _spectrum(BuildContext context) {
    final h = sizeOf(n['height'], context) ?? 64;
    final style = n.str('style') ?? 'bars';
    return SizedBox(
      height: style == 'ring' ? (sizeOf(n['width'], context) ?? h) : h,
      width: style == 'ring' ? (sizeOf(n['width'], context) ?? h) : null,
      child: CustomPaint(
        painter: _SpectrumPainter(
          live: s.live,
          style: style,
          count: (n.num('count', 3, 96) ?? 32).round(),
          color: s.color(n['color']) ?? s.ink(),
          color2: s.color(n['color2']),
          fill: n.num('fill', 0.05, 1) ?? 0.6,
          round: n.flag('round', true),
          gain: n.num('gain', 0.1, 5) ?? 1,
        ),
      ),
    );
  }

  Widget _queue(BuildContext context) {
    final limit = (n.num('limit', 1, 50) ?? 4).round();
    final list = s.live.snap.upcoming.take(limit).toList();
    final title = _style(context, 14, FontWeight.w600, s.ink());
    final sub = title.copyWith(color: s.color(n['subColor']) ?? s.inkSoft(), fontSize: (title.fontSize ?? 14) * 0.86, fontWeight: FontWeight.w400);
    if (list.isEmpty) {
      final empty = n.str('empty');
      return empty == null ? const SizedBox.shrink() : Text(empty, style: sub);
    }
    final coverSize = n.num('coverSize', 0, 200) ?? 40;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        for (final (i, song) in list.indexed)
          Padding(
            padding: EdgeInsets.only(top: i == 0 ? 0 : (n.num('gap', 0, 100) ?? 10)),
            child: Row(children: [
              if (n.flag('numbers')) SizedBox(width: 24, child: Text('${i + 1}', style: sub)),
              if (coverSize > 0)
                SizedBox.square(
                  dimension: coverSize,
                  child: ClipRRect(
                    borderRadius: BorderRadius.circular(n.num('coverCorner', 0, 100) ?? 8),
                    child: _CoverImage(path: song.artwork, fit: BoxFit.cover, palette: s.palette, ink: s.inkSoft()),
                  ),
                ),
              if (coverSize > 0) const SizedBox(width: 12),
              Expanded(
                child: Column(crossAxisAlignment: CrossAxisAlignment.start, mainAxisSize: MainAxisSize.min, children: [
                  Text(song.title, style: title, maxLines: 1, overflow: TextOverflow.ellipsis),
                  if ((song.artist ?? '').isNotEmpty) Text(song.artist!, style: sub, maxLines: 1, overflow: TextOverflow.ellipsis),
                ]),
              ),
              if (n.flag('quality') && song.quality.isNotEmpty) Text(song.quality, style: sub.copyWith(fontFamily: 'monospace', fontSize: 11)),
            ]),
          ),
      ],
    );
  }

  // ------------------------------------------------ shaders and glass

  Widget _shader(BuildContext context) {
    final name = n.str('shader') ?? n.str('src');
    final fallbackColor = s.color(n['fallback']) ?? s.palette.dark;
    final fallback = ColoredBox(color: fallbackColor);
    final source = name == null ? null : s.files.text(name, PlayerLimits.maxShaderBytes);
    if (source == null) return fallback;
    final own = n['uniforms'];
    final images = <String, String?>{'cover': s.live.snap.song?.artwork};
    final rawImages = n['images'];
    if (rawImages is Map) {
      rawImages.forEach((k, v) {
        final str = v?.toString() ?? '';
        images[k.toString()] = str == '{cover}' ? s.live.snap.song?.artwork : str == '{nextCover}' ? s.live.snap.upcoming.firstOrNull?.artwork : s.files.path(str);
      });
    }
    final live = s.live;
    return ShaderView(
      source: source,
      live: live,
      images: images,
      fallback: fallback,
      showErrors: s.dev,
      uniforms: (declared) {
        final out = builtinUniforms(live, s.token);
        if (own is Map) {
          own.forEach((k, v) {
            if (!declared.contains(k)) return;
            try {
              final val = uniformValue(v, live.lookup, s.color);
              if (val != null) out[k.toString()] = val;
            } on FormatException {
              // Reported when the player loads.
            }
          });
        }
        return out;
      },
    );
  }

  Widget _effect(BuildContext context) {
    final kind = n.str('kind') ?? n.str('effect') ?? 'mesh';
    if (kind == 'grain') return GrainEffect(live: s.live, amount: n.num('amount', 0, 1) ?? 0.06);
    final raw = n['colors'];
    final names = raw is List ? raw : const ['coverVibrant', 'coverAlt', 'accent', 'coverLight'];
    final colors = [for (final c in names.take(4)) s.color(c) ?? const Color(0x00000000)];
    return MeshEffect(
      live: s.live,
      base: s.color(n['base']) ?? s.token('background') ?? const Color(0xFF07060C),
      colors: colors,
      intensity: n.num('intensity', 0, 2) ?? 0.8,
      speed: n.num('speed', 0, 10) ?? 1,
      react: n.num('react', 0, 4) ?? 1,
      grain: n.num('grain', 0, 0.5) ?? 0.035,
    );
  }

  Widget _blur(BuildContext context) {
    final r = n.num('blur', 0, 120) ?? 24;
    final tint = s.color(n['tint']) ?? const Color(0x00000000);
    final radius = _radius();
    return ClipRRect(
      borderRadius: radius ?? BorderRadius.zero,
      child: BackdropFilter.grouped(
        filter: ui.ImageFilter.blur(sigmaX: r / 2, sigmaY: r / 2),
        child: ColoredBox(color: tint, child: const SizedBox.expand()),
      ),
    );
  }
}

// ---------------------------------------------------------------- parts

/// Built-in icon names for `icon` blocks and buttons.
IconData? iconNamed(String? name) => switch (name) {
      'play' => Icons.play_arrow_rounded,
      'pause' => Icons.pause_rounded,
      'next' => Icons.skip_next_rounded,
      'previous' => Icons.skip_previous_rounded,
      'shuffle' => Icons.shuffle_rounded,
      'repeat' => Icons.repeat_rounded,
      'repeatOne' => Icons.repeat_one_rounded,
      'like' => Icons.favorite_border_rounded,
      'liked' => Icons.favorite_rounded,
      'lyrics' => Icons.lyrics_outlined,
      'queue' => Icons.queue_music_rounded,
      'more' => Icons.more_horiz_rounded,
      'moreVert' => Icons.more_vert_rounded,
      'close' || 'down' => Icons.keyboard_arrow_down_rounded,
      'up' => Icons.keyboard_arrow_up_rounded,
      'back' => Icons.arrow_back_rounded,
      'tune' => Icons.tune_rounded,
      'cast' => Icons.cast_rounded,
      'speaker' => Icons.speaker_rounded,
      'headphones' => Icons.headphones_rounded,
      'usb' => Icons.usb_rounded,
      'bluetooth' => Icons.bluetooth_rounded,
      'volume' => Icons.volume_up_rounded,
      'hd' => Icons.hd_rounded,
      'equalizer' => Icons.equalizer_rounded,
      'wave' => Icons.graphic_eq_rounded,
      'album' => Icons.album_rounded,
      'artist' => Icons.person_rounded,
      'timer' => Icons.timer_outlined,
      'search' => Icons.search_rounded,
      'menu' => Icons.menu_rounded,
      'settings' => Icons.settings_rounded,
      'share' => Icons.ios_share_rounded,
      'star' => Icons.star_rounded,
      'bolt' => Icons.bolt_rounded,
      'check' => Icons.check_rounded,
      'forward10' => Icons.forward_10_rounded,
      'replay10' => Icons.replay_10_rounded,
      'music' => Icons.music_note_rounded,
      'radio' => Icons.radio_rounded,
      'vinyl' => Icons.album_outlined,
      'home' => Icons.home_rounded,
      'library' => Icons.library_music_rounded,
      'grid' => Icons.grid_view_rounded,
      'list' => Icons.view_list_rounded,
      'folder' => Icons.folder_outlined,
      'store' => Icons.storefront_rounded,
      'refresh' => Icons.refresh_rounded,
      'chevron' => Icons.chevron_right_rounded,
      'person' => Icons.person_outline_rounded,
      'palette' => Icons.palette_outlined,
      'history' => Icons.history_rounded,
      'add' => Icons.add_rounded,
      'car' => Icons.directions_car_outlined,
      'code' => Icons.code_rounded,
      'info' => Icons.info_outline_rounded,
      _ => null,
    };

/// Where a home-screen widget's taps (`tap`) and live progress bars
/// (`progress`) are, found after layout.
class BlockZone {
  final String kind;
  final String? action;
  final Color? color;
  final Color? track;
  final double thickness;
  const BlockZone(this.kind, {this.action, this.color, this.track, this.thickness = 4});
}

/// Draw shadows as blurred layers instead of box shadows. Only for
/// preview pictures: the test renderer draws box shadows without blur.
bool debugBlurredShadows = false;

/// [w] with [shadows] under it.
Widget shadowed(Widget w, List<BoxShadow> shadows, BorderRadius? radius, BoxShape shape) {
  if (!debugBlurredShadows) {
    return DecoratedBox(
      decoration: BoxDecoration(boxShadow: shadows, shape: shape, borderRadius: shape == BoxShape.circle ? null : radius),
      child: w,
    );
  }
  return Stack(
    clipBehavior: Clip.none,
    fit: StackFit.passthrough,
    children: [
      for (final sh in shadows)
        Positioned.fill(
          child: Transform.translate(
            offset: sh.offset,
            child: ImageFiltered(
              imageFilter: ui.ImageFilter.blur(sigmaX: sh.blurRadius / 2, sigmaY: sh.blurRadius / 2, tileMode: TileMode.decal),
              child: DecoratedBox(
                decoration: BoxDecoration(color: sh.color, shape: shape, borderRadius: shape == BoxShape.circle ? null : radius),
              ),
            ),
          ),
        ),
      w,
    ],
  );
}

/// Reports how far the scroll view below it has scrolled (its own, not
/// nested ones).
class ScrollReporter extends StatelessWidget {
  final ValueChanged<double> onScroll;
  final Widget child;
  const ScrollReporter({super.key, required this.onScroll, required this.child});

  @override
  Widget build(BuildContext context) => NotificationListener<ScrollNotification>(
    onNotification: (e) {
      if (e.depth == 0 && e.metrics.axis == Axis.vertical) onScroll(e.metrics.pixels);
      return false;
    },
    child: child,
  );
}

/// A list row arriving: it rises (or slides in) and fades up.
class _Arrive extends StatefulWidget {
  final double delayMs;
  final bool horizontal;
  final Widget child;
  const _Arrive({required this.delayMs, required this.horizontal, required this.child});

  @override
  State<_Arrive> createState() => _ArriveState();
}

class _ArriveState extends State<_Arrive> with SingleTickerProviderStateMixin {
  late final AnimationController _c = AnimationController(
    vsync: this,
    duration: Duration(milliseconds: 340 + widget.delayMs.round()),
  )..forward();

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _c,
    child: widget.child,
    builder: (_, child) {
      final total = 340 + widget.delayMs;
      final t = Curves.easeOutQuart.transform(((_c.value * total - widget.delayMs) / 340).clamp(0.0, 1.0));
      if (t >= 1) return child!;
      final off = (1 - t) * 18;
      return Opacity(
        opacity: t,
        child: Transform.translate(offset: widget.horizontal ? Offset(off, 0) : Offset(0, off), child: child),
      );
    },
  );
}

/// Shrinks a little while a finger is down, and springs back.
class _Pressable extends StatefulWidget {
  final double scale;
  final Widget child;
  const _Pressable({required this.scale, required this.child});

  @override
  State<_Pressable> createState() => _PressableState();
}

class _PressableState extends State<_Pressable> {
  bool _down = false;

  void _set(bool v) {
    if (_down != v) setState(() => _down = v);
  }

  @override
  Widget build(BuildContext context) => Listener(
    behavior: HitTestBehavior.translucent,
    onPointerDown: (_) => _set(true),
    onPointerUp: (_) => _set(false),
    onPointerCancel: (_) => _set(false),
    child: AnimatedScale(
      scale: _down ? widget.scale : 1,
      duration: Duration(milliseconds: _down ? 70 : 240),
          curve: _down ? Curves.easeOut : Curves.easeOutBack,
      child: widget.child,
    ),
  );
}

class _MiniButton extends StatelessWidget {
  final IconData icon;
  final double size;
  final Color color;
  final Color? background;
  final bool dim;
  final String label;
  final VoidCallback onTap;
  const _MiniButton({required this.icon, required this.size, required this.color, this.background, this.dim = false, required this.label, required this.onTap});

  @override
  Widget build(BuildContext context) => Semantics(
        button: true,
        label: label,
        child: Material(
          type: MaterialType.transparency,
          child: InkWell(
            customBorder: const CircleBorder(),
            onTap: onTap,
            child: Ink(
              width: math.max(size, 44),
              height: math.max(size, 44),
              decoration: BoxDecoration(color: background, shape: BoxShape.circle),
              child: Icon(icon, size: size * 0.5, color: dim ? color.withValues(alpha: color.a * 0.45) : color),
            ),
          ),
        ),
      );
}

class _CoverImage extends StatelessWidget {
  final String? path;
  final BoxFit fit;
  final CoverPalette palette;
  final Color ink;
  const _CoverImage({required this.path, required this.fit, required this.palette, required this.ink});

  @override
  Widget build(BuildContext context) {
    final placeholder = DecoratedBox(
      decoration: BoxDecoration(gradient: LinearGradient(colors: [palette.light, palette.dark], begin: Alignment.topLeft, end: Alignment.bottomRight)),
      child: Center(child: Icon(Icons.music_note_rounded, color: ink, size: 40)),
    );
    final p = path;
    if (p == null) return placeholder;
    return LayoutBuilder(builder: (context, c) {
      final want = (c.maxWidth.isFinite ? c.maxWidth : 600) * MediaQuery.devicePixelRatioOf(context);
        // A few fixed sizes, so a cover shown at several sizes (a grid, a
        // flight into the album page) decodes once, not once per size.
        final px = const [128, 256, 384, 512, 768, 1024, 1600].firstWhere((b) => b >= want, orElse: () => 1600);
      return Image.file(File(p), fit: fit, cacheWidth: px, gaplessPlayback: true, width: double.infinity, height: double.infinity, errorBuilder: (_, _, _) => placeholder);
    });
  }
}

class _PathPainter extends CustomPainter {
  final Path path;
  final Rect box;
  final Color? fill;
  final double? stroke;
  final Color strokeColor;
  _PathPainter(this.path, this.box, this.fill, this.stroke, this.strokeColor);

  @override
  void paint(Canvas canvas, Size size) {
    canvas.save();
    canvas.scale(size.width / box.width, size.height / box.height);
    canvas.translate(-box.left, -box.top);
    if (fill != null) canvas.drawPath(path, Paint()..color = fill!);
    if (stroke != null) {
      canvas.drawPath(
        path,
        Paint()
          ..color = strokeColor
          ..style = PaintingStyle.stroke
          ..strokeWidth = stroke! * box.width / math.max(size.width, 0.01)
          ..strokeCap = StrokeCap.round
          ..strokeJoin = StrokeJoin.round,
      );
    }
    canvas.restore();
  }

  @override
  bool shouldRepaint(_PathPainter old) => old.path != path || old.fill != fill || old.stroke != stroke || old.strokeColor != strokeColor;
}

/// `time` blocks: rebuild only when the shown second changes.
class _TimeText extends StatefulWidget {
  final PNode n;
  final PScope s;
  final TextStyle style;
  const _TimeText({required this.n, required this.s, required this.style});
  @override
  State<_TimeText> createState() => _TimeTextState();
}

class _TimeTextState extends State<_TimeText> {
  String _text = '';

  String _now() {
    final c = widget.s.live.clocks;
    return switch (widget.n.str('show')) {
      'remaining' => '-${PlayerLive.clock(math.max(0, c.durationMs - c.positionMs))}',
      'length' || 'duration' => PlayerLive.clock(c.durationMs),
      'both' => '${PlayerLive.clock(c.positionMs)} / ${PlayerLive.clock(c.durationMs)}',
      _ => PlayerLive.clock(c.positionMs),
    };
  }

  void _tick() {
    final t = _now();
    if (t != _text) setState(() => _text = t);
  }

  @override
  void initState() {
    super.initState();
    _text = _now();
    widget.s.live.frame.addListener(_tick);
  }

  @override
  void didUpdateWidget(_TimeText old) {
    super.didUpdateWidget(old);
    if (old.s.live != widget.s.live) {
      old.s.live.frame.removeListener(_tick);
      widget.s.live.frame.addListener(_tick);
    }
  }

  @override
  void dispose() {
    widget.s.live.frame.removeListener(_tick);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => Text(
        _text,
        style: widget.style.copyWith(fontFeatures: const [ui.FontFeature.tabularFigures()]),
        maxLines: 1,
        textAlign: _textAlign(widget.n.str('textAlign')),
      );
}

/// Long words that scroll sideways when they don't fit.
class _Marquee extends StatelessWidget {
  final String text;
  final TextStyle style;
  final PlayerLive live;
  const _Marquee({required this.text, required this.style, required this.live});

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(builder: (context, c) {
      final tp = TextPainter(text: TextSpan(text: text, style: style), textDirection: TextDirection.ltr, maxLines: 1)..layout();
      final width = tp.width;
      final height = tp.height;
      tp.dispose();
      if (!c.maxWidth.isFinite || width <= c.maxWidth) return Text(text, style: style, maxLines: 1);
      const gap = 48.0;
      return ClipRect(
        child: SizedBox(
          height: height,
          width: c.maxWidth,
          child: AnimatedBuilder(
            animation: live.frame,
            builder: (_, _) {
              // 30 px/s with a 2 s pause at the start of each lap.
              final lap = (width + gap) / 30 + 2;
              final t = live.clocks.time % lap;
              final x = t < 2 ? 0.0 : -(t - 2) * 30;
              return Stack(clipBehavior: Clip.none, children: [
                Positioned(left: x, child: Text(text, style: style, maxLines: 1, softWrap: false)),
                Positioned(left: x + width + gap, child: Text(text, style: style, maxLines: 1, softWrap: false)),
              ]);
            },
          ),
        ),
      );
    });
  }
}

class _ProgressBar extends StatefulWidget {
  final PNode n;
  final PScope s;
  const _ProgressBar({required this.n, required this.s});
  @override
  State<_ProgressBar> createState() => _ProgressBarState();
}

class _ProgressBarState extends State<_ProgressBar> {
  double? _drag;

  void _seek(double f) => widget.s.live.run('seek:${f.clamp(0.0, 1.0)}');

  @override
  Widget build(BuildContext context) {
    final n = widget.n, s = widget.s;
    final style = n.str('style') ?? 'line';
    final thick = n.num('thickness', 1, 60) ?? switch (style) { 'thick' => 6.0, 'pill' => 14.0, 'wave' => 3.0, _ => 4.0 };
    final color = s.color(n['color']) ?? s.ink();
    final track = s.color(n['track']) ?? color.withValues(alpha: 0.22);
    final seekable = n.flag('seek', true);
    final times = n.flag('times');
    final bar = SizedBox(
      height: math.max(thick + 16, style == 'wave' ? 28 : 24),
      child: LayoutBuilder(builder: (context, c) {
        double frac(Offset o) => (o.dx / math.max(c.maxWidth, 1)).clamp(0.0, 1.0);
        Widget paint = CustomPaint(
          size: Size(c.maxWidth, double.infinity),
          painter: _ProgressPainter(
            live: s.live,
            drag: () => _drag,
            style: style,
            thick: thick,
            color: color,
            track: track,
            thumb: n.flag('thumb', style == 'line'),
            thumbColor: s.color(n['thumbColor']) ?? color,
          ),
        );
        if (!seekable) return paint;
        return GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTapUp: (d) => _seek(frac(d.localPosition)),
          onHorizontalDragStart: (d) => setState(() => _drag = frac(d.localPosition)),
          onHorizontalDragUpdate: (d) => setState(() => _drag = frac(d.localPosition)),
          onHorizontalDragEnd: (_) {
            final d = _drag;
            setState(() => _drag = null);
            if (d != null) _seek(d);
          },
          onHorizontalDragCancel: () => setState(() => _drag = null),
          child: paint,
        );
      }),
    );
    if (!times) return bar;
    final ts = TextStyle(fontSize: n.num('timeSize', 6, 40) ?? 11, color: s.color(n['timeColor']) ?? s.inkSoft(), fontFamily: s.font(n.str('timeFont')) ?? 'monospace');
    return Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.stretch, children: [
      bar,
      Row(children: [
        _TimeText(n: PNode('time', const {}, const [], ''), s: s, style: ts),
        const Spacer(),
        _TimeText(n: PNode('time', {'show': n.str('right') ?? 'length'}, const [], ''), s: s, style: ts),
      ]),
    ]);
  }
}

class _ProgressPainter extends CustomPainter {
  final PlayerLive live;
  final double? Function() drag;
  final String style;
  final double thick;
  final Color color, track, thumbColor;
  final bool thumb;
  _ProgressPainter({required this.live, required this.drag, required this.style, required this.thick, required this.color, required this.track, required this.thumb, required this.thumbColor})
      : super(repaint: live.frame);

  @override
  void paint(Canvas canvas, Size size) {
    final f = drag() ?? live.clocks.progress;
    final y = size.height / 2;
    final r = Radius.circular(thick / 2);
    if (style == 'wave') {
      // A sine line that ripples with the music up to the playhead.
      final played = Paint()
        ..color = color
        ..style = PaintingStyle.stroke
        ..strokeWidth = thick
        ..strokeCap = StrokeCap.round;
      final amp = 3 + live.clocks.level * 5;
      final p = Path()..moveTo(0, y);
      final end = size.width * f;
      for (double x = 0; x <= end; x += 2) {
        p.lineTo(x, y + math.sin(x / 7 - live.clocks.time * 5) * amp);
      }
      canvas.drawLine(Offset(end, y), Offset(size.width, y), Paint()
        ..color = track
        ..strokeWidth = thick
        ..strokeCap = StrokeCap.round);
      canvas.drawPath(p, played);
    } else {
      canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(0, y - thick / 2, size.width, thick), r), Paint()..color = track);
      if (f > 0) canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(0, y - thick / 2, size.width * f, thick), r), Paint()..color = color);
    }
    if (thumb) canvas.drawCircle(Offset(size.width * f, y), math.max(thick, 6) * (drag() != null ? 1.4 : 1), Paint()..color = thumbColor);
  }

  @override
  bool shouldRepaint(_ProgressPainter old) => true;
}

class _MeterPainter extends CustomPainter {
  final PlayerLive live;
  final String style, channel;
  final Color color, hot, track, ink;
  final double floorDb;
  final bool useRms, showScale;
  _MeterPainter({
    required this.live,
    required this.style,
    required this.channel,
    required this.color,
    required this.hot,
    required this.track,
    required this.ink,
    required this.floorDb,
    required this.useRms,
    required this.showScale,
  }) : super(repaint: live.frame);

  double _db(double v) => v <= 0.0000316 ? -90 : 20 * math.log(v) / math.ln10;
  double _norm(double v) => ((_db(v) - floorDb) / -floorDb).clamp(0.0, 1.0);

  @override
  void paint(Canvas canvas, Size size) {
    final c = live.clocks;
    final chans = switch (channel) {
      'left' => [(c.rmsL, c.peakL, c.holdL, 'L')],
      'right' => [(c.rmsR, c.peakR, c.holdR, 'R')],
      'mono' => [((c.rmsL + c.rmsR) / 2, math.max(c.peakL, c.peakR), math.max(c.holdL, c.holdR), 'M')],
      _ => [(c.rmsL, c.peakL, c.holdL, 'L'), (c.rmsR, c.peakR, c.holdR, 'R')],
    };
    if (style == 'vu') {
      _vu(canvas, size, chans);
      return;
    }
    final gap = 4.0;
    final h = (size.height - gap * (chans.length - 1)) / chans.length;
    for (final (i, ch) in chans.indexed) {
      final top = i * (h + gap);
      final v = _norm(useRms ? ch.$1 : ch.$2);
      final hold = _norm(ch.$3);
      final rect = Rect.fromLTWH(0, top, size.width, h);
      canvas.drawRRect(RRect.fromRectAndRadius(rect, Radius.circular(h / 2)), Paint()..color = track);
      if (style == 'segments') {
        const n = 30;
        final w = size.width / n;
        for (var k = 0; k < n; k++) {
          final at = (k + 1) / n;
          if (at > v) break;
          final db = floorDb * (1 - at);
          canvas.drawRRect(
            RRect.fromRectAndRadius(Rect.fromLTWH(k * w + 1, top, w - 2, h), const Radius.circular(1.5)),
            Paint()..color = db > -3 ? hot : color,
          );
        }
      } else {
        final hotAt = ((-3 - floorDb) / -floorDb).clamp(0.0, 1.0);
        canvas.drawRRect(
          RRect.fromRectAndRadius(Rect.fromLTWH(0, top, size.width * v, h), Radius.circular(h / 2)),
          Paint()
            ..shader = LinearGradient(colors: [color, color, hot], stops: [0, hotAt, math.min(1, hotAt + 0.02)]).createShader(rect),
        );
      }
      if (hold > 0.01) {
        canvas.drawRect(Rect.fromLTWH(size.width * hold - 2, top, 2, h), Paint()..color = _db(ch.$3) > -1 ? hot : ink);
      }
    }
  }

  void _vu(Canvas canvas, Size size, List<(double, double, double, String)> chans) {
    final gap = 10.0;
    final w = (size.width - gap * (chans.length - 1)) / chans.length;
    for (final (i, ch) in chans.indexed) {
      final box = Rect.fromLTWH(i * (w + gap), 0, w, size.height);
      final pivot = Offset(box.center.dx, box.bottom - 14);
      final len = math.min(box.height - 30, w * 0.75);
      // Classic VU: -20 to +3 VU, 0 VU at -18 dBFS RMS.
      double angleFor(double vu) => (-50 + (vu + 20) / 23 * 100) * math.pi / 180;
      if (showScale) {
        final tp = TextPainter(textDirection: TextDirection.ltr);
        for (final mark in const [-20, -10, -5, -3, 0, 3]) {
          final a = angleFor(mark.toDouble());
          final dir = Offset(math.sin(a), -math.cos(a));
          canvas.drawLine(pivot + dir * (len - 8), pivot + dir * len, Paint()
            ..color = mark > 0 ? hot : ink
            ..strokeWidth = 1.2);
          tp.text = TextSpan(text: mark > 0 ? '+$mark' : '$mark', style: TextStyle(fontSize: 9, color: mark > 0 ? hot : ink, fontFamily: 'monospace'));
          tp.layout();
          tp.paint(canvas, pivot + dir * (len + 8) - Offset(tp.width / 2, tp.height / 2));
        }
        tp.text = TextSpan(text: ch.$4, style: TextStyle(fontSize: 10, color: ink, fontFamily: 'monospace'));
        tp.layout();
        tp.paint(canvas, Offset(box.left + 8, box.bottom - tp.height - 4));
        tp.dispose();
      }
      final vu = (_db(ch.$1) + 18).clamp(-22.0, 4.0);
      final a = angleFor(vu);
      final dir = Offset(math.sin(a), -math.cos(a));
      canvas.drawLine(pivot, pivot + dir * len, Paint()
        ..color = color
        ..strokeWidth = 2
        ..strokeCap = StrokeCap.round);
      canvas.drawCircle(pivot, 6, Paint()..color = track.withValues(alpha: 1));
    }
  }

  @override
  bool shouldRepaint(_MeterPainter old) => true;
}

class _SpectrumPainter extends CustomPainter {
  final PlayerLive live;
  final String style;
  final int count;
  final Color color;
  final Color? color2;
  final double fill, gain;
  final bool round;
  _SpectrumPainter({required this.live, required this.style, required this.count, required this.color, this.color2, required this.fill, required this.round, required this.gain})
      : super(repaint: live.frame);

  /// The level of bar [i]: the three bands spread across the bars, with a
  /// gentle per-bar wobble so they don't move as one block.
  double amp(int i) {
    final c = live.clocks;
    final f = count > 1 ? i / (count - 1) : 0.0;
    final band = f < 0.5 ? c.bass + (c.mid - c.bass) * f * 2 : c.mid + (c.treble - c.mid) * (f - 0.5) * 2;
    final wobble = 0.7 + 0.3 * math.sin(c.time * (2.3 + i * 0.37) + i * 1.7);
    final quiet = live.snap.playing ? 0.04 : 0.02;
    return (quiet + band * wobble * 1.1 * gain).clamp(0.02, 1.0);
  }

  Color _col(int i) => color2 == null ? color : Color.lerp(color, color2, count > 1 ? i / (count - 1) : 0)!;

  @override
  void paint(Canvas canvas, Size size) {
    final w = size.width, h = size.height;
    final slot = w / count;
    final bw = slot * fill;
    final rad = round ? Radius.circular(bw / 2) : Radius.zero;
    switch (style) {
      case 'mirror':
        for (var i = 0; i < count; i++) {
          final bh = amp(i) * h;
          canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(i * slot + (slot - bw) / 2, (h - bh) / 2, bw, bh), rad), Paint()..color = _col(i));
        }
      case 'dots':
        for (var i = 0; i < count; i++) {
          canvas.drawCircle(Offset(i * slot + slot / 2, h - amp(i) * (h - bw) - bw / 2), bw / 2, Paint()..color = _col(i));
        }
      case 'wave' || 'line':
        final p = Path();
        double px = 0, py = h / 2;
        for (var i = 0; i < count; i++) {
          final x = count > 1 ? i * w / (count - 1) : 0.0;
          final y = style == 'line' ? h - amp(i) * h : h / 2 - (amp(i) - 0.04) * h / 2 * (i.isEven ? 1 : -1);
          if (i == 0) {
            p.moveTo(x, y);
          } else {
            p.cubicTo((px + x) / 2, py, (px + x) / 2, y, x, y);
          }
          px = x;
          py = y;
        }
        canvas.drawPath(p, Paint()
          ..color = color
          ..style = PaintingStyle.stroke
          ..strokeWidth = 2.5
          ..strokeCap = StrokeCap.round);
      case 'ring':
        final r0 = math.min(w, h) * 0.32;
        final center = Offset(w / 2, h / 2);
        final stroke = math.max(1.0, 2 * math.pi * r0 / count * fill);
        for (var i = 0; i < count; i++) {
          final a = 2 * math.pi * i / count - math.pi / 2;
          final len = amp(i) * math.min(w, h) * 0.18;
          final dir = Offset(math.cos(a), math.sin(a));
          canvas.drawLine(center + dir * r0, center + dir * (r0 + len), Paint()
            ..color = _col(i)
            ..strokeWidth = stroke
            ..strokeCap = round ? StrokeCap.round : StrokeCap.butt);
        }
      default:
        for (var i = 0; i < count; i++) {
          final bh = amp(i) * h;
          canvas.drawRRect(RRect.fromRectAndRadius(Rect.fromLTWH(i * slot + (slot - bw) / 2, h - bh, bw, bh), rad), Paint()..color = _col(i));
        }
    }
  }

  @override
  bool shouldRepaint(_SpectrumPainter old) => true;
}

// ---------------------------------------------------------------- screens

/// `list`: rows from a data source, each drawn from the `item` template
/// with the row's fields as `item.<field>` (and `index`). Lazy when it has
/// room to scroll: only the rows on screen are built, and pages load as
/// they come into view. `direction: "row"` scrolls sideways (a shelf);
/// `columns` or `itemWidth` make a grid.
class ListBlock extends StatefulWidget {
  final PNode n;
  final PScope s;
  final PAxis axis;
  const ListBlock({super.key, required this.n, required this.s, required this.axis});

  @override
  State<ListBlock> createState() => _ListBlockState();
}

class _ListBlockState extends State<ListBlock> {
  static const _page = 100;
  final Map<int, Map<String, Object?>> _rows = {};
  final Set<int> _loading = {};
  int? _total;
  String _source = '';
  int _gen = 0;
  ScreenData? _data;

  PNode get n => widget.n;
  PScope get s => widget.s;

  int get _limit => n.num('limit', 1, 100000)?.round() ?? 100000;

  @override
  void initState() {
    super.initState();
    _source = _sourceNow();
    _attach();
    _reset();
  }

  String _sourceNow() => fillTemplate(n.str('source') ?? '', s.look).trim();

  void _attach() {
    _data?.changes.removeListener(_onChanged);
    _data = s.data;
    _data?.changes.addListener(_onChanged);
  }

  @override
  void didUpdateWidget(ListBlock old) {
    super.didUpdateWidget(old);
    if (!identical(old.s.data, s.data)) _attach();
    final src = _sourceNow();
    if (src != _source) {
      _source = src;
      _reset();
    }
  }

  void _onChanged() => _reset(keep: true);

  /// Start over. [keep]: leave the old rows up until the new ones arrive,
  /// so a library update doesn't flash.
  void _reset({bool keep = false}) {
    _gen++;
    _loading.clear();
    if (!keep) {
      _rows.clear();
      _total = null;
    }
    _load(0, replace: keep);
  }

  Future<void> _load(int page, {bool replace = false}) async {
    final data = s.data;
    if (data == null || _source.isEmpty || !_loading.add(page)) return;
    final gen = _gen;
    try {
      final p = await data.load(_source, page * _page, _page);
      if (!mounted || gen != _gen) return;
      setState(() {
        if (replace) _rows.clear();
        for (final (i, row) in p.items.indexed) {
          _rows[page * _page + i] = row;
        }
        _total = p.total;
      });
    } on Object {
      if (mounted && gen == _gen) setState(() => _total ??= 0);
    } finally {
      if (gen == _gen) _loading.remove(page);
    }
  }

  @override
  void dispose() {
    _data?.changes.removeListener(_onChanged);
    super.dispose();
  }

  Lookup _rowLook(Map<String, Object?> row, int i) => (name) {
        if (name.startsWith('item.')) return row[name.substring(5)];
        if (name == 'index') return i;
        if (name == 'number') return i + 1;
        if (name == 'first') return i == 0;
        return s.look(name);
      };

  Widget _part(String key, Lookup look, PAxis axis) {
    final raw = n[key];
    if (raw is! Map) return const SizedBox.shrink();
    try {
      final node = s.player.buildPart(raw.cast<String, Object?>(), look, '${n.where}.$key');
      return buildBlock(node, s.nested.withLook(look), axis, bounded: false);
    } on PlayerError catch (e) {
      return s.dev ? Text('$e', style: const TextStyle(color: Color(0xFFFFB4AB), fontSize: 11)) : const SizedBox.shrink();
    }
  }

  Widget _row(int i, PAxis axis) {
    final row = _rows[i];
    if (row == null) {
      _load(i ~/ _page);
      return SizedBox(height: n.num('itemHeight', 0, 1000) ?? 56);
    }
    final w = _part('item', _rowLook(row, i), axis);
    final stagger = n.num('stagger', 0, 400);
    if (stagger == null || stagger == 0 || !_entering.add(i) || i > 24) return w;
    // Rows arrive one after another the first time the list shows.
    final late = DateTime.now().difference(_born).inMilliseconds > 600;
    if (late) return w;
    return _Arrive(delayMs: (stagger * i).clamp(0, 320).toDouble(), horizontal: n.str('direction') == 'row', child: w);
  }

  final Set<int> _entering = {};
  final DateTime _born = DateTime.now();

  @override
  Widget build(BuildContext context) {
    final horizontal = n.str('direction') == 'row';
    final count = math.min(_total ?? 0, _limit);
    final gap = n.num('gap', 0, 200) ?? 0;
    final pad = insetsOf(n['padding']) ?? EdgeInsets.zero;
    final columns = n.num('columns', 1, 12)?.round();
    final itemWidth = n.num('itemWidth', 40, 1000);
    final grid = !horizontal && (columns != null && columns > 1 || itemWidth != null);
    final aspect = n.num('itemAspect', 0.1, 10) ?? 0.75;
    final header = n['header'] is Map ? _part('header', s.look, PAxis.column) : null;
    final empty = _total == 0 && n['empty'] is Map ? _part('empty', s.look, PAxis.column) : null;
    final scroll = n.flag('scroll', true);
    final axis = horizontal ? PAxis.row : PAxis.column;

    return LayoutBuilder(builder: (context, c) {
      final bounded = horizontal ? c.hasBoundedWidth : c.hasBoundedHeight;
      // With no room to scroll in (inside a scroll or an unsized column),
      // every row is laid out: keep those lists short with `limit`.
      final lazy = scroll && bounded;
      final itemGrid = grid
          ? (columns != null && itemWidth == null
              ? SliverGridDelegateWithFixedCrossAxisCount(crossAxisCount: columns, mainAxisSpacing: gap, crossAxisSpacing: gap, childAspectRatio: aspect)
              : SliverGridDelegateWithMaxCrossAxisExtent(maxCrossAxisExtent: itemWidth ?? 180, mainAxisSpacing: gap, crossAxisSpacing: gap, childAspectRatio: aspect))
          : null;
      final Widget body;
      if (itemGrid != null) {
        body = SliverGrid(delegate: SliverChildBuilderDelegate((_, i) => _row(i, PAxis.stack), childCount: count), gridDelegate: itemGrid);
      } else {
        body = SliverList(
          delegate: SliverChildBuilderDelegate((_, i) {
            final w = _row(i, axis);
            if (gap <= 0 || i == count - 1) return w;
            return Padding(padding: horizontal ? EdgeInsets.only(right: gap) : EdgeInsets.only(bottom: gap), child: w);
          }, childCount: count),
        );
      }
      final report = !horizontal && lazy ? s.onScroll : null;
      // A screen's main list ends above the floating bar.
      final endPad = report == null ? 0.0 : MediaQuery.paddingOf(context).bottom;
      Widget view = CustomScrollView(
        scrollDirection: horizontal ? Axis.horizontal : Axis.vertical,
        shrinkWrap: !lazy,
        physics: lazy ? const BouncingScrollPhysics(parent: AlwaysScrollableScrollPhysics()) : const NeverScrollableScrollPhysics(),
        slivers: [
          if (header != null) SliverToBoxAdapter(child: header),
          SliverPadding(padding: pad, sliver: body),
          if (empty != null) SliverToBoxAdapter(child: empty),
          if (endPad > 0) SliverToBoxAdapter(child: SizedBox(height: endPad)),
        ],
      );
      if (report != null) view = ScrollReporter(onScroll: report, child: view);
      if (horizontal && !c.hasBoundedHeight) {
        // A shelf needs a height: its own, or a row's.
        return SizedBox(height: n.num('height', 20, 2000) ?? 200, child: view);
      }
      return view;
    });
  }
}

/// `field`: a text box. What is typed goes to the screen under the
/// `bind` name (read it back as that name, for example `{query}` in a
/// list's `source`).
class _FieldBlock extends StatefulWidget {
  final PNode n;
  final PScope s;
  final TextStyle style;
  const _FieldBlock({required this.n, required this.s, required this.style});

  @override
  State<_FieldBlock> createState() => _FieldBlockState();
}

class _FieldBlockState extends State<_FieldBlock> {
  late final TextEditingController _text = TextEditingController(text: widget.s.look(widget.n.str('bind') ?? 'query')?.toString() ?? '');

  @override
  void dispose() {
    _text.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final n = widget.n, s = widget.s;
    final hintColor = s.color(n['hintColor']) ?? s.token('inkFaint');
    final icon = n.str('icon');
    return TextField(
      controller: _text,
      autofocus: n.flag('autofocus'),
      style: widget.style,
      cursorColor: s.token('accent'),
      textInputAction: TextInputAction.search,
      onChanged: (v) => s.onInput?.call(n.str('bind') ?? 'query', v),
      decoration: InputDecoration(
        isDense: true,
        border: InputBorder.none,
        hintText: n.str('hint') ?? n.str('placeholder'),
        hintStyle: widget.style.copyWith(color: hintColor),
        prefixIcon: icon == null ? null : Icon(_fieldIcon(icon), color: hintColor, size: (widget.style.fontSize ?? 16) + 4),
        suffixIcon: _text.text.isEmpty
            ? null
            : IconButton(
                icon: Icon(Icons.close_rounded, color: hintColor),
                onPressed: () {
                  _text.clear();
                  s.onInput?.call(n.str('bind') ?? 'query', '');
                  setState(() {});
                },
              ),
      ),
    );
  }

  static IconData _fieldIcon(String name) => switch (name) {
        'search' => Icons.search_rounded,
        'filter' => Icons.filter_list_rounded,
        _ => Icons.edit_outlined,
      };
}
