#!/usr/bin/env bash
# Download lyrebird (Tor's pluggable-transport binary: obfs4, WebTunnel, Snowflake, meek)
# from the official Tor Expert Bundle and place it where the app bundler expects it.
#
#   scripts/fetch-lyrebird.sh <tor-platform> [rust-target-triple]
#
# tor-platform: linux-x86_64 | linux-i686 | macos-aarch64 | macos-x86_64 | windows-x86_64 |
#               windows-i686 | android-aarch64 | android-armv7 | android-x86_64 | android-x86
#
# Desktop: writes apps/freevpn/src-tauri/binaries/lyrebird-<triple>[.exe] (Tauri sidecar).
# Android: writes apps/freevpn/src-tauri/gen/android/app/src/main/jniLibs/<abi>/liblyrebird.so
#
# Set TOR_VERSION to pin a Tor Browser release; otherwise the latest stable is used.
set -euo pipefail

platform="${1:?usage: fetch-lyrebird.sh <tor-platform> [rust-target-triple]}"
triple="${2:-}"
root="$(cd "$(dirname "$0")/.." && pwd)"
dist="https://dist.torproject.org/torbrowser"

if [[ -z "${TOR_VERSION:-}" ]]; then
  TOR_VERSION="$(curl -fsSL "$dist/" | grep -oE 'href="[0-9]+\.[0-9]+(\.[0-9]+)?/"' \
    | sed -E 's/href="([^/]+)\/"/\1/' | sort -V | tail -1)"
fi
echo "Using Tor Browser $TOR_VERSION expert bundle for $platform"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
archive="tor-expert-bundle-$platform-$TOR_VERSION.tar.gz"
curl -fsSL -o "$work/$archive" "$dist/$TOR_VERSION/$archive"
curl -fsSL -o "$work/$archive.asc" "$dist/$TOR_VERSION/$archive.asc" || true
mkdir "$work/x"
tar -xzf "$work/$archive" -C "$work/x"

src="$(find "$work/x" -type f \( -name lyrebird -o -name lyrebird.exe \) | head -1)"
[[ -n "$src" ]] || { echo "lyrebird not found in $archive" >&2; exit 1; }

case "$platform" in
  android-*)
    case "$platform" in
      android-aarch64) abi=arm64-v8a ;;
      android-armv7) abi=armeabi-v7a ;;
      android-x86_64) abi=x86_64 ;;
      android-x86) abi=x86 ;;
    esac
    dest="$root/apps/freevpn/src-tauri/gen/android/app/src/main/jniLibs/$abi/liblyrebird.so"
    ;;
  *)
    [[ -n "$triple" ]] || triple="$(rustc -vV | sed -n 's/^host: //p')"
    ext=""; [[ "$src" == *.exe ]] && ext=".exe"
    dest="$root/apps/freevpn/src-tauri/binaries/lyrebird-$triple$ext"
    ;;
esac

mkdir -p "$(dirname "$dest")"
cp "$src" "$dest"
chmod +x "$dest"
echo "Installed $dest"
