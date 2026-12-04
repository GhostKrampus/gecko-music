# .gko packages and the Store

Everything that isn't needed to start the app and play audio is a `.gko`
package: players, the Local Library scanner, and later sources, lyrics and
downloads. The app opens the **Store** to install them.

## The file

A `.gko` file is a zip of a package folder:

```
gko.json      manifest (id, name, version, capabilities…)
SIGNATURE     ed25519 signature over every other file
…             the package's own files (player.json, pictures, a native .so…)
```

The app installs a package only if a trusted key signed it. The core holds
the trusted keys (the app sets them at start and the core keeps them, so a
headless start trusts the same ones); every install, load and code call
checks against that one set. It unpacks into
a staging folder (no absolute paths, no `..`, no links, size limits), checks
the signature, and only then swaps it in, so a bad download never replaces a
working package.

## Where to get them

| | |
|---|---|
| In the app | **Store** |
| Browse or download | the [`store` branch](https://github.com/GhostKrampus/gecko-music/tree/store) (`packages/` folder) |
| Release downloads | the [`packages` release](https://github.com/GhostKrampus/gecko-music/releases/tag/packages) |
| Marketplace index | `https://raw.githubusercontent.com/GhostKrampus/gecko-music/store/index.json` |

CI rebuilds and republishes all of them on every push to `main`. Tagged
releases attach them too.

## Official packages in this repo

| Folder | Package |
|---|---|
| `packages/players/signal` | Signal player |
| `packages/players/aurora` | Aurora player |
| `packages/players/turntable` | Turntable player |
| `packages/widgets/cassette` | Cassette home-screen widget |
| `packages/widgets/vinyl` | Vinyl home-screen widget |
| `packages/widgets/glass` | Glass home-screen widget |
| `packages/local-library` | Local Library (Rust crate + `package/gko.json`) |

To add one, put a folder under `packages/players/` or `packages/widgets/` (data-only) or extend
`scripts/build-packages.sh` for native packages.

## Building and signing yourself

```bash
cargo run -p gko-cli -- keygen my.key            # prints your public key
cargo run -p gko-cli -- sign path/to/package my.key
cargo run -p gko-cli -- pack path/to/package out/my-package-1.0.0.gko
cargo run -p gko-cli -- index out https://example.com/packages
cargo run -p gko-cli -- install out/my-package-1.0.0.gko /tmp/store <public key>
```

`scripts/build-packages.sh <out> <key>` does all of that for the official
packages (run `scripts/build-native.sh release` first for Local Library).

## The index

```json
{ "gko-index": 1, "packages": [
  { "id": "app.gecko.player-aurora", "name": "Aurora", "version": "1.0.0",
    "description": "…", "capabilities": ["ui.player"], "author": "Gecko",
    "file": "app.gecko.player-aurora-1.0.0.gko", "url": "https://…",
    "size": 3352, "blake3": "…", "signer": "<public key hex>" } ] }
```

## Signing keys

CI signs with the `GKO_SIGNING_KEY` repository secret (32 bytes of hex, the
format `gko keygen` writes) and builds the app to trust its public key. If
the secret is missing, CI uses a one-off key per run: packages from that run
install only on the APK from the same run.

### Trust tiers

| Where it comes from | Signed? | What it may contain |
|---|---|---|
| The Store or a downloaded `.gko` | Yes, by a trusted key | Anything, including native (`.so`) and Android (`.dex`) code |
| Your own folders under `Android/data/app.gecko/files/` (`players/`, `screens/`, `widgets/`) | No | Data only: players, screens, looks and widgets |

The unsigned folders are for making packages on the phone. Gecko reads only
JSON and pictures from them and never loads code from them, so a package
that needs native or Android code has to be signed and installed.
