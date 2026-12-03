// Gecko view format: where screen lists get their rows. Players don't need
// this; screens packages (gecko.screens/1) do.

import 'package:flutter/foundation.dart';

/// One page of rows for a `list` block.
class DataPage {
  /// Each row's fields, read in the item template as `item.<field>`.
  final List<Map<String, Object?>> items;

  /// All rows the source has, for lazy lists.
  final int total;
  const DataPage(this.items, this.total);
  static const empty = DataPage([], 0);
}

/// Rows for lists and grids. The app reads the core's library; tests and
/// previews use a fake.
///
/// Sources:
/// - `library:<node>`: the children of a library node (`root`, `recent`,
///   `albums`, `artists`, `tracks`, `album:<id>`, `artist:<id>`)
/// - `search:<text>`: artists, albums and tracks matching the text
/// - `queue`: the play queue, in play order
abstract class ScreenData {
  /// Fires when rows may have changed (a scan landed, the queue moved).
  Listenable get changes;

  Future<DataPage> load(String source, int offset, int limit);

  /// The file to show for an `artwork` field, or null.
  String? artworkPath(Object? artwork);
}
