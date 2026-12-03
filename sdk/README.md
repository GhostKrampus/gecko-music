# sdk

The .gko SDK lands here in phase 3: the WIT host API (`sdk/wit/`), the
`gko-sdk` crate with `#[gko::package]`, `gko-bindgen`, and templates.

The phase 0 native ABI lives in `core/crates/gko-abi` and is the seed for the
generated C-ABI table.

## Widgets

[widgets/](widgets/) is the home-screen widget SDK: the starter template,
the widget.json schema and the preview tool. Reference: docs/widgets.md.
