// Gecko player format: expressions, colours, text templates and easings.
//
// Everything a player file can compute lives here, with no Flutter widgets,
// so it is easy to test. See docs/players.md for the reference.

import 'dart:math' as math;
import 'dart:ui' show Color;

import 'package:flutter/animation.dart' show Curve, Curves, Cubic;

/// Looks a name up while evaluating: facts (`playing`), clocks (`bass`),
/// settings (`setting.layout`) and song info (`song.rate`).
typedef Lookup = Object? Function(String name);

/// A parsed expression such as `playing && setting.glow` or
/// `0.6 + bass * 0.4`. Parse once with [Expr.parse], evaluate often.
abstract class Expr {
  const Expr();

  Object? eval(Lookup look);

  /// Evaluate as a condition: false, 0, null and '' are false.
  bool test(Lookup look) => truthy(eval(look));

  /// Evaluate as a number (`null` when it is not one).
  double? number(Lookup look) => toNumber(eval(look));

  static final Map<String, Expr> _cache = {};

  /// Parse [src]; throws [FormatException] with the position of the problem.
  static Expr parse(String src) {
    final hit = _cache[src];
    if (hit != null) return hit;
    final e = _Parser(src).parseAll();
    if (_cache.length > 4000) _cache.clear();
    return _cache[src] = e;
  }

  /// A condition that is empty or missing always holds.
  static bool holds(String? cond, Lookup look) {
    if (cond == null || cond.trim().isEmpty) return true;
    return parse(cond).test(look);
  }
}

bool truthy(Object? v) {
  if (v == null) return false;
  if (v is bool) return v;
  if (v is num) return v != 0;
  if (v is String) return v.isNotEmpty && v != 'false' && v != '0';
  return true;
}

double? toNumber(Object? v) {
  if (v is num) return v.toDouble();
  if (v is bool) return v ? 1 : 0;
  if (v is String) return double.tryParse(v.trim());
  return null;
}

class _Lit extends Expr {
  final Object? value;
  const _Lit(this.value);
  @override
  Object? eval(Lookup look) => value;
}

class _Name extends Expr {
  final String name;
  const _Name(this.name);
  @override
  Object? eval(Lookup look) => look(name);
}

class _Not extends Expr {
  final Expr a;
  const _Not(this.a);
  @override
  Object? eval(Lookup look) => !a.test(look);
}

class _Neg extends Expr {
  final Expr a;
  const _Neg(this.a);
  @override
  Object? eval(Lookup look) => -(a.number(look) ?? 0);
}

class _Bin extends Expr {
  final String op;
  final Expr a, b;
  const _Bin(this.op, this.a, this.b);

  @override
  Object? eval(Lookup look) {
    switch (op) {
      case '&&':
        return a.test(look) && b.test(look);
      case '||':
        final x = a.eval(look);
        return truthy(x) ? x : b.eval(look);
      case '==':
        return _eq(a.eval(look), b.eval(look));
      case '!=':
        return !_eq(a.eval(look), b.eval(look));
    }
    if (op == '+') {
      final l = a.eval(look), r = b.eval(look);
      if ((l is String && toNumber(l) == null) || (r is String && toNumber(r) == null)) return '${_show(l)}${_show(r)}';
    }
    final x = a.number(look) ?? 0, y = b.number(look) ?? 0;
    switch (op) {
      case '<':
        return x < y;
      case '>':
        return x > y;
      case '<=':
        return x <= y;
      case '>=':
        return x >= y;
      case '+':
        return x + y;
      case '-':
        return x - y;
      case '*':
        return x * y;
      case '/':
        return y == 0 ? 0.0 : x / y;
      case '%':
        return y == 0 ? 0.0 : x % y;
    }
    return null;
  }

  static bool _eq(Object? x, Object? y) {
    if (x is num || y is num) {
      final a = toNumber(x), b = toNumber(y);
      return a != null && a == b;
    }
    if (x is bool || y is bool) return truthy(x) == truthy(y);
    return '${x ?? ''}' == '${y ?? ''}';
  }
}

class _Cond extends Expr {
  final Expr c, a, b;
  const _Cond(this.c, this.a, this.b);
  @override
  Object? eval(Lookup look) => c.test(look) ? a.eval(look) : b.eval(look);
}

/// Built-in functions: `sin(x)`, `clamp(x, lo, hi)`, `mix(a, b, t)` ...
class _Call extends Expr {
  final String fn;
  final List<Expr> args;
  const _Call(this.fn, this.args);

  static const names = {
    'sin', 'cos', 'abs', 'min', 'max', 'clamp', 'mix', 'step', 'smooth',
    'floor', 'ceil', 'round', 'sqrt', 'pow', 'db', 'fract',
  };

  @override
  Object? eval(Lookup look) {
    double n(int i) => i < args.length ? (args[i].number(look) ?? 0) : 0;
    switch (fn) {
      case 'sin':
        return math.sin(n(0));
      case 'cos':
        return math.cos(n(0));
      case 'abs':
        return n(0).abs();
      case 'min':
        return math.min(n(0), n(1));
      case 'max':
        return math.max(n(0), n(1));
      case 'clamp':
        return n(0).clamp(math.min(n(1), n(2)), math.max(n(1), n(2)));
      case 'mix':
        return n(0) + (n(1) - n(0)) * n(2);
      case 'step':
        return n(1) >= n(0) ? 1.0 : 0.0;
      case 'smooth':
        final t = ((n(2) - n(0)) / ((n(1) - n(0)) == 0 ? 1 : (n(1) - n(0)))).clamp(0.0, 1.0);
        return t * t * (3 - 2 * t);
      case 'floor':
        return n(0).floorToDouble();
      case 'ceil':
        return n(0).ceilToDouble();
      case 'round':
        return n(0).roundToDouble();
      case 'sqrt':
        return math.sqrt(math.max(0, n(0)));
      case 'pow':
        return math.pow(n(0), n(1)).toDouble();
      case 'fract':
        return n(0) - n(0).floorToDouble();
      case 'db':
        // Linear level to dBFS, floored at -90.
        final v = n(0);
        return v <= 0.0000316 ? -90.0 : 20 * math.log(v) / math.ln10;
    }
    return null;
  }
}

class _Parser {
  final String s;
  int i = 0;
  _Parser(this.s);

  Never _fail(String what) => throw FormatException('$what in "$s"', s, i);

  void _ws() {
    while (i < s.length && ' \t\n\r'.contains(s[i])) {
      i++;
    }
  }

  bool _eat(String t) {
    _ws();
    if (s.startsWith(t, i)) {
      // Don't read '=' out of '==' or '<' out of '<='.
      if ((t == '<' || t == '>' || t == '!') && s.startsWith('=', i + 1)) return false;
      i += t.length;
      return true;
    }
    return false;
  }

  Expr parseAll() {
    final e = _ternary();
    _ws();
    if (i < s.length) _fail('Unexpected "${s[i]}"');
    return e;
  }

  Expr _ternary() {
    final c = _or();
    if (_eat('?')) {
      final a = _ternary();
      if (!_eat(':')) _fail('Expected ":"');
      return _Cond(c, a, _ternary());
    }
    return c;
  }

  Expr _or() {
    var e = _and();
    while (_eat('||')) {
      e = _Bin('||', e, _and());
    }
    return e;
  }

  Expr _and() {
    var e = _cmp();
    while (_eat('&&')) {
      e = _Bin('&&', e, _cmp());
    }
    return e;
  }

  Expr _cmp() {
    var e = _add();
    while (true) {
      String? op;
      for (final o in const ['==', '!=', '<=', '>=', '<', '>']) {
        if (_eat(o)) {
          op = o;
          break;
        }
      }
      if (op == null) {
        // A single '=' means '==' too, for people used to it.
        _ws();
        if (i < s.length && s[i] == '=' ) {
          i++;
          op = '==';
        } else {
          return e;
        }
      }
      e = _Bin(op, e, _add());
    }
  }

  Expr _add() {
    var e = _mul();
    while (true) {
      if (_eat('+')) {
        e = _Bin('+', e, _mul());
      } else if (_eat('-')) {
        e = _Bin('-', e, _mul());
      } else {
        return e;
      }
    }
  }

  Expr _mul() {
    var e = _unary();
    while (true) {
      if (_eat('*')) {
        e = _Bin('*', e, _unary());
      } else if (_eat('/')) {
        e = _Bin('/', e, _unary());
      } else if (_eat('%')) {
        e = _Bin('%', e, _unary());
      } else {
        return e;
      }
    }
  }

  Expr _unary() {
    if (_eat('!')) return _Not(_unary());
    if (_eat('-')) return _Neg(_unary());
    return _atom();
  }

  Expr _atom() {
    _ws();
    if (i >= s.length) _fail('Unexpected end');
    final c = s[i];
    if (c == '(') {
      i++;
      final e = _ternary();
      if (!_eat(')')) _fail('Expected ")"');
      return e;
    }
    if (c == "'" || c == '"') {
      final end = s.indexOf(c, i + 1);
      if (end < 0) _fail('Unclosed string');
      final v = s.substring(i + 1, end);
      i = end + 1;
      return _Lit(v);
    }
    final num = RegExp(r'\d+(\.\d+)?|\.\d+').matchAsPrefix(s, i);
    if (num != null) {
      i = num.end;
      return _Lit(double.parse(num.group(0)!));
    }
    final id = RegExp(r'[@A-Za-z_$][\w.$]*').matchAsPrefix(s, i);
    if (id != null) {
      i = id.end;
      var name = id.group(0)!;
      if (name.startsWith('@')) name = name.substring(1);
      if (name == 'true') return const _Lit(true);
      if (name == 'false') return const _Lit(false);
      if (name == 'pi') return const _Lit(math.pi);
      if (_eat('(')) {
        if (!_Call.names.contains(name)) _fail('Unknown function "$name"');
        final args = <Expr>[];
        if (!_eat(')')) {
          do {
            args.add(_ternary());
          } while (_eat(','));
          if (!_eat(')')) _fail('Expected ")"');
        }
        return _Call(name, args);
      }
      return _Name(name);
    }
    _fail('Unexpected "$c"');
  }
}

// ---------------------------------------------------------------- values

/// A value that may be live: `"=bass * 2"` is an expression evaluated on
/// every frame, anything else is a constant.
class Live {
  final double? constant;
  final Expr? expr;
  const Live.constant(double this.constant) : expr = null;
  const Live.expr(Expr this.expr) : constant = null;

  bool get isConstant => expr == null;

  double value(Lookup look, double fallback) => constant ?? expr!.number(look) ?? fallback;

  static Live? of(Object? v) {
    if (v is num) return Live.constant(v.toDouble());
    if (v is String) {
      final t = v.trim();
      if (t.startsWith('=')) return Live.expr(Expr.parse(t.substring(1)));
      final d = double.tryParse(t);
      if (d != null) return Live.constant(d);
    }
    return null;
  }
}

/// Fill `{title}`, `{rate}`, `{setting.x}` placeholders. `{{` is a brace.
String fillTemplate(String text, Lookup look) {
  if (!text.contains('{')) return text;
  return text.replaceAllMapped(RegExp(r'\{\{|\}\}|\{([^{}]+)\}'), (m) {
    final k = m.group(1);
    if (k == null) return m.group(0)![0];
    final key = k.trim();
    if (key.startsWith('=')) {
      try {
        final v = Expr.parse(key.substring(1)).eval(look);
        return _show(v);
      } on FormatException {
        return '';
      }
    }
    return _show(look(key));
  });
}

String _show(Object? v) {
  if (v == null) return '';
  if (v is double) {
    if (v == v.roundToDouble()) return v.toInt().toString();
    return v.toStringAsFixed(1);
  }
  return '$v';
}

// ---------------------------------------------------------------- colours

/// Parse a colour: `#RGB`, `#RRGGBB`, `#RRGGBBAA`, a name from the
/// player's palette or the live tokens (`$accent`, `$cover`), with an
/// optional alpha (`$ink@0.5`) and fallbacks (`$cover|#202020`).
Color? parseColor(Object? v, Color? Function(String token) token) {
  if (v is! String) {
    if (v is int) return Color(v);
    return null;
  }
  for (final part in v.split('|')) {
    final c = _oneColor(part.trim(), token);
    if (c != null) return c;
  }
  return null;
}

Color? _oneColor(String s, Color? Function(String token) token) {
  if (s.isEmpty || s == 'none' || s == 'transparent') {
    return s.isEmpty ? null : const Color(0x00000000);
  }
  double? alpha;
  final at = s.lastIndexOf('@');
  if (at > 0) {
    alpha = double.tryParse(s.substring(at + 1));
    s = s.substring(0, at);
  }
  Color? c;
  if (s.startsWith('#')) {
    var h = s.substring(1);
    if (h.length == 3 || h.length == 4) h = h.split('').map((x) => '$x$x').join();
    final n = int.tryParse(h, radix: 16);
    if (n != null && h.length == 6) c = Color(0xFF000000 | n);
    if (n != null && h.length == 8) c = Color(((n & 0xFF) << 24) | (n >> 8));
  } else if (s.startsWith(r'$')) {
    c = token(s.substring(1));
  } else {
    c = _named[s] ?? token(s);
  }
  if (c == null) return null;
  if (alpha != null) c = c.withValues(alpha: c.a * alpha.clamp(0.0, 1.0));
  return c;
}

const _named = {
  'white': Color(0xFFFFFFFF),
  'black': Color(0xFF000000),
  'red': Color(0xFFE5484D),
  'green': Color(0xFF46A758),
  'blue': Color(0xFF3E63DD),
  'yellow': Color(0xFFFFE629),
};

// ---------------------------------------------------------------- easing

/// `linear`, `ease`, `easeIn`, `easeOut`, `easeInOut`, `back`, `bounce`,
/// `elastic`, `spring`, `steps(n)` or `cubic(a, b, c, d)`.
Curve parseEasing(Object? v, [Curve fallback = Curves.easeInOut]) {
  if (v is! String) return fallback;
  final s = v.trim();
  switch (s) {
    case 'linear':
      return Curves.linear;
    case 'ease':
      return Curves.ease;
    case 'easeIn':
      return Curves.easeIn;
    case 'easeOut':
      return Curves.easeOut;
    case 'easeInOut':
    case 'smooth':
      return Curves.easeInOut;
    case 'back':
      return Curves.easeOutBack;
    case 'anticipate':
      return Curves.easeInBack;
    case 'bounce':
      return Curves.bounceOut;
    case 'elastic':
      return Curves.elasticOut;
    case 'spring':
      return const _Spring();
  }
  final steps = RegExp(r'^steps\((\d+)\)$').firstMatch(s);
  if (steps != null) return _Steps(int.parse(steps.group(1)!).clamp(1, 100));
  final cub = RegExp(r'^cubic(?:-bezier)?\(([^)]*)\)$').firstMatch(s);
  if (cub != null) {
    final n = cub.group(1)!.split(',').map((x) => double.tryParse(x.trim()) ?? 0).toList();
    if (n.length == 4) return Cubic(n[0].clamp(0, 1), n[1], n[2].clamp(0, 1), n[3]);
  }
  return fallback;
}

class _Steps extends Curve {
  final int n;
  const _Steps(this.n);
  @override
  double transformInternal(double t) => (t * n).floorToDouble() / n;
}

/// A damped spring that overshoots a little and settles.
class _Spring extends Curve {
  const _Spring();
  @override
  double transformInternal(double t) => 1 - math.exp(-6 * t) * math.cos(9 * t);
}
