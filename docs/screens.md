# Screens and looks

Every main screen of Gecko (Home, Library, albums, artists, search, the
queue, settings, the bottom bar and the mini player) comes from a **screens
package**. The app itself only has a small built-in home for setting up and
for recovery. Swap the package and the whole app changes, the same way a
player package changes Now Playing.

Screens use the player format's engine, so everything in
[players.md](players.md) works here: blocks, styles and classes,
components, expressions and `{templates}`, settings, variants, motion,
shaders and fonts. This page covers only what screens add.

## Packages

| Kind | Capability | File | Official |
| --- | --- | --- | --- |
| Screens | `ui.screens` | `screens.json` (`gecko.screens/1`) | `app.gecko.screens` |
| Look | `ui.look` | `look.json` (`gecko.look/1`) | `app.gecko.look`, `app.gecko.look-oled`, `app.gecko.look-paper` |

A look only holds `colors` (and optionally `fonts`), and they override the
screens' own colours of the same name. So any screens package that uses
the common token names (`background`, `shade`, `panel`, `raised`, `line`,
`ink`, `inkSoft`, `muted`, `accent`, `accent2`, `onAccent`) can be
recoloured by any look. A colour can name a cover colour instead of a hex
value: the official look sets `"accent": "coverVibrant"` and
`"accent2": "coverAlt"`, so the whole app takes its colours from what is
playing.
Choose them in Settings, under Screens and look.

Your own screens or looks go in `Android/data/app.gecko/files/screens/<name>/`
(a folder with `gko.json` and the file), and show up in that picker.

## screens.json

```json
{
  "format": "gecko.screens/1",
  "name": "My Screens",
  "start": "home",
  "colors": { "background": "#0B0D0C", "accent": "#C8F25A" },
  "fonts": { "display": "fonts/Display.ttf", "body": "fonts/Body.ttf" },
  "styles": { ".name": { "size": 15, "weight": 600 } },
  "components": { },
  "settings": [ ],
  "tabs": [ { "screen": "home", "label": "Home", "icon": "home" } ],
  "bottom": { "type": "column", "children": [ ] },
  "screens": {
    "home": { "title": "Home", "root": { "type": "column", "children": [ ] } },
    "album": { "data": "library:{param.id}", "background": { }, "root": { } }
  }
}
```

- `screens`: each screen has a `root` block, an optional `background`
  block drawn behind it, and an optional `data` (see Page data).
  `"bottom": false` hides the bottom block on that screen.
- `tabs`: the screens the bottom bar switches between. Opening a tab
  screen goes back to its top.
- `bottom`: drawn under every screen (unless it opts out): your tab bar
  and mini player. Highlight the current tab with `tab`, for example
  `"color": "=tab == 'home' ? '$accent' : '$muted'"`.
- A body font named `body` is used by every text without a `font`.
- `background` (top level): drawn behind every screen, and it stays put
  while screens change, so a living backdrop doesn't restart on every tap.
  A screen's own `background` covers it.
- `"bottomFloats": true`: the bottom block floats over the screens, which
  scroll under it. A screen's main list (or `scroll`) ends above it by
  itself.
- `"transition"` on a screen: how it arrives when opened, `zoom`
  (default), `slide`, `rise` or `fade`. Tabs always fade through.

## Visual effects

These work in screens and players alike.

### effect

Built-in GPU effects, compiled into the app, so they run on every Android
version (a package's own `.agsl` shaders need Android 13).

```json
{ "type": "effect", "kind": "mesh", "inset": true,
  "colors": ["$accent@0.55", "$accent2@0.42", "#5BE7FF@0.16", "$accent@0.3"],
  "base": "$background", "intensity": 0.8, "speed": 1, "react": 1, "grain": 0.03 }
```

- `mesh`: up to four colour fields drift and fold into each other over
  `base`. A colour's alpha is how strongly it shows. They default to the
  playing cover's colours, and glide to the next cover's when the song
  changes. `react` swells them with the bass; `speed: 0` holds them still.
  `grain` adds film grain so gradients don't band.
- `grain`: moving film grain over whatever is under it (`amount`, 0 to 1).

The mesh is drawn small and stretched smoothly, at up to 30 updates a
second, so it costs almost nothing and the screen above it keeps the
display's full rate (90 or 120 Hz).

**Keep it smooth:** frosted glass (`glass`, and the `blur` block) has to
re-blur everything under it on every frame when that is moving. Over a
living backdrop, use it only where content scrolls underneath (a floating
bar, a top bar) and give cards a plain translucent `background` instead.

### Shared-element flights

`"hero": "album-{item.id}"` on any block: when a screen opens with a block
of the same `hero` name, the block flies from where it was to where it
lands (an album cover from the grid into the album page, for example).
Names must be unique on a screen.

### Scrolling

`scroll` is how far the screen's main list has scrolled, in pixels. Use it
in any pose field to make headers move with the page:

```json
{ "type": "cover", "source": "page",
  "y": "=scroll * 0.45", "scale": "=max(0.72, 1 - scroll / 900)", "opacity": "=clamp(1 - scroll / 360, 0, 1)" }
```

### Press and arrival

- Tappable blocks in screens shrink slightly while pressed and spring
  back. Set `"press": 0.9` for more, or `"press": false` for none.
  `"haptic": true` adds a tick on tap.
- `"stagger": 40` on a `list`: the first rows arrive one after another,
  40 ms apart, when the list first shows.

### Gradient text

```json
{ "type": "text", "text": "{greeting}",
  "gradient": { "colors": ["$ink", "$accent", "$accent2"], "angle": 105, "shimmer": 1 } }
```

`shimmer` slides the gradient through the words (0 holds it still).

### Buttons

A button's `background` can be a gradient
(`{ "colors": ["$accent", "$accent2"], "angle": 110 }`).

## New blocks

### list

Rows from a data source, each drawn from the `item` template.

```json
{ "type": "list", "grow": true, "source": "library:albums",
  "itemWidth": 180, "itemAspect": 0.72, "gap": 16, "padding": [4, 20, 20, 20],
  "header": { "type": "text", "text": "Albums" },
  "item": { "type": "column", "tap": "open:album?id={item.id}", "children": [
    { "type": "cover", "source": "item", "size": 1, "corner": 12 },
    { "type": "text", "text": "{item.title}" }
  ] },
  "empty": { "type": "text", "text": "No albums yet." } }
```

| Field | Means |
| --- | --- |
| `source` | Where rows come from (below). Templates work: `search:{query}` |
| `item` | The block for each row. Inside it, `item.<field>`, `index` (from 0), `number` (from 1) and `first` |
| `header`, `empty` | A block above the rows; a block shown when there are none |
| `direction` | `"row"` scrolls sideways (a shelf; give it a `height`) |
| `columns` / `itemWidth` | Make a grid: a fixed number of columns, or as many as fit at that width |
| `itemAspect` | Grid cell width / height (default 0.75) |
| `gap`, `padding`, `limit` | Space between rows, around them, and the most rows shown |
| `scroll` | `false` to never scroll by itself |

Give a list room (`grow` in a column) and it is lazy: only rows on screen
are built, and rows load 100 at a time as they come into view, so a list
of 50,000 tracks scrolls smoothly. Inside a `scroll` it lays out every row,
so keep those short with `limit`.

Each row is built with its own fields, so `=expr` fields, `class`
templates and style `when` rules can all read `item.*`.

### field

A text box. What is typed is stored under its `bind` name (default
`query`) and read back by that name.

```json
{ "type": "field", "bind": "query", "hint": "Artists, albums, songs", "icon": "search" }
```

### cover with source

`"source": "item"` shows the row's cover and `"source": "page"` the
screen's (see Page data). A background can use it too:
`"background": { "cover": "page", "blur": 80, "dim": 0.7 }`.

## Sources and row fields

| Source | Rows |
| --- | --- |
| `library:recent` | Albums, newest first (up to 50) |
| `library:albums`, `library:artists`, `library:tracks` | Everything, by name |
| `library:album:<id>` | An album's tracks in order |
| `library:artist:<id>` | An artist's albums |
| `search:<text>` | Artists, then albums, then tracks |
| `queue`, `upnext` | The whole queue, or what plays after this song |

Every row has `id`, `kind` (`album`, `artist`, `track`), `title`,
`subtitle`, `artwork`, `quality` ("FLAC 24/96", "DSD128"), `hires`, `dsd`,
`duration`, `playable`, `browsable` and `index`. Tracks also have `entry`,
which equals `songId` while that track plays, for highlighting. Queue
rows have `artist`, `album` and `current`.

## Page data

`"data": "library:{param.id}"` loads the node a screen is about. Read it
as `page.title`, `page.subtitle`, `page.artwork`, `page.quality`,
`page.hires` and `page.total` (how many children it has). The page's own
cover colours are `pageCover`, `pageDark`, `pageLight`, `pageVibrant` and
`pageAlt`, for backdrops that match the album you're looking at.

## Names screens can read

Everything players can read (`title`, `artist`, `playing`, `signal`,
`bitPerfect`, `song.*`, `out.*` and the rest), plus:

| Name | Value |
| --- | --- |
| `tab`, `screen`, `canBack` | The current tab and screen; whether back goes somewhere |
| `param.<name>` | What the screen was opened with |
| `page.<field>` | The screen's data |
| `<bind>` or `var.<name>` | Text typed in a field, or a value set with `var:` |
| `library.tracks`, `library.albums`, `library.artists`, `library.hires`, `library.empty` | Library size |
| `scanning`, `scanStatus`, `hasLocalLibrary` | Scanning state, and whether Local Library is installed |
| `songId` | The playing queue entry |
| `scroll` | How far the screen's main list has scrolled |
| `greeting`, `hour` | "Good morning" (afternoon, evening, late night), and the hour |

## Actions

Player actions (`playPause`, `next`, `shuffle`, `set:`, `toggle:`,
`customise`…) work, plus:

| Action | Does |
| --- | --- |
| `open:<screen>?k=v&k2=v2` | Open a screen with parameters (a tab screen with none switches tab) |
| `close` | Go back |
| `tab:<screen>` | Switch tab |
| `var:<name>=<value>` | Set a value the screen can read (for example a section) |
| `playNode:<node>[@start]` | Play an album, artist, track or `tracks`, from a track |
| `shuffleNode:<node>` | Play it shuffled |
| `playQueue:<index>` | Jump to a queue entry |
| `player` | Open Now Playing with the chosen player |
| `players`, `looks`, `store[:kind]`, `scan`, `setup`, `debug` | The player list, the screens and look picker, the store, a rescan, the recommended setup, the output and developer screen |

Actions are templates, so `"tap": "{=item.kind == 'track' ? 'playNode:' + item.id : 'open:' + item.kind + '?id=' + item.id}"` works.

## Setup and recovery

With no screens package installed (a fresh install), Gecko opens its
built-in home. **Set up in one tap** installs Gecko Screens, Gecko Look,
Local Library and the Signal player from the store, then scans the phone.
If a screens package has a mistake, the built-in home opens with the error
so the app always works.
