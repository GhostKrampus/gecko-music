# Gecko widgets: the home-screen widget SDK

Gecko's home-screen widgets are `.gko` packages. Anyone can make one: a
cassette, a record, a VU meter, a poster, a pixel-art boombox. A widget is a
JSON file of blocks, the same blocks as [players](players.md), so if you
have made a player you already know most of this.

You add the **Gecko** widget to your home screen, then pick which design it
shows (and customise it). Every widget on the home screen can show a
different design.

## Contents

- [How it works](#how-it-works)
- [Your first widget in five minutes](#your-first-widget-in-five-minutes)
- [Package layout](#package-layout)
- [widget.json](#widgetjson)
- [Size and canvas](#size-and-canvas)
- [Animation: frames and phase](#animation-frames-and-phase)
- [Taps](#taps)
- [The progress bar](#the-progress-bar)
- [Names you can read](#names-you-can-read)
- [Settings](#settings)
- [Fonts and pictures](#fonts-and-pictures)
- [What works differently from players](#what-works-differently-from-players)
- [Previewing on a computer](#previewing-on-a-computer)
- [Trying it on your phone](#trying-it-on-your-phone)
- [Publishing](#publishing)
- [Limits](#limits)
- [Editor support](#editor-support)
- [Examples](#examples)

## How it works

Android launchers can only show pictures and a few simple views, so Gecko
draws your widget for them:

1. When the song, play/pause, shuffle or repeat changes (and every two
   minutes while playing), Gecko lays your blocks out at the widget's real
   size and takes a picture of it.
2. If your widget moves (see [frames](#animation-frames-and-phase)), Gecko
   takes one picture per frame and the launcher flips through them, like a
   flipbook. The launcher stops flipping when the screen is off.
3. Gecko notes where your buttons are and lays invisible tap areas exactly
   over them, and lays a real progress bar over yours so it moves between
   pictures (Android 12 and newer; on older phones a tap opens Gecko).

So a widget is a still picture, or a short loop that repeats. It can't
react to every beat, but it can do a great deal: spinning reels, a winding
tape, a turning record, a blinking light, bars that dance.

## Your first widget in five minutes

```
gko new widget my-widget com.you.my-widget "My Widget"
scripts/widget-preview.sh my-widget
```

`gko new widget` writes a working starter (`sdk/widgets/template/`): the
cover, the song, a progress bar, three buttons and bars that dance while it
plays. `widget-preview.sh` draws it as a phone would, for playing, paused
and nothing playing, into `my-widget/preview/`. Change `widget.json`, run it
again, and when you like it, [copy it to your phone](#trying-it-on-your-phone).

## Package layout

```
my-widget/
  gko.json          the package manifest
  widget.json       the widget
  images/…          pictures (png, jpg, webp)
  fonts/…           .ttf / .otf fonts
```

`gko.json`:

```json
{
  "gko": 1,
  "id": "com.you.my-widget",
  "name": "My Widget",
  "version": "1.0.0",
  "api": "gko:host@0.1",
  "description": "What it looks like, in one sentence.",
  "capabilities": ["ui.widget"],
  "widget": "widget.json",
  "author": "You"
}
```

`id` is lower case, dotted and yours. `widget` defaults to `widget.json`.
Paths inside a package are relative and can't leave the folder.

## widget.json

```json
{
  "format": "gecko.widget/1",
  "name": "Tiny",
  "size": { "width": 2, "height": 1 },
  "frames": { "count": 8, "interval": 90, "when": "playing" },
  "colors": { "ink": "#fff", "card": "#111" },
  "root": { "type": "row", "padding": 12, "gap": 10, "background": "$card", "corner": 22, "tap": "open",
    "children": [
      { "type": "cover", "width": 40, "height": 40, "corner": 10, "rotate": "=playing ? phase * 360 : 0" },
      { "type": "text", "text": "{title}", "grow": true, "color": "$ink" },
      { "type": "button", "action": "playPause", "icon": "=playing ? 'pause' : 'play'", "color": "$ink" }
    ] }
}
```

Fields:

| Field | What it is |
|---|---|
| `format` | Always `"gecko.widget/1"`. |
| `name`, `author`, `description` | Shown in the widget picker. |
| `size` | Home-screen cells: `width`, `height` (what it takes when added, default 4×2) and `minWidth`, `minHeight` (the smallest it can be resized to). |
| `frames` | [Animation](#animation-frames-and-phase): `count`, `interval`, `when`. |
| `canvas` | `[width, height]`: design at a fixed size, scaled to fit. See [Size and canvas](#size-and-canvas). |
| `root` | The widget's blocks. |
| `background` | Blocks drawn behind `root`, filling the widget. |
| `colors`, `fonts`, `styles`, `components`, `keyframes`, `settings`, `variants` | Exactly as in [players](players.md#playerjson). |

Every block, value, colour, expression, style and component works as in
the [player reference](players.md#blocks-and-layout). This page covers what
is different for widgets.

## Size and canvas

A widget's size depends on the phone, the launcher's grid and how the user
resized it. Two ways to deal with that:

**Fluid** (no `canvas`): lay out with rows, columns, `grow` and `flex`, like
a player, so it fits any size. `w` and `h` (the widget's size in dp) let you
change the layout by size:

```json
{ "type": "cover", "height": "fill", "aspect": 1, "when": "w > h * 1.6" }
```

**Canvas**: say `"canvas": [340, 200]` and design at exactly that size, with
`left`/`top` placing every part. Gecko scales the whole picture to fit the
widget and centres it, keeping its shape. Best for objects (a cassette, a
radio, a Game Boy) where every part has its place. A canvas widget has
transparent space around it when the widget's shape differs; put a
`background` on `root` only inside the canvas.

Roughly, one home-screen cell is 70-90 dp wide and 90-110 dp high.
`widget-preview.sh` draws your default and smallest sizes; give
`WIDGET_SIZES=320x150,180x180` for others.

## Animation: frames and phase

```json
"frames": { "count": 6, "interval": 90, "when": "playing" }
```

Gecko draws `count` pictures (at most 16), and the launcher shows them
`interval` ms apart (30 to 10 000), around and around, for as long as `when`
holds (default `playing`). When `when` doesn't hold, the widget is one still
picture: a paused widget costs nothing.

While drawing frame *n*, these names tell you where you are:

| Name | Value |
|---|---|
| `phase` | 0 at the first frame, rising to just under 1 at the last (`frame / frames`). |
| `frame` | 0, 1, 2 … `frames - 1`. |
| `frames` | The frame count. |
| `loop` | Seconds the loop takes (`frames × interval / 1000`). |

Drive motion with `phase`, and make it end where it began, so the loop has
no seam:

```json
{ "type": "path", "d": "…six teeth…", "rotate": "=phase * -60" }
```

A hub with six teeth looks the same every 60°, so turning 60° over the loop
looks like it turns forever, with only 6 frames. Some patterns:

| Motion | Expression | Frames |
|---|---|---|
| Turn something with *n*-fold symmetry | `"rotate": "=phase * 360 / n"` | 4-8 |
| Turn something with no symmetry (a cover) | `"rotate": "=phase * 360"` | 12-16 |
| Pulse | `"opacity": "=0.6 + 0.4 * (0.5 + 0.5 * cos(phase * 2 * pi))"` | 6-10 |
| Bars, each offset | `"height": "=6 + 14 * (0.5 + 0.5 * sin((phase + 0.2) * 2 * pi))"` | 8 |
| Blink | `"opacity": "=frame < frames / 2 ? 1 : 0.2"` | 2 |
| Slide and come back | `"x": "=sin(phase * 2 * pi) * 6"` | 8 |

`time` and `playTime` run once round the loop with `phase` (from 0 to
`loop` seconds), so an `animate` loop whose duration fits the loop a whole
number of times (`"animate": "spin 540ms"` with 6 frames of 90 ms) also
loops cleanly; others jump at the seam. `enter` shows blocks already in
place, `states` show their end pose, and `on` (events) doesn't run: nothing
ticks between pictures.

Fewer, slower frames save battery: 6 frames at 90 ms looks smooth for
spinning things.

## Taps

Any block with `tap`, and every `button` with an `action`, becomes a tap
area on Android 12 and newer, placed exactly over it. Up to 12 per widget;
smaller areas sit on top of larger ones, so a button inside a tappable card
works.

| Action | Does |
|---|---|
| `playPause`, `play`, `pause` | Through the media session, so playback keeps going with Gecko closed. |
| `next`, `previous` | |
| `shuffle`, `repeat` | Toggle shuffle; cycle repeat off, all, one. |
| `forward`, `forward:30`, `back`, `back:30` | Skip 10 (or n) seconds. |
| `seek:0.5` | Jump to a point (0-1). |
| `open` | Open Gecko. Anything else also opens Gecko. |
| `customise` | Open this widget's setup screen. |

On phones before Android 12, launchers can't place tap areas: a tap anywhere
opens Gecko.

`controls` (previous, play, next in one block) draws fine but is one area:
use three `button`s on a widget.

## The progress bar

Put a `progress` block where the bar goes:

```json
{ "type": "progress", "thickness": 4, "color": "$ink", "track": "$ink@0.2", "thumb": false }
```

On Android 12 and newer, Gecko leaves it out of the picture and lays a real
progress bar over the same place, in your `color` and `track`, so it moves
every few seconds without a new picture. One per widget. Elsewhere it is
drawn in the picture and moves when the widget redraws. `progress`, the
name, is also there for your own drawings (a winding tape, a filling
ring); those move when the widget redraws (song changes, play/pause, and
every two minutes while playing).

## Names you can read

Everything players can read (see [players](players.md#names-you-can-read)):
the song (`title`, `artist`, `album`, `quality`, `song.*`, `next.*`), facts
(`playing`, `paused`, `hasSong`, `shuffle`, `repeat`, `bitPerfect`,
`hires`…), the output (`signal`, `out.*`), `progress`, `position`,
`duration`, `elapsed`, `remaining`, and `setting.<id>`. Plus:

| Name | Value |
|---|---|
| `w`, `h` | The widget's size in dp (the canvas's when it has one). |
| `phase`, `frame`, `frames`, `loop` | See [Animation](#animation-frames-and-phase). |

Levels (`bass`, `level`, `peakL`…) read 0: a picture can't follow the music.
Covers' colours are there as always: `$cover`, `$coverDark`, `$coverLight`,
`$coverVibrant`, `$coverAlt`.

## Settings

Settings work as in [players](players.md#settings-and-variants). The user
sees them in the widget's setup screen (when they add it, or long-press it
and choose reconfigure), with a live preview, and every widget on the home
screen keeps its own choices.

```json
"settings": [
  { "id": "shell", "type": "select", "label": "Shell", "default": "smoke", "options": [
    { "value": "smoke", "label": "Smoke" },
    { "value": "clear", "label": "Clear", "colors": { "shell": "#B9C3CC@0.55" } }
  ] }
]
```

## Fonts and pictures

```json
"fonts": { "mono": "fonts/JetBrainsMono.ttf", "body": "fonts/Inter.ttf" }
```

Then `"font": "mono"` on any text. A font called `body` is used for all text
that doesn't name one. Pictures: `{ "type": "image", "src": "images/grille.png" }`
or `"background": { "image": "images/wood.jpg" }`. Include the font's licence
file in the package.

## What works differently from players

| | On a widget |
|---|---|
| Motion | `phase` (see above). `animate` follows `time` round the loop; `enter` starts finished; `on` doesn't run. |
| Levels, `meter`, `spectrum` | Read 0 / draw at rest. Draw your own bars with `phase`. |
| `shader` (.agsl) | Not drawn. `effect` (`mesh`, `grain`) works. |
| `queue`, `list`, `scroll`, `field` | Don't make sense on a picture: not drawn. |
| `progress` | A real bar on Android 12+ (see above). `seek` drag doesn't apply. |
| `glass`, `blur`, shadows, gradients, pictures, fonts | All work. |
| Text that ticks (`{elapsed}`) | Shows the time when drawn: use the progress bar for live time. |

## Previewing on a computer

```
scripts/widget-preview.sh path/to/my-widget [out-dir]
```

Needs [Flutter](https://flutter.dev) and this repository. For each size and
for playing, paused and nothing playing, it writes:

| File | |
|---|---|
| `<size>-<state>-<n>.png` | Every frame, at 2× (as on a typical phone). |
| `<size>-<state>.gif` | The animation (with Python and Pillow). |
| `<size>-<state>-areas.png` | Frame 0 with tap areas (pink) and the progress bar (green) outlined. |
| `preview.json` | Frame counts, interval, and every area's place and action. |

Options, as environment variables: `WIDGET_SIZES=320x150,180x180` (dp),
`WIDGET_SETTINGS='{"shell":"clear"}'`, `WIDGET_VARIANT=…`,
`WIDGET_COVER=path/to/cover.png`. A mistake in widget.json stops it with the
place it went wrong (`root.children[2].rotate: …`).

## Trying it on your phone

1. Copy your folder to `Android/data/app.gecko/files/widgets/<name>/` (over
   USB, `adb push`, or a file manager).
2. Long-press the home screen, add the **Gecko** widget and pick your design
   (it is marked *yours*). For a widget already there, long-press it and
   reconfigure.
3. Copy again after a change: the widget redraws with your new widget.json
   the next time it draws (change song or press play/pause to see it now).

```
adb push my-widget /sdcard/Android/data/app.gecko/files/widgets/
```

## Publishing

A widget is an ordinary `.gko`: sign it and pack it (see
[packages](packages.md)).

```
gko sign my-widget my.key
gko pack my-widget com.you.my-widget-1.0.0.gko
```

People install a `.gko` file from Gecko's store screen, and widgets from
the official store appear in the widget setup screen's **Get more** list.

## Limits

| | |
|---|---|
| widget.json | 2 MB |
| Blocks | 5 000, nested at most 40 deep |
| Frames | 16 |
| Interval | 30-10 000 ms |
| Tap areas | 12 |
| Size | 1-8 cells each way |
| Canvas | 1-4 000 dp each way |
| Pixels | Gecko draws fewer pixels per dp for big, many-framed widgets so they stay within about 6 million pixels in all. |

## Editor support

`sdk/widgets/widget.schema.json` describes widget.json for editors. In VS
Code, add to your settings:

```json
"json.schemas": [{ "fileMatch": ["**/widget.json"], "url": "./sdk/widgets/widget.schema.json" }]
```

## Examples

The official widgets are in `packages/widgets/`:

| Package | Shows off |
|---|---|
| `cassette` | A canvas design: reels with `phase`, tape packs sized by `progress`, a pulsing light, cover-coloured label, four shells. |
| `vinyl` | A turning cover (12 frames, no symmetry), a tonearm that lifts on pause, a blurred cover backdrop. |
| `glass` | Fluid layout from 1 to 8 cells, the mesh `effect`, a native progress bar, layouts by `w` and `h`. |
| `sdk/widgets/template` | The starter `gko new widget` makes. |
