// Gecko view engine: the `effect` block. Built-in GPU effects that any
// screens or player package can use, on every Android version (they are
// compiled into the app, unlike a package's own .agsl shaders):
//
//  - `mesh`: a living mesh gradient of up to four colours that drift and
//    fold into each other, swelling with the bass. Colours default to the
//    playing cover's, and glide to the next cover's when the song changes.
//  - `grain`: moving film grain, drawn over anything.
//
// When the GPU program can't load, a painter draws a close match.

import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';

import 'live.dart';

/// The compiled programs, loaded once.
class EffectPrograms {
  static final Map<String, Future<ui.FragmentProgram?>> _cache = {};

  static Future<ui.FragmentProgram?> load(String name) => _cache.putIfAbsent(name, () async {
    try {
      return await ui.FragmentProgram.fromAsset('shaders/$name.frag');
    } on Object {
      return null;
    }
  });
}

class MeshEffect extends StatefulWidget {
  /// The player's clocks; without them the effect keeps its own time (app
  /// screens outside any player).
  final PlayerLive? live;
  final Color base;
  final List<Color> colors;
  final double intensity;
  final double speed;
  final double react;
  final double grain;
  const MeshEffect({super.key, this.live, required this.base, required this.colors, this.intensity = 0.8, this.speed = 1, this.react = 1, this.grain = 0.035});

  @override
  State<MeshEffect> createState() => _MeshEffectState();
}

class _MeshEffectState extends State<MeshEffect> with SingleTickerProviderStateMixin {
  ui.FragmentShader? _shader;
  late _MeshState _state;
  bool _failed = false;

  /// Own clock, when there is no player.
  Ticker? _ticker;
  final ValueNotifier<double> _ownTime = ValueNotifier(0);

  @override
  void initState() {
    super.initState();
    _state = _MeshState(widget);
    if (widget.live == null) {
      _ticker = createTicker((d) => _ownTime.value = d.inMicroseconds / 1e6)..start();
    }
    EffectPrograms.load('mesh').then((p) {
      if (!mounted) return;
      setState(() {
        if (p == null) {
          _failed = true;
        } else {
          _shader = p.fragmentShader();
        }
      });
    });
  }

  @override
  void didUpdateWidget(MeshEffect old) {
    super.didUpdateWidget(old);
    _state.target(widget);
  }

  @override
  void dispose() {
    _ticker?.dispose();
    _ownTime.dispose();
    _shader?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final live = widget.live;
    return RepaintBoundary(
      child: CustomPaint(
        painter: _MeshPainter(
          frame: live?.frame ?? _ownTime,
          time: live == null ? () => _ownTime.value : () => live.clocks.time,
          bass: live == null ? () => 0 : () => live.clocks.bass,
          state: _state,
          shader: _shader,
          fallback: _failed || _shader == null,
        ),
        child: const SizedBox.expand(),
      ),
    );
  }
}

/// Colours easing toward their targets, so a new cover blends in.
class _MeshState {
  List<Color> colors;
  List<Color> _to;
  Color base;
  Color _baseTo;
  double intensity, speed, react, grain;
  double _last = -1;
  double _time = 0;
  double energy = 0;

  _MeshState(MeshEffect w)
    : colors = _four(w.colors),
      _to = _four(w.colors),
      base = w.base,
      _baseTo = w.base,
      intensity = w.intensity,
      speed = w.speed,
      react = w.react,
      grain = w.grain;

  static List<Color> _four(List<Color> c) {
    if (c.isEmpty) return const [Color(0x00000000), Color(0x00000000), Color(0x00000000), Color(0x00000000)];
    return [for (var i = 0; i < 4; i++) c[i % c.length]];
  }

  void target(MeshEffect w) {
    _to = _four(w.colors);
    _baseTo = w.base;
    intensity = w.intensity;
    speed = w.speed;
    react = w.react;
    grain = w.grain;
  }

  /// Step to [now] (seconds); returns the effect's own clock.
  double step(double now, double bass) {
    final dt = _last < 0 ? 0.0 : (now - _last).clamp(0.0, 0.1);
    _last = now;
    _time += dt * speed;
    final k = 1 - math.exp(-dt / 0.45);
    colors = [for (var i = 0; i < 4; i++) Color.lerp(colors[i], _to[i], k)!];
    base = Color.lerp(base, _baseTo, k)!;
    energy += ((bass * react).clamp(0.0, 1.5) - energy) * (1 - math.exp(-dt / 0.12));
    return _time;
  }
}

class _MeshPainter extends CustomPainter {
  final double Function() time;
  final double Function() bass;
  final _MeshState state;
  final ui.FragmentShader? shader;
  final bool fallback;
  _MeshPainter({required Listenable frame, required this.time, required this.bass, required this.state, required this.shader, required this.fallback})
    : super(repaint: frame);

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    final t = state.step(time(), bass());
    final sh = shader;
    if (sh != null && !fallback) {
      var i = 0;
      void f(double v) => sh.setFloat(i++, v);
      void c(Color col) {
        f(col.r);
        f(col.g);
        f(col.b);
        f(col.a);
      }

      f(size.width);
      f(size.height);
      f(t);
      f(state.energy);
      f(state.intensity);
      f(state.grain);
      c(state.base);
      for (final col in state.colors) {
        c(col);
      }
      canvas.drawRect(Offset.zero & size, Paint()..shader = sh);
      return;
    }
    // The painter: four soft lights drifting over the base.
    canvas.drawRect(Offset.zero & size, Paint()..color = state.base);
    final tt = t * 0.11;
    final centres = [
      Offset(0.20 + 0.15 * math.sin(tt * 0.9), 0.18 + 0.10 * math.cos(tt * 1.1)),
      Offset(0.85 + 0.12 * math.cos(tt * 0.7), 0.30 + 0.14 * math.sin(tt * 0.8 + 1)),
      Offset(0.30 + 0.20 * math.cos(tt * 0.6 + 2), 0.75 + 0.10 * math.sin(tt * 1.2)),
      Offset(0.75 + 0.15 * math.sin(tt + 3), 0.95 + 0.08 * math.cos(tt * 0.9)),
    ];
    final r = size.longestSide * (0.55 + 0.12 * state.energy);
    for (var k = 0; k < 4; k++) {
      final col = state.colors[k];
      final a = (col.a * state.intensity * 0.85).clamp(0.0, 1.0);
      final centre = Offset(centres[k].dx * size.width, centres[k].dy * size.height);
      canvas.drawCircle(centre, r, Paint()..shader = ui.Gradient.radial(centre, r, [col.withValues(alpha: a), col.withValues(alpha: 0)], const [0, 1]));
    }
  }

  @override
  bool shouldRepaint(_MeshPainter old) => old.shader != shader || old.fallback != fallback;
}

class GrainEffect extends StatefulWidget {
  final PlayerLive live;
  final double amount;
  const GrainEffect({super.key, required this.live, this.amount = 0.06});

  @override
  State<GrainEffect> createState() => _GrainEffectState();
}

class _GrainEffectState extends State<GrainEffect> {
  ui.FragmentShader? _shader;

  @override
  void initState() {
    super.initState();
    EffectPrograms.load('grain').then((p) {
      if (mounted && p != null) setState(() => _shader = p.fragmentShader());
    });
  }

  @override
  void dispose() {
    _shader?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final sh = _shader;
    // Without the program there is no grain: nothing else draws it cheaply.
    if (sh == null) return const SizedBox.expand();
    return IgnorePointer(
      child: RepaintBoundary(
        child: CustomPaint(painter: _GrainPainter(widget.live, sh, widget.amount), child: const SizedBox.expand()),
      ),
    );
  }
}

class _GrainPainter extends CustomPainter {
  final PlayerLive live;
  final ui.FragmentShader shader;
  final double amount;
  _GrainPainter(this.live, this.shader, this.amount) : super(repaint: live.frame);

  @override
  void paint(Canvas canvas, Size size) {
    if (size.isEmpty) return;
    shader
      ..setFloat(0, size.width)
      ..setFloat(1, size.height)
      ..setFloat(2, live.clocks.time)
      ..setFloat(3, amount);
    canvas.drawRect(Offset.zero & size, Paint()..shader = shader);
  }

  @override
  bool shouldRepaint(_GrainPainter old) => old.amount != amount || old.shader != shader;
}
