// Gecko player format: motion. Every block can move by itself (loops),
// arrive (enter), react (on events) and change with facts (states), and any
// pose field can follow an expression on every frame (`"scale": "=1 + bass * 0.2"`).

import 'dart:async';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/widgets.dart';

import 'expr.dart';
import 'live.dart';
import 'model.dart';

/// A block's transform on one frame.
class Pose {
  double x = 0, y = 0, scale = 1, scaleX = 1, scaleY = 1;
  double rotate = 0, rotateX = 0, rotateY = 0, opacity = 1, blur = 0;

  static const keys = ['x', 'y', 'scale', 'scaleX', 'scaleY', 'rotate', 'rotateX', 'rotateY', 'opacity', 'blur'];
  static bool multiplies(String k) => k == 'scale' || k == 'scaleX' || k == 'scaleY' || k == 'opacity';
  static double neutral(String k) => multiplies(k) ? 1 : 0;

  double get(String k) => switch (k) {
        'x' => x,
        'y' => y,
        'scale' => scale,
        'scaleX' => scaleX,
        'scaleY' => scaleY,
        'rotate' => rotate,
        'rotateX' => rotateX,
        'rotateY' => rotateY,
        'opacity' => opacity,
        'blur' => blur,
        _ => 0,
      };

  void set(String k, double v) {
    switch (k) {
      case 'x':
        x = v.clamp(-2000, 2000);
      case 'y':
        y = v.clamp(-2000, 2000);
      case 'scale':
        scale = v.clamp(0, 20);
      case 'scaleX':
        scaleX = v.clamp(-20, 20);
      case 'scaleY':
        scaleY = v.clamp(-20, 20);
      case 'rotate':
        rotate = v;
      case 'rotateX':
        rotateX = v;
      case 'rotateY':
        rotateY = v;
      case 'opacity':
        opacity = v;
      case 'blur':
        blur = v.clamp(0, 80);
    }
  }

  /// Layer [v] on with weight [w]: offsets add, scales and opacity multiply.
  void add(String k, double v, [double w = 1]) {
    if (multiplies(k)) {
      set(k, get(k) * (1 + (v - 1) * w));
    } else {
      set(k, get(k) + v * w);
    }
  }

  bool get still =>
      x == 0 && y == 0 && scale == 1 && scaleX == 1 && scaleY == 1 && rotate == 0 && rotateX == 0 && rotateY == 0 && opacity >= 1 && blur <= 0;
}

/// Keyframes: poses at points 0..1 with an easing into each.
class Keyframes {
  final List<double> at;
  final List<Map<String, double>> frames;
  final List<Curve?> easings;
  Keyframes(this.at, this.frames, this.easings);

  /// `[{"at": 0, "scale": 1}, {"at": 0.5, "scale": 1.1}]`, the same with
  /// `"0%"` style keys, or a list without `at` spread evenly.
  static Keyframes? parse(Object? v) {
    final entries = <(double, Map<String, Object?>)>[];
    if (v is Map) {
      v.forEach((k, f) {
        final key = k.toString().trim();
        final pos = key == 'from' ? 0.0 : key == 'to' ? 1.0 : double.tryParse(key.replaceAll('%', ''));
        if (pos != null && f is Map) entries.add(((key.endsWith('%') ? pos / 100 : pos).clamp(0.0, 1.0), f.cast()));
      });
    } else if (v is List) {
      final list = v.whereType<Map>().toList();
      for (final (i, f) in list.indexed) {
        final m = f.cast<String, Object?>();
        final pos = toNumber(m['at']) ?? (list.length == 1 ? 1.0 : i / (list.length - 1));
        entries.add((pos > 1 ? pos / 100 : pos, m));
      }
    }
    if (entries.isEmpty) return null;
    entries.sort((a, b) => a.$1.compareTo(b.$1));
    if (entries.length > 32) entries.removeRange(32, entries.length);
    return Keyframes(
      [for (final e in entries) e.$1],
      [
        for (final e in entries)
          {for (final k in Pose.keys) if (toNumber(e.$2[k]) != null) k: toNumber(e.$2[k])!}
      ],
      [for (final e in entries) e.$2['easing'] == null ? null : parseEasing(e.$2['easing'])],
    );
  }

  /// Layer the pose at phase [t] (0..1) onto [pose] with weight [w].
  void apply(double t, Pose pose, Curve easing, [double w = 1]) {
    final keys = <String>{for (final f in frames) ...f.keys};
    for (final k in keys) {
      pose.add(k, valueAt(k, t, easing), w);
    }
  }

  double valueAt(String k, double t, Curve easing) {
    final n = Pose.neutral(k);
    if (t <= at.first) return frames.first[k] ?? n;
    if (t >= at.last) return frames.last[k] ?? n;
    for (var i = 1; i < at.length; i++) {
      if (t <= at[i]) {
        final span = at[i] - at[i - 1];
        final local = span <= 0 ? 1.0 : (t - at[i - 1]) / span;
        final e = (easings[i] ?? easing).transform(local.clamp(0.0, 1.0));
        final a = frames[i - 1][k] ?? n, b = frames[i][k] ?? n;
        return a + (b - a) * e;
      }
    }
    return frames.last[k] ?? n;
  }
}

/// One animation of a block.
class Anim {
  final Keyframes frames;
  final double durationMs;
  final double delayMs;

  /// "loop", "pingpong" or "once".
  final String repeat;
  final Curve easing;

  /// What drives it: "time" (default), "playTime", "progress", or a level
  /// ("level", "bass", "mid", "treble") used directly as the phase.
  final String clock;

  /// The animation runs only while this holds.
  final String? whileCond;

  /// For `enter`: play again on every new song.
  final bool onSong;

  Anim(this.frames, this.durationMs, this.delayMs, this.repeat, this.easing, this.clock, this.whileCond, this.onSong);

  static const _loops = {'float', 'sway', 'breathe', 'pulse', 'spin', 'shake', 'drift', 'beat', 'glow', 'bounce', 'wobble'};
  static const _enters = {'fade', 'rise', 'drop', 'zoom', 'slideStart', 'slideEnd', 'pop', 'blurIn', 'flip'};

  static List<Anim> parseList(Object? v, Map<String, Object?> named, String kind) {
    if (v == null) return const [];
    final list = v is List ? v : [v];
    return [for (final a in list) ?parse(a, named, kind)];
  }

  /// A preset string (`"spin 8s"`, `"rise 600ms easeOut"`), or an object
  /// with `keyframes` (a name or inline), `preset`, `duration`, `delay`,
  /// `repeat`, `easing`, `clock`, `amount`, `while` and `onSong`.
  static Anim? parse(Object? v, Map<String, Object?> named, String kind) {
    Map<String, Object?> o;
    if (v is String) {
      o = {};
      for (final w in v.trim().split(RegExp(r'\s+'))) {
        final ms = RegExp(r'^(\d+(?:\.\d+)?)(ms|s)$').firstMatch(w);
        if (ms != null) {
          final n = double.parse(ms.group(1)!) * (ms.group(2) == 's' ? 1000 : 1);
          o[o.containsKey('duration') ? 'delay' : 'duration'] = n;
        } else if (w == 'onSong') {
          o['onSong'] = true;
        } else if (const {'loop', 'pingpong', 'once'}.contains(w)) {
          o['repeat'] = w;
        } else if (w.startsWith('x') && double.tryParse(w.substring(1)) != null) {
          o['amount'] = double.parse(w.substring(1));
        } else if (_loops.contains(w) || _enters.contains(w)) {
          o['preset'] = w;
        } else if (named.containsKey(w)) {
          o['keyframes'] = w;
        } else {
          o['easing'] = w;
        }
      }
    } else if (v is Map) {
      o = v.cast();
    } else {
      return null;
    }
    final amount = toNumber(o['amount']) ?? 1;
    final kfRaw = o['keyframes'];
    Keyframes? frames = kfRaw is String ? Keyframes.parse(named[kfRaw]) : Keyframes.parse(kfRaw);
    double dur = toNumber(o['duration']) ?? 0;
    var repeat = o['repeat']?.toString() ?? (kind == 'loop' ? 'loop' : 'once');
    var easing = parseEasing(o['easing'], kind == 'loop' ? Curves.easeInOut : Curves.easeOutCubic);
    var clock = o['clock']?.toString() ?? 'time';
    final preset = o['preset']?.toString();
    if (frames == null && preset != null) {
      final p = _preset(preset, amount);
      if (p == null) return null;
      frames = p.$1;
      if (dur <= 0) dur = p.$2;
      if (o['easing'] == null && p.$3 != null) easing = p.$3!;
      if (o['clock'] == null && p.$4 != null) clock = p.$4!;
      if (o['repeat'] == null && kind == 'loop') repeat = 'loop';
    }
    if (frames == null) return null;
    if (dur <= 0) dur = kind == 'loop' ? 2000 : 450;
    return Anim(
      frames,
      dur.clamp(16, 600000).toDouble(),
      (toNumber(o['delay']) ?? 0).clamp(0, 60000).toDouble(),
      repeat,
      easing,
      clock,
      o['while']?.toString(),
      truthy(o['onSong']),
    );
  }

  static (Keyframes, double, Curve?, String?)? _preset(String name, double a) {
    Keyframes k(List<Map<String, double>> f) => Keyframes(
          [for (var i = 0; i < f.length; i++) f.length == 1 ? 1 : i / (f.length - 1)],
          f,
          List.filled(f.length, null),
        );
    switch (name) {
      case 'float':
        return (k([{'y': 0}, {'y': -8 * a}, {'y': 0}]), 3200, null, null);
      case 'sway':
        return (k([{'rotate': 0}, {'rotate': 3 * a}, {'rotate': 0}, {'rotate': -3 * a}, {'rotate': 0}]), 4000, null, null);
      case 'breathe':
        return (k([{'scale': 1}, {'scale': 1 + 0.04 * a}, {'scale': 1}]), 4000, null, null);
      case 'pulse':
        return (k([{'scale': 1}, {'scale': 1 + 0.08 * a}, {'scale': 1}]), 1200, null, null);
      case 'spin':
        return (k([{'rotate': 0}, {'rotate': 360}]), 8000 / a.clamp(0.05, 20), Curves.linear, null);
      case 'shake':
        return (k([{'x': 0}, {'x': -4 * a}, {'x': 4 * a}, {'x': -4 * a}, {'x': 4 * a}, {'x': 0}]), 500, Curves.linear, null);
      case 'drift':
        return (
          k([{'x': 0, 'y': 0}, {'x': 12 * a, 'y': -8 * a}, {'x': 0, 'y': -14 * a}, {'x': -12 * a, 'y': -6 * a}, {'x': 0, 'y': 0}]),
          9000,
          null,
          null
        );
      case 'wobble':
        return (k([{'rotate': 0}, {'rotate': -6 * a}, {'rotate': 5 * a}, {'rotate': -3 * a}, {'rotate': 0}]), 900, null, null);
      case 'bounce':
        return (k([{'y': 0}, {'y': -14 * a}, {'y': 0}, {'y': -5 * a}, {'y': 0}]), 1100, null, null);
      case 'beat':
        return (k([{'scale': 1}, {'scale': 1 + 0.12 * a}]), 1000, Curves.linear, 'bass');
      case 'glow':
        return (k([{'opacity': 1 - 0.4 * a.clamp(0, 2.5)}, {'opacity': 1}]), 1000, Curves.linear, 'level');
      case 'fade':
        return (k([{'opacity': 0}, {'opacity': 1}]), 450, null, null);
      case 'rise':
        return (k([{'opacity': 0, 'y': 24 * a}, {'opacity': 1, 'y': 0}]), 550, null, null);
      case 'drop':
        return (k([{'opacity': 0, 'y': -24 * a}, {'opacity': 1, 'y': 0}]), 550, null, null);
      case 'zoom':
        return (k([{'opacity': 0, 'scale': 0.85}, {'opacity': 1, 'scale': 1}]), 500, null, null);
      case 'pop':
        return (k([{'scale': 0.6, 'opacity': 0}, {'scale': 1, 'opacity': 1}]), 600, Curves.easeOutBack, null);
      case 'slideStart':
        return (k([{'opacity': 0, 'x': -40 * a}, {'opacity': 1, 'x': 0}]), 550, null, null);
      case 'slideEnd':
        return (k([{'opacity': 0, 'x': 40 * a}, {'opacity': 1, 'x': 0}]), 550, null, null);
      case 'blurIn':
        return (k([{'opacity': 0, 'blur': 20 * a}, {'opacity': 1, 'blur': 0}]), 600, null, null);
      case 'flip':
        return (k([{'rotateY': 90, 'opacity': 0}, {'rotateY': 0, 'opacity': 1}]), 650, null, null);
    }
    return null;
  }

  /// Phase 0..1 for a loop at the current clocks.
  double loopPhase(PClocks c) {
    switch (clock) {
      case 'progress':
        return c.progress;
      case 'level':
        return c.level;
      case 'bass':
        return c.bass;
      case 'mid':
        return c.mid;
      case 'treble':
        return c.treble;
    }
    final t = (clock == 'playTime' ? c.playTime : c.time) * 1000 - delayMs;
    if (t < 0) return 0;
    return repeatPhase(t / durationMs, repeat);
  }
}

/// Fold a running phase into 0..1 for `loop`, `pingpong` or `once`.
double repeatPhase(double p, String repeat) {
  switch (repeat) {
    case 'once':
      return p.clamp(0.0, 1.0);
    case 'pingpong':
      final f = p % 2;
      return f <= 1 ? f : 2 - f;
    default:
      return p - p.floorToDouble();
  }
}

/// A state: a pose the block eases into while its condition holds.
class StateRule {
  final String cond;
  final Map<String, double> pose;
  final Map<String, Expr> livePose;
  final Duration duration;
  final Curve curve;
  StateRule(this.cond, this.pose, this.livePose, this.duration, this.curve);

  static List<StateRule> parseList(Object? v, Object? transition) {
    if (v is! List) return const [];
    final out = <StateRule>[];
    for (final s in v.whereType<Map>()) {
      final m = s.cast<String, Object?>();
      final cond = m['when']?.toString();
      if (cond == null) continue;
      final pose = <String, double>{};
      final live = <String, Expr>{};
      for (final k in Pose.keys) {
        final l = Live.of(m[k]);
        if (l == null) continue;
        if (l.isConstant) {
          pose[k] = l.constant!;
        } else {
          live[k] = l.expr!;
        }
      }
      final (d, c) = parseTransition(m['transition'] ?? transition);
      out.add(StateRule(cond, pose, live, d, c));
    }
    return out;
  }
}

/// `350`, `"spring"`, or `{"duration": 500, "easing": "back"}`.
(Duration, Curve) parseTransition(Object? v) {
  if (v == 'spring') return (const Duration(milliseconds: 700), parseEasing('spring'));
  if (v is Map) {
    return (
      Duration(milliseconds: (toNumber(v['duration']) ?? 350).clamp(0, 10000).round()),
      parseEasing(v['easing'], Curves.easeOutCubic)
    );
  }
  final n = toNumber(v);
  return (Duration(milliseconds: (n ?? 350).clamp(0, 10000).round()), Curves.easeOutCubic);
}

/// Everything about a block's motion, parsed from its fields.
class MotionSpec {
  final Map<String, double> base;
  final Map<String, Expr> live;
  final List<Anim> loops;
  final Anim? enter;
  final Map<String, Anim> on;
  final List<StateRule> states;
  final Alignment origin;
  final double perspective;

  MotionSpec(this.base, this.live, this.loops, this.enter, this.on, this.states, this.origin, this.perspective);

  bool get none => base.isEmpty && live.isEmpty && loops.isEmpty && enter == null && on.isEmpty && states.isEmpty;

  /// Needs to repaint on every frame (not only when an animation runs).
  bool get everyFrame =>
      live.isNotEmpty || loops.isNotEmpty || states.any((s) => s.livePose.isNotEmpty || _clocky(s.cond));

  static bool _clocky(String c) => clocky(c);

  static bool clocky(String c) => RegExp(r'\b(time|progress|position|level|bass|mid|treble|peakL|peakR|rmsL|rmsR)\b').hasMatch(c);

  static MotionSpec of(PNode n, Map<String, Object?> keyframes) {
    final base = <String, double>{};
    final live = <String, Expr>{};
    for (final k in Pose.keys) {
      final l = Live.of(n[k]);
      if (l == null) continue;
      if (l.isConstant) {
        if (l.constant != Pose.neutral(k)) base[k] = l.constant!;
      } else {
        live[k] = l.expr!;
      }
    }
    final on = <String, Anim>{};
    final rawOn = n['on'];
    if (rawOn is Map) {
      rawOn.forEach((k, v) {
        final a = Anim.parse(v, keyframes, 'on');
        if (a != null) on[k.toString()] = a;
      });
    }
    return MotionSpec(
      base,
      live,
      Anim.parseList(n['animate'], keyframes, 'loop'),
      Anim.parse(n['enter'], keyframes, 'enter'),
      on,
      StateRule.parseList(n['states'], n['transition']),
      _origin(n),
      (n.num('perspective', 100, 10000) ?? 900),
    );
  }

  static Alignment _origin(PNode n) {
    var x = 0.0, y = 0.0;
    for (final w in (n.str('origin') ?? '').toLowerCase().split(RegExp(r'[\s-]+'))) {
      switch (w) {
        case 'left' || 'start':
          x = -1;
        case 'right' || 'end':
          x = 1;
        case 'top':
          y = -1;
        case 'bottom':
          y = 1;
      }
    }
    final ox = n.num('originX', 0, 1), oy = n.num('originY', 0, 1);
    if (ox != null) x = ox * 2 - 1;
    if (oy != null) y = oy * 2 - 1;
    return Alignment(x, y);
  }
}

/// Wraps a block in its motion. Draws the child untouched when the block
/// doesn't move, so still players cost nothing.
class Motion extends StatefulWidget {
  final PNode node;
  final PlayerLive live;
  final Map<String, Object?> keyframes;
  final Widget child;

  /// Names for conditions and expressions; the player's own by default
  /// (screens add their vars, tab and scroll).
  final Lookup? lookup;
  const Motion({super.key, required this.node, required this.live, required this.keyframes, required this.child, this.lookup});

  @override
  State<Motion> createState() => _MotionState();
}

class _MotionState extends State<Motion> with TickerProviderStateMixin {
  late MotionSpec spec;
  AnimationController? _enter;
  final Map<String, AnimationController> _on = {};
  final List<AnimationController> _states = [];
  final List<double> _targets = [];
  StreamSubscription<String>? _sub;
  Listenable? _listen;

  @override
  void initState() {
    super.initState();
    _setup(first: true);
  }

  @override
  void didUpdateWidget(Motion old) {
    super.didUpdateWidget(old);
    if (!identical(old.node.props, widget.node.props)) {
      final oldSpec = spec;
      final keepEnter = _enter;
      spec = MotionSpec.of(widget.node, widget.keyframes);
      if (_sameShape(oldSpec, spec)) {
        _updateStates();
        return;
      }
      _teardown(keepEnter: keepEnter != null && spec.enter != null);
      _setup(first: false);
    } else {
      _updateStates();
    }
  }

  bool _sameShape(MotionSpec a, MotionSpec b) =>
      a.states.length == b.states.length &&
      (a.enter == null) == (b.enter == null) &&
      a.on.keys.toSet().containsAll(b.on.keys) &&
      b.on.keys.toSet().containsAll(a.on.keys) &&
      a.everyFrame == b.everyFrame;

  void _setup({required bool first}) {
    if (first) spec = MotionSpec.of(widget.node, widget.keyframes);
    final e = spec.enter;
    if (e != null) {
      _enter ??= AnimationController(vsync: this, duration: Duration(milliseconds: (e.durationMs + e.delayMs).round()));
      if (first) {
        // A picture (a home-screen widget) shows everything already in place.
        if (widget.live.still) {
          _enter!.value = 1;
        } else {
          _enter!.forward(from: 0);
        }
      }
    }
    for (final entry in spec.on.entries) {
      final a = entry.value;
      final times = a.repeat == 'pingpong' ? 2 : 1;
      _on[entry.key] = AnimationController(vsync: this, duration: Duration(milliseconds: (a.durationMs * times).round()), value: 1);
    }
    for (final s in spec.states) {
      final v = _holds(s.cond) ? 1.0 : 0.0;
      _states.add(AnimationController(vsync: this, duration: s.duration, value: v));
      _targets.add(v);
    }
    if (spec.on.isNotEmpty || (spec.enter?.onSong ?? false)) {
      _sub = widget.live.events.listen(_onEvent);
    }
    _listen = Listenable.merge([
      if (spec.everyFrame) widget.live.frame,
      ?_enter,
      ..._on.values,
      ..._states,
    ]);
  }

  void _teardown({bool keepEnter = false}) {
    _sub?.cancel();
    _sub = null;
    if (!keepEnter) {
      _enter?.dispose();
      _enter = null;
    }
    for (final c in _on.values) {
      c.dispose();
    }
    _on.clear();
    for (final c in _states) {
      c.dispose();
    }
    _states.clear();
    _targets.clear();
  }

  bool _holds(String cond) {
    try {
      return Expr.holds(cond, widget.lookup ?? widget.live.lookup);
    } on FormatException {
      return false;
    }
  }

  void _updateStates() {
    for (var i = 0; i < spec.states.length && i < _states.length; i++) {
      final s = spec.states[i];
      final target = _holds(s.cond) ? 1.0 : 0.0;
      if (_targets[i] != target) {
        _targets[i] = target;
        _states[i].animateTo(target, duration: s.duration, curve: s.curve);
      }
    }
  }

  void _onEvent(String e) {
    if (e == 'songChange' && (spec.enter?.onSong ?? false)) _enter?.forward(from: 0);
    final c = _on[e];
    if (c != null) c.forward(from: 0);
  }

  void _tap() {
    final c = _on['tap'];
    if (c != null) c.forward(from: 0);
  }

  @override
  void dispose() {
    _teardown();
    super.dispose();
  }

  Pose _pose() {
    final look = widget.lookup ?? widget.live.lookup;
    final c = widget.live.clocks;
    final p = Pose();
    spec.base.forEach(p.set);
    spec.live.forEach((k, e) => p.set(k, e.number(look) ?? Pose.neutral(k)));
    for (final a in spec.loops) {
      if (a.whileCond != null && !_holds(a.whileCond!)) continue;
      a.frames.apply(a.loopPhase(c), p, a.easing);
    }
    if (spec.everyFrame) _updateStates();
    for (var i = 0; i < spec.states.length && i < _states.length; i++) {
      final w = _states[i].value;
      if (w.abs() < 0.001) continue;
      final s = spec.states[i];
      s.pose.forEach((k, v) => p.add(k, v, w));
      s.livePose.forEach((k, e) => p.add(k, e.number(look) ?? Pose.neutral(k), w));
    }
    final e = spec.enter;
    if (e != null && _enter != null && _enter!.value < 1) {
      final total = e.durationMs + e.delayMs;
      final t = ((_enter!.value * total - e.delayMs) / e.durationMs).clamp(0.0, 1.0);
      e.frames.apply(t, p, e.easing);
    }
    for (final entry in spec.on.entries) {
      final ctl = _on[entry.key];
      if (ctl == null || ctl.value >= 1) continue;
      final a = entry.value;
      final ping = a.repeat == 'pingpong';
      a.frames.apply(repeatPhase(ping ? ctl.value * 2 : ctl.value, ping ? 'pingpong' : 'once'), p, a.easing);
    }
    return p;
  }

  @override
  Widget build(BuildContext context) {
    if (spec.none) return widget.child;
    Widget child = widget.child;
    if (spec.on.containsKey('tap')) {
      child = Listener(behavior: HitTestBehavior.translucent, onPointerUp: (_) => _tap(), child: child);
    }
    return AnimatedBuilder(
      animation: _listen!,
      child: RepaintBoundary(child: child),
      builder: (context, child) {
        final p = _pose();
        if (p.still) return child!;
        Widget w = child!;
        if (p.blur > 0.3) {
          w = ImageFiltered(imageFilter: ui.ImageFilter.blur(sigmaX: p.blur / 2, sigmaY: p.blur / 2, tileMode: TileMode.decal), child: w);
        }
        final m = Matrix4.identity();
        if (p.rotateX != 0 || p.rotateY != 0) m.setEntry(3, 2, 1 / spec.perspective);
        m.translateByDouble(p.x, p.y, 0, 1);
        if (p.rotateX != 0) m.rotateX(p.rotateX * math.pi / 180);
        if (p.rotateY != 0) m.rotateY(p.rotateY * math.pi / 180);
        if (p.rotate != 0) m.rotateZ(p.rotate * math.pi / 180);
        final sx = p.scale * p.scaleX, sy = p.scale * p.scaleY;
        if (sx != 1 || sy != 1) m.scaleByDouble(sx, sy, 1, 1);
        w = Transform(transform: m, alignment: spec.origin, child: w);
        final o = p.opacity.clamp(0.0, 1.0);
        if (o < 1) w = Opacity(opacity: o, child: w);
        return w;
      },
    );
  }
}
