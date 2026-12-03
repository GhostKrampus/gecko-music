// Gecko player format: the document, its checks, variants, settings and
// style sheets, resolved into a tree of blocks for the renderer.

import 'dart:convert';

import 'expr.dart';

/// The format string a player.json must carry.
const playerFormat = 'gecko.player/1';

/// Limits that keep a broken or hostile file from hanging the app.
class PlayerLimits {
  static const maxBlocks = 5000;
  static const maxDepth = 40;
  static const maxFileBytes = 2 * 1024 * 1024;
  static const maxShaderBytes = 64 * 1024;
  static const maxImageBytes = 8 * 1024 * 1024;
  static const maxSettings = 40;
  static const maxVariants = 16;
}

/// Every block type this version draws. Others are skipped with a warning.
const blockTypes = {
  'column', 'row', 'stack', 'scroll', 'box', 'space',
  'text', 'title', 'artist', 'album', 'time', 'quality',
  'cover', 'image', 'shape', 'path', 'icon',
  'button', 'controls', 'progress',
  'meter', 'spectrum', 'queue', 'lyrics',
  'shader', 'blur', 'use',
  // Built-in GPU effects (mesh gradient, film grain).
  'effect',
  // Screens (gecko.screens/1): rows from the library, and a text field.
  'list', 'field',
};

/// Fields of a `list` block that hold block templates, built per row (or
/// once, for the header) with the row's fields in scope.
const listTemplateKeys = {'item', 'header', 'empty'};

/// Fields that stay `"=expr"` strings for the renderer to evaluate on every
/// frame (the pose) or per use (shader uniforms).
const livePropKeys = {'x', 'y', 'scale', 'scaleX', 'scaleY', 'rotate', 'rotateX', 'rotateY', 'opacity', 'blur', 'uniforms'};

/// Something wrong in a player file, with where it is (`root.children[2]`).
class PlayerError implements Exception {
  final String message;
  final String where;
  PlayerError(this.message, [this.where = '']);
  @override
  String toString() => where.isEmpty ? message : '$where: $message';
}

/// One option of a `select` setting. Choosing it can also patch colours
/// and styles, like a small variant.
class SettingOption {
  final String value;
  final String label;
  final String? color;
  final Map<String, Object?> colors;
  final Map<String, Object?> styles;
  SettingOption(this.value, this.label, this.color, this.colors, this.styles);
}

/// A user-facing switch the player declares: `toggle`, `select`, `slider`
/// or `color`.
class PlayerSetting {
  final String id;
  final String type;
  final String label;
  final String? group;
  final Object? defaultValue;
  final List<SettingOption> options;
  final double min, max, step;
  final String? when;

  PlayerSetting({
    required this.id,
    required this.type,
    required this.label,
    this.group,
    this.defaultValue,
    this.options = const [],
    this.min = 0,
    this.max = 1,
    this.step = 0,
    this.when,
  });

  /// [v] made valid for this setting, or the default.
  Object? coerce(Object? v) {
    switch (type) {
      case 'toggle':
        return v == null ? truthy(defaultValue) : truthy(v);
      case 'slider':
        final d = toNumber(v) ?? toNumber(defaultValue) ?? min;
        return d.clamp(min, max).toDouble();
      case 'select':
      case 'color':
        final s = v?.toString();
        if (s != null && options.any((o) => o.value == s)) return s;
        if (type == 'color' && s != null && s.startsWith('#')) return s;
        return defaultValue?.toString() ?? (options.isEmpty ? '' : options.first.value);
    }
    return v ?? defaultValue;
  }
}

/// A named alternative look: palette, styles and keyframes laid over the
/// base, and optionally a different root.
class PlayerVariant {
  final String id;
  final String label;
  final Map<String, Object?> raw;
  PlayerVariant(this.id, this.label, this.raw);
}

/// A parsed player.json, before the user's choices are applied.
class PlayerDoc {
  final String name;
  final String? author;
  final String? description;
  final Map<String, Object?> raw;
  final List<PlayerSetting> settings;
  final List<PlayerVariant> variants;
  final List<String> warnings;

  PlayerDoc._(this.name, this.author, this.description, this.raw, this.settings, this.variants, this.warnings);

  static PlayerDoc parse(String text) {
    if (text.length > PlayerLimits.maxFileBytes) throw PlayerError('player.json is larger than 2 MB');
    final Object? json;
    try {
      json = jsonDecode(text);
    } on FormatException catch (e) {
      throw PlayerError('player.json is not valid JSON: ${e.message} (offset ${e.offset})');
    }
    if (json is! Map<String, Object?>) throw PlayerError('player.json must be an object');
    final fmt = json['format'];
    if (fmt != playerFormat) throw PlayerError('"format" must be "$playerFormat" (found ${jsonEncode(fmt)})');
    if (json['root'] is! Map) throw PlayerError('"root" must be a block object');

    final warnings = <String>[];
    final settings = <PlayerSetting>[];
    final rawSettings = json['settings'];
    if (rawSettings is List) {
      for (final (i, s) in rawSettings.indexed) {
        if (s is! Map) throw PlayerError('must be an object', 'settings[$i]');
        if (settings.length >= PlayerLimits.maxSettings) {
          warnings.add('Only the first ${PlayerLimits.maxSettings} settings are used');
          break;
        }
        settings.add(_setting(s.cast<String, Object?>(), 'settings[$i]'));
      }
    }
    final variants = <PlayerVariant>[];
    final rawVariants = json['variants'];
    if (rawVariants is List) {
      for (final (i, v) in rawVariants.indexed) {
        if (v is! Map || v['id'] is! String) throw PlayerError('needs an "id"', 'variants[$i]');
        if (variants.length >= PlayerLimits.maxVariants) break;
        final m = v.cast<String, Object?>();
        variants.add(PlayerVariant(m['id'] as String, (m['label'] ?? m['id']).toString(), m));
      }
    }
    final doc = PlayerDoc._(
      (json['name'] ?? 'Untitled player').toString(),
      json['author']?.toString(),
      json['description']?.toString(),
      json,
      settings,
      variants,
      warnings,
    );
    // Build once with defaults so mistakes show up when the file loads.
    final probe = doc.resolve(const PlayerChoices());
    probe.check((_) => null, warnings);
    for (final v in variants) {
      doc.resolve(PlayerChoices(variant: v.id)).check((_) => null, warnings);
    }
    return doc;
  }

  static PlayerSetting _setting(Map<String, Object?> s, String where) {
    final id = s['id'];
    if (id is! String || id.isEmpty) throw PlayerError('needs an "id"', where);
    final type = (s['type'] ?? 'toggle').toString();
    if (!const {'toggle', 'select', 'slider', 'color'}.contains(type)) {
      throw PlayerError('unknown type "$type" (toggle, select, slider or color)', where);
    }
    final options = <SettingOption>[];
    final raw = s['options'];
    if (raw is List) {
      for (final o in raw) {
        if (o is Map) {
          final m = o.cast<String, Object?>();
          final value = (m['value'] ?? m['id'] ?? '').toString();
          options.add(SettingOption(
            value,
            (m['label'] ?? value).toString(),
            m['color']?.toString() ?? (type == 'color' ? value : null),
            _map(m['colors']),
            _map(m['styles']),
          ));
        } else if (o != null) {
          options.add(SettingOption('$o', '$o', type == 'color' ? '$o' : null, const {}, const {}));
        }
      }
    }
    if ((type == 'select') && options.isEmpty) throw PlayerError('a select needs "options"', where);
    return PlayerSetting(
      id: id,
      type: type,
      label: (s['label'] ?? id).toString(),
      group: s['group']?.toString(),
      defaultValue: s['default'],
      options: options,
      min: toNumber(s['min']) ?? 0,
      max: toNumber(s['max']) ?? 1,
      step: toNumber(s['step']) ?? 0,
      when: s['when']?.toString(),
    );
  }

  /// Apply the user's variant and settings: the palette, style sheet,
  /// keyframes and block tree the renderer draws.
  ResolvedPlayer resolve(PlayerChoices choices) {
    final variant = variants.where((v) => v.id == choices.variant).firstOrNull;
    final colors = <String, Object?>{..._map(raw['colors'])};
    final styles = <String, List<Map<String, Object?>>>{};
    final keyframes = <String, Object?>{..._map(raw['keyframes'])};
    final components = <String, Object?>{..._map(raw['components'])};
    void addStyles(Object? s) {
      _map(s).forEach((sel, rule) {
        final list = styles.putIfAbsent(sel, () => []);
        if (rule is Map) list.add(rule.cast<String, Object?>());
        if (rule is List) list.addAll(rule.whereType<Map>().map((r) => r.cast<String, Object?>()));
      });
    }

    addStyles(raw['styles']);
    var root = raw['root'] as Map;
    var background = raw['background'];
    if (variant != null) {
      colors.addAll(_map(variant.raw['colors']));
      keyframes.addAll(_map(variant.raw['keyframes']));
      components.addAll(_map(variant.raw['components']));
      addStyles(variant.raw['styles']);
      if (variant.raw['root'] is Map) root = variant.raw['root'] as Map;
      if (variant.raw.containsKey('background')) background = variant.raw['background'];
    }
    final values = <String, Object?>{};
    for (final s in settings) {
      final v = s.coerce(choices.settings[s.id]);
      values[s.id] = v;
      if (s.type == 'select' || s.type == 'color') {
        final o = s.options.where((o) => o.value == v).firstOrNull;
        if (o != null) {
          colors.addAll(o.colors);
          addStyles(o.styles);
          if (s.type == 'color' && o.color != null) colors[s.id] = o.color;
        } else if (s.type == 'color') {
          colors[s.id] = v;
        }
      }
    }
    return ResolvedPlayer(
      doc: this,
      variant: variant?.id,
      settings: values,
      colors: colors,
      styles: styles,
      keyframes: keyframes,
      components: components,
      rootRaw: root.cast<String, Object?>(),
      backgroundRaw: background is Map ? background.cast<String, Object?>() : null,
    );
  }
}

/// What the user picked in the customise screen.
class PlayerChoices {
  final String? variant;
  final Map<String, Object?> settings;
  const PlayerChoices({this.variant, this.settings = const {}});

  PlayerChoices copyWith({String? variant, bool clearVariant = false, Map<String, Object?>? settings}) =>
      PlayerChoices(variant: clearVariant ? null : (variant ?? this.variant), settings: settings ?? this.settings);

  Map<String, Object?> toJson() => {'variant': variant, 'settings': settings};

  static PlayerChoices fromJson(Object? j) {
    if (j is! Map) return const PlayerChoices();
    return PlayerChoices(variant: j['variant'] as String?, settings: _map(j['settings']));
  }
}

/// A player with the user's choices applied.
class ResolvedPlayer {
  final PlayerDoc doc;
  final String? variant;
  final Map<String, Object?> settings;
  final Map<String, Object?> colors;
  final Map<String, List<Map<String, Object?>>> styles;
  final Map<String, Object?> keyframes;
  final Map<String, Object?> components;
  final Map<String, Object?> rootRaw;
  final Map<String, Object?>? backgroundRaw;

  ResolvedPlayer({
    required this.doc,
    required this.variant,
    required this.settings,
    required this.colors,
    required this.styles,
    required this.keyframes,
    required this.components,
    required this.rootRaw,
    required this.backgroundRaw,
  });

  /// Build the block tree for the current facts. Style rules and `class`
  /// templates that depend on facts are applied here, so call it again when
  /// facts change (not on every frame: motion reads clocks by itself).
  PlayerTree build(Lookup look) {
    final b = _Builder(this, look);
    final root = b.node(rootRaw, 'root', 0);
    final bg = backgroundRaw == null ? null : b.node(backgroundRaw!, 'background', 0);
    return PlayerTree(root, bg, b.count);
  }

  /// Build one part of the file (a list's row template, a screen) with its
  /// own lookup.
  PNode buildPart(Map<String, Object?> raw, Lookup look, String where) => _Builder(this, look).node(raw, where, 0);

  /// Build with [look] and collect problems: bad expressions, unknown
  /// types, missing keyframes. Throws on the first hard error.
  void check(Lookup look, List<String> warnings) {
    final tree = build((n) => look(n));
    void walk(PNode n) {
      if (!blockTypes.contains(n.type)) warnings.add('${n.where}: unknown block type "${n.type}" is skipped');
      for (final k in const ['when', 'visible']) {
        final c = n.props[k];
        if (c is String) _parseOrThrow(c, '${n.where}.$k');
      }
      for (final e in n.props.entries) {
        final v = e.value;
        if (v is String && v.startsWith('=') && livePropKeys.contains(e.key)) _parseOrThrow(v.trimLeft().substring(1), '${n.where}.${e.key}');
      }
      n.children.forEach(walk);
      if (n.type == 'list') {
        for (final k in listTemplateKeys) {
          final t = n.props[k];
          if (t is Map) walk(buildPart(t.cast<String, Object?>(), look, '${n.where}.$k'));
        }
      }
    }

    walk(tree.root);
    if (tree.background != null) walk(tree.background!);
  }

  static void _parseOrThrow(String src, String where) {
    try {
      Expr.parse(src);
    } on FormatException catch (e) {
      throw PlayerError(e.message, where);
    }
  }
}

/// A block, with its style sheet already merged in.
class PNode {
  final String type;
  final Map<String, Object?> props;
  final List<PNode> children;

  /// Where this block is in the file, for error messages.
  final String where;

  PNode(this.type, this.props, this.children, this.where);

  Object? operator [](String k) => props[k];
  bool has(String k) => props[k] != null;
  String? str(String k) => props[k]?.toString();

  double? num(String k, [double? lo, double? hi]) {
    final v = toNumber(props[k]);
    if (v == null || v.isNaN) return null;
    if (lo != null && v < lo) return lo;
    if (hi != null && v > hi) return hi;
    return v;
  }

  bool flag(String k, [bool fallback = false]) {
    final v = props[k];
    if (v == null) return fallback;
    return truthy(v);
  }
}

class PlayerTree {
  final PNode root;
  final PNode? background;
  final int blocks;
  PlayerTree(this.root, this.background, this.blocks);
}

class _Builder {
  final ResolvedPlayer r;
  final Lookup look;
  int count = 0;
  _Builder(this.r, this.look);

  PNode node(Map<String, Object?> raw, String where, int depth) {
    if (depth > PlayerLimits.maxDepth) throw PlayerError('blocks are nested deeper than ${PlayerLimits.maxDepth}', where);
    if (++count > PlayerLimits.maxBlocks) throw PlayerError('more than ${PlayerLimits.maxBlocks} blocks', where);
    var own = raw;
    var type = (own['type'] ?? 'column').toString();
    // `use`: a component from "components", with this block's fields on top.
    var hops = 0;
    while (type == 'use') {
      final name = own['component']?.toString();
      final comp = r.components[name];
      if (comp is! Map) throw PlayerError('no component named "$name"', where);
      if (++hops > 8) throw PlayerError('components use each other in a loop', where);
      final merged = <String, Object?>{...comp.cast<String, Object?>()};
      own.forEach((k, v) {
        if (k != 'type' && k != 'component') merged[k] = v;
      });
      own = merged;
      type = (own['type'] ?? 'column').toString();
    }

    final props = <String, Object?>{};
    void apply(List<Map<String, Object?>>? rules) {
      if (rules == null) return;
      for (final rule in rules) {
        final cond = rule['when'];
        if (cond is String && !_holds(cond, '$where (style)')) continue;
        rule.forEach((k, v) {
          if (k != 'when') props[k] = v;
        });
      }
    }

    apply(r.styles[type]);
    final cls = own['class'];
    if (cls is String && cls.isNotEmpty) {
      for (final c in fillTemplate(cls, look).split(RegExp(r'\s+'))) {
        if (c.isNotEmpty) apply(r.styles['.$c']);
      }
    }
    final id = own['id'];
    if (id is String) apply(r.styles['#$id']);
    own.forEach((k, v) {
      if (k != 'children' && k != 'class') props[k] = v;
    });
    // `"=expr"` fields are worked out now (when facts change). Pose fields
    // stay live and are worked out on every frame by the motion layer.
    for (final e in props.entries.toList()) {
      final v = e.value;
      if (v is String && v.startsWith('=') && !livePropKeys.contains(e.key)) {
        try {
          props[e.key] = Expr.parse(v.substring(1)).eval(look);
        } on FormatException catch (err) {
          throw PlayerError(err.message, '$where.${e.key}');
        }
      }
    }

    // A list's row templates stay raw: each row is built with its own fields.
    if (type == 'list') {
      for (final k in listTemplateKeys) {
        if (own[k] is Map) props[k] = own[k];
      }
    }

    final kids = <PNode>[];
    final rawKids = own['children'];
    if (rawKids is List) {
      for (final (i, k) in rawKids.indexed) {
        if (k is Map) kids.add(node(k.cast<String, Object?>(), '$where.children[$i]', depth + 1));
      }
    }
    return PNode(type, props, kids, where);
  }

  bool _holds(String cond, String where) {
    try {
      return Expr.holds(cond, look);
    } on FormatException catch (e) {
      throw PlayerError(e.message, where);
    }
  }
}

Map<String, Object?> _map(Object? v) => v is Map ? v.cast<String, Object?>() : const {};
