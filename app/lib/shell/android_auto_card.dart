// One-time guide for Android Auto on a sideloaded install. Android Auto
// hides apps that didn't come from the Play Store until "Unknown sources"
// is turned on in its developer settings.

import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';

class AndroidAutoCard extends StatefulWidget {
  const AndroidAutoCard({super.key});

  @override
  State<AndroidAutoCard> createState() => _AndroidAutoCardState();
}

class _AndroidAutoCardState extends State<AndroidAutoCard> {
  static const _shell = MethodChannel('app.gecko/shell');
  bool _show = false;

  @override
  void initState() {
    super.initState();
    _check();
  }

  Future<File> _flag() async => File('${(await getApplicationSupportDirectory()).path}/android-auto-guide-done');

  Future<void> _check() async {
    try {
      if (await (await _flag()).exists()) return;
      final installed = await _shell.invokeMethod<bool>('androidAutoInstalled') ?? false;
      if (installed && mounted) setState(() => _show = true);
    } catch (_) {
      // No Android Auto, or not on Android: nothing to show.
    }
  }

  Future<void> _dismiss() async {
    setState(() => _show = false);
    try {
      await (await _flag()).writeAsString('1');
    } catch (_) {}
  }

  @override
  Widget build(BuildContext context) {
    if (!_show) return const SizedBox.shrink();
    final text = Theme.of(context).textTheme;
    return Card(
      margin: const EdgeInsets.only(bottom: 12),
      child: Padding(
        padding: const EdgeInsets.fromLTRB(16, 12, 8, 8),
        child: Column(crossAxisAlignment: CrossAxisAlignment.start, children: [
          Row(children: [
            const Icon(Icons.directions_car_outlined),
            const SizedBox(width: 12),
            Expanded(child: Text('Using Android Auto?', style: text.titleMedium)),
          ]),
          const SizedBox(height: 8),
          const Text(
            'Gecko isn\'t installed from the Play Store, so Android Auto hides it until you allow '
            'unknown sources once:\n'
            '1. Open Android Auto\'s settings.\n'
            '2. Tap "Version" ten times and confirm to turn on developer mode.\n'
            '3. Open ⋮ › Developer settings and turn on "Unknown sources".\n'
            'Gecko then shows up in your car.',
          ),
          Row(mainAxisAlignment: MainAxisAlignment.end, children: [
            TextButton(onPressed: _dismiss, child: const Text('Done')),
            FilledButton.tonal(
              onPressed: () => _shell.invokeMethod('openAndroidAuto'),
              child: const Text('Open Android Auto'),
            ),
          ]),
        ]),
      ),
    );
  }
}
