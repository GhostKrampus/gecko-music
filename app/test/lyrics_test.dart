import 'dart:io';
import 'dart:ui' as ui;

import 'package:material_ui/material_ui.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/packages/packages.dart';
import 'package:gecko/packages/schema.dart';
import 'package:gecko/packages/services.dart';
import 'package:gecko/player/lyrics.dart';
import 'package:gecko/player/screen.dart';

import 'player_test.dart' show FakeSource, demo;
import 'package:gecko/src/rust/api/packages.dart' show PackageCallError, PackageErrorKind;

/// Word-synced around the demo song's position (64 s), with a duet and
/// background vocals.
GklLyrics sample() => GklLyrics.parse({
      'format': 'gkl/1',
      'synced': true,
      'lines': [
        {'start': 58000, 'end': 61000, 'text': 'Lanterns on the water', 'voice': 'v1'},
        {
          'start': 62000,
          'end': 66500,
          'text': 'Hold on tight to the harbour lights',
          'voice': 'v1',
          'words': [
            {'start': 62000, 'end': 62400, 'text': 'Hold '},
            {'start': 62400, 'end': 62800, 'text': 'on '},
            {'start': 62800, 'end': 63400, 'text': 'tight '},
            {'start': 63400, 'end': 63600, 'text': 'to '},
            {'start': 63600, 'end': 63800, 'text': 'the '},
            {'start': 63800, 'end': 64200, 'text': 'har'},
            {'start': 64200, 'end': 64600, 'text': 'bour '},
            {'start': 64600, 'end': 66500, 'text': 'lights'},
          ],
        },
        {
          'start': 64000,
          'end': 65500,
          'text': '(harbour lights)',
          'background': true,
          'words': [
            {'start': 64000, 'end': 64800, 'text': '(harbour '},
            {'start': 64800, 'end': 65500, 'text': 'lights)'},
          ],
        },
        {'start': 67000, 'end': 70000, 'text': 'I will find my way back home', 'voice': 'v2'},
        {'start': 78000, 'end': 82000, 'text': 'When the tide comes in'},
      ],
    })!;

void main() {
  group('gkl/1', () {
    test('parses and finds the line being sung', () {
      final l = sample();
      expect(l.synced, isTrue);
      expect(l.wordSynced, isTrue);
      expect(l.indexAt(57000), -1);
      expect(l.indexAt(64000), 1, reason: 'background lines are not the main line');
      expect(l.indexAt(68000), 3);
      expect(l.lines[3].otherSide, isTrue);
      final w = l.lines[1].words[7];
      expect(w.progress(64600), 0);
      expect(w.progress(65550), closeTo(0.5, 0.01));
      expect(w.progress(70000), 1);
      expect(GklLyrics.parse({'lines': []}), isNull);
      final plain = GklLyrics.parse({'lines': [{'text': 'a'}]})!;
      expect(plain.synced, isFalse);
    });

    test('songs become package input', () {
      final s = demo('').song!;
      final i = songInput(s);
      expect(i['title'], 'Harbour Lights');
      expect(i['duration_ms'], 252000);
    });

    test('package errors read cleanly', () {
      final e = PackageError.from(const PackageCallError(kind: PackageErrorKind.loginNeeded, message: 'Wrong user name or password'));
      expect(e.loginNeeded, isTrue);
      expect(e.message, 'Wrong user name or password');
      final r = PackageError.from(const PackageCallError(kind: PackageErrorKind.rateLimited, message: 'Slow down'));
      expect((r.rateLimited, r.loginNeeded), (true, false));
      expect(PackageError.from(StateError('boom')).message, contains('boom'));
    });

    test('manifests declare settings, actions and logins', () {
      final m = PackageManifest.parse(File('../packages/navidrome/package/gko.json').readAsStringSync(), '/x');
      expect(m.native, isTrue);
      expect(m.secretIds, {'password'});
      expect(m.actions.map((a) => a.id), containsAll(['test', 'sync']));
      expect(m.settings.firstWhere((f) => f.id == 'quality').options, isNotEmpty);
    });

    test('scrobbles count like Last.fm', () {
      expect(ScrobbleService.counts(100000, 200000), isTrue);
      expect(ScrobbleService.counts(20000, 25000), isFalse);
      expect(ScrobbleService.counts(240000, 3600000), isTrue);
    });
  });

  testWidgets('the Lyrics player follows the singer', (tester) async {
    tester.view.physicalSize = const Size(390, 844) * 3;
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final cover = File('test/fixtures/cover2.png').absolute.path;
    final snap = demo(cover);
    LyricsService.instance.put(snap.song!, sample());
    addTearDown(LyricsService.instance.clear);
    final pkg = await tester.runAsync(() => PlayerPackage.load('../packages/players/lyrics', origin: 'bundled'));
    expect(pkg!.doc.warnings, isEmpty, reason: pkg.doc.warnings.join('\n'));
    final source = FakeSource(snap);
    final key = GlobalKey();
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      home: RepaintBoundary(key: key, child: PlayerScreen(package: pkg, source: () => source)),
    ));
    for (var i = 0; i < 6; i++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 60)));
      await tester.pump(const Duration(milliseconds: 100));
    }
    await tester.pump(const Duration(milliseconds: 700));
    expect(tester.takeException(), isNull);
    expect(find.textContaining('Lanterns'), findsOneWidget);
    expect(find.text('har'), findsOneWidget, reason: 'syllables are drawn piece by piece');
    final shots = Platform.environment['PLAYER_SHOTS'];
    if (shots != null) {
      await tester.runAsync(() async {
        final boundary = key.currentContext!.findRenderObject()! as RenderRepaintBoundary;
        final img = await boundary.toImage(pixelRatio: 2);
        final png = await img.toByteData(format: ui.ImageByteFormat.png);
        await File('$shots/lyrics-player.png').writeAsBytes(png!.buffer.asUint8List());
      });
    }
    await tester.pumpWidget(const SizedBox());
  });
}
