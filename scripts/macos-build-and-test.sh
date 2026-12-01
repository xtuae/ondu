#!/usr/bin/env bash
# One-shot macOS build + test for FreeVPN. Run from the repo root:
#
#   bash scripts/macos-build-and-test.sh
#
# Installs missing tools (asks first), builds the CLI and the .dmg, runs the real-Tor
# end-to-end tests, and writes everything to freevpn-macos-report.txt, which you can
# share for debugging.
set -uo pipefail

cd "$(dirname "$0")/.."
LOCK="$PWD/.macos-build-and-test.lock"
if ! mkdir "$LOCK" 2>/dev/null; then
  echo "Another run of this script is already in progress (remove $LOCK if it isn't)."
  exit 1
fi
trap 'rmdir "$LOCK" 2>/dev/null' EXIT
REPORT="$PWD/freevpn-macos-report.txt"
: > "$REPORT"
exec > >(tee -a "$REPORT") 2>&1

step() { echo; echo "==== $* ===="; }
fail() { echo "FAILED: $*"; echo; echo "Report saved to $REPORT"; exit 1; }
ask() { read -r -p "$1 [y/N] " a </dev/tty; [[ "$a" =~ ^[Yy] ]]; }

step "System"
sw_vers; uname -m
ARCH="$(uname -m)"
if [[ "$ARCH" == arm64 ]]; then TRIPLE=aarch64-apple-darwin; TORP=macos-aarch64; else TRIPLE=x86_64-apple-darwin; TORP=macos-x86_64; fi

step "Prerequisites"
xcode-select -p >/dev/null 2>&1 || { echo "Xcode Command Line Tools missing."; xcode-select --install; fail "re-run after the Xcode tools finish installing"; }
if ! command -v cargo >/dev/null; then
  [[ -x "$HOME/.cargo/bin/cargo" ]] && export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v cargo >/dev/null; then
  ask "Rust is not installed. Install it with rustup?" || fail "Rust is required"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  export PATH="$HOME/.cargo/bin:$PATH"
fi
if ! command -v node >/dev/null; then
  if command -v brew >/dev/null && ask "Node.js is not installed. Install node@22 with Homebrew?"; then
    brew install node@22 && export PATH="$(brew --prefix node@22)/bin:$PATH"
  else
    fail "Node.js 22 is required (https://nodejs.org)"
  fi
fi
if ! command -v pnpm >/dev/null; then
  corepack enable pnpm 2>/dev/null || npm install -g pnpm@10 || fail "could not install pnpm"
fi
rustc --version; cargo --version; node --version; pnpm --version

# Tests don't need debug info; skipping it roughly halves the build's disk use.
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
FREE_GB="$(df -g . | awk 'NR==2{print $4}')"
echo "Free disk space: ${FREE_GB} GB"
[[ "$FREE_GB" -lt 6 ]] && echo "WARNING: the full build needs about 6 GB free; it may fail with 'No space left on device'."

step "Unit tests"
cargo test --workspace 2>&1 | grep -E "test result|error|FAILED|panicked" || true
cargo test --workspace >/dev/null 2>&1 || fail "unit tests"

step "Build CLI (release)"
cargo build --release -p freevpn-cli || fail "CLI build"

step "Fetch lyrebird (Snowflake/WebTunnel/obfs4 transport)"
LB=""
if scripts/fetch-lyrebird.sh "$TORP" "$TRIPLE"; then
  LB="apps/freevpn/src-tauri/binaries/lyrebird-$TRIPLE"
  xattr -d com.apple.quarantine "$LB" 2>/dev/null || true
else
  echo "lyrebird download failed; the Snowflake test will be skipped"
fi

step "End-to-end tests over the real Tor network (takes 5-15 minutes)"
echo "Note: the system-proxy test briefly changes your Mac's SOCKS proxy and restores it."
echo "      macOS will ask for your password twice (to set and to restore it)."
scripts/e2e.sh target/release/freevpn "$LB"
E2E=$?

step "Build the app (.app + .dmg)"
(
  cd apps/freevpn
  pnpm install --frozen-lockfile || exit 1
  CONF=()
  [[ -n "$LB" ]] && CONF=(--config src-tauri/tauri.release.conf.json)
  pnpm tauri build --target "$TRIPLE" "${CONF[@]}"
) || fail "app build"

APP="$(find "target/$TRIPLE/release/bundle/macos" -maxdepth 1 -name '*.app' | head -1)"
DMG="$(find "target/$TRIPLE/release/bundle/dmg" -maxdepth 1 -name '*.dmg' | head -1)"

step "Launch test (15 s)"
EXE="$(find "$APP/Contents/MacOS" -type f -perm -u+x ! -name 'lyrebird*' | head -1)"
"$EXE" > /tmp/freevpn-app.log 2>&1 &
PID=$!
sleep 15
if kill -0 "$PID" 2>/dev/null; then echo "PASS: app is running"; kill "$PID"; else echo "FAIL: app exited"; cat /tmp/freevpn-app.log; fi

step "Done"
echo "CLI:  $PWD/target/release/freevpn"
echo "App:  $PWD/$APP"
echo "DMG:  $PWD/$DMG"
echo "End-to-end: $([[ $E2E == 0 ]] && echo 'all core tests passed' || echo 'some core tests FAILED (see table above)')"
echo
echo "Report saved to $REPORT. Paste it back to Claude."
echo "Try it: open \"$APP\"  (first launch: right-click > Open, because the build is unsigned)"
