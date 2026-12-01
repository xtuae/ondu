#!/usr/bin/env bash
# Build a signed macOS release of Ondu and (optionally) publish it to GitHub Releases.
#
#   scripts/release-macos.sh            # build only: .dmg, updater .tar.gz + .sig, latest.json
#   scripts/release-macos.sh --publish  # also create the GitHub release macos-v<version>
#
# Auto-update: the app downloads https://github.com/xtuae/ondu/releases/latest/download/latest.json,
# then the .tar.gz it names, and installs it only if its signature matches the public key built
# into the app (tauri.conf.json → plugins.updater.pubkey). The private key never enters the repo:
#
#   ONDU_UPDATER_KEY  path to the private key (default ~/.tauri/ondu-updater.key)
#
# Tags are macos-v* (not v*) so release.yml doesn't attach untested platforms.
set -euo pipefail
cd "$(dirname "$0")/.."

REPO="xtuae/ondu"
KEY="${ONDU_UPDATER_KEY:-$HOME/.tauri/ondu-updater.key}"
PUBLISH=0; [[ "${1:-}" == "--publish" ]] && PUBLISH=1

ARCH="$(uname -m)"
if [[ "$ARCH" == arm64 ]]; then TRIPLE=aarch64-apple-darwin; TORP=macos-aarch64; PLAT=darwin-aarch64; SUF=aarch64
else TRIPLE=x86_64-apple-darwin; TORP=macos-x86_64; PLAT=darwin-x86_64; SUF=x64; fi

VERSION="$(python3 -c 'import json;print(json.load(open("apps/freevpn/src-tauri/tauri.conf.json"))["version"])')"
TAG="macos-v$VERSION"
[[ -f "$KEY" ]] || { echo "Missing updater key at $KEY"; exit 1; }
echo "Building Ondu $VERSION for $TRIPLE"

[[ -x "apps/freevpn/src-tauri/binaries/lyrebird-$TRIPLE" ]] || scripts/fetch-lyrebird.sh "$TORP" "$TRIPLE"

(
  cd apps/freevpn
  pnpm install --frozen-lockfile
  TAURI_SIGNING_PRIVATE_KEY="$(cat "$KEY")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" \
    pnpm tauri build --target "$TRIPLE" --config src-tauri/tauri.updater.conf.json
)

B="target/$TRIPLE/release/bundle"
DMG="$B/dmg/Ondu_${VERSION}_${SUF}.dmg"
TGZ="$B/macos/Ondu.app.tar.gz"
SIG="$TGZ.sig"
for f in "$DMG" "$TGZ" "$SIG"; do [[ -f "$f" ]] || { echo "Missing $f"; exit 1; }; done

# Asset names must be unique per release; keep the architecture in the update archive's name.
OUT="target/release-out/$TAG"; rm -rf "$OUT"; mkdir -p "$OUT"
cp "$DMG" "$OUT/"
cp "$TGZ" "$OUT/Ondu_${VERSION}_${SUF}.app.tar.gz"
cp "$SIG" "$OUT/Ondu_${VERSION}_${SUF}.app.tar.gz.sig"

NOTES="${ONDU_RELEASE_NOTES:-See https://github.com/$REPO/releases/tag/$TAG}"
python3 - "$OUT/latest.json" "$VERSION" "$PLAT" "$(cat "$SIG")" \
  "https://github.com/$REPO/releases/download/$TAG/Ondu_${VERSION}_${SUF}.app.tar.gz" "$NOTES" <<'EOF'
import json, sys, datetime
out, version, plat, sig, url, notes = sys.argv[1:]
json.dump({
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": {plat: {"signature": sig, "url": url}, plat + "-app": {"signature": sig, "url": url}},
}, open(out, "w"), indent=2)
EOF

echo
echo "Release files in $OUT:"
ls -la "$OUT"
( cd "$OUT" && shasum -a 256 ./*.dmg )

if [[ $PUBLISH == 1 ]]; then
  if [[ -n "${ONDU_NOTES_FILE:-}" ]]; then NOTE_ARGS=(--notes-file "$ONDU_NOTES_FILE"); else NOTE_ARGS=(--notes "$NOTES"); fi
  gh release create "$TAG" "$OUT"/* -R "$REPO" --title "Ondu $VERSION for macOS" "${NOTE_ARGS[@]}" --latest
fi
