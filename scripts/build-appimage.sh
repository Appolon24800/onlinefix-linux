#!/bin/sh
set -eu

output=${1:-dist/OnlineFix-Linux-x86_64.AppImage}
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
appdir=$(mktemp -d "${TMPDIR:-/tmp}/onlinefix-appimage.XXXXXX")
trap 'rm -rf "$appdir"' EXIT

cargo build --release --locked --manifest-path "$root/Cargo.toml"
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/icons/hicolor/512x512/apps"
install -m755 "$root/target/release/onlinefix-linux" "$appdir/usr/bin/onlinefix-linux"
install -m755 "$root/packaging/appimage/AppRun" "$appdir/AppRun"
install -m644 "$root/packaging/appimage/onlinefix-linux.desktop" "$appdir/usr/share/applications/onlinefix-linux.desktop"
install -m644 "$root/packaging/appimage/onlinefix-linux.png" "$appdir/usr/share/icons/hicolor/512x512/apps/onlinefix-linux.png"

command -v appimagetool >/dev/null 2>&1 || {
  echo 'appimagetool is required' >&2
  exit 1
}
mkdir -p "$(dirname -- "$output")"
appimagetool "$appdir" "$output"
