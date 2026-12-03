// Gecko player format: the live state a player reads. Facts (what is
// playing, the output path, settings) change now and then and rebuild the
// block tree; clocks (time, position, levels) change on every frame and are
// read only by the parts that move.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart';

import 'expr.dart';

/// One song, as players see it.
class PSong {
  final String id;
  final String title;
  final String? artist;
  final String? album;

  /// Absolute path of the cover file.
  final String? artwork;

  /// "FLAC 24/96", "DSD128", or ''.
  final String quality;
  final String? codec;
  final int? sampleRate;
  final int? bits;
  final int? dsdRate;
  final int? durationMs;

  /// What the player opens, and the package (and its id) it came from:
  /// lyrics and scrobblers use these.
  final String? uri;
  final String? source;
  final String? sourceId;

  const PSong({
    required this.id,
    required this.title,
    this.artist,
    this.album,
    this.artwork,
    this.quality = '',
    this.codec,
    this.sampleRate,
    this.bits,
    this.dsdRate,
    this.durationMs,
    this.uri,
    this.source,
    this.sourceId,
  });

  bool get isDsd => (dsdRate ?? 0) > 0;
  bool get hires => isDsd || (sampleRate ?? 0) > 48000 || (bits ?? 0) > 16;
  bool get lossless {
    final c = (codec ?? quality).toUpperCase();
    return isDsd || const ['FLAC', 'ALAC', 'WAV', 'AIFF', 'PCM', 'APE', 'WV'].any(c.startsWith);
  }
}

/// What the audio output is doing, for audiophile readouts.
class POutput {
  final bool bitPerfect;
  final String route;
  final String device;
  final String format;
  final int sampleRate;
  final int sourceRate;
  final int sourceBits;

  /// "DSD64 as DoP", "DSD128 converted to PCM" or ''.
  final String dsd;
  final String? reason;
  final int bufferedMs;
  final int underruns;

  const POutput({
    this.bitPerfect = false,
    this.route = '',
    this.device = '',
    this.format = '',
    this.sampleRate = 0,
    this.sourceRate = 0,
    this.sourceBits = 0,
    this.dsd = '',
    this.reason,
    this.bufferedMs = 0,
    this.underruns = 0,
  });
}

class PlayerSnapshot {
  final PSong? song;
  final PSong? previous;
  final List<PSong> upcoming;
  final bool playing;
  final bool shuffle;

  /// "off", "one" or "all".
  final String repeat;
  final int positionMs;
  final int durationMs;
  final POutput output;

  const PlayerSnapshot({
    this.song,
    this.previous,
    this.upcoming = const [],
    this.playing = false,
    this.shuffle = false,
    this.repeat = 'off',
    this.positionMs = 0,
    this.durationMs = 0,
    this.output = const POutput(),
  });
}

/// Live loudness, linear 0..1 full scale.
class PLevels {
  final double peakL, peakR, rmsL, rmsR, bass, mid, treble;
  const PLevels({
    this.peakL = 0,
    this.peakR = 0,
    this.rmsL = 0,
    this.rmsR = 0,
    this.bass = 0,
    this.mid = 0,
    this.treble = 0,
  });
}

/// Where a player gets its data and sends its buttons. The app uses the
/// core; tests and previews use a fake.
abstract class PlayerSource {
  PlayerSnapshot get snapshot;

  /// Fires when [snapshot] changed.
  Listenable get changes;
  PLevels levels();
  Future<void> playPause();
  Future<void> next();
  Future<void> previous();
  Future<void> seek(int positionMs);
  Future<void> setShuffle(bool on);
  Future<void> setRepeat(String mode);
  void dispose();
}

/// The clocks that move every frame. Levels are smoothed like a meter
/// (fast attack, slower release) and scaled so music sits around 0.3-0.8.
class PClocks {
  /// Seconds since the player opened.
  double time = 0;

  /// Seconds that advance only while playing (for spinning records).
  double playTime = 0;
  double positionMs = 0;
  double durationMs = 0;
  double level = 0, bass = 0, mid = 0, treble = 0;
  double peakL = 0, peakR = 0, rmsL = 0, rmsR = 0;

  /// Peak hold for meters, decaying 12 dB/s after 1 s.
  double holdL = 0, holdR = 0;
  double _holdAgeL = 0, _holdAgeR = 0;

  double get progress => durationMs <= 0 ? 0 : (positionMs / durationMs).clamp(0.0, 1.0);
}

/// Callbacks for actions the screen handles (customise, close, events).
class PlayerHooks {
  final VoidCallback? close;
  final VoidCallback? customise;
  final void Function(String id, Object? value)? setSetting;
  final void Function(String event)? event;
  final void Function(String name)? open;

  /// Actions the player itself doesn't know (screens add navigation and
  /// library actions here). Returns whether it was handled.
  final Future<bool> Function(String verb, String arg)? action;
  const PlayerHooks({this.close, this.customise, this.setSetting, this.event, this.open, this.action});
}

class PlayerLive extends ChangeNotifier {
  final PlayerSource source;
  final PClocks clocks = PClocks();

  /// Ticks once per frame, after [clocks] moved.
  final ValueNotifier<int> frame = ValueNotifier(0);

  /// Events fired by buttons or by the player itself (`songChange`,
  /// `play`, `pause`), for `on` animations.
  final StreamController<String> _events = StreamController.broadcast();
  Stream<String> get events => _events.stream;

  Map<String, Object?> settings = const {};
  String? variant;
  bool landscape = false;

  /// Drawn as still pictures (a home-screen widget): nothing ticks, so
  /// entrances start finished.
  bool still = false;
  PlayerHooks hooks = const PlayerHooks();

  PlayerSnapshot _snap;
  int _snapAt = 0;
  double _lastElapsed = 0;

  PlayerLive(this.source) : _snap = source.snapshot {
    source.changes.addListener(_onSource);
  }

  PlayerSnapshot get snap => _snap;
  PSong? get song => _snap.song;

  void _onSource() {
    final old = _snap;
    _snap = source.snapshot;
    _snapAt = DateTime.now().millisecondsSinceEpoch;
    if (old.song?.id != _snap.song?.id) _events.add('songChange');
    if (old.playing != _snap.playing) _events.add(_snap.playing ? 'play' : 'pause');
    notifyListeners();
  }

  void fire(String event) {
    _events.add(event);
    hooks.event?.call(event);
  }

  /// Advance the clocks; [elapsed] is seconds since the player opened.
  void onFrame(double elapsed) {
    final dt = (elapsed - _lastElapsed).clamp(0.0, 0.25);
    _lastElapsed = elapsed;
    final c = clocks;
    c.time = elapsed;
    if (_snap.playing) c.playTime += dt;
    c.durationMs = _snap.durationMs.toDouble();
    // Interpolate between core updates so bars move smoothly.
    final since = _snap.playing ? DateTime.now().millisecondsSinceEpoch - _snapAt : 0;
    c.positionMs = (_snap.positionMs + since.clamp(0, 1500)).toDouble();
    if (c.durationMs > 0) c.positionMs = math.min(c.positionMs, c.durationMs);

    final l = source.levels();
    double follow(double cur, double target, double attack, double release) {
      final k = target > cur ? attack : release;
      return cur + (target - cur) * (1 - math.exp(-dt / k));
    }

    // Bands are RMS: lift them so typical music fills the range.
    double lift(double v) => (math.sqrt(v.clamp(0.0, 1.0)) * 1.6).clamp(0.0, 1.0);
    c.bass = follow(c.bass, lift(l.bass), 0.03, 0.18);
    c.mid = follow(c.mid, lift(l.mid * 1.6), 0.03, 0.15);
    c.treble = follow(c.treble, lift(l.treble * 2.5), 0.02, 0.12);
    c.level = follow(c.level, lift((l.rmsL + l.rmsR) / 2), 0.03, 0.2);
    c.rmsL = follow(c.rmsL, l.rmsL, 0.05, 0.3);
    c.rmsR = follow(c.rmsR, l.rmsR, 0.05, 0.3);
    c.peakL = follow(c.peakL, l.peakL, 0.005, 0.4);
    c.peakR = follow(c.peakR, l.peakR, 0.005, 0.4);
    double hold(double h, double p, double age, void Function(double) setAge) {
      if (p >= h) {
        setAge(0);
        return p;
      }
      setAge(age + dt);
      if (age + dt < 1) return h;
      return h * math.pow(10, -12 * dt / 20); // -12 dB/s
    }

    c.holdL = hold(c.holdL, l.peakL, c._holdAgeL, (a) => c._holdAgeL = a);
    c.holdR = hold(c.holdR, l.peakR, c._holdAgeR, (a) => c._holdAgeR = a);
    frame.value++;
  }

  /// Find a name for expressions and templates.
  Object? lookup(String name) {
    final s = _snap;
    final song = s.song;
    final c = clocks;
    if (name.startsWith('setting.') || name.startsWith('settings.')) {
      return settings[name.substring(name.indexOf('.') + 1)];
    }
    if (name.startsWith('song.')) return _songField(song, name.substring(5));
    if (name.startsWith('next.')) return _songField(s.upcoming.firstOrNull, name.substring(5));
    if (name.startsWith('prev.')) return _songField(s.previous, name.substring(5));
    if (name.startsWith('out.')) return _outField(s.output, name.substring(4));
    switch (name) {
      // Facts
      case 'playing':
        return s.playing;
      case 'paused':
        return !s.playing;
      case 'shuffle':
        return s.shuffle;
      case 'repeat':
        return s.repeat != 'off';
      case 'repeatOne':
        return s.repeat == 'one';
      case 'repeatAll':
        return s.repeat == 'all';
      case 'hasSong':
        return song != null;
      case 'hasNext':
        return s.upcoming.isNotEmpty;
      case 'hasPrev':
        return s.previous != null;
      case 'landscape':
        return landscape;
      case 'portrait':
        return !landscape;
      case 'bitPerfect':
        return s.output.bitPerfect;
      case 'hires':
        return song?.hires ?? false;
      case 'lossless':
        return song?.lossless ?? false;
      case 'dsd':
        return song?.isDsd ?? false;
      case 'dop':
        return s.output.dsd.contains('DoP');
      case 'liked':
        return false;
      case 'lyrics':
        return false;
      case 'variant':
        return variant ?? '';
      // Text
      case 'title':
        return song?.title ?? 'Nothing playing';
      case 'artist':
        return song?.artist ?? '';
      case 'album':
        return song?.album ?? '';
      case 'songId':
        return song?.id ?? '';
      case 'quality':
        return song?.quality ?? '';
      case 'elapsed':
        return clock(c.positionMs);
      case 'remaining':
        return '-${clock(math.max(0, c.durationMs - c.positionMs))}';
      case 'length':
      case 'durationText':
        return clock(c.durationMs);
      case 'path':
        return s.output.bitPerfect ? 'bit-perfect' : 'mixer';
      case 'signal':
        return signalText(s);
      // Clocks
      case 'time':
        return c.time;
      case 'playTime':
        return c.playTime;
      case 'progress':
        return c.progress;
      case 'position':
        return c.positionMs / 1000;
      case 'duration':
        return c.durationMs / 1000;
      case 'level':
        return c.level;
      case 'bass':
        return c.bass;
      case 'mid':
        return c.mid;
      case 'treble':
        return c.treble;
      case 'peakL':
        return c.peakL;
      case 'peakR':
        return c.peakR;
      case 'rmsL':
        return c.rmsL;
      case 'rmsR':
        return c.rmsR;
    }
    return null;
  }

  static Object? _songField(PSong? s, String f) {
    if (s == null) return null;
    switch (f) {
      case 'id':
        return s.id;
      case 'title':
        return s.title;
      case 'artist':
        return s.artist ?? '';
      case 'album':
        return s.album ?? '';
      case 'quality':
        return s.quality;
      case 'codec':
        return s.codec ?? '';
      case 'rate':
        return s.sampleRate == null ? null : s.sampleRate! / 1000;
      case 'bits':
        return s.bits;
      case 'dsd':
        return s.dsdRate == null || s.dsdRate == 0 ? null : dsdName(s.dsdRate!);
      case 'hires':
        return s.hires;
      case 'lossless':
        return s.lossless;
      case 'duration':
        return clock((s.durationMs ?? 0).toDouble());
    }
    return null;
  }

  static Object? _outField(POutput o, String f) {
    switch (f) {
      case 'rate':
        return o.sampleRate / 1000;
      case 'format':
        return o.format;
      case 'route':
        return o.route;
      case 'device':
        return o.device;
      case 'dsd':
        return o.dsd;
      case 'bitPerfect':
        return o.bitPerfect;
      case 'reason':
        return o.reason ?? '';
      case 'buffer':
        return (o.bufferedMs / 1000).toStringAsFixed(1);
      case 'underruns':
        return o.underruns;
      case 'sourceRate':
        return o.sourceRate / 1000;
      case 'sourceBits':
        return o.sourceBits;
    }
    return null;
  }

  /// "DSD64 as DoP · USB · bit-perfect", "FLAC 24/96 · 96 kHz · mixer".
  static String signalText(PlayerSnapshot s) {
    final o = s.output;
    final parts = <String>[
      if (o.dsd.isNotEmpty) o.dsd else if ((s.song?.quality ?? '').isNotEmpty) s.song!.quality,
      if (o.sampleRate > 0) '${_khz(o.sampleRate)} kHz',
      if (o.route.isNotEmpty) o.route,
      o.bitPerfect ? 'bit-perfect' : 'mixer',
    ];
    return parts.join(' · ');
  }

  static String _khz(int hz) {
    final k = hz / 1000;
    return k == k.roundToDouble() ? '${k.toInt()}' : k.toStringAsFixed(1);
  }

  static String dsdName(int rate) {
    final base = rate % 44100 == 0 ? 44100 : 48000;
    return 'DSD${rate ~/ base}';
  }

  static String clock(double ms) {
    final sec = (ms / 1000).floor().clamp(0, 359999);
    final h = sec ~/ 3600, m = (sec % 3600) ~/ 60, s = sec % 60;
    final ss = s.toString().padLeft(2, '0');
    return h > 0 ? '$h:${m.toString().padLeft(2, '0')}:$ss' : '$m:$ss';
  }

  /// Run what a button asks for. Returns false for an unknown action.
  Future<bool> run(String action) async {
    final a = action.trim();
    final colon = a.indexOf(':');
    final verb = colon < 0 ? a : a.substring(0, colon);
    final arg = colon < 0 ? '' : a.substring(colon + 1);
    switch (verb) {
      case 'playPause':
        await source.playPause();
      case 'play':
        if (!_snap.playing) await source.playPause();
      case 'pause':
        if (_snap.playing) await source.playPause();
      case 'next':
        await source.next();
      case 'previous':
        await source.previous();
      case 'forward':
        await source.seek((clocks.positionMs + (toNumber(arg) ?? 10) * 1000).round());
      case 'back':
      case 'rewind':
        await source.seek(math.max(0, (clocks.positionMs - (toNumber(arg) ?? 10) * 1000).round()));
      case 'seek':
        final f = toNumber(arg) ?? 0;
        await source.seek((clocks.durationMs * f.clamp(0.0, 1.0)).round());
      case 'seekTo':
        // seekTo:<ms> (a lyrics line, a chapter).
        await source.seek(math.max(0, (toNumber(arg) ?? 0).round()));
      case 'shuffle':
        await source.setShuffle(!_snap.shuffle);
      case 'repeat':
        await source.setRepeat(switch (_snap.repeat) { 'off' => 'all', 'all' => 'one', _ => 'off' });
      case 'close':
        hooks.close?.call();
      case 'customise':
      case 'customize':
        hooks.customise?.call();
      case 'event':
        fire(arg);
      case 'open':
        hooks.open?.call(arg);
      case 'set':
        // set:id=value
        final eq = arg.indexOf('=');
        if (eq > 0) hooks.setSetting?.call(arg.substring(0, eq), arg.substring(eq + 1));
      case 'toggle':
        hooks.setSetting?.call(arg, !truthy(settings[arg]));
      case 'cycle':
        hooks.setSetting?.call(arg, _cycleMarker);
      default:
        return await hooks.action?.call(verb, arg) ?? false;
    }
    return true;
  }

  @override
  void dispose() {
    source.changes.removeListener(_onSource);
    _events.close();
    frame.dispose();
    super.dispose();
  }
}

/// Passed to [PlayerHooks.setSetting] to mean "the next option".
const Object cycleMarker = _cycleMarker;
const Object _cycleMarker = Object();
