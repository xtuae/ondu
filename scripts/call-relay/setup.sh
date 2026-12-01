#!/usr/bin/env bash
# Set up an Ondu call relay on a fresh Ubuntu/Debian server (run as root):
#
#   curl -fsSL https://raw.githubusercontent.com/xtuae/ondu/main/scripts/call-relay/setup.sh | sudo bash
#
# What it does
#   Installs the UDP gateway from tun2proxy (pinned version, checksum-verified) and runs it as a
#   locked-down systemd service on TCP port 443. Ondu on Android sends voice/video call traffic
#   (UDP) through Tor to this relay inside a TCP connection; the relay sends it on as real UDP.
#
# What the relay can see
#   Which call servers are being reached and when (call contents stay end-to-end encrypted by the
#   call app). It never sees who is calling: connections arrive from Tor exit relays.
#
# Choosing a server: anywhere outside the country whose network blocks calls. Any small VM works
# (1 vCPU, 512 MB). Calls use ~50-100 kbit/s each for voice, more for video.
set -euo pipefail

VERSION="v0.8.5"   # keep in sync with the tun2proxy version Ondu is built with (Cargo.toml)
PORT="${ONDU_RELAY_PORT:-443}"   # 443: most Tor exits allow it, many block unusual ports

case "$(uname -m)" in
  x86_64)  ASSET="tun2proxy-x86_64-unknown-linux-musl.zip"
           SHA="e39ec0e3dfad4805b79077dd705765e5c7d17f1cc6068813cba590e55c6d32d1" ;;
  aarch64) ASSET="tun2proxy-aarch64-unknown-linux-gnu.zip"
           SHA="acd08979c050ebc2cb67a2ee380e741eb784842634e35191f3c52ce54c7ff485" ;;
  *) echo "Unsupported CPU: $(uname -m)"; exit 1 ;;
esac

[[ $EUID -eq 0 ]] || { echo "Run as root (sudo)."; exit 1; }
command -v unzip >/dev/null || { apt-get update -qq && apt-get install -y -qq unzip curl; }

TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
echo "Downloading tun2proxy $VERSION ($ASSET)"
curl -fsSL -o "$TMP/t.zip" "https://github.com/tun2proxy/tun2proxy/releases/download/$VERSION/$ASSET"
echo "$SHA  $TMP/t.zip" | sha256sum -c - >/dev/null || { echo "Checksum mismatch: refusing to install."; exit 1; }
unzip -q -o "$TMP/t.zip" -d "$TMP/x"
BIN="$(find "$TMP/x" -type f -name 'udpgw-server' | head -1)"
[[ -n "$BIN" ]] || { echo "udpgw-server not found in $ASSET"; exit 1; }
install -m 0755 "$BIN" /usr/local/bin/ondu-call-relay

cat > /etc/systemd/system/ondu-call-relay.service <<EOF
[Unit]
Description=Ondu call relay (UDP over TCP gateway)
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=/usr/local/bin/ondu-call-relay --listen-addr 0.0.0.0:$PORT --udp-timeout 60 --verbosity warn
Restart=always
RestartSec=2
DynamicUser=yes
AmbientCapabilities=CAP_NET_BIND_SERVICE
CapabilityBoundingSet=CAP_NET_BIND_SERVICE
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictAddressFamilies=AF_INET AF_INET6
RestrictNamespaces=yes
LockPersonality=yes
MemoryDenyWriteExecute=yes
SystemCallArchitectures=native
LimitNOFILE=65536

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now ondu-call-relay
sleep 1
systemctl is-active --quiet ondu-call-relay || { journalctl -u ondu-call-relay -n 20 --no-pager; exit 1; }

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then ufw allow "$PORT/tcp" >/dev/null; fi

IP="$(curl -fsS4 https://api.ipify.org 2>/dev/null || hostname -I | awk '{print $1}')"
echo
echo "Ondu call relay is running on TCP port $PORT."
echo "In Ondu on Android: Settings → Calls → Call relay → $IP:$PORT"
echo "Make sure your cloud firewall / security group allows inbound TCP $PORT."
