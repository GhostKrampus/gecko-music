import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/player/blocks.dart' show debugBlurredShadows;
import 'package:gecko/player/data.dart';
import 'package:gecko/screens/home.dart' show RecoveryHome;
import 'package:gecko/screens/host.dart';
import 'package:gecko/ui/theme.dart';
import 'package:gecko/screens/model.dart';
import 'package:material_ui/material_ui.dart';

import 'player_test.dart' show FakeSource, demo;

/// A pretend library.
class FakeData implements ScreenData {
  final String cover;
  final ValueNotifier<int> _changes = ValueNotifier(0);
  FakeData(this.cover);

  /// A different cover for each row, so pictures show real variety.
  static String coverFor(int i) => File('test/fixtures/cover${i % 6 + 1}.png').absolute.path;

  Map<String, Object?> _album(int i) => {
        'id': 'album:$i',
        'kind': 'album',
        'title': ['Night Ferry', 'Low Tide Choir', 'Glass Weather', 'Northbound'][i % 4],
        'subtitle': 'Juno Vale · ${2014 + i}',
        'artwork': coverFor(i),
        'quality': i.isEven ? 'FLAC 24/96' : 'FLAC 16/44.1',
        'hires': i.isEven,
        'browsable': true,
        'playable': true,
        'index': i,
      };

  Map<String, Object?> _track(int i) => {
        'id': 'track:$i',
        'entry': 'lib:$i',
        'kind': 'track',
        'title': ['Harbour Lights', 'Tidewater', 'Salt Lines', 'A Long Way Home'][i % 4],
        'subtitle': 'Juno Vale',
        'artist': 'Juno Vale',
        'artwork': coverFor(i),
        'quality': i % 3 == 0 ? 'DSD64' : 'FLAC 24/96',
        'hires': true,
        'duration': '4:1$i',
        'index': i,
        'current': i == 1,
        'playable': true,
      };

  @override
  Listenable get changes => _changes;

  @override
  Future<DataPage> load(String source, int offset, int limit) async {
    List<Map<String, Object?>> rows;
    if (source.startsWith('node:')) {
      final id = source.substring(5);
      return DataPage([
        {..._album(0), 'id': id, 'title': id.startsWith('artist') ? 'Juno Vale' : 'Night Ferry'}
      ], 9);
    } else if (source == 'library:artists') {
      rows = [for (var i = 0; i < 12; i++) {'id': 'artist:$i', 'kind': 'artist', 'title': ['Juno Vale', 'Maren Holt', 'Kite Season', 'Odessa Low', 'The Quiet Fleet', 'Arlo Bright'][i % 6], 'subtitle': '2 albums · 18 tracks', 'artwork': coverFor(i + 3)}];
    } else if (source.startsWith('library:album:') || source == 'library:tracks' || source == 'queue' || source.startsWith('search:')) {
      rows = [for (var i = 0; i < 40; i++) _track(i)];
    } else {
      rows = [for (var i = 0; i < 30; i++) _album(i)];
    }
    return DataPage(rows.skip(offset).take(limit).toList(), rows.length);
  }

  @override
  String? artworkPath(Object? artwork) => artwork is String ? artwork : null;
}

void main() {
  final cover = FakeData.coverFor(4);

  test('screens package loads without warnings, with and without a look', () async {
    for (final look in [null, '../packages/looks/default', '../packages/looks/paper', '../packages/looks/oled']) {
      final pkg = await ScreensPackage.load('../packages/screens', lookDir: look);
      expect(pkg.doc.warnings, isEmpty, reason: pkg.doc.warnings.join('\n'));
      expect(pkg.doc.tabs.map((t) => t.screen), ['home', 'library', 'search', 'settings']);
    }
  });

  test('open parses screens and parameters', () {
    final (name, params) = parseOpen('album?id=album:5&from=home%20page');
    expect(name, 'album');
    expect(params, {'id': 'album:5', 'from': 'home page'});
  });

  // Each step: an action, then a picture.
  const steps = [
    ('home', 'tab:home'),
    ('library', 'tab:library'),
    ('library-artists', 'var:section=artists'),
    ('library-tracks', 'var:section=tracks'),
    ('album', 'open:album?id=album:0'),
    ('artist', 'open:artist?id=artist:0'),
    ('search', 'tab:search'),
    ('queue', 'open:queue'),
    ('settings', 'tab:settings'),
    ('home-again', 'tab:home'),
  ];

  for (final look in const ['default', 'paper', 'oled']) {
    for (final size in const [Size(390, 844), Size(360, 640)]) {
      testWidgets('screens draw with $look at ${size.width.toInt()}x${size.height.toInt()}', (tester) async {
        tester.view.physicalSize = size * 3;
        tester.view.devicePixelRatio = 3;
        addTearDown(tester.view.reset);
        final pkg = await tester.runAsync(() => ScreensPackage.load('../packages/screens', lookDir: '../packages/looks/$look'));
        final source = FakeSource(demo(cover));
        final data = FakeData(cover);
        final view = GlobalKey<ScreensViewState>();
        final shot = GlobalKey();
        await tester.pumpWidget(MaterialApp(
          debugShowCheckedModeBanner: false,
          home: RepaintBoundary(
            key: shot,
            child: ScreensView(
              key: view,
              package: pkg!,
              source: () => source,
              data: data,
              facts: () async => {'library.tracks': 1284, 'library.albums': 96, 'library.artists': 41, 'library.hires': 512, 'library.empty': false, 'hasLocalLibrary': true, 'scanning': false, 'scanStatus': ''},
            ),
          ),
        ));
        Future<void> settle() async {
          for (var i = 0; i < 8; i++) {
            await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 40)));
            await tester.pump(const Duration(milliseconds: 120));
          }
        }

        final shots = Platform.environment['SCREENS_SHOTS'];
        if (shots != null) {
          debugBlurredShadows = true;
          addTearDown(() => debugBlurredShadows = false);
          // Real icons in the pictures (tests draw them as boxes otherwise).
          final flutterRoot = Platform.environment['FLUTTER_ROOT'];
          final icons = File('$flutterRoot/bin/cache/artifacts/material_fonts/MaterialIcons-Regular.otf');
          if (flutterRoot != null && icons.existsSync()) {
            await tester.runAsync(() async {
              final loader = FontLoader('MaterialIcons')..addFont(icons.readAsBytes().then(ByteData.sublistView));
              await loader.load();
            });
          }
        }
        await settle();
        await settle();
        for (final (name, action) in steps) {
          if (name == 'album' || name == 'artist' || name == 'queue') {
            // Opened screens stack on the tab; start from Home.
            await tester.runAsync(() => view.currentState!.run('tab:home'));
          }
          await tester.runAsync(() => view.currentState!.run(action));
          await settle();
          final err = tester.takeException();
          if (Platform.environment['PLAYER_DEBUG'] == null) {
            expect(err, isNull, reason: '$name at $size');
          } else if (err != null) {
            // ignore: avoid_print
            print('$look $name at $size: $err');
          }
          if (shots != null && size.width == 390) {
            await tester.runAsync(() async {
              final boundary = shot.currentContext!.findRenderObject()! as RenderRepaintBoundary;
              final img = await boundary.toImage(pixelRatio: 2);
              final png = await img.toByteData(format: ui.ImageByteFormat.png);
              await File('$shots/$look-$name.png').writeAsBytes(png!.buffer.asUint8List());
            });
          }
        }
        // Back from an opened screen returns to its tab.
        await tester.runAsync(() => view.currentState!.run('tab:home'));
        await tester.runAsync(() => view.currentState!.run('open:album?id=album:3'));
        expect(view.currentState!.current, 'album');
        await tester.runAsync(() => view.currentState!.run('close'));
        expect(view.currentState!.current, 'home');
        await tester.pumpWidget(const SizedBox());
      });
    }
  }

  testWidgets('first-run setup screen draws in Gecko\'s own look', (tester) async {
    tester.view.physicalSize = const Size(390, 844) * 3;
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.reset);
    final shot = GlobalKey();
    final flutterRoot = Platform.environment['FLUTTER_ROOT'];
    if (Platform.environment['SCREENS_SHOTS'] != null && flutterRoot != null) {
      // Real fonts in the picture.
      await tester.runAsync(() async {
        final fonts = '$flutterRoot/bin/cache/artifacts/material_fonts';
        for (final (family, files) in [
          ('MaterialIcons', ['$fonts/MaterialIcons-Regular.otf']),
          ('Roboto', ['$fonts/Roboto-Regular.ttf', '$fonts/Roboto-Medium.ttf', '$fonts/Roboto-Bold.ttf']),
          (geckoDisplayFont, ['assets/fonts/Unbounded.ttf']),
        ]) {
          final loader = FontLoader(family);
          for (final f in files) {
            loader.addFont(File(f).readAsBytes().then(ByteData.sublistView));
          }
          await loader.load();
        }
      });
    }
    await tester.pumpWidget(MaterialApp(
      debugShowCheckedModeBanner: false,
      theme: geckoTheme(),
      home: RepaintBoundary(
        key: shot,
        child: RecoveryHome(error: null, settingUp: false, setupStatus: '', onAction: (_) {}),
      ),
    ));
    for (var i = 0; i < 4; i++) {
      await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 40)));
      await tester.pump(const Duration(milliseconds: 120));
    }
    expect(find.text('Set up Gecko'), findsOneWidget);
    expect(tester.takeException(), isNull);
    final shots = Platform.environment['SCREENS_SHOTS'];
    if (shots != null) {
      await tester.runAsync(() async {
        final boundary = shot.currentContext!.findRenderObject()! as RenderRepaintBoundary;
        final img = await boundary.toImage(pixelRatio: 2);
        final png = await img.toByteData(format: ui.ImageByteFormat.png);
        await File('$shots/setup.png').writeAsBytes(png!.buffer.asUint8List());
      });
    }
    await tester.pumpWidget(const SizedBox());
  });
}
