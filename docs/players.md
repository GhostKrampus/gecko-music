# Gecko players: the format reference

A **player** is the Now Playing screen. The official ones (Signal, Aurora,
Turntable) install from the Store, and anyone can make their own as a `.gko`
package. A player is
plain JSON plus optional pictures, fonts and AGSL shaders: no code runs, so a
player can't break playback or read your files.

This page covers format `gecko.player/1`. The official players in
`packages/players/` use most of it and are the best place to start.

## Contents

1. [Package layout](#package-layout)
2. [Trying a player on your phone](#trying-a-player-on-your-phone)
3. [player.json](#playerjson)
4. [Blocks and layout](#blocks-and-layout)
5. [Styles, classes and components](#styles-classes-and-components)
6. [Values: colours, sizes, templates, expressions](#values)
7. [Names you can read](#names-you-can-read)
8. [Block reference](#block-reference)
9. [Actions](#actions)
10. [Motion](#motion)
11. [Shaders](#shaders)
12. [Settings and variants](#settings-and-variants)
13. [Landscape and small screens](#landscape-and-small-screens)
14. [Limits and errors](#limits-and-errors)

## Package layout

```
my-player/
  gko.json          the package manifest
  player.json       the player
  images/…          pictures (png, jpg, webp)
  shaders/…         .agsl shaders
  fonts/…           .ttf / .otf fonts
```

`gko.json`:

```json
{
  "gko": 1,
  "id": "com.you.my-player",
  "name": "My Player",
  "version": "1.0.0",
  "api": "gko:host@0.1",
  "capabilities": ["ui.player"],
  "player": "player.json"
}
```

`id` is lower case, dotted, and unique to you. `player` defaults to
`player.json`. Paths inside a package are relative and can't leave the
folder.

## Trying a player on your phone

1. Copy your folder to `Android/data/app.gecko/files/players/<name>/` (over
   USB, `adb push`, or a file manager). The Players screen shows the exact
   path.
2. Open **Players**, turn on **Authoring mode**, and open your player.
3. Edit and save on your computer, then copy again: in authoring mode the
   player reloads within a second of a file changing, and mistakes appear as
   a red note instead of a blank screen.

`adb push my-player /sdcard/Android/data/app.gecko/files/players/` in a loop
(or your editor's on-save hook) gives you live editing.

## player.json

```json
{
  "format": "gecko.player/1",
  "name": "My Player",
  "author": "You",
  "description": "One line about it.",
  "colors": { "background": "#0B0D0C", "accent": "$coverVibrant" },
  "fonts": { "display": "fonts/MyFont-Bold.ttf" },
  "settings": [ … ],
  "variants": [ … ],
  "styles": { … },
  "keyframes": { … },
  "components": { … },
  "background": { …block… },
  "root": { …block… }
}
```

Only `format` and `root` are required.

- **root** is the screen, laid out top to bottom inside the phone's safe area.
  Put `"safeArea": false` on it to draw under the status bar.
- **background** is drawn full screen behind `root` (a blurred cover, a
  shader, a picture).
- **colors** names your palette. A colour can refer to another
  (`"panel": "$background@0.8"`) and to the live cover colours.
- **fonts** maps a name to a font file. Use the name in `"font"`.

## Blocks and layout

Every block is an object with a `type`. Groups have `children`.

```json
{ "type": "column", "gap": 16, "padding": 20, "children": [
  { "type": "cover", "flex": 1 },
  { "type": "title" },
  { "type": "row", "justify": "between", "children": [
    { "type": "button", "action": "previous" },
    { "type": "button", "action": "playPause", "size": 72 },
    { "type": "button", "action": "next" }
  ] }
] }
```

| Group | What it does |
|---|---|
| `column` | Children top to bottom. |
| `row` | Children left to right. |
| `box` | A column meant to be a panel (same as `column`). |
| `stack` | Children on top of each other. |
| `scroll` | A scrolling column (`"direction": "row"` for sideways). |

Group fields:

| Field | Values |
|---|---|
| `gap` | Space between children. Default 12. |
| `justify` | Main axis: `start`, `center`, `end`, `between`, `around`, `evenly`. |
| `align` | Cross axis: `start`, `center`, `end`, `stretch`. In a stack: `center`, `top`, `bottom start`… |
| `expand` | Stack only: children fill it. |

Sharing room:

- `"flex": n` (or `"grow": true` for 1) makes a block take a share of the
  space left in its column or row. A `flex` cover is the usual way to make the
  cover as big as the screen allows.
- Words (`text`, `title`, `quality`…) in a row shrink with an ellipsis rather
  than overflow. To centre a word between two buttons, use
  `"justify": "between"` on the row.
- `{ "type": "space", "size": 24 }` is a fixed gap; `{ "type": "space",
  "grow": true }` pushes its neighbours apart.

In a **stack**, place a child with `align`, or pin it with `left`, `top`,
`right`, `bottom` (numbers), or fill it with `"inset": true`.

Fields every block has:

| Field | Values |
|---|---|
| `when` | Condition; the block is left out when false. |
| `width`, `height` | Number, `"50%"`, `"40vw"`, `"30vh"`, `"fill"`. |
| `aspect` | `1`, `"16:9"`. The block keeps this shape, centred in its room. |
| `minWidth`, `maxWidth`, `minHeight`, `maxHeight` | Numbers. |
| `padding`, `margin` | `16`, `[v, h]`, `[top, right, bottom, left]` or `{"x": 8, "top": 4}`. |
| `background` | A colour, a gradient or a picture (below). |
| `corner` | Radius, or `[tl, tr, br, bl]`. |
| `border`, `borderColor` | Width and colour of an outline. |
| `shadow` | `true`, or `{ "blur": 30, "y": 14, "x": 0, "spread": 0, "color": "#000@0.4" }`. |
| `glass` | Frosted glass: `true`, a blur amount, or `{ "blur": 30, "tint": "#fff@0.1" }`. |
| `clip` | Clip children to the corners. |
| `tap`, `longPress` | An [action](#actions). |
| `class`, `id` | For [styles](#styles-classes-and-components). |
| motion fields | See [Motion](#motion). |

`background` can be:

```json
"background": "$panel"
"background": { "colors": ["#1b1d1c", "#0b0d0c"], "angle": 180 }
"background": { "colors": ["$accent@0.4", "#0000"], "type": "radial", "center": "top", "radius": 1.2 }
"background": { "colors": ["#f00", "#0f0", "#00f", "#f00"], "type": "sweep", "stops": [0, 0.3, 0.6, 1] }
"background": { "cover": true, "blur": 80, "dim": 0.5 }
"background": { "cover": "next", "blur": 20 }
"background": { "image": "images/paper.jpg", "dim": 0.2 }
```

## Styles, classes and components

`styles` sets fields for many blocks at once. A block's fields are merged in
this order, later wins:

1. the rule for its type (`"text": {…}`)
2. the rules for each of its classes (`".card": {…}`), in order
3. the rule for its id (`"#play": {…}`)
4. its own fields

```json
"styles": {
  "button": { "color": "$ink" },
  ".card": { "background": "$panel", "corner": 14, "padding": 12 },
  ".title": [ { "size": 28 }, { "when": "landscape", "size": 20 } ]
}
```

A rule can be a list; items with `when` apply only while it holds. Classes
can be templates, so `"class": "card {setting.size}"` picks `.card` and
`.big` when the `size` setting is `big`.

`components` are reusable blocks:

```json
"components": {
  "chip": { "type": "quality", "background": "$panel", "corner": 12, "padding": [6, 10] }
},
"root": { "type": "row", "children": [ { "type": "use", "component": "chip", "color": "$accent" } ] }
```

A `use` block's own fields go on top of the component's. Variants can swap a
component for a different one, which is how the Aurora "Liquid cover" variant
replaces the cover with a shader.

## Values

### Colours

| Form | Example |
|---|---|
| Hex | `#fff`, `#C8F25A`, `#C8F25A80` (last pair is alpha) |
| Palette or live colour | `$accent`, `$panel` |
| With alpha | `$ink@0.5`, `#000@0.3` |
| Fallbacks | `$cover|#202020` |
| Names | `white`, `black`, `none`, `transparent` |

Live colours, always there: `ink`, `inkSoft`, `inkFaint`, `accent`,
`cover` (the cover's average colour), `coverDark`, `coverLight`,
`coverVibrant`, `coverAlt` (a second vivid colour, another hue), `surface`, `background`, `good`, `warn`. Define the same name
in `colors` to replace one.

### Sizes

Numbers are logical pixels. Strings: `"50%"` of the parent, `"40vw"` /
`"30vh"` of the screen, `"fill"`.

### Text templates

Any text can hold `{name}` placeholders and `{=expression}`:

```json
{ "type": "text", "text": "{artist}{=album ? ' · ' + album : ''}" }
{ "type": "text", "text": "{out.rate} kHz · {path}" }
{ "type": "text", "text": "Peak {=round(db(max(peakL, peakR)))} dBFS" }
```

Text that reads a clock (levels, time) redraws every frame by itself. `{{`
writes a brace.

### Expressions

Conditions (`when`, `while`, states) and `=` fields use a small expression
language:

| | |
|---|---|
| Logic | `&&`, `||`, `!`, `a ? b : c` |
| Compare | `==` (or `=`), `!=`, `<`, `>`, `<=`, `>=` |
| Maths | `+ - * / %`, `+` joins text |
| Literals | `1.5`, `'text'`, `"text"`, `true`, `false`, `pi` |
| Functions | `sin cos abs min max clamp(x,lo,hi) mix(a,b,t) step(edge,x) smooth(a,b,x) floor ceil round sqrt pow fract db(level)` |

Any field can be `"=expression"`. Most are worked out when something changes
(a new song, a setting, play/pause). The pose fields (`x`, `y`, `scale`,
`scaleX`, `scaleY`, `rotate`, `rotateX`, `rotateY`, `opacity`, `blur`) and
shader `uniforms` are worked out on **every frame**, so they can follow the
music:

```json
{ "type": "cover", "scale": "=1 + bass * 0.08", "blur": "=paused ? 6 : 0" }
```

## Names you can read

**Facts** (change now and then): `playing`, `paused`, `shuffle`, `repeat`,
`repeatOne`, `repeatAll`, `hasSong`, `hasNext`, `hasPrev`, `landscape`,
`portrait`, `bitPerfect`, `hires`, `lossless`, `dsd`, `dop`, `variant`,
`setting.<id>`.

**Song**: `title`, `artist`, `album`, `quality` ("FLAC 24/96"),
`song.codec`, `song.rate` (kHz), `song.bits`, `song.dsd` ("DSD128"),
`song.duration`; the same under `next.` and `prev.`.

**Output**: `signal` ("FLAC 24/96 · 96 kHz · USB · bit-perfect"), `path`
("bit-perfect" or "mixer"), `out.rate`, `out.format`, `out.route`,
`out.device`, `out.dsd`, `out.bitPerfect`, `out.reason`, `out.buffer`,
`out.underruns`, `out.sourceRate`, `out.sourceBits`.

**Clocks** (every frame): `time` (seconds since the player opened),
`playTime` (only advances while playing), `progress` (0-1), `position`,
`duration` (seconds), `elapsed`, `remaining`, `length` (text).

**Levels** (every frame, 0-1, smoothed like a meter): `level`, `bass`,
`mid`, `treble`, `peakL`, `peakR`, `rmsL`, `rmsR`. These are measured from
the audio actually going to your DAC, after any conversion, without
touching it: bit-perfect stays bit-perfect. They read 0 while paused and for
DSD sent as DoP.

## Block reference

### Words

| Block | Shows | Fields |
|---|---|---|
| `title` | `{title}` | |
| `artist` | `{artist}` | |
| `album` | `{album}` | |
| `text` | `text` | |
| `time` | the playhead | `show`: `elapsed`, `remaining`, `length`, `both` |
| `quality` | `{quality}`, or `{signal}` with `"show": "signal"` | `style` (`chip`, `text`), `hiresColor`, `dot` (green dot when bit-perfect), `dotColor`, `upper` |

Word fields: `text`, `size`, `weight` (`100`-`900` or `light`, `bold`…),
`color`, `font`, `italic`, `spacing` (letter spacing), `lineHeight`, `lines`,
`textAlign`, `upper`, `tabular`, `textShadow` (`true` or `{ "blur", "color" }`),
`marquee` (scroll sideways when too long).

### Pictures and shapes

| Block | Fields |
|---|---|
| `cover` | `source` (`current`, `next`, `prev`), `size` (share of the width, default 0.82), `width`, `height`, `aspect`, `corner`, `shape: circle`, `fit` (`cover`, `contain`), `shadow` (on by default), `spin` (`true` or a speed), `frame` (a picture drawn over it) |
| `image` | `src` (a package path, or `{cover}`, `{nextCover}`, `{prevCover}`), `fallback`, `fit` (`cover`, `contain`, `fill`, `none`), `tint`, `corner` |
| `shape` | `shape` (`rect`, `circle`, `pill`, `line`, `ring`), `fill` (colour or gradient), `stroke`, `strokeColor`, `size`, `corner` |
| `path` | `d` (SVG path data), `viewBox` (default `0 0 24 24`), `size`/`height`/`width`, `fill`, `stroke`, `strokeColor` |
| `icon` | `icon` (see below), or `image`, `size`, `color`, `tint` |

Icons: `play pause next previous shuffle repeat repeatOne like liked lyrics
queue more moreVert close down up back tune cast speaker headphones usb
bluetooth volume hd equalizer wave album artist timer search menu settings
share star bolt check forward10 replay10 music radio vinyl`.

### Controls

| Block | Fields |
|---|---|
| `button` | `action`, `icon`, `iconOn`, `image`, `imageOn`, `text`, `size` (default 48), `iconSize`, `color`, `activeColor`, `background`, `activeBackground`, `active` (condition), `corner` (round when left out), `children` (any content), `direction`, `label` (for screen readers) |
| `controls` | Previous, play/pause, next in one block. `size`, `gap`, `color`, `playBackground`, `playColor`, `style: plain`, `extras` (adds shuffle and repeat) |
| `progress` | `style` (`line`, `thick`, `pill`, `wave`), `thickness`, `color`, `track`, `thumb`, `thumbColor`, `seek` (tap and drag, on by default), `times`, `timeColor`, `timeSize`, `timeFont`, `right` (`length` or `remaining`) |
| `queue` | Upcoming songs. `limit`, `coverSize`, `coverCorner`, `numbers`, `quality`, `gap`, `empty` (text when nothing is next), `subColor` |

A button is "on" for play/pause while playing, for `shuffle` and `repeat`
while they're on, for `toggle:<setting>` while the setting is on, or by its
own `active` condition. Shuffle and repeat buttons dim while off unless you
give an `activeColor`.

### Meters

| Block | Fields |
|---|---|
| `meter` | `style` (`bar`, `segments`, `vu`), `channel` (`both`, `left`, `right`, `mono`), `measure` (`peak` or `rms`), `floor` (dB, default -48), `color`, `hotColor` (above -3 dBFS), `track`, `labelColor`, `scale` |
| `spectrum` | `style` (`bars`, `mirror`, `dots`, `wave`, `line`, `ring`), `count`, `color`, `color2` (gradient across bars), `fill` (bar width share), `round`, `gain` |
| `lyrics` | `size`, `weight`, `color`, `dim`, `align`, `glow`, `blur`, `anchor`, `lead`, `seek`, `lines`, `empty` (see [lyrics.md](lyrics.md)) |

`vu` is a classic needle meter with 0 VU at -18 dBFS RMS. Bars and segments
show peaks with a peak-hold mark. `spectrum` spreads the bass, mid and treble
levels across its bars; it is a visualizer, not an analyser.

### Glass and shaders

| Block | Fields |
|---|---|
| `blur` | Blurs whatever is behind it: `blur`, `tint`, `corner` |
| `shader` | See [Shaders](#shaders) |

## Actions

Buttons (`action`) and any block (`tap`, `longPress`) can run:

| Action | Does |
|---|---|
| `playPause`, `play`, `pause` | |
| `next`, `previous` | |
| `forward`, `forward:30` | Skip ahead 10 (or n) seconds |
| `back`, `back:30` | Skip back |
| `seek:0.5` | Jump to a point (0-1) |
| `shuffle`, `repeat` | Toggle shuffle; cycle repeat off, all, one |
| `close` | Leave the player |
| `customise` | Open the customise sheet |
| `set:<setting>=<value>` | Change a setting |
| `toggle:<setting>` | Flip a toggle setting |
| `cycle:<setting>` | Next option of a select |
| `event:<name>` | Fire an event for `on` animations |

## Motion

Any block can move. All motion is drawn on the block's own layer, so even a
busy player never rebuilds the screen to animate.

### Pose

`x`, `y` (pixels), `scale`, `scaleX`, `scaleY`, `rotate`, `rotateX`,
`rotateY` (degrees), `opacity` (0-1), `blur` (pixels), plus `origin`
(`center`, `top left`, `bottom`…) or `originX`/`originY` (0-1), and
`perspective` for 3D turns. Each can be a number or a live `"=expression"`.

### Loops: `animate`

```json
"animate": "float"
"animate": "spin 8s"
"animate": [ "breathe", { "preset": "beat", "amount": 0.4, "while": "playing" } ]
"animate": { "keyframes": "wobble", "duration": 1200, "repeat": "pingpong", "easing": "easeInOut" }
"animate": { "keyframes": [ { "at": 0, "y": 0 }, { "at": 1, "y": -10 } ], "clock": "bass" }
```

Presets: `float`, `sway`, `breathe`, `pulse`, `spin`, `shake`, `drift`,
`wobble`, `bounce`, `beat` (follows the bass), `glow` (opacity follows the
level).

Fields: `preset` or `keyframes`, `duration` (ms; or `"8s"` in the short
form), `delay`, `repeat` (`loop`, `pingpong`, `once`), `easing`, `amount`
(scales a preset), `while` (runs only while true) and `clock`:

| clock | Drives it with |
|---|---|
| `time` | wall time (default) |
| `playTime` | time that stops while paused (records!) |
| `progress` | the song's progress |
| `level`, `bass`, `mid`, `treble` | the level itself is the phase: 0 is the first keyframe, 1 the last |

### Entrances: `enter`

```json
"enter": "rise"
"enter": "fade 900ms onSong"
"enter": { "preset": "pop", "delay": 120, "onSong": true }
```

Presets: `fade`, `rise`, `drop`, `zoom`, `pop`, `slideStart`, `slideEnd`,
`blurIn`, `flip`. With `onSong` it plays again for every new song.

### Events: `on`

```json
"on": { "tap": "pulse 300ms", "songChange": "wobble", "play": { "keyframes": "kick", "duration": 400 } }
```

Events: `tap` (this block), `songChange`, `play`, `pause`, and anything you
fire with `event:<name>`.

### States: `states`

A state eases the block into a pose while its condition holds, and back out
when it stops:

```json
"states": [
  { "when": "paused", "scale": 0.92, "opacity": 0.8, "transition": "spring" },
  { "when": "bass > 0.7", "rotate": 2, "transition": 120 }
]
```

`transition` is milliseconds, `"spring"`, or `{ "duration": 500, "easing":
"back" }`, and can be set for the whole block with `"transition"`.

Offsets add up and scales multiply, so loops, states, entrances and events
combine.

### Keyframes

Define named keyframes in `keyframes` (or inline):

```json
"keyframes": {
  "kick": { "0%": { "scale": 1 }, "30%": { "scale": 0.86 }, "100%": { "scale": 1, "easing": "back" } },
  "orbit": [ { "x": 0, "y": 0 }, { "x": 10, "y": -6 }, { "x": 0, "y": 0 } ]
}
```

A list without `at` is spread evenly. `easing` on a keyframe is the easing
into it.

Easings: `linear`, `ease`, `easeIn`, `easeOut`, `easeInOut`, `back`,
`anticipate`, `bounce`, `elastic`, `spring`, `steps(n)`,
`cubic(a, b, c, d)`.

## Shaders

A `shader` block draws an AGSL shader (Android's shading language, close to
GLSL) from your package. It's compiled on the phone, so it needs Android 13
or newer; older phones show the `fallback` colour. In authoring mode a
compile error is shown on the block.

```json
{ "type": "shader", "shader": "shaders/aurora.agsl", "inset": true, "fallback": "$coverDark",
  "uniforms": { "intensity": "setting.intensity", "tint": "$accent", "wobble": "=bass * 2" },
  "images": { "paper": "images/paper.png" } }
```

```glsl
uniform float2 size;     // the block in pixels
uniform float time;      // seconds
uniform float bass;
uniform half4 accent;

half4 main(float2 p) {
    float2 uv = p / size;
    return half4(accent.rgb * (0.5 + 0.5 * sin(uv.x * 10.0 + time)) * (0.6 + bass), 1.0);
}
```

Declare any of these and they're filled in for you: `size`, `time`,
`progress`, `level`, `bass`, `mid`, `treble`, `peak` (float2, L/R), `rms`
(float2), `playing`, `position`, `duration`, `playTime`, and the colours
`accent`, `ink`, `cover`, `coverDark`, `coverLight`, `coverVibrant`, `coverAlt`,
`background` (half4/float4 RGBA, 0-1).

Your own uniforms come from `uniforms`: a number, a list, a colour, a
setting name or a live `=expression`. Up to float4; `int` uniforms work too.

`uniform shader cover;` gets the album art, and `uniform float2 coverSize;`
its size in pixels (`cover.eval(uv * coverSize)` samples it). Other
`uniform shader x;` inputs come from `images` (a package picture, `{cover}`
or `{nextCover}`); each gets an `xSize` uniform too.

## Settings and variants

**Settings** appear in the customise sheet and can be read anywhere as
`setting.<id>`.

```json
"settings": [
  { "id": "layout", "type": "select", "label": "Show", "default": "cover",
    "options": [ { "value": "cover", "label": "Cover" }, { "value": "meters", "label": "Meters" } ] },
  { "id": "glow", "type": "toggle", "label": "Glow", "default": true },
  { "id": "speed", "type": "slider", "label": "Speed", "min": 0, "max": 2, "step": 0.1, "default": 1 },
  { "id": "tint", "type": "color", "label": "Tint", "default": "#C8F25A", "options": ["#C8F25A", "#FFB454", "#8FD3FF"] }
]
```

- `select` options can carry `colors` and `styles`, applied while that option
  is chosen: a theme switch needs no conditions at all.
- A `color` setting is also a palette colour of the same name (`$tint`).
- `group` puts settings under a heading; `when` hides a setting unless its
  condition holds (for example only in one variant).

**Variants** are whole alternative looks, chosen under "Style":

```json
"variants": [
  { "id": "minimal", "label": "Minimal",
    "colors": { … }, "styles": { … }, "keyframes": { … }, "components": { … },
    "root": { … }, "background": { … } }
]
```

Everything in a variant is laid over the base; `root` and `background`
replace them if given.

## Landscape and small screens

Use `when: "landscape"` / `"portrait"` to give each its own layout, sharing
pieces through components (Aurora and Turntable do this). Give the cover (or
your main picture) `"flex": 1` so it shrinks to whatever room is left, and
check your player on a small phone: in authoring mode, overflowing blocks
show the usual yellow and black stripes.

## Limits and errors

| Limit | |
|---|---|
| player.json | 2 MB |
| Blocks | 5,000 |
| Nesting | 40 deep |
| A shader | 64 KB |
| Settings | 40 |
| Variants | 16 |

When a player loads, Gecko builds it with every variant and reports the
first real mistake with where it is (`root.children[2].when: Expected ")"`).
Unknown block types are skipped with a warning, so a player made for a newer
Gecko still opens on an older one.
