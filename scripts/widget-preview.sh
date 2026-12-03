#!/usr/bin/env bash
# Draw a home-screen widget package the way a phone will, on your computer.
#
#   scripts/widget-preview.sh <widget-dir> [out-dir]
#
# Writes, for each size (WIDGET_SIZES="320x150,160x160" in dp, or the
# widget's own default and smallest size) and for playing, paused and
# nothing playing:
#
#   <size>-<state>-<n>.png   each animation frame
#   <size>-<state>.gif       the animation (needs python3 with Pillow)
#   <size>-<state>-areas.png frame 0 with tap areas (pink) and the progress
#                            bar (green) outlined (needs Pillow)
#   preview.json             frame counts, interval and areas
#
# Also: WIDGET_SETTINGS='{"shell":"clear"}', WIDGET_VARIANT=…,
# WIDGET_COVER=path/to/cover.png. Needs Flutter (flutter.dev).
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIR="$(cd "${1:?usage: widget-preview.sh <widget-dir> [out-dir]}" && pwd)"
OUT="${2:-$DIR/preview}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
rm -f "$OUT"/*.png "$OUT"/*.gif "$OUT"/preview.json
FLUTTER_ROOT="${FLUTTER_ROOT:-$(dirname "$(dirname "$(command -v flutter)")")}"
export FLUTTER_ROOT WIDGET_DIR="$DIR" WIDGET_OUT="$OUT"
cd "$ROOT/app"
flutter test tool/widget_preview_test.dart --reporter=silent 2>&1 | sed -e 's/^Shell: //' | grep -v -e '^\s*$' -e 'running flutter as root' -e 'superuser privileges' -e '^  /$' -e '📎' || true
[ -f "$OUT/preview.json" ] || { echo "No pictures: see the errors above." >&2; exit 1; }
python3 - "$OUT" <<'PY' 2>/dev/null || echo "(install Pillow for GIFs and area outlines: pip install pillow)"
import json, sys
from PIL import Image, ImageDraw
out = sys.argv[1]
rep = json.load(open(f"{out}/preview.json"))
for p in rep["pictures"]:
    frames = [Image.open(f).convert("RGBA") for f in p["frames"]]
    if len(frames) > 1:
        frames[0].save(f"{out}/{p['name']}.gif", save_all=True, append_images=frames[1:],
                       duration=p["interval"], loop=0, disposal=2)
    im = frames[0].copy()
    d = ImageDraw.Draw(im)
    for z in p["zones"]:
        box = [z["left"] * im.width, z["top"] * im.height,
               (z["left"] + z["width"]) * im.width, (z["top"] + z["height"]) * im.height]
        d.rectangle(box, outline=(80, 240, 160) if z["kind"] == "progress" else (255, 80, 170), width=3)
    im.save(f"{out}/{p['name']}-areas.png")
print("GIFs and area outlines written.")
PY
