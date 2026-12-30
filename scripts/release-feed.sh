#!/bin/sh
# Builds latest.json for the in-app updater from finished signed build(s).
# Usage:
#   scripts/release-feed.sh <version> [notes] [dist_dir] [out_json]
#
# When `dist_dir` is passed, reads normalized filenames already collected there
# (`Lane_<ver>_x64-setup.exe`, `..._universal.app.tar.gz`, `..._amd64.AppImage`, etc.)
# and writes `<dist_dir>/latest.json` (unless `out_json` is given).
# When `dist_dir` is omitted, scans Cargo `target/<triple>/release/bundle/` for any built
# Windows, macOS, and Linux updater artifacts and writes `target/release-latest.json`
# (or `out_json` if given).
set -eu

VER="$1"
NOTES="${2:-}"
DIST_DIR="${3:-}"
OUT_JSON="${4:-}"

PY="${PYTHON:-}"
if [ -z "$PY" ]; then
  if command -v python3 >/dev/null 2>&1; then
    PY=python3
  elif command -v python >/dev/null 2>&1; then
    PY=python
  else
    echo "python3/python is required to build latest.json" >&2
    exit 1
  fi
fi

"$PY" - "$VER" "$NOTES" "$DIST_DIR" "$OUT_JSON" <<'PY'
import datetime
import json
import os
import pathlib
import sys

ver, notes, dist_arg, out_arg = sys.argv[1:]
repo = os.environ.get("LANE_RELEASE_REPO", "try-lane/lane").strip("/")
base = f"https://github.com/{repo}/releases/download/v{ver}"
platforms = {}

def add(key: str, sig_path: pathlib.Path, public_name: str) -> None:
    sig = sig_path.read_text(encoding="utf-8").strip()
    if not sig:
        return
    platforms[key] = {"signature": sig, "url": f"{base}/{public_name}"}

if dist_arg:
    dist = pathlib.Path(dist_arg)
    if not dist.is_dir():
        sys.exit(f"dist directory not found: {dist}")
    # Preferred normalized names produced by release-push.sh / CI
    candidates = [
        ("windows-x86_64", f"Lane_{ver}_x64-setup.exe"),
        ("darwin-aarch64", f"Lane_{ver}_universal.app.tar.gz"),
        ("darwin-x86_64", f"Lane_{ver}_universal.app.tar.gz"),
        ("linux-x86_64", f"Lane_{ver}_amd64.AppImage"),
    ]
    for key, fname in candidates:
        sig = dist / f"{fname}.sig"
        if (dist / fname).is_file() and sig.is_file():
            add(key, sig, fname)
    # Optional per-arch macOS archives when not shipping universal
    for key, fname in [
        ("darwin-aarch64", f"Lane_{ver}_aarch64.app.tar.gz"),
        ("darwin-x86_64", f"Lane_{ver}_x64.app.tar.gz"),
    ]:
        if key in platforms:
            continue
        sig = dist / f"{fname}.sig"
        if (dist / fname).is_file() and sig.is_file():
            add(key, sig, fname)
    out = pathlib.Path(out_arg) if out_arg else (dist / "latest.json")
else:
    target = pathlib.Path("target")
    win = target / "x86_64-pc-windows-msvc" / "release" / "bundle" / "nsis" / f"Lane_{ver}_x64-setup.exe"
    if win.is_file() and win.with_name(win.name + ".sig").is_file():
        add("windows-x86_64", win.with_name(win.name + ".sig"), f"Lane_{ver}_x64-setup.exe")

    for triple, keys, pub in [
        ("universal-apple-darwin", ["darwin-aarch64", "darwin-x86_64"], f"Lane_{ver}_universal.app.tar.gz"),
        ("aarch64-apple-darwin", ["darwin-aarch64"], f"Lane_{ver}_aarch64.app.tar.gz"),
        ("x86_64-apple-darwin", ["darwin-x86_64"], f"Lane_{ver}_x64.app.tar.gz"),
    ]:
        mac_dir = target / triple / "release" / "bundle" / "macos"
        if mac_dir.is_dir():
            for arc in sorted(mac_dir.glob("*.app.tar.gz")):
                sig = arc.with_name(arc.name + ".sig")
                if sig.is_file():
                    for k in keys:
                        if k not in platforms:
                            add(k, sig, pub)
                    break

    lin_dir = target / "x86_64-unknown-linux-gnu" / "release" / "bundle" / "appimage"
    if lin_dir.is_dir():
        for img in sorted(lin_dir.glob("*.AppImage")):
            sig = img.with_name(img.name + ".sig")
            if sig.is_file():
                add("linux-x86_64", sig, f"Lane_{ver}_amd64.AppImage")
                break
    out = pathlib.Path(out_arg) if out_arg else (target / "release-latest.json")

if not platforms:
    sys.exit("no signed updater artifacts (.sig) found — build with TAURI_SIGNING_PRIVATE_KEY")

doc = {
    "version": ver,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": platforms,
}
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
print(f"{out} ({', '.join(platforms)})")
PY
