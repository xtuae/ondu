#!/usr/bin/env bash
# End-to-end tests against the real Tor network.
#
#   scripts/e2e.sh <path-to-freevpn-cli> [lyrebird-path]
#
# Prints a results table and writes it to $GITHUB_STEP_SUMMARY when running in CI.
# Core checks (direct route, SOCKS, HTTP, .onion) fail the script; region, Snowflake and
# system-proxy checks are reported but non-fatal, because they depend on the live network.
set -uo pipefail

BIN="${1:?usage: e2e.sh <freevpn> [lyrebird]}"
LYREBIRD="${2:-}"
PORT=19150
DATA="$(mktemp -d)"
LOG="$(mktemp)"
PID=""
FAILED=0
RESULTS=()
rm -f regions.txt

record() { # name status detail
  RESULTS+=("| $1 | $2 | $3 |")
  echo "[$2] $1: $3"
}

start() { # extra args...
  "$BIN" --listen "127.0.0.1:$PORT" --data-dir "$DATA" "$@" >"$LOG" 2>&1 &
  PID=$!
  for _ in $(seq 1 240); do
    grep -q "Connected to Tor" "$LOG" && return 0
    kill -0 "$PID" 2>/dev/null || break
    sleep 1
  done
  echo "--- freevpn log ---"; tail -30 "$LOG"
  stop
  return 1
}

stop() {
  [[ -n "$PID" ]] && kill -INT "$PID" 2>/dev/null && wait "$PID" 2>/dev/null
  PID=""
}

socks() { curl -sS --max-time 60 --retry 2 --socks5-hostname "127.0.0.1:$PORT" "$@"; }
http_proxy() { curl -sS --max-time 60 --retry 2 -x "http://127.0.0.1:$PORT" "$@"; }

core() { # name status-on-fail cmd...
  local name="$1"; shift
  local out
  if out="$("$@" 2>&1)"; then record "$name" PASS "$(echo "$out" | head -c 120 | tr '\n|' '  ')"; return 0; fi
  record "$name" FAIL "$(echo "$out" | head -c 160 | tr '\n|' '  ')"
  FAILED=1
  return 1
}

is_tor() { grep -q '"IsTor":true' <<<"$1"; }

# --- 1. Direct route ------------------------------------------------------------------
t0=$(date +%s)
if start; then
  record "Bootstrap (direct)" PASS "$(( $(date +%s) - t0 ))s"

  out="$(socks https://check.torproject.org/api/ip)"
  if is_tor "$out"; then record "SOCKS5 → check.torproject.org" PASS "$out"; else record "SOCKS5 → check.torproject.org" FAIL "$out"; FAILED=1; fi

  out="$(http_proxy https://check.torproject.org/api/ip)"
  if is_tor "$out"; then record "HTTP CONNECT → check.torproject.org" PASS "$out"; else record "HTTP CONNECT → check.torproject.org" FAIL "$out"; FAILED=1; fi

  code="$(http_proxy -o /dev/null -w '%{http_code}' http://example.com/)"
  if [[ "$code" == 200 ]]; then record "HTTP plain GET → example.com" PASS "HTTP $code"; else record "HTTP plain GET → example.com" FAIL "HTTP $code"; FAILED=1; fi

  code="$(socks -o /dev/null -w '%{http_code}' https://duckduckgogg42xjoc72x3sjasowoarfbgcmvfimaftt6twagswzczad.onion/)"
  if [[ "$code" =~ ^(200|301|302)$ ]]; then record ".onion (DuckDuckGo)" PASS "HTTP $code"; else record ".onion (DuckDuckGo)" FAIL "HTTP $code"; FAILED=1; fi

  echo; echo "=== Live exit regions (fetched through Tor) ==="
  "$BIN" --listen "127.0.0.1:$((PORT + 1))" --data-dir "$DATA-regions" regions --via-tor 2>/dev/null | tee regions.txt || true
  stop
else
  record "Bootstrap (direct)" FAIL "did not connect within 240s"
  FAILED=1
fi

# --- 2. Exit countries ------------------------------------------------------------------
# The exit IP's country is looked up in Tor's own relay database (Onionoo), which uses the
# same GeoIP data Tor uses to pick exits; commercial GeoIP services often disagree.
exit_country_of() { # ip -> two-letter code
  local cc
  cc="$(curl -sS --max-time 30 "https://onionoo.torproject.org/details?search=$1&fields=country" \
    | grep -oE '"country":"[a-z]{2}"' | head -1 | cut -d'"' -f4)"
  [[ -z "$cc" ]] && cc="$(curl -sS --max-time 30 "https://ipinfo.io/$1/country" | tr -d '[:space:]' | tr '[:upper:]' '[:lower:]')"
  echo "$cc"
}
for cc in us gb sg ae ru; do
  if [[ -s regions.txt ]] && grep -qE "^$cc .* unavailable" regions.txt; then
    record "Exit country $cc" SKIP "no Tor exits in this country right now (live ranking)"
    continue
  fi
  t0=$(date +%s)
  if start --exit-country "$cc"; then
    ip="$(socks https://check.torproject.org/api/ip 2>&1 | grep -oE '"IP":"[^"]+"' | cut -d'"' -f4)"
    secs=$(( $(date +%s) - t0 ))
    if [[ -z "$ip" ]]; then record "Exit country $cc" WARN "no connection through a $cc exit (${secs}s)"
    else
      got="$(exit_country_of "$ip")"
      if [[ "$got" == "$cc" ]]; then record "Exit country $cc" PASS "exit $ip in $got (${secs}s)"
      else record "Exit country $cc" WARN "exit $ip located in '${got:0:20}' (${secs}s)"; fi
    fi
    stop
  else
    record "Exit country $cc" WARN "could not connect"
  fi
done

# --- 3. Snowflake -----------------------------------------------------------------------
if [[ -n "$LYREBIRD" && -x "$LYREBIRD" ]]; then
  t0=$(date +%s)
  if start --route snowflake --pt-binary "$LYREBIRD"; then
    out="$(socks https://check.torproject.org/api/ip)"
    if is_tor "$out"; then record "Snowflake route" PASS "$(( $(date +%s) - t0 ))s, $out"
    else record "Snowflake route" WARN "$out"; fi
    stop
  else
    record "Snowflake route" WARN "did not bootstrap within 240s"
  fi
else
  record "Snowflake route" SKIP "no lyrebird binary"
fi

# --- 4. macOS system proxy ---------------------------------------------------------------
# Recent macOS asks for an admin password to change proxy settings: a password prompt appears.
if [[ "$(uname)" == Darwin ]]; then
  iface="$(route -n get default 2>/dev/null | awk '/interface:/{print $2}')"
  svc="$(networksetup -listallhardwareports | awk -v d="$iface" '/^Hardware Port:/{sub(/^Hardware Port: /,""); p=$0} /^Device:/{if ($2==d) print p}' | head -1)"
  [[ -z "$svc" ]] && svc="$(networksetup -listallnetworkservices | sed 1d | grep -v '^\*' | head -1)"
  if start --system-proxy; then
    for _ in $(seq 1 120); do grep -qE "System proxy enabled|Could not set system proxy" "$LOG" && break; sleep 1; done
    msg="$(grep -E "System proxy enabled|Could not set system proxy" "$LOG" | head -1)"
    on="$(networksetup -getsocksfirewallproxy "$svc" 2>&1 | tr '\n' ' ')"
    stop
    off="$(networksetup -getsocksfirewallproxy "$svc" 2>&1 | tr '\n' ' ')"
    if [[ "$on" == *"Enabled: Yes"* && "$on" == *"$PORT"* && "$off" == *"Enabled: No"* ]]; then
      record "System proxy set + restored ($svc)" PASS "ok"
    else
      record "System proxy set + restored ($svc)" WARN "${msg:0:120} / on: ${on:0:40} / off: ${off:0:30}"
    fi
  fi
fi

# --- Summary -----------------------------------------------------------------------------
{
  echo "## Ondu end-to-end results ($(uname -sm))"
  echo
  echo "| Test | Result | Detail |"
  echo "|---|---|---|"
  printf '%s\n' "${RESULTS[@]}"
  if [[ -s regions.txt ]]; then
    echo; echo "### Live exit regions"; echo; echo '```'; cat regions.txt; echo '```'
  fi
} > e2e-summary.md
cat e2e-summary.md
[[ -n "${GITHUB_STEP_SUMMARY:-}" ]] && cat e2e-summary.md >> "$GITHUB_STEP_SUMMARY"
rm -rf "$DATA" "$DATA-regions" "$LOG"
exit $FAILED
