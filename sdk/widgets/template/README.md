# My Widget

A home-screen widget for [Gecko](https://github.com/GhostKrampus/gecko-music),
made with the Gecko widget SDK.

- `gko.json`: the package manifest (id, name, version, `ui.widget`).
- `widget.json`: the widget itself (`gecko.widget/1`).

## Try it

On a computer (needs Flutter and a copy of the Gecko repository):

    scripts/widget-preview.sh path/to/my-widget

On your phone: copy this folder to
`Android/data/app.gecko/files/widgets/my-widget/`, long-press the home
screen, add the **Gecko** widget and pick **My Widget (yours)**. Every time
you copy a changed widget.json, the widget redraws.

## Publish it

Sign and pack it into a `.gko` (see docs/packages.md):

    gko sign my-widget my.key
    gko pack my-widget my-widget-1.0.0.gko

The full reference is docs/widgets.md.
