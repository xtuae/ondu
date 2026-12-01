# Ondu

**A free, open-source VPN for macOS, Windows, Linux and Android (Google TV coming), powered by the Tor network.**

No accounts, no servers to pay for, no logs. Ondu embeds [Arti](https://gitlab.torproject.org/tpo/core/arti),
the Tor Project's Rust rewrite of Tor, and routes your traffic through Tor's ~7,000 volunteer relays.

<p align="center">
  <img src="docs/screenshots/off.png" width="200" alt="Disconnected">
  <img src="docs/screenshots/connecting.png" width="200" alt="Connecting">
  <img src="docs/screenshots/on.png" width="200" alt="Connected">
</p>
<p align="center"><img src="docs/screenshots/tv.png" width="620" alt="TV / large-screen layout"></p>

## Free routes

| Route | What it looks like on the wire | Setup | Use when |
|---|---|---|---|
| **Direct** | Tor traffic to public relays | none | Tor isn't blocked (fastest) |
| **Snowflake** | A WebRTC video call through volunteer browser proxies | none (built-in bridges) | Tor is blocked (Iran, Russia, China, etc.) |
| **WebTunnel** | Ordinary HTTPS/WebSocket traffic to a website | bridge lines | Deep packet inspection blocks Snowflake |
| **obfs4** | Random-looking bytes to unlisted bridges | bridge lines | Public relay IPs are blocked |
| **Custom** | Any bridge lines you paste | bridge lines | You received bridges from a friend or the Tor Project |

Free bridge lines: <https://bridges.torproject.org>, Telegram [@GetBridgesBot](https://t.me/GetBridgesBot),
or email `bridges@torproject.org` from Gmail or Riseup.

Snowflake, WebTunnel and obfs4 run through **lyrebird**, the Tor Project's pluggable-transport binary. Release builds
ship it automatically (`scripts/fetch-lyrebird.sh` pulls it from the official Tor Expert Bundle).

## Exit locations (regions)

Pick where your traffic appears to come from, or **Fastest** (any country). Europe has most of Tor's
exit capacity, so the app offers the **Netherlands, Germany, Sweden, Austria, France, Norway, Romania,
Switzerland, Denmark, Luxembourg, Bulgaria, Italy, Finland, United Kingdom** and Russia, plus the
**United States**, Singapore and the UAE. In the app, tap **Check live availability**
while connected. It fetches the Tor Project's live relay list (Onionoo) *through Tor* and shows how many
**stable** exit relays each country has. From a terminal:

```bash
freevpn regions              # rank all countries by exit capacity and stability
```

```bash
freevpn --exit-country us    # us, gb, sg, ae, ru, de, nl, ch, ...
```

What to expect: the US, Germany and the Netherlands host most Tor exit capacity, so they're fast and stable.
The UK has fewer exits. Singapore and Russia have only a handful, so connections are slower and break more often.
The UAE usually has **no** Tor exits at all, so that choice may fail to connect. The live check shows current numbers.

> **If you're *inside* Russia or the UAE**, the exit country doesn't help you connect. Both countries block
> Tor, so choose the **Snowflake** or **WebTunnel** route to get in.

## Technology

| Layer | Choice | Why |
|---|---|---|
| Tor client | **Arti 0.48** (`arti-client`) | Memory-safe Rust; the Tor Project's successor to C tor; embeddable as a library |
| Censorship circumvention | Arti bridges + **lyrebird** PTs | Snowflake, WebTunnel, obfs4 from one binary |
| Device-wide VPN | **tun2proxy** (userspace TCP/IP stack) + Android `VpnService` | Packets become Tor streams; fake-IP DNS so lookups never leak |
| App shell | **Tauri 2** | One Rust and web codebase for macOS, Windows, Linux and Android; ~10 MB installers |
| UI | **Svelte 5** (runes) + Vite 7 + TypeScript | Small, fast, reactive; D-pad focus styles for TV |
| TLS | rustls + ring | No OpenSSL; cross-compiles cleanly to Android and Windows ARM |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full design.

## How it protects you, per platform

| Platform | Mode | What's covered |
|---|---|---|
| **Android** (phones, tablets) | Full VPN (`VpnService` → TUN → Tor) | All apps, all TCP; DNS through Tor; IPv6 captured; non-DNS UDP blocked |
| **Google TV / Android TV** | Same APK (leanback launcher, D-pad UI) | Same as Android. See [roadmap](#roadmap) |
| **macOS / Windows / Linux** | System proxy + local SOCKS5/HTTP proxy on `127.0.0.1:9150` | Browsers and apps that honour the system proxy. Other apps can point at the proxy manually |

> **Honest limits:** Tor carries TCP only, so UDP apps (most games, WebRTC calls, QUIC) won't work through it. Tor
> is slower than a commercial VPN, and some sites block Tor exits. For strong anonymity in a browser, use Tor
> Browser: a VPN-style tunnel hides your IP, but it doesn't stop browser fingerprinting.

## Repository layout

```
crates/freevpn-core/        Engine: Arti client, routes/bridges, mixed SOCKS5+HTTP proxy, TUN bridge, system proxy
crates/freevpn-cli/         `freevpn` headless binary (servers, Raspberry Pi, scripting)
apps/freevpn/               Tauri 2 app (Svelte 5 UI in src/, Rust shell in src-tauri/)
plugins/tauri-plugin-vpn/   Android VpnService bridge (Kotlin) for Tauri
scripts/                    fetch-lyrebird.sh, patch-android-tv.py
.github/workflows/          CI (fmt, clippy, tests, Android check) and Release (all platforms)
```

## Build

Prerequisites: Rust ≥ 1.89, Node 22 + pnpm 10, plus [Tauri's system dependencies](https://v2.tauri.app/start/prerequisites/).

```bash
cd apps/freevpn && pnpm install
```

```bash
pnpm tauri dev
```

Desktop release build (with the bundled transport):

```bash
scripts/fetch-lyrebird.sh linux-x86_64        # or macos-aarch64, windows-x86_64, ...
```

```bash
cd apps/freevpn && pnpm tauri build --config src-tauri/tauri.release.conf.json
```

Android (needs the Android SDK, NDK r27+ and Java 17):

```bash
cd apps/freevpn && pnpm tauri android init && pnpm tauri icon app-icon.svg && python3 ../../scripts/patch-android-tv.py
```

```bash
for p in android-aarch64 android-armv7 android-x86_64 android-x86; do scripts/fetch-lyrebird.sh $p; done
```

```bash
cd apps/freevpn && pnpm tauri android build --apk
```

Headless CLI:

```bash
cargo run -p freevpn-cli --release -- --route snowflake --system-proxy
```

Tagging `v*` runs `.github/workflows/release.yml`, which builds `.dmg`/`.app` (Apple Silicon + Intel), `.msi`/`.exe`,
`.deb`/`.rpm`/`.AppImage`, and an Android `.apk`/`.aab` that also installs on Google TV.

## Roadmap

- [ ] **Desktop full-tunnel (TUN) mode**: bind Arti's relay sockets to the physical interface through a custom
      `tor-rtcompat` runtime so a TUN default route can't loop. Needs a privileged helper (macOS
      NetworkExtension, Windows service + Wintun, Linux `CAP_NET_ADMIN`).
- [ ] **Google TV polish**: TV-specific layout tests, banner art, and a Play Store TV listing.
- [ ] Exit-country selection (Arti `geoip`, currently experimental).
- [ ] Per-app split tunnelling on Android (`addAllowedApplication`).
- [ ] Automatic route fallback: Direct → Snowflake → WebTunnel when bootstrap stalls.
- [ ] Auto-fetch bridges with Arti's Moat/Rdsys client once it stabilises.
- [ ] iOS (NetworkExtension packet tunnel).
- [ ] Reproducible builds and signed releases.

## License

GPL-3.0-or-later. Tor and Arti are trademarks/projects of The Tor Project, Inc. Ondu is not affiliated with or
endorsed by The Tor Project.

## Menu bar, notifications and settings (desktop)

Closing the window keeps Ondu running in the menu bar. The shield icon fills in while you're
protected; its menu connects and disconnects, changes exit location, gets a new identity, opens
Settings and checks for updates. Settings cover open at login, connect on launch, Dock icon (macOS),
notifications, system proxy, proxy port, bridge lines and automatic updates.

**macOS password, once.** Recent macOS versions need admin rights to change proxy settings. The
first time you connect, Ondu asks for your password once and installs `/etc/sudoers.d/ondu`, a rule
that lets only your user run only `networksetup -setsocksfirewallproxy` and
`-setsocksfirewallproxystate` without a password. After that, connecting and disconnecting never
ask. To remove it: `sudo rm /etc/sudoers.d/ondu`.

## Releases and auto-update (macOS)

```bash
scripts/release-macos.sh --publish
```

This builds the `.dmg` plus a signed update archive, writes `latest.json` and creates the GitHub release
`macos-v<version>`. Installed copies check
`https://github.com/xtuae/ondu/releases/latest/download/latest.json` every six hours and install an
update only if its signature matches the public key in `tauri.conf.json`. The private key lives outside
the repo (`~/.tauri/ondu-updater.key`, or set `ONDU_UPDATER_KEY`); keep a backup, because without it
existing installs can't be updated. Bump `version` in `tauri.conf.json`, `Cargo.toml` and
`package.json` before each release.
