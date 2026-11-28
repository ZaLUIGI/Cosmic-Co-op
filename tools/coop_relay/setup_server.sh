#!/bin/sh
# Installs coop_relay as an always-on service on a Linux server (Debian or Ubuntu; run as root).
#
# Copy this file and coop_relay.cpp to the server, then run it there:
#   scp tools/coop_relay/coop_relay.cpp tools/coop_relay/setup_server.sh root@<server>:
#   ssh root@<server> sh setup_server.sh
# Running it again rebuilds from the coop_relay.cpp next to it and restarts the service.
#
# Afterwards the room server listens on UDP 27016 (room codes, the public list and relayed game
# traffic all use that one port). The server's own firewall is opened here (ufw, or plain iptables
# as on Oracle Cloud images); a cloud provider's firewall in front of the server (Hetzner Firewall,
# Oracle security list, AWS security group...) has to allow UDP 27016 in its web console.
set -eu

PORT=27016
DIR=/opt/coop_relay
SRC="$(dirname "$0")/coop_relay.cpp"

[ "$(id -u)" = 0 ] || { echo "run as root (sudo sh $0)"; exit 1; }
[ -f "$SRC" ] || { echo "coop_relay.cpp must be next to this script"; exit 1; }

echo "== compiler"
if ! command -v g++ >/dev/null 2>&1; then
    apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq g++ >/dev/null
fi

echo "== build"
mkdir -p "$DIR"
cp "$SRC" "$DIR/coop_relay.cpp"
g++ -O2 -std=c++17 -o "$DIR/coop_relay.new" "$DIR/coop_relay.cpp"
mv "$DIR/coop_relay.new" "$DIR/coop_relay"

echo "== service"
id coop_relay >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin coop_relay
cat > /etc/systemd/system/coop-relay.service <<EOF
[Unit]
Description=Galaxy2Coop room server (coop_relay)
After=network-online.target
Wants=network-online.target

[Service]
User=coop_relay
ExecStart=$DIR/coop_relay --port $PORT --bind 0.0.0.0
Restart=always
RestartSec=2
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes

[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable coop-relay >/dev/null 2>&1
systemctl restart coop-relay

echo "== firewall"
if command -v ufw >/dev/null 2>&1 && ufw status | grep -q "Status: active"; then
    ufw allow $PORT/udp >/dev/null
    echo "ufw: opened UDP $PORT"
elif command -v iptables >/dev/null 2>&1; then
    # (Oracle Cloud's Ubuntu images reject everything but SSH in iptables)
    iptables -C INPUT -p udp --dport $PORT -j ACCEPT 2>/dev/null || iptables -I INPUT -p udp --dport $PORT -j ACCEPT
    if command -v netfilter-persistent >/dev/null 2>&1; then netfilter-persistent save >/dev/null 2>&1 || true; fi
    echo "iptables: opened UDP $PORT"
else
    echo "no ufw or iptables found: nothing to open here"
fi

sleep 1
if systemctl is-active --quiet coop-relay; then
    echo "== done: coop_relay is running on UDP $PORT"
    echo "   logs: journalctl -u coop-relay -f"
else
    echo "== coop_relay did not start:"
    journalctl -u coop-relay -n 20 --no-pager
    exit 1
fi
