# sdk

Everything you need to build `.gko` packages.

## Native packages (Rust)

[rust/gko-sdk](rust/gko-sdk) is the SDK for native packages: library
sources, streaming services (HTTP, HTTPS, HLS, DASH), browse and search,
browser logins, word-synced lyrics and scrobblers.
[rust/templates](rust/templates) has a working starter for each kind; `gko
new source|service|lyrics|scrobbler` copies one. Reference:
[docs/sdk.md](../docs/sdk.md) and [docs/lyrics.md](../docs/lyrics.md).

The C ABI under it lives in `core/crates/gko-abi`.

## Widgets

[widgets/](widgets/) is the home-screen widget SDK: the starter template,
the widget.json schema and the preview tool. Reference: docs/widgets.md.
