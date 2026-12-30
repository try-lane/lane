# Releasing Lane

The in-app updater reads `https://github.com/try-lane/lane/releases/latest/download/latest.json`.
A release is a set of signed Windows, macOS (universal), and Linux installers plus `latest.json`, published directly as Release `v<version>` in `try-lane/lane`.

Every installer must be signed with the Tauri updater private key (matching the `pubkey` in `app/tauri.conf.json`); a build signed with any other key is refused by installed launchers, so keep the signing key safe and constant.

## Before Releasing

1. `main` is green in CI and the version in `app/tauri.conf.json` (and `Cargo.toml`) matches the release version.
2. Run through `docs/RELEASE_CHECKLIST.md`.

## From GitHub Actions (Recommended)

One-time setup under **Settings → Secrets and variables → Actions**:
- `TAURI_SIGNING_PRIVATE_KEY` — Tauri updater private key
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` — key password (if set)
- Optional build-time integrations: `LANE_MSA_CLIENT_ID`, `LANE_DISCORD_CLIENT_ID`, `LANE_CF_PROXY`

Then go to **Actions → release → Run workflow**, enter the version and release notes, and run. The workflow runs tests, builds signed bundles across Windows, macOS, and Linux, generates `latest.json`, and publishes GitHub Release `v<version>` directly using the built-in `GITHUB_TOKEN`.

## Manual Local Release

```sh
export TAURI_SIGNING_PRIVATE_KEY="path/to/key"
cd app && cargo tauri build --target x86_64-pc-windows-msvc --bundles nsis && cd ..
sh scripts/release-push.sh 0.1.0 "Release notes"
```

`scripts/release-feed.sh` generates `latest.json` from the signed artifacts; `scripts/release-push.sh` calls it and uploads everything to GitHub Releases via `gh`.
