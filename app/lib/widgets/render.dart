// Draws a home-screen widget into pictures, away from any screen: the
// launcher shows pictures, so Gecko lays the blocks out offscreen, takes one
// picture per animation frame and notes where the tap areas and the live
// progress bar are.

import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/scheduler.dart';
import 'package:flutter/widgets.dart';
import 'package:material_ui/material_ui.dart' show Material, MaterialType;

import '../player/blocks.dart';
import '../player/expr.dart';
import '../player/live.dart';
import '../player/model.dart';
import '../screens/host.dart' show loadPackageFonts;
import 'model.dart';

/// A tap area or the progress bar, in fractions of the widget (0-1), so the
/// host can place it at any size.
class WidgetZone {
  final BlockZone zone;
  final Rect rect;
  const WidgetZone(this.zone, this.rect);

  Map<String, Object?> toJson() => {
    'kind': zone.kind,
    if (zone.action != null) 'action': zone.action,
    if (zone.color != null) 'color': zone.color!.toARGB32(),
    if (zone.track != null) 'track': zone.track!.toARGB32(),
    'thickness': zone.thickness,
    'left': rect.left,
    'top': rect.top,
    'width': rect.width,
    'height': rect.height,
  };
}

class WidgetPicture {
  /// PNG files, shown one after another.
  final List<String> frames;
  final int interval;
  final List<WidgetZone> zones;
  final int width, height;
  const WidgetPicture(this.frames, this.interval, this.zones, this.width, this.height);

  Map<String, Object?> toJson() => {
    'frames': frames,
    'interval': interval,
    'zones': [for (final z in zones) z.toJson()],
    'width': width,
    'height': height,
  };
}

/// Pixels a widget may take, all frames together, so the launcher isn't
/// asked to hold more than a few screens' worth.
const widgetPixelBudget = 6 * 1000 * 1000;
const widgetFramePixels = 1600 * 1000;

/// The player's facts as one still moment: nothing plays while a picture is
/// drawn.
class StillSource implements PlayerSource {
  @override
  final PlayerSnapshot snapshot;
  final PLevels still;
  StillSource(this.snapshot, [this.still = const PLevels()]);
  final ValueNotifier<int> _changes = ValueNotifier(0);
  @override
  Listenable get changes => _changes;
  @override
  PLevels levels() => still;
  @override
  Future<void> playPause() async {}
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
  void dispose() => _changes.dispose();
}

/// The root of an offscreen render tree: lays its child out at a fixed
/// size.
class _Root extends RenderObject with RenderObjectWithChildMixin<RenderBox> {
  final Size size;
  _Root(this.size);

  @override
  bool get isRepaintBoundary => true;

  @override
  void performLayout() => child?.layout(BoxConstraints.tight(size));

  @override
  void performResize() {}

  @override
  void debugAssertDoesMeetConstraints() {}

  @override
  Rect get paintBounds => Offset.zero & size;

  @override
  Rect get semanticBounds => Offset.zero & size;

  @override
  void paint(PaintingContext context, Offset offset) {
    if (child != null) context.paintChild(child!, offset);
  }

  void prepare() {
    scheduleInitialLayout();
    scheduleInitialPaint(OffsetLayer()..attach(this));
  }

  OffsetLayer get picture => layer! as OffsetLayer;
}

/// Package fonts, loaded once per package folder.
final Map<String, Future<Map<String, String>>> _fonts = {};

/// Load a package's fonts and wait for the engine to say so: text drawn
/// before that notice would be laid out again later, after its tree is
/// gone.
Future<Map<String, String>> _loadFonts(WidgetPackage pkg) async {
  if (pkg.fontFiles.isEmpty) return const {};
  final told = Completer<void>();
  void listener() {
    if (!told.isCompleted) told.complete();
  }

  PaintingBinding.instance.systemFonts.addListener(listener);
  try {
    final out = await loadPackageFonts(pkg.id, pkg.fontFiles);
    await told.future.timeout(const Duration(milliseconds: 500), onTimeout: () {});
    return out;
  } finally {
    PaintingBinding.instance.systemFonts.removeListener(listener);
  }
}

/// Draw [pkg] at [size] (dp) and [density] (pixels per dp) into PNG files
/// in [outDir], named from [stem].
Future<WidgetPicture> renderWidget({
  required WidgetPackage pkg,
  required PlayerSnapshot snapshot,
  required CoverPalette palette,
  required Size size,
  required double density,
  required String outDir,
  String stem = 'frame',
  Map<String, Object?> settings = const {},
  String? variant,
  Map<String, String>? fonts,
  bool nativeProgress = false,
  Duration settle = const Duration(milliseconds: 1500),
}) async {
  final families = fonts ?? await _fonts.putIfAbsent(pkg.dir, () => _loadFonts(pkg));
  final resolved = pkg.doc.doc.resolve(PlayerChoices(variant: variant, settings: settings));
  final source = StillSource(snapshot);
  final live = PlayerLive(source)
    ..settings = resolved.settings
    ..variant = resolved.variant
    ..still = true;
  final c = live.clocks
    ..positionMs = snapshot.positionMs.toDouble()
    ..durationMs = snapshot.durationMs.toDouble();
  if (c.durationMs > 0) c.positionMs = math.min(c.positionMs, c.durationMs);

  final f = pkg.doc.frames;
  var phase = 0.0, frame = 0;
  final loop = f.count * f.interval / 1000;
  Object? look(String name) => switch (name) {
    'phase' => phase,
    'frame' => frame,
    'frames' => f.count,
    'w' => size.width,
    'h' => size.height,
    'loop' => loop,
    _ => live.lookup(name),
  };
  var moving = false;
  try {
    moving = f.count > 1 && Expr.holds(f.when, look);
  } on FormatException {
    moving = false;
  }
  final count = moving ? f.count : 1;

  // Keep the pictures inside the budget by drawing fewer pixels per dp.
  var px = density;
  final area = size.width * size.height;
  if (area > 0) {
    px = math.min(px, math.sqrt(widgetFramePixels / area));
    px = math.min(px, math.sqrt(widgetPixelBudget / (area * count)));
  }
  px = math.max(px, 0.5);

  final root = _Root(size);
  var repaint = false;
  final pipeline = PipelineOwner(onNeedVisualUpdate: () => repaint = true);
  pipeline.rootNode = root;
  root.prepare();
  // The app's own build owner: global keys (which some blocks use) are
  // only found through it. This engine shows no screen of its own.
  final owner = WidgetsBinding.instance.buildOwner!;
  RenderObjectToWidgetElement<RenderBox>? element;

  Widget tree() {
    final scope = PScope(
      live: live,
      player: resolved,
      files: PlayerFiles(pkg.dir),
      palette: palette,
      fonts: families,
      zones: true,
      nativeProgress: nativeProgress,
      look: look,
    );
    final t = resolved.build(look);
    final bg = scope.color(resolved.colors['background']);
    // Nothing runs on its own clock in a picture: motion follows `phase`.
    return TickerMode(
      enabled: false,
      child: MediaQuery(
      data: MediaQueryData(size: size, devicePixelRatio: px, textScaler: TextScaler.noScaling),
      child: Directionality(
        textDirection: TextDirection.ltr,
        child: DefaultTextStyle(
          style: TextStyle(color: scope.ink(), fontFamily: scope.font('body'), fontSize: 14),
          child: Material(
            type: MaterialType.transparency,
            child: BackdropGroup(
            child: ColoredBox(
              color: bg ?? const Color(0x00000000),
              child: Stack(fit: StackFit.expand, children: [
                if (t.background != null) Positioned.fill(child: buildBlock(t.background!, scope, PAxis.stack)),
                Positioned.fill(child: _canvas(pkg.doc, buildBlock(t.root, scope, PAxis.stack))),
              ]),
            ),
          ),
          ),
        ),
      ),
      ),
    );
  }

  void pump() {
    element = RenderObjectToWidgetAdapter<RenderBox>(container: root, child: tree()).attachToRenderTree(owner, element);
    owner.buildScope(element!);
    live.frame.value++;
    owner.buildScope(element!);
    owner.finalizeTree();
    pipeline.flushLayout();
    pipeline.flushCompositingBits();
    pipeline.flushPaint();
  }

  void setFrame(int i) {
    frame = i;
    phase = count <= 1 ? 0 : i / count;
    // Clocks run once around the loop, so motion driven by time lines up
    // at the end.
    c.time = phase * loop;
    c.playTime = phase * loop;
  }

  setFrame(0);
  pump();
  // Pictures (the cover, package images) and effects load in the
  // background: draw again until nothing changes for a moment.
  final until = DateTime.now().add(settle);
  var quiet = 0;
  while (DateTime.now().isBefore(until) && quiet < 4) {
    await Future<void>.delayed(const Duration(milliseconds: 25));
    // Some blocks (anything laid out by its size) put their rebuild off to
    // the next frame, and nothing draws frames here: run one.
    final sched = SchedulerBinding.instance;
    if (sched.transientCallbackCount > 0 && sched.schedulerPhase == SchedulerPhase.idle) {
      sched.handleBeginFrame(null);
      sched.handleDrawFrame();
    }
    if (repaint || _anyDirty(element!)) {
      repaint = false;
      quiet = 0;
      owner.buildScope(element!);
      owner.finalizeTree();
      pipeline.flushLayout();
      pipeline.flushCompositingBits();
      pipeline.flushPaint();
    } else if (PaintingBinding.instance.imageCache.pendingImageCount == 0) {
      quiet++;
    }
  }

  final zones = <WidgetZone>[];
  void visit(RenderObject r) {
    if (r is RenderMetaData && r.metaData is BlockZone && r.hasSize) {
      // In the widget's own coordinates, through any scaling (a canvas).
      final rect = MatrixUtils.transformRect(r.getTransformTo(root), Offset.zero & r.size);
      if (rect.width > 0 && rect.height > 0) {
        final z = r.metaData as BlockZone;
        final scale = r.size.height > 0 ? rect.height / r.size.height : 1.0;
        zones.add(WidgetZone(
          scale == 1 ? z : BlockZone(z.kind, action: z.action, color: z.color, track: z.track, thickness: z.thickness * scale),
          Rect.fromLTWH(rect.left / size.width, rect.top / size.height, rect.width / size.width, rect.height / size.height),
        ));
      }
    }
    r.visitChildren(visit);
  }

  root.visitChildren(visit);
  // Biggest first, so the host lays smaller areas (buttons) over larger ones.
  zones.sort((a, b) => (b.rect.width * b.rect.height).compareTo(a.rect.width * a.rect.height));

  final dir = Directory(outDir);
  await dir.create(recursive: true);
  final files = <String>[];
  var w = 0, h = 0;
  for (var i = 0; i < count; i++) {
    if (i > 0) {
      setFrame(i);
      pump();
    }
    final layer = root.picture;
    final img = await layer.toImage(Offset.zero & size, pixelRatio: px);
    w = img.width;
    h = img.height;
    final data = await img.toByteData(format: ui.ImageByteFormat.png);
    img.dispose();
    if (data == null) throw PlayerError('could not draw frame $i');
    final file = File('${dir.path}/$stem-$i.png');
    await file.writeAsBytes(data.buffer.asUint8List(), flush: true);
    files.add(file.path);
  }

  // Take the tree down so tickers and listeners stop.
  element = RenderObjectToWidgetAdapter<RenderBox>(container: root).attachToRenderTree(owner, element);
  owner.buildScope(element!);
  owner.finalizeTree();
  live.dispose();
  source.dispose();
  return WidgetPicture(files, f.interval, zones, w, h);
}

/// A widget drawn on a fixed `canvas` (its own coordinates) is scaled to
/// fit the widget and centred, so it keeps its shape at every size.
Widget _canvas(WidgetDoc doc, Widget root) {
  final c = doc.canvas;
  if (c == null) return root;
  return FittedBox(child: SizedBox(width: c.width, height: c.height, child: root));
}

bool _anyDirty(Element root) {
  var dirty = root.dirty;
  void visit(Element e) {
    if (dirty) return;
    if (e.dirty) {
      dirty = true;
    } else {
      e.visitChildren(visit);
    }
  }

  root.visitChildren(visit);
  return dirty;
}
