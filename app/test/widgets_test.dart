import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/player/blocks.dart';
import 'package:gecko/player/live.dart';
import 'package:gecko/player/model.dart';
import 'package:gecko/player/screen.dart' show coverPalette;
import 'package:gecko/widgets/model.dart';
import 'package:gecko/widgets/render.dart';

import 'player_test.dart' show demo;

/// Every official widget package.
List<Directory> officialWidgets() =>
    [...Directory('../packages/widgets').listSync(), Directory('../sdk/widgets/template')].whereType<Directory>().where((d) => File('${d.path}/gko.json').existsSync()).toList()
      ..sort((a, b) => a.path.compareTo(b.path));

void main() {
  group('widget format', () {
    test('needs its format and a root', () {
      expect(() => WidgetDoc.parse('{"format":"gecko.player/1","root":{}}'), throwsA(isA<PlayerError>()));
      expect(() => WidgetDoc.parse('{"format":"gecko.widget/1"}'), throwsA(isA<PlayerError>()));
      expect(() => WidgetDoc.parse('{"format":"gecko.widget/1","root":{},"canvas":[0,10]}'), throwsA(isA<PlayerError>()));
    });

    test('reads size, frames and canvas', () {
      final d = WidgetDoc.parse('{"format":"gecko.widget/1","size":{"width":5,"height":3,"minWidth":9},"frames":{"count":99,"interval":5},"canvas":[300,150],"root":{"type":"stack"}}');
      expect(d.cellsWide, 5);
      expect(d.cellsHigh, 3);
      expect(d.minCellsWide, 5, reason: 'never more than the size itself');
      expect(d.frames.count, WidgetFrames.maxCount);
      expect(d.frames.interval, 30);
      expect(d.frames.when, 'playing');
      expect(d.canvas, const Size(300, 150));
      final still = WidgetDoc.parse('{"format":"gecko.widget/1","root":{}}');
      expect(still.frames.count, 1);
    });
  });

  group('official widgets', () {
    final shots = Platform.environment['WIDGET_SHOTS'];
    for (final dir in officialWidgets()) {
      final name = dir.path.split('/').last;
      testWidgets('$name draws its frames and zones', (tester) async {
        Object? loadError;
        final pkg = await tester.runAsync(() => WidgetPackage.load(dir.path).catchError((Object e) {
              loadError = e;
              throw e;
            }));
        expect(loadError, isNull);
        expect(pkg, isNotNull);
        final flutterRoot = Platform.environment['FLUTTER_ROOT'];
        if (shots != null && flutterRoot != null) {
          debugBlurredShadows = true;
          addTearDown(() => debugBlurredShadows = false);
          await tester.runAsync(() async {
            final fonts = '$flutterRoot/bin/cache/artifacts/material_fonts';
            for (final (family, files) in [
              ('MaterialIcons', ['$fonts/MaterialIcons-Regular.otf']),
              ('Roboto', ['$fonts/Roboto-Regular.ttf', '$fonts/Roboto-Medium.ttf', '$fonts/Roboto-Bold.ttf', '$fonts/Roboto-Black.ttf']),
            ]) {
              final loader = FontLoader(family);
              for (final f in files) {
                if (File(f).existsSync()) loader.addFont(File(f).readAsBytes().then(ByteData.sublistView));
              }
              await loader.load();
            }
          });
        }
        final out = shots ?? Directory.systemTemp.createTempSync('gecko-widget').path;
        final cases = <(String, String, PlayerSnapshot, Size, Map<String, Object?>)>[
          ('playing', 'test/fixtures/cover2.png', demo('test/fixtures/cover2.png'), const Size(350, 180), const {}),
          ('paused', 'test/fixtures/cover5.png', _paused(demo('test/fixtures/cover5.png')), const Size(350, 180), const {}),
          ('empty', '', const PlayerSnapshot(), const Size(260, 180), const {}),
        ];
        // One cell high, for widgets that allow it.
        if (pkg!.doc.minCellsHigh == 1) cases.add(('short', 'test/fixtures/cover4.png', demo('test/fixtures/cover4.png'), const Size(350, 84), const {}));
        for (final setting in pkg.doc.doc.settings) {
          for (final o in setting.options.skip(1)) {
            cases.add(('${setting.id}-${o.value}', 'test/fixtures/cover3.png', demo('test/fixtures/cover3.png'), const Size(350, 180), {setting.id: o.value}));
          }
        }
        for (final (label, cover, snap, size, settings) in cases) {
          final palette = await tester.runAsync(() => coverPalette(cover.isEmpty ? null : cover));
          final pic = await tester.runAsync(() => renderWidget(
                pkg: pkg,
                snapshot: snap,
                palette: palette!,
                size: size,
                density: 2,
                outDir: out,
                stem: '$name-$label',
                settings: settings,
              ));
          expect(tester.takeException(), isNull, reason: '$name $label');
          expect(pic, isNotNull);
          expect(pic!.frames, isNotEmpty);
          if (label == 'playing') {
            expect(pic.frames.length, pkg.doc.frames.count, reason: 'animates while playing');
            expect(pic.zones.where((z) => z.zone.kind == 'tap'), isNotEmpty, reason: 'has tap areas');
            for (final z in pic.zones) {
              expect(z.rect.left, inInclusiveRange(-0.01, 1.01));
              expect(z.rect.top, inInclusiveRange(-0.01, 1.01));
            }
          }
          if (label == 'paused') expect(pic.frames.length, 1, reason: 'a still picture while paused');
          for (final f in pic.frames) {
            expect(File(f).lengthSync(), greaterThan(1000));
          }
        }
      });
    }
  });
}

PlayerSnapshot _paused(PlayerSnapshot s) => PlayerSnapshot(
      song: s.song,
      upcoming: s.upcoming,
      playing: false,
      positionMs: 190000,
      durationMs: s.durationMs,
      output: s.output,
    );
