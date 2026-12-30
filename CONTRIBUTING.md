# Contributing to Lane

Thanks for taking the time to contribute!

## Repository Layout

- `crates/lane-core/` — Pure Rust launcher core (action bus, permissions, auth, installers, game supervisor, Modrinth/CurseForge, themes, addons).
- `app/` — Thin Tauri 2 desktop shell (`lane`).
- `ui/` — Zero-bundler vanilla HTML/CSS/JS frontend and localization dictionaries (`ui/i18n/*.js`).
- `plugins/` — Official first-party plugins (`mclogs`, `notes`).
- `docs/` — Architecture, theme authoring, plugin authoring, and release guides.

## Development Setup

1. Install [Rust (stable)](https://rustup.rs/) and the [Tauri 2 prerequisites](https://tauri.app/start/prerequisites/) for your OS.
2. Run the launcher locally:
   ```sh
   cargo run -p lane
   ```
3. Before opening a pull request, make sure formatting, lints, Rust tests, and UI tests pass:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
   If you changed files in `ui/`, also run the jsdom test suite:
   ```sh
   npm install --no-save jsdom
   node scripts/ui-mount-test.js
   node scripts/ui-plugins-catalog-test.js
   node scripts/ui-plugins-updates-test.js
   node scripts/ui-plugins-dev-test.js
   node scripts/ui-doctor-test.js
   node scripts/yggdrasil-plugin-test.js
   ```

## Guidelines

- Keep changes focused and scoped to one bug or feature per PR.
- Never bypass `Core::dispatch` permission checks or weaken theme/plugin CSP invariants.
- When changing user-facing copy in `ui/`, keep all 9 dictionaries in `ui/i18n/*.js` in sync.
- Run `cargo fmt --all` before committing.
