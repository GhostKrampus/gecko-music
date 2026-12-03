// Draws a widget package the way a phone's home screen will show it, for
// making widgets on a computer. Run it with scripts/widget-preview.sh:
//
//   scripts/widget-preview.sh path/to/my-widget [out-dir]
//
// Environment: WIDGET_DIR (the package), WIDGET_OUT (where pictures go),
// WIDGET_SIZES ("320x150,160x160", dp), WIDGET_SETTINGS (JSON, your
// settings' values), WIDGET_VARIANT, WIDGET_COVER (a picture for the cover).

import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/player/blocks.dart';
import 'package:gecko/player/live.dart';
import 'package:gecko/player/screen.dart' show coverPalette;
import 'package:gecko/widgets/model.dart';
import 'package:gecko/widgets/render.dart';

PlayerSnapshot _song(String cover, {required bool playing}) => PlayerSnapshot(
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
      playing: playing,
      positionMs: playing ? 64000 : 190000,
      durationMs: 252000,
      output: const POutput(bitPerfect: true, route: 'USB', format: 'I32', sampleRate: 96000, sourceRate: 96000, sourceBits: 24),
    );

void main() {
  final env = Platform.environment;
  final dir = env['WIDGET_DIR'];
  testWidgets('preview', (tester) async {
    if (dir == null) {
      markTestSkipped('set WIDGET_DIR');
      return;
    }
    final out = env['WIDGET_OUT'] ?? '$dir/preview';
    Directory(out).createSync(recursive: true);
    final flutterRoot = env['FLUTTER_ROOT'];
    debugBlurredShadows = true;
    // Real fonts and icons (tests draw boxes otherwise).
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

    WidgetPackage? pkg;
    Object? problem;
    await tester.runAsync(() async {
      try {
        pkg = await WidgetPackage.load(dir);
      } on Object catch (e) {
        problem = e;
      }
    });
    if (pkg == null) {
      stderr.writeln('\n✗ $problem\n');
      fail('$problem');
    }
    final p = pkg!;
    final settings = env['WIDGET_SETTINGS'] == null ? <String, Object?>{} : (jsonDecode(env['WIDGET_SETTINGS']!) as Map).cast<String, Object?>();
    final sizes = <Size>[];
    for (final s in (env['WIDGET_SIZES'] ?? '').split(',').where((s) => s.contains('x'))) {
      final parts = s.split('x');
      sizes.add(Size(double.parse(parts[0]), double.parse(parts[1])));
    }
    if (sizes.isEmpty) {
      // Roughly what a phone gives the widget's default and smallest sizes.
      sizes.add(Size(p.doc.cellsWide * 80.0, p.doc.cellsHigh * 90.0));
      if (p.doc.minCellsWide != p.doc.cellsWide || p.doc.minCellsHigh != p.doc.cellsHigh) {
        sizes.add(Size(p.doc.minCellsWide * 80.0, p.doc.minCellsHigh * 90.0));
      }
    }
    final cover = env['WIDGET_COVER'] ?? 'test/fixtures/cover2.png';
    final report = <String, Object?>{'package': p.id, 'name': p.name, 'frames': p.doc.frames.count, 'interval': p.doc.frames.interval, 'pictures': []};
    for (final size in sizes) {
      for (final (state, snap) in [
        ('playing', _song(cover, playing: true)),
        ('paused', _song(cover, playing: false)),
        ('empty', const PlayerSnapshot()),
      ]) {
        final palette = await tester.runAsync(() => coverPalette(snap.song?.artwork));
        final stem = '${size.width.round()}x${size.height.round()}-$state';
        final pic = await tester.runAsync(() => renderWidget(
              pkg: p,
              snapshot: snap,
              palette: palette!,
              size: size,
              density: 2,
              outDir: out,
              stem: stem,
              settings: settings,
              variant: env['WIDGET_VARIANT'],
            ));
        final err = tester.takeException();
        if (err != null) stderr.writeln('✗ $stem: $err');
        if (pic == null) continue;
        (report['pictures']! as List).add({'name': stem, 'size': [size.width, size.height], ...pic.toJson()});
        stdout.writeln('✓ $stem: ${pic.frames.length} frame(s), ${pic.zones.length} tap/progress area(s)');
      }
    }
    File('$out/preview.json').writeAsStringSync(const JsonEncoder.withIndent('  ').convert(report));
    stdout.writeln('\nPictures and preview.json are in $out');
  });
}
