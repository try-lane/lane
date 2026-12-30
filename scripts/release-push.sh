#!/bin/sh
# Publishes finished signed build(s) (Windows / macOS / Linux) as Release v<version>
# directly to GitHub (`try-lane/lane` by default) using the GitHub CLI (`gh`).
# Usage:
#   scripts/release-push.sh <version> [notes] [dist_dir]
set -eu
export PYTHONUTF8=1
export PYTHONIOENCODING=utf-8

VER="$1"
NOTES="${2:-}"
DIST_IN="${3:-}"
REPO="${LANE_RELEASE_REPO:-try-lane/lane}"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

copy_first() {
  dir="$1"
  suffix="$2"
  dst_name="$3"
  [ -d "$dir" ] || return 1
  for f in "$dir"/*; do
    [ -f "$f" ] || continue
    case "$f" in
      *"$suffix")
        cp "$f" "$STAGE/$dst_name"
        return 0
        ;;
    esac
  done
  return 1
}

if [ -n "$DIST_IN" ]; then
  [ -d "$DIST_IN" ] || { echo "dist directory not found: $DIST_IN" >&2; exit 1; }
  for f in "$DIST_IN"/*; do
    [ -f "$f" ] || continue
    case "$(basename "$f")" in
      latest.json) ;;
      *) cp "$f" "$STAGE/" ;;
    esac
  done
else
  WIN="target/x86_64-pc-windows-msvc/release/bundle/nsis/Lane_${VER}_x64-setup.exe"
  if [ -f "$WIN" ] && [ -f "$WIN.sig" ]; then
    cp "$WIN" "$STAGE/Lane_${VER}_x64-setup.exe"
    cp "$WIN.sig" "$STAGE/Lane_${VER}_x64-setup.exe.sig"
  fi
  for pair in \
    "universal-apple-darwin:universal" \
    "aarch64-apple-darwin:aarch64" \
    "x86_64-apple-darwin:x64"; do
    triple="${pair%%:*}"
    label="${pair##*:}"
    B="target/$triple/release/bundle"
    copy_first "$B/dmg" ".dmg" "Lane_${VER}_${label}.dmg" || true
    if copy_first "$B/macos" ".app.tar.gz" "Lane_${VER}_${label}.app.tar.gz"; then
      copy_first "$B/macos" ".app.tar.gz.sig" "Lane_${VER}_${label}.app.tar.gz.sig" || true
    fi
  done
  LB="target/x86_64-unknown-linux-gnu/release/bundle"
  if copy_first "$LB/appimage" ".AppImage" "Lane_${VER}_amd64.AppImage"; then
    copy_first "$LB/appimage" ".AppImage.sig" "Lane_${VER}_amd64.AppImage.sig" || true
  fi
  copy_first "$LB/deb" ".deb" "Lane_${VER}_amd64.deb" || true
fi

LANE_RELEASE_REPO="$REPO" sh scripts/release-feed.sh "$VER" "$NOTES" "$STAGE" >/dev/null
TAG="v$VER"
printf '%s\n' "$NOTES" > "$STAGE/notes.md"

if ! gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
  gh release create "$TAG" -R "$REPO" --target main --draft --title "Lane $VER" --notes-file "$STAGE/notes.md"
fi

set -- "$STAGE/latest.json"
for f in "$STAGE"/Lane_"${VER}"_*; do
  [ -f "$f" ] && set -- "$@" "$f"
done
gh release upload "$TAG" -R "$REPO" --clobber "$@"
gh release edit "$TAG" -R "$REPO" --draft=false --latest
echo "Published $TAG -> https://github.com/$REPO/releases/tag/$TAG"
