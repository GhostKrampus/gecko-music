import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/player/expr.dart';
import 'package:gecko/player/live.dart';
import 'package:gecko/player/model.dart';
import 'package:gecko/player/motion.dart';
import 'package:gecko/player/screen.dart';
import 'package:gecko/player/svg_path.dart';
import 'package:material_ui/material_ui.dart';

/// A pretend core: one song playing, with moving levels.
class FakeSource implements PlayerSource {
  final ValueNotifier<int> _changes = ValueNotifier(0);
  PlayerSnapshot snap;
  double t = 0;
  FakeSource(this.snap);

  @override
  PlayerSnapshot get snapshot => snap;
  @override
  Listenable get changes => _changes;
  void set(PlayerSnapshot s) {
    snap = s;
    _changes.value++;
  }

  @override
  PLevels levels() {
    t += 0.016;
    final v = 0.2 + 0.15 * math.sin(t * 3);
    return PLevels(peakL: v * 1.8, peakR: v * 1.6, rmsL: v, rmsR: v * 0.9, bass: v * 0.6, mid: v * 0.3, treble: v * 0.15);
  }

  @override
  Future<void> playPause() async => set(PlayerSnapshot(
        song: snap.song,
        upcoming: snap.upcoming,
        playing: !snap.playing,
        positionMs: snap.positionMs,
        durationMs: snap.durationMs,
        output: snap.output,
      ));
  @override
  Future<void> next() async {}
  @override
  Future<void> previous() async {}
  @override
  Future<void> seek(int positionMs) async {}
  @override
  Future<void> setShuffle(bool on) async {}
  @override
  Future<void> setRepeat(String mode) async {}
  @override
  void dispose() {}
}

PlayerSnapshot demo(String cover) => PlayerSnapshot(
      song: PSong(
        id: 'lib:1',
        title: 'Harbour Lights',
        artist: 'Juno Vale',
        album: 'Night Ferry',
        artwork: cover,
        quality: 'FLAC 24/96',
        codec: 'FLAC',
        sampleRate: 96000,
        bits: 24,
        durationMs: 252000,
      ),
      upcoming: [PSong(id: 'lib:2', title: 'Tidewater', artist: 'Juno Vale', artwork: cover)],
      playing: true,
      positionMs: 64000,
      durationMs: 252000,
      output: const POutput(bitPerfect: true, route: 'USB', format: 'I32', sampleRate: 96000, sourceRate: 96000, sourceBits: 24),
    );

void main() {
  group('expressions', () {
    Object? look(String n) => const {'playing': true, 'bass': 0.5, 'setting.layout': 'big', 'title': 'Song'}[n];

    test('conditions', () {
      expect(Expr.holds('playing && setting.layout == "big"', look), isTrue);
      expect(Expr.holds('!playing || bass > 0.6', look), isFalse);
      expect(Expr.holds("setting.layout = 'big'", look), isTrue);
      expect(Expr.holds(null, look), isTrue);
      expect(Expr.holds('@playing', look), isTrue);
    });

    test('maths, functions and strings', () {
      expect(Expr.parse('1 + bass * 2').number(look), 2.0);
      expect(Expr.parse('clamp(bass * 4, 0, 1)').number(look), 1.0);
      expect(Expr.parse('playing ? 1 : 0').number(look), 1.0);
      expect(Expr.parse("'x' + title").eval(look), 'xSong');
      expect(Expr.parse('round(db(0.5))').number(look), -6.0);
    });

    test('mistakes say where', () {
      expect(() => Expr.parse('playing &&'), throwsFormatException);
      expect(() => Expr.parse('nope(1)'), throwsFormatException);
    });

    test('templates', () {
      expect(fillTemplate('{title} · {=bass * 2}', look), 'Song · 1');
      expect(fillTemplate('{{literal}}', look), '{literal}');
    });

    test('colours', () {
      Color? tok(String t) => t == 'accent' ? const Color(0xFFC8F25A) : null;
      expect(parseColor('#fff', tok), const Color(0xFFFFFFFF));
      expect(parseColor('#11223380', tok), const Color(0x80112233));
      expect(parseColor(r'$accent', tok), const Color(0xFFC8F25A));
      expect(parseColor(r'$missing|#000', tok), const Color(0xFF000000));
      expect(parseColor('#FFFFFF@0.5', tok)!.a, closeTo(0.5, 0.01));
    });
  });

  group('motion', () {
    test('keyframes interpolate and layer', () {
      final k = Keyframes.parse({'0%': {'scale': 1}, '50%': {'scale': 2}, '100%': {'scale': 1}})!;
      final p = Pose();
      k.apply(0.25, p, Curves.linear);
      expect(p.scale, closeTo(1.5, 0.001));
    });

    test('presets and strings', () {
      final a = Anim.parse('spin 1800ms', const {}, 'loop')!;
      expect(a.durationMs, 1800);
      final e = Anim.parse('rise 600ms onSong', const {}, 'enter')!;
      expect(e.onSong, isTrue);
      expect(repeatPhase(1.25, 'pingpong'), closeTo(0.75, 0.001));
    });
  });

  test('svg paths parse', () {
    expect(parseSvgPath('M6 9l6 6 6-6'), isNotNull);
    expect(parseSvgPath('M10 10 A5 5 0 1 1 20 20 Z 3'), isNotNull);
    expect(parseSvgPath('M0 0 C1 1 2 2 3 3 S4 4 5 5 Q6 6 7 7 T8 8 H9 V10 z')!.getBounds().width, greaterThan(0));
  });

  group('model', () {
    test('style sheets, classes, components and variants', () {
      final doc = PlayerDoc.parse('''{
        "format": "gecko.player/1",
        "settings": [{"id": "big", "type": "toggle", "default": true},
                     {"id": "tone", "type": "select", "default": "a", "options": [{"value": "a"}, {"value": "b", "colors": {"accent": "#ff0000"}}]}],
        "variants": [{"id": "v", "styles": {"text": {"size": 30}}}],
        "styles": {"text": {"size": 12, "color": "red"}, ".big": [{"size": 20}, {"when": "playing", "weight": 800}]},
        "components": {"label": {"type": "text", "text": "hi", "class": "big"}},
        "root": {"type": "column", "children": [
          {"type": "use", "component": "label", "id": "x"},
          {"type": "text", "class": "{=setting.big ? 'big' : 'small'}", "size2": "=1 + 1"}
        ]}
      }''');
      Object? look(String n) => n == 'playing' ? true : n == 'setting.big' ? true : null;
      final r = doc.resolve(const PlayerChoices());
      final kids = r.build(look).root.children;
      expect(kids[0].type, 'text');
      expect(kids[0]['size'], 20);
      expect(kids[0]['weight'], 800);
      expect(kids[0]['color'], 'red');
      expect(kids[1]['size'], 20);
      expect(kids[1]['size2'], 2.0);
      expect(doc.resolve(const PlayerChoices(variant: 'v')).build(look).root.children[1]['size'], 20);
      expect(doc.resolve(const PlayerChoices(settings: {'tone': 'b'})).colors['accent'], '#ff0000');
    });

    test('bad files are explained', () {
      expect(() => PlayerDoc.parse('{"format": "x", "root": {}}'), throwsA(isA<PlayerError>()));
      expect(
        () => PlayerDoc.parse('{"format": "gecko.player/1", "root": {"type": "column", "children": [{"type": "text", "when": "a &&"}]}}'),
        throwsA(predicate((e) => '$e'.contains('root.children[0].when'))),
      );
      expect(
        () => PlayerDoc.parse('{"format": "gecko.player/1", "components": {"a": {"type": "use", "component": "a"}}, "root": {"type": "use", "component": "a"}}'),
        throwsA(isA<PlayerError>()),
      );
    });
  });

  group('official players', () {
    final dir = Directory('../packages/players');
    final names = [for (final d in dir.listSync().whereType<Directory>()) d.path.split('/').last]..sort();

    for (final name in names) {
      test('$name loads without warnings', () async {
        final pkg = await PlayerPackage.load('${dir.path}/$name', origin: 'bundled');
        expect(pkg.doc.warnings, isEmpty, reason: pkg.doc.warnings.join('\n'));
        // Every variant and every option of every select builds too.
        for (final s in pkg.doc.settings.where((s) => s.type == 'select')) {
          for (final o in s.options) {
            pkg.doc.resolve(PlayerChoices(settings: {s.id: o.value})).build((_) => null);
          }
        }
      });

      for (final size in const [Size(390, 844), Size(360, 640), Size(844, 390)]) {
        testWidgets('$name draws at ${size.width.toInt()}x${size.height.toInt()}', (tester) async {
          tester.view.physicalSize = size * 3;
          tester.view.devicePixelRatio = 3;
          addTearDown(tester.view.reset);
          final cover = File('test/fixtures/cover.png').absolute.path;
          final pkg = await tester.runAsync(() => PlayerPackage.load('${dir.path}/$name', origin: 'bundled'));
          final source = FakeSource(demo(cover));
          final key = GlobalKey();
          await tester.pumpWidget(MaterialApp(
            debugShowCheckedModeBanner: false,
            home: RepaintBoundary(key: key, child: PlayerScreen(package: pkg!, source: () => source)),
          ));
          // Let files, fonts and the cover palette load.
          for (var i = 0; i < 6; i++) {
            await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 60)));
            await tester.pump(const Duration(milliseconds: 100));
          }
          await tester.pump(const Duration(seconds: 2));
          // Pause: states and the tonearm move.
          await tester.runAsync(source.playPause);
          await tester.pump(const Duration(milliseconds: 500));
          await tester.pump(const Duration(seconds: 1));
          // PLAYER_DEBUG=1 lets the framework print layout errors in full.
          if (Platform.environment['PLAYER_DEBUG'] == null) expect(tester.takeException(), isNull);
          final shots = Platform.environment['PLAYER_SHOTS'];
          if (shots != null && size.width == 390) {
            await tester.runAsync(source.playPause);
            for (var i = 0; i < 10; i++) {
              await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 50)));
              await tester.pump(const Duration(milliseconds: 300));
            }
            await tester.runAsync(() async {
              final boundary = key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
              final img = await boundary.toImage(pixelRatio: 2);
              final png = await img.toByteData(format: ui.ImageByteFormat.png);
              await File('$shots/$name.png').writeAsBytes(png!.buffer.asUint8List());
            });
          }
          await tester.pumpWidget(const SizedBox());
        });
      }
    }
  });
}
