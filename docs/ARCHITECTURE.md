# Architecture

```
            ┌──────────────────────── FreeVPN app (Tauri 2) ────────────────────────┐
            │  Svelte 5 UI  ──invoke/events──▶  src-tauri (commands, tray, settings)│
            └───────────────────────────────────────┬───────────────────────────────┘
                                                    │
                                     ┌──────────────▼──────────────┐
                                     │        freevpn-core         │
  apps / browsers ──SOCKS5/HTTP────▶ │  mixed proxy (127.0.0.1:9150)│
  (system proxy on desktop)          │          │                  │
                                     │          ▼                  │
  Android VpnService TUN fd ───────▶ │  tun2proxy (userspace       │
  (all device packets)               │  TCP/IP, fake-IP DNS) ──────┤──▶ SOCKS5 to the proxy above
                                     │          │                  │
                                     │          ▼                  │
                                     │  Arti TorClient ── routes ──┼──▶ Direct relays
                                     │                             │──▶ lyrebird: Snowflake / WebTunnel / obfs4
                                     └─────────────────────────────┘
```

## freevpn-core

* **`Engine`**: owns the Arti `TorClient`, publishes `Status` through a `tokio::sync::watch` channel
  (`Disconnected → Connecting{progress} → Connected{tun}` or `Error`), and keeps live traffic counters.
  * `start()` binds the proxy port *first* (so a busy port fails fast), builds the Arti config from
    `EngineConfig` (data dir and route), bootstraps with progress events, then serves the proxy.
  * `new_identity()` swaps in `TorClient::isolated_client()`: new connections get fresh circuits and
    usually a new exit IP.
  * `attach_tun_fd(fd, mtu)` (Unix) starts the TUN bridge as a child task of the engine's shutdown token.
* **`routes`**: maps the UI route choice to Arti `bridges` and `transports` config. Snowflake falls back to the
  Tor Project's default bridges; other routes need user bridge lines. `lyrebird` is configured as a
  managed pluggable transport, launched on demand.
* **`proxy`**: one port that sniffs the first byte. `0x05` means SOCKS5 (no-auth or any user/pass, CONNECT).
  A capital letter means HTTP (`CONNECT host:port` tunnels, or absolute-form `GET http://…` requests rewritten
  to origin-form with `Connection: close`). Host names are passed to Tor unresolved.
* **`tun`**: `tun2proxy::general_run_async` with `ArgDns::Virtual`. DNS queries are answered with addresses from
  198.18.0.0/15, and the matching TCP connection is sent to SOCKS with the *original host name*, so Tor
  resolves it at the exit. Non-DNS UDP is dropped, because Tor carries only TCP.
* **`sysproxy`**: best-effort OS proxy configuration (`networksetup` on macOS, the WinINET registry on Windows,
  `gsettings` or `kwriteconfig5` on Linux). Always restored on disconnect and app exit.

## Android

`plugins/tauri-plugin-vpn` is a Tauri mobile plugin:

1. `prepare` calls `VpnService.prepare()` and shows the system consent dialog.
2. `start` makes `FreeVpnService` build the interface: `10.111.222.1/24` + `fd66:f7ee:7c0::1/64`, default
   routes for IPv4 and IPv6 (so nothing leaks), DNS `10.111.222.2` (answered in-tunnel), and
   **`addDisallowedApplication(own package)`** so Arti's own relay connections bypass the tunnel. The fd
   is `detachFd()`-ed and returned to Rust, which owns and closes it.
3. `onRevoke` fires a `revoked` plugin event, and the UI disconnects.

The VpnService is bound by the system while the interface is up, which keeps the app process (and the Rust
engine inside it) alive in the background.

**Google TV**: the plugin manifest declares `leanback` and `touchscreen` as not required.
`scripts/patch-android-tv.py` adds `LEANBACK_LAUNCHER`, a TV banner, and legacy JNI packaging (so
`liblyrebird.so` is extracted and executable). The UI switches to a two-column layout on large screens and
has strong `:focus-visible` rings for D-pad navigation.

## Desktop

Desktop uses system-proxy mode because a full TUN default route would also capture Arti's own
connections to Tor relays (a routing loop). Android avoids this by excluding the app from the VPN. The planned
desktop fix is a custom `tor-rtcompat` TCP provider that binds relay sockets to the physical interface
(`IP_BOUND_IF` on macOS, `IP_UNICAST_IF` on Windows, `SO_BINDTODEVICE` or fwmark on Linux), plus a privileged helper
to create the TUN device.

## Threat model (short)

* Protects: your IP from sites you visit, your browsing from your ISP or local network, DNS leaks (in TUN mode),
  and Tor blocking (with bridges).
* Doesn't protect: browser fingerprinting and logged-in accounts (use Tor Browser), UDP traffic, or a
  compromised device.
