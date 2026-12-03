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
  /// The player's clocks, for the bass; without them the mesh doesn't
  /// react to the music.
  final PlayerLive? live;
  final Color base;
  final List<Color> colors;
  final double intensity;
  final double speed;
  final double react;
  final double grain;
  const MeshEffect({
    super.key,
    this.live,
    required this.base,
    required this.colors,
    this.intensity = 0.8,
    this.speed = 1,
    this.react = 1,
    this.grain = 0.035,
  });

  @override
  State<MeshEffect> createState() => _MeshEffectState();
}

/// The mesh is soft, so it is drawn small (about 1/8 of the screen on each
/// side) at up to 30 frames a second, then stretched with smooth
/// filtering. That costs a few thousand pixels of shader work per update
/// instead of millions per frame, and the screen above it draws at the
/// display's full rate. Its own ticker stops when the screen is hidden.
class _MeshEffectState extends State<MeshEffect> with SingleTickerProviderStateMixin {
  static const _maxSide = 160.0;
  static const _interval = 1 / 30;

  ui.FragmentShader? _shader;
  bool _failed = false;
  late final _MeshState _state = _MeshState(widget);
  late final Ticker _ticker = createTicker(_onTick);
  final ValueNotifier<ui.Image?> _image = ValueNotifier(null);
  Size _size = Size.zero;
  double _lastDraw = -1;

  @override
  void initState() {
    super.initState();
    EffectPrograms.load('mesh').then((p) {
      if (!mounted) return;
      if (p == null) {
        _failed = true;
      } else {
        _shader = p.fragmentShader();
      }
      _lastDraw = -1;
      // Draw the first picture at once (also where no frames tick, such as
      // a home-screen widget drawn in the background).
      setState(() {});
    });
    _ticker.start();
  }

  @override
  void didUpdateWidget(MeshEffect old) {
    super.didUpdateWidget(old);
    _state.target(widget);
  }

  void _onTick(Duration d) {
    final now = d.inMicroseconds / 1e6;
    if (_size.isEmpty || (_shader == null && !_failed)) return;
    if (_lastDraw >= 0 && now - _lastDraw < _interval) return;
    final first = _lastDraw < 0;
    _lastDraw = now;
    final live = widget.live;
    final moving = _state.step(now, live?.clocks.bass ?? 0);
    // Still and settled: nothing to redraw.
    if (!moving && !first && _image.value != null) return;
    _draw();
  }

  void _draw() {
    final scale = math.min(1.0, _maxSide / _size.longestSide);
    final w = math.max(8, (_size.width * scale).round()), h = math.max(8, (_size.height * scale).round());
    final rec = ui.PictureRecorder();
    _paintMesh(Canvas(rec), Size(w.toDouble(), h.toDouble()));
    final img = rec.endRecording().toImageSync(w, h);
    final old = _image.value;
    _image.value = img;
    old?.dispose();
  }

  void _paintMesh(Canvas canvas, Size size) {
    final t = _state.time;
    final sh = _failed ? null : _shader;
    if (sh != null) {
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
      f(_state.energy);
      f(_state.intensity);
      // Grain would be stretched into blotches: the full-size layers add
      // their own.
      f(0);
      c(_state.base);
      for (final col in _state.colors) {
        c(col);
      }
      canvas.drawRect(Offset.zero & size, Paint()..shader = sh);
      return;
    }
    // The painter: four soft lights drifting over the base.
    canvas.drawRect(Offset.zero & size, Paint()..color = _state.base);
    final tt = t * 0.11;
    final centres = [
      Offset(0.20 + 0.15 * math.sin(tt * 0.9), 0.18 + 0.10 * math.cos(tt * 1.1)),
      Offset(0.85 + 0.12 * math.cos(tt * 0.7), 0.30 + 0.14 * math.sin(tt * 0.8 + 1)),
      Offset(0.30 + 0.20 * math.cos(tt * 0.6 + 2), 0.75 + 0.10 * math.sin(tt * 1.2)),
      Offset(0.75 + 0.15 * math.sin(tt + 3), 0.95 + 0.08 * math.cos(tt * 0.9)),
    ];
    final r = size.longestSide * (0.55 + 0.12 * _state.energy);
    for (var k = 0; k < 4; k++) {
      final col = _state.colors[k];
      final a = (col.a * _state.intensity * 0.85).clamp(0.0, 1.0);
      final centre = Offset(centres[k].dx * size.width, centres[k].dy * size.height);
      canvas.drawCircle(centre, r, Paint()..shader = ui.Gradient.radial(centre, r, [col.withValues(alpha: a), col.withValues(alpha: 0)], const [0, 1]));
    }
  }

  @override
  void dispose() {
    _ticker.dispose();
    _image.value?.dispose();
    _image.dispose();
    _shader?.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return LayoutBuilder(builder: (context, c) {
      final size = c.biggest;
      if (size.isFinite && size != _size) {
        _size = size;
        _lastDraw = -1;
      }
      if (_image.value == null && !_size.isEmpty && (_shader != null || _failed)) _draw();
      return RepaintBoundary(
        child: CustomPaint(painter: _ImagePainter(_image), child: const SizedBox.expand()),
      );
    });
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
  double time = 0;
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
    if (c.isEmpty) return [for (var i = 0; i < 4; i++) const Color(0x00000000)];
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

  /// Step to [now] (seconds). Returns whether anything changed.
  bool step(double now, double bass) {
    final dt = _last < 0 ? 0.0 : (now - _last).clamp(0.0, 0.1);
    _last = now;
    time += dt * speed;
    final k = 1 - math.exp(-dt / 0.45);
    var easing = false;
    for (var i = 0; i < 4; i++) {
      if (colors[i] != _to[i]) {
        final c = Color.lerp(colors[i], _to[i], k)!;
        colors[i] = _close(c, _to[i]) ? _to[i] : c;
        easing = true;
      }
    }
    if (base != _baseTo) {
      final c = Color.lerp(base, _baseTo, k)!;
      base = _close(c, _baseTo) ? _baseTo : c;
      easing = true;
    }
    final target = (bass * react).clamp(0.0, 1.5);
    final was = energy;
    energy += (target - energy) * (1 - math.exp(-dt / 0.12));
    return easing || (speed > 0 && dt > 0) || (energy - was).abs() > 0.002;
  }

  static bool _close(Color a, Color b) => (a.r - b.r).abs() + (a.g - b.g).abs() + (a.b - b.b).abs() + (a.a - b.a).abs() < 0.004;
}

/// Draws the small mesh picture stretched over the block, smoothly.
class _ImagePainter extends CustomPainter {
  final ValueNotifier<ui.Image?> image;
  _ImagePainter(this.image) : super(repaint: image);

  @override
  void paint(Canvas canvas, Size size) {
    final img = image.value;
    if (img == null || size.isEmpty) return;
    canvas.drawImageRect(
      img,
      Rect.fromLTWH(0, 0, img.width.toDouble(), img.height.toDouble()),
      Offset.zero & size,
      Paint()..filterQuality = FilterQuality.medium,
    );
  }

  @override
  bool shouldRepaint(_ImagePainter old) => old.image != image;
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
