import 'package:flutter/services.dart';
import 'package:flutter_rust_bridge/flutter_rust_bridge_for_generated.dart';
import 'package:material_ui/material_ui.dart';

import 'debug/debug_screen.dart';
import 'screens/home.dart';
import 'src/rust/frb_generated.dart';
import 'ui/theme.dart';
import 'widgets/host.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  // One native library, loaded once: Kotlin (JNA) and Dart share it.
  await GeckoCore.init(
    externalLibrary: ExternalLibrary.open('libgecko_bridge.so'),
  );
  runApp(const GeckoApp());
}

/// Android's home-screen widgets: a background engine with no screen that
/// draws widget pictures when asked (see widgets/host.dart).
@pragma('vm:entry-point')
Future<void> widgetMain() async {
  WidgetsFlutterBinding.ensureInitialized();
  await GeckoCore.init(externalLibrary: ExternalLibrary.open('libgecko_bridge.so'));
  WidgetService.start();
}

/// The screen that opens when a widget is added to the home screen.
@pragma('vm:entry-point')
Future<void> widgetSetupMain() async {
  WidgetsFlutterBinding.ensureInitialized();
  await GeckoCore.init(externalLibrary: ExternalLibrary.open('libgecko_bridge.so'));
  const channel = MethodChannel('app.gecko/widgetSetup');
  final a = ((await channel.invokeMethod<Map<Object?, Object?>>('args')) ?? const {}).cast<String, Object?>();
  runApp(WidgetSetupApp(
    args: WidgetSetupArgs(
      (a['id'] as num? ?? 0).toInt(),
      a['root'] as String? ?? '',
      Size((a['width'] as num? ?? 320).toDouble(), (a['height'] as num? ?? 160).toDouble()),
      (a['density'] as num? ?? 2).toDouble(),
    ),
    onDone: (ok) => channel.invokeMethod<void>('done', ok),
  ));
}

class GeckoApp extends StatelessWidget {
  const GeckoApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: 'Gecko',
      debugShowCheckedModeBanner: false,
      theme: geckoTheme(),
      home: GeckoHome(debug: (_) => const DebugPlayerScreen()),
    );
  }
}
