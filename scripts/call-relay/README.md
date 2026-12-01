# Ondu call relay

Voice and video calls use UDP, which Tor can't carry. On Android, Ondu can wrap call traffic
in a TCP connection that goes **through Tor** to a call relay, which sends it on as real UDP:

```
phone ── Tor (3 relays) ── call relay ── WhatsApp / Telegram / … call servers
```

The local network only sees Tor (or Snowflake), so calls work even where the network blocks
them. Expect a short delay: Tor adds roughly 0.3–1 s.

## Run one

Any small Linux server outside the blocking country (1 vCPU, 512 MB, Ubuntu or Debian):

```bash
curl -fsSL https://raw.githubusercontent.com/xtuae/ondu/main/scripts/call-relay/setup.sh | sudo bash
```

Then allow inbound **TCP 443** in the server's cloud firewall, and in Ondu go to
**Settings → Calls → Call relay**, enter `IP:443`, tap **Test**, and reconnect.

The relay is tun2proxy's `udpgw-server` (pinned version, checksum-verified), running as a
locked-down systemd service (`ondu-call-relay`). Logs: `journalctl -u ondu-call-relay`.

## What the relay can and can't see

- **Can see:** which call servers are reached, when, and how much data flows. Call contents
  stay end-to-end encrypted by the call app.
- **Can't see:** who is calling. Connections arrive from Tor exit relays, not from phones.

The relay has no password, so anyone who knows its address can send UDP through it. Keep the
address to the people you share Ondu with, and watch the server's traffic.
