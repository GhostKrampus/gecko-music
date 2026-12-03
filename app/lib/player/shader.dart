// Gecko player format: the `shader` block. A player's .agsl file is
// compiled on the phone (Android 13+) and drawn into a texture; Dart feeds
// it the clocks, colours and the block's own uniforms on every frame.

import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'expr.dart';
import 'live.dart';

const _channel = MethodChannel('app.gecko/shaders');

/// Values for a shader's uniforms, worked out on every frame.
typedef UniformValues = Map<String, List<double>> Function(Set<String> declared);

class ShaderView extends StatefulWidget {
  final String source;
  final PlayerLive live;
  final UniformValues uniforms;

  /// Pictures for `uniform shader name;` inputs: name to file path.
  final Map<String, String?> images;
  final Widget fallback;

  /// Show compile errors (while authoring).
  final bool showErrors;

  const ShaderView({
    super.key,
    required this.source,
    required this.live,
    required this.uniforms,
    required this.images,
    required this.fallback,
    this.showErrors = false,
  });

  @override
  State<ShaderView> createState() => _ShaderViewState();
}

class _ShaderViewState extends State<ShaderView> {
  int? _id;
  String? _error;
  Set<String> _declared = const {};
  Set<String> _inputs = const {};
  Size? _size;
  double _ratio = 1;
  final Map<String, List<double>> _sent = {};
  Map<String, String?> _sentImages = const {};
  bool _disposed = false;

  @override
  void initState() {
    super.initState();
    _create();
  }

  Future<void> _create() async {
    if (defaultTargetPlatform != TargetPlatform.android || kIsWeb) {
      setState(() => _error = 'Shaders run on Android 13 or newer');
      return;
    }
    try {
      final r = await _channel.invokeMapMethod<String, Object?>('create', {'source': widget.source});
      if (_disposed) {
        final id = r?['id'];
        if (id != null) unawaited(_channel.invokeMethod('dispose', {'id': id}));
        return;
      }
      if (r == null || r['error'] != null) {
        setState(() => _error = (r?['error'] ?? 'Shader failed').toString());
        return;
      }
      _declared = {for (final u in (r['uniforms'] as List? ?? const [])) (u as Map)['name'] as String};
      _inputs = {for (final n in (r['inputs'] as List? ?? const [])) n as String};
      setState(() => _id = (r['id'] as num).toInt());
      widget.live.frame.addListener(_push);
      _sendSize();
      _sendImages();
      _push();
    } on PlatformException catch (e) {
      setState(() => _error = e.message ?? e.code);
    } on MissingPluginException {
      setState(() => _error = 'Shaders are not available here');
    }
  }

  @override
  void didUpdateWidget(ShaderView old) {
    super.didUpdateWidget(old);
    if (old.source != widget.source) {
      _release();
      _id = null;
      _error = null;
      _sent.clear();
      _sentImages = const {};
      _create();
      return;
    }
    if (old.live != widget.live) {
      old.live.frame.removeListener(_push);
      if (_id != null) widget.live.frame.addListener(_push);
    }
    _sendImages();
  }

  void _sendSize() {
    final id = _id, s = _size;
    if (id == null || s == null) return;
    _channel.invokeMethod('resize', {
      'id': id,
      'width': (s.width * _ratio).round().clamp(1, 4096),
      'height': (s.height * _ratio).round().clamp(1, 4096),
    });
  }

  void _sendImages() {
    final id = _id;
    if (id == null) return;
    final want = {for (final n in _inputs) n: widget.images[n]};
    if (mapEquals(want, _sentImages)) return;
    want.forEach((name, path) {
      if (_sentImages[name] != path || !_sentImages.containsKey(name)) {
        _channel.invokeMethod('image', {'id': id, 'name': name, 'path': path});
      }
    });
    _sentImages = want;
  }

  void _push() {
    final id = _id;
    if (id == null) return;
    final values = widget.uniforms(_declared);
    final changed = <String, List<double>>{};
    values.forEach((k, v) {
      if (!_declared.contains(k)) return;
      final old = _sent[k];
      if (old == null || !listEquals(old, v)) {
        changed[k] = v;
        _sent[k] = v;
      }
    });
    if (changed.isNotEmpty) _channel.invokeMethod('uniforms', {'id': id, 'values': changed});
  }

  void _release() {
    widget.live.frame.removeListener(_push);
    final id = _id;
    if (id != null) _channel.invokeMethod('dispose', {'id': id});
  }

  @override
  void dispose() {
    _disposed = true;
    _release();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    if (_error != null) {
      if (!widget.showErrors) return widget.fallback;
      return Stack(fit: StackFit.passthrough, children: [
        widget.fallback,
        Positioned(
          left: 4,
          right: 4,
          top: 4,
          child: Text('Shader: $_error',
              maxLines: 6,
              style: const TextStyle(color: Color(0xFFFF8A80), fontSize: 10, fontFamily: 'monospace')),
        ),
      ]);
    }
    final id = _id;
    return LayoutBuilder(builder: (context, c) {
      final size = c.biggest;
      final ratio = MediaQuery.devicePixelRatioOf(context).clamp(1.0, 2.0);
      if (size.isFinite && (size != _size || ratio != _ratio)) {
        _size = size;
        _ratio = ratio;
        WidgetsBinding.instance.addPostFrameCallback((_) => _sendSize());
      }
      if (id == null) return widget.fallback;
      return Texture(textureId: id);
    });
  }
}

/// The built-in uniforms every shader may declare, plus colours as RGBA.
Map<String, List<double>> builtinUniforms(PlayerLive live, Color? Function(String) token) {
  final c = live.clocks;
  final out = <String, List<double>>{
    'progress': [c.progress],
    'level': [c.level],
    'bass': [c.bass],
    'mid': [c.mid],
    'treble': [c.treble],
    'peak': [c.peakL, c.peakR],
    'rms': [c.rmsL, c.rmsR],
    'playing': [live.snap.playing ? 1 : 0],
    'position': [c.positionMs / 1000],
    'duration': [c.durationMs / 1000],
    'playTime': [c.playTime],
  };
  for (final name in const ['accent', 'ink', 'cover', 'coverDark', 'coverLight', 'coverVibrant', 'coverAlt', 'background']) {
    final col = token(name);
    if (col != null) out[name] = rgba(col);
  }
  return out;
}

List<double> rgba(Color c) => [c.r, c.g, c.b, c.a];

/// A uniform value from a player file: a number, a list, a colour, a
/// setting name or an `=expression`.
List<double>? uniformValue(Object? v, Lookup look, Color? Function(Object?) color) {
  if (v is num) return [v.toDouble()];
  if (v is bool) return [v ? 1 : 0];
  if (v is List) return [for (final x in v) toNumber(x is String && x.startsWith('=') ? Expr.parse(x.substring(1)).eval(look) : x) ?? 0];
  if (v is String) {
    final s = v.trim();
    if (s.startsWith('=')) {
      final r = Expr.parse(s.substring(1)).eval(look);
      if (r is num) return [r.toDouble()];
      if (r is bool) return [r ? 1 : 0];
      final col = color(r);
      return col == null ? null : rgba(col);
    }
    final col = color(s);
    if (col != null) return rgba(col);
    final n = toNumber(look(s));
    if (n != null) return [n];
  }
  return null;
}
