// SVG path data (`d`) to a Flutter Path: M L H V C S Q T A Z, absolute and
// relative.

import 'dart:ui';

Path? parseSvgPath(String d) {
  final tokens = RegExp(r'[MmLlHhVvCcSsQqTtAaZz]|[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?').allMatches(d).map((m) => m.group(0)!).toList();
  if (tokens.isEmpty) return null;
  final p = Path();
  var i = 0;
  var cmd = '';
  double x = 0, y = 0, sx = 0, sy = 0;
  double? cx, cy; // last control point, for S and T
  bool isCmd(String t) => RegExp(r'^[A-Za-z]$').hasMatch(t);
  double n() {
    if (i >= tokens.length || isCmd(tokens[i])) throw const FormatException('missing number');
    return double.parse(tokens[i++]);
  }

  try {
    while (i < tokens.length) {
      if (isCmd(tokens[i])) {
        cmd = tokens[i++];
      } else if (cmd.isEmpty) {
        // Numbers with no command: ignore the rest.
        return i == 0 ? null : p;
      }
      final rel = cmd == cmd.toLowerCase();
      final ox = rel ? x : 0.0, oy = rel ? y : 0.0;
      switch (cmd.toUpperCase()) {
        case 'M':
          x = ox + n();
          y = oy + n();
          p.moveTo(x, y);
          sx = x;
          sy = y;
          cx = null;
          // Further pairs are line-tos.
          cmd = rel ? 'l' : 'L';
        case 'L':
          x = ox + n();
          y = oy + n();
          p.lineTo(x, y);
          cx = null;
        case 'H':
          x = ox + n();
          p.lineTo(x, y);
          cx = null;
        case 'V':
          y = oy + n();
          p.lineTo(x, y);
          cx = null;
        case 'C':
          final x1 = ox + n(), y1 = oy + n(), x2 = ox + n(), y2 = oy + n();
          x = ox + n();
          y = oy + n();
          p.cubicTo(x1, y1, x2, y2, x, y);
          cx = x2;
          cy = y2;
        case 'S':
          final x1 = cx == null ? x : 2 * x - cx, y1 = cy == null || cx == null ? y : 2 * y - cy;
          final x2 = ox + n(), y2 = oy + n();
          x = ox + n();
          y = oy + n();
          p.cubicTo(x1, y1, x2, y2, x, y);
          cx = x2;
          cy = y2;
        case 'Q':
          final x1 = ox + n(), y1 = oy + n();
          x = ox + n();
          y = oy + n();
          p.quadraticBezierTo(x1, y1, x, y);
          cx = x1;
          cy = y1;
        case 'T':
          final x1 = cx == null ? x : 2 * x - cx, y1 = cy == null || cx == null ? y : 2 * y - cy;
          x = ox + n();
          y = oy + n();
          p.quadraticBezierTo(x1, y1, x, y);
          cx = x1;
          cy = y1;
        case 'A':
          final rx = n(), ry = n(), rot = n(), large = n() != 0, sweep = n() != 0;
          x = ox + n();
          y = oy + n();
          p.arcToPoint(Offset(x, y), radius: Radius.elliptical(rx.abs(), ry.abs()), rotation: rot, largeArc: large, clockwise: sweep);
          cx = null;
        case 'Z':
          p.close();
          x = sx;
          y = sy;
          cx = null;
          cmd = '';
        default:
          return null;
      }
    }
  } on FormatException {
    return p;
  }
  return p;
}
