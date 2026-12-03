import 'package:flutter_test/flutter_test.dart';
import 'package:gecko/src/rust/api/core.dart';

void main() {
  // The Rust library is not loaded in host widget tests; the debug screen is
  // exercised on devices. This keeps `flutter test` meaningful for pure Dart.
  test('CoreStatus is a plain data class', () {
    final s = CoreStatus(
      version: '0.1.0',
      startedBy: 'test',
      librarySchema: 1,
      trackCount: BigInt.zero,
      state: 'idle',
      queueLen: 0,
      positionMs: BigInt.zero,
      durationMs: null,
      shuffle: false,
      repeat: 'off',
    );
    expect(s.state, 'idle');
  });
}
