# Lyrics

Gecko's lyrics view follows the singer. With word-timed lyrics each word
fills letter by letter as it's sung, with a soft glow on the current word
and a slight swell on held notes. Duets put the second voice on the other
side, background vocals sit smaller under their line, long instrumental
gaps show three dots, and tapping a line jumps to it.

Lyrics come from `lyrics.source` packages. The official one, **Lyrics**
(`app.gecko.lyrics`), looks in this order:

1. Files next to the song with the same name: `.ttml`, `.elrc`, `.lrc`, `.txt`.
2. Lyrics in the file's tags (`LYRICS`, `USLT`), which may hold LRC text.
3. LRCLIB (lrclib.net), if "Look up lyrics online" is on. It sends the
   title, artist, album and length.

The Navidrome package answers with your server's lyrics too.

## gkl/1

```json
{
  "format": "gkl/1",
  "synced": true,
  "source": "elrc file",
  "lines": [
    { "start": 12000, "end": 14500, "text": "Hold on tight", "voice": "v1",
      "words": [
        { "start": 12000, "end": 12400, "text": "Hold " },
        { "start": 12400, "end": 12900, "text": "on " },
        { "start": 12900, "end": 14500, "text": "tight" }
      ] },
    { "start": 13000, "end": 14000, "text": "(hold on)", "background": true, "voice": "v1",
      "words": [
        { "start": 13000, "end": 13500, "text": "(hold " },
        { "start": 13500, "end": 14000, "text": "on)" }
      ] },
    { "start": 15000, "text": "I will find my way back", "voice": "v2" }
  ]
}
```

- Times are milliseconds from the start of the track.
- `synced: false` with lines of `text` only is plain lyrics.
- `words` is optional. Each word's `text` includes the space after it, so a
  line's words joined make its text. A syllable has no space after it
  (`"beau"`, `"ti"`, `"ful "`), and the view keeps syllables of one word
  together when it wraps.
- `voice`: `v1` is the main voice; `v2` sits on the other side; `v3` is
  both together. Any other name is shown as a second voice.
- `background: true` lines are drawn smaller, in italics, under the line
  before them.
- `end` is optional; it defaults to the next line's start.

## Formats the SDK reads

`gko_sdk::lyrics::parse_any(text)` reads any of these into gkl/1:

**LRC**, line-synced:

```
[ar:Juno Vale]
[offset:+250]
[00:12.00]Hold on tight
[00:15.00][01:10.00]A line sung twice
```

`[offset:+250]` moves everything 250 ms earlier, as in other players.

**Word-timed LRC** (enhanced LRC), with duets and background vocals:

```
[00:12.00]v1: <00:12.00>Hold <00:12.40>on <00:12.90>tight<00:14.50>
[bg: <00:13.00>(hold <00:13.50>on)<00:14.00>]
[00:15.00]v2: <00:15.00>beau<00:15.30>ti<00:15.50>ful <00:16.00>day<00:17.00>
```

A stamp after the last word closes it. `M:`, `F:` and `D:` also mark
voices.

**TTML**, Apple style, with `itunes:timing="Word"` spans, `ttm:agent`
voices and `ttm:role="x-bg"` background vocals.

**Plain text** becomes unsynced lyrics.

`gko_sdk::lyrics::to_lrc` writes line-synced LRC back out.

## The `lyrics` block

Players and screens show lyrics with the `lyrics` block:

```json
{ "type": "lyrics", "flex": 1, "size": 30, "weight": "heavy", "align": "start",
  "blur": true, "glow": true, "anchor": 0.3, "empty": "No lyrics for this song" }
```

| Field | Default | |
|---|---|---|
| `size`, `weight`, `font`, `color` | 26, heavy, body, `ink` | Text of the line being sung |
| `dim` | `ink` at 30% | Lines not being sung, and the part of a word not sung yet |
| `align` | `start` | `start`, `center`, `end`. The second voice takes the other side |
| `glow` | true | Glow on the word being sung |
| `blur` | false | Soften lines further from the singer |
| `softness` | 0.12 | Width of the fill's edge, as a share of the word |
| `anchor` | 0.32 | Where the current line sits, from the top (0) to the bottom (1) |
| `lead` | 120 | Light lines this many ms early |
| `gap` | 14 | Space under each line |
| `shrink` | 0.96 | Scale of lines not being sung |
| `seek` | true | Tap a line to jump to it |
| `lines` | 3 | Home-screen widgets: how many lines to show |
| `empty`, `loading` | | Text when there are no lyrics, and while looking |

The official **Lyrics** player (`app.gecko.player-lyrics`) is a full-screen
lyrics view built from this block.
