<div align="center">

<br />

<img src="ui/logo.svg" width="84" height="84" alt="Lane" />

# Lane

**A fast, borderless, infinitely customizable Minecraft: Java Edition launcher.**

Built with a Rust core (`lane-core`), Tauri 2 shell, and zero-bundler vanilla HTML/CSS/JS.<br />
Windows · macOS · Linux

<br />

[![CI](https://github.com/try-lane/lane/actions/workflows/ci.yml/badge.svg)](https://github.com/try-lane/lane/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/try-lane/lane?label=release&color=18181b)](https://github.com/try-lane/lane/releases/latest)
[![License](https://img.shields.io/badge/license-MIT-18181b)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux-18181b)](#build-from-source)

</div>

---

## Why Lane

- **Fast and lightweight.** Native Rust core with a zero-framework frontend — minimal memory footprint and instant startup.
- **Unrestricted themes, zero JavaScript.** `.lanetheme` packages restyle tokens, surfaces, and full screen templates (`extend`, `bare`, or `blank`) declaratively with user-configurable options and **no executable code**.
- **Sandboxed plugin ecosystem.** Plugins run in isolated iframes through a single permission-checked `Core::dispatch` bus, signed with Ed25519 keys, installable from the official catalog or any community `lane-catalog.json` repository.
- **Complete Minecraft workflow.** Microsoft OAuth (PKCE window + device code), Fabric, Quilt, Forge, NeoForge, Modrinth and CurseForge catalogs, Quick Play into worlds and servers, NBT world inspection and backups, mod diagnostics, 3D skins manager, Discord Rich Presence, and launcher import (Prism, MultiMC, Modrinth, CurseForge, Vanilla).
- **Always recoverable.** Hold `Shift` at launch (or pass `--safe`) to open Safe Mode without loading themes or plugins, or press `Ctrl+Alt+Shift+T` to reset to the default theme.

---

## Architecture

Every capability — built-in views, theme `data-action` hooks, and sandboxed plugins — passes through one typed Rust action bus with strict caller permission enforcement.

| Path | Role |
| :--- | :--- |
| `crates/lane-core/` | Pure Rust core: action registry, permissions, auth & encrypted secrets vault, Java/loader installers, game supervisor, Modrinth/CurseForge, worlds/backups, Discord RPC, theme & addon engines |
| `app/` | Thin Tauri 2 shell (`lane`): single `action` IPC command, custom URI protocols (`theme://`, `addon://`, `wall://`, `font://`, `shot://`, `art://`, `rimg://`), OS file associations (`.mrpack`, `.lanetheme`), tray, updater |
| `ui/` | Zero-bundler vanilla HTML/CSS/JS frontend with 3-layer CSS (`@layer invariants, tokens, app`) and 10 languages (`ru` + 9 dictionaries in `ui/i18n/`) |
| `plugins/` | Official first-party plugins (`mclogs`, `notes`) |
| `docs/` | Architecture and authoring guides (`ARCHITECTURE.md`, `THEMES.md`, `ADDONS.md`, `RELEASING.md`) plus reference themes and plugins |

---

## Build from Source

Prerequisites: [Rust (stable)](https://rustup.rs/) and the [Tauri 2 system prerequisites](https://tauri.app/start/prerequisites/). Node.js is **not** required to build the desktop app (only to run the optional jsdom UI test suite).

```sh
# Run the core test suite
cargo test -p lane-core

# Start in debug mode
cargo run -p lane

# Start in Safe Mode (no themes or plugins loaded)
cargo run -p lane -- --safe

# Build an optimized release binary
cargo build -p lane --release
```

### Runtime & Build-Time Environment Variables

| Variable | Purpose |
| :--- | :--- |
| `LANE_MSA_CLIENT_ID` | Azure application (client) ID for Microsoft sign-in (build-time or runtime) |
| `LANE_DISCORD_CLIENT_ID` | Discord Application ID for Rich Presence (build-time or runtime) |
| `LANE_CF_PROXY` | Optional HTTPS proxy URL (`https://.../v1`) for CurseForge API requests |
| `LANE_CF_API_KEY` | Optional local runtime CurseForge API key (also configurable in Settings) |
| `LANE_LOG_STARTUP=1` | Print cold-startup timing (`app.ready`) to stderr |
| `LANE_NO_KEYCHAIN=1` | Disable OS keychain integration (useful in headless CI) |

---

## Themes & Plugins

- **Package a theme or plugin** with zero dependencies:
  ```sh
  node scripts/pack-release.js path/to/my-theme --out dist/my-theme.lanetheme --catalog lane-catalog.json
  ```
- **Publish a community source:** commit `lane-catalog.json` to any GitHub repository — players add `owner/repo` once in **Plugins → Catalog** and get SHA-256 verified installs and updates.
- See [docs/THEMES.md](docs/THEMES.md) and [docs/ADDONS.md](docs/ADDONS.md) for the complete authoring reference.

---

## Verification & CI

`.github/workflows/ci.yml` runs on every push and pull request across Ubuntu, Windows, and macOS:

```sh
# Rust formatting, lints, and unit/integration tests
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# UI & template verification (requires jsdom: npm install --no-save jsdom)
node scripts/ui-mount-test.js
node scripts/ui-plugins-catalog-test.js
node scripts/ui-plugins-updates-test.js
node scripts/ui-plugins-dev-test.js
node scripts/ui-doctor-test.js
node scripts/yggdrasil-plugin-test.js
```
