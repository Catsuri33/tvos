#!/bin/sh
# netd's WireGuard tunnel against a real server (the kernel's, set up with
# `wg`), each in a network namespace of its own: nothing on this PC's
# network changes and no root is needed. The smoke test can't do this: the
# box's kernel has no namespaces.
#   tools/vpn-test.sh [test]     real_tunnel, kill_switch; both by default
# The kill switch's takes about 5 minutes: it looks at every packet the box
# sends while the server vanishes, the cable is pulled and netd restarts.
# Needs wg, ip and ping, and a kernel with WireGuard and user namespaces.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
if [ "${1:-}" != inside ]; then
    cd "$(dirname "$0")/../src"
    BIN=$(cargo test -p matte-netd --no-run 2>&1 | sed -n 's/.*(\(target[^)]*\)).*/\1/p')
    [ -x "$BIN" ] || { echo "matte-netd's tests didn't build"; exit 1; }
    for t in ${1:-real_tunnel kill_switch}; do
        unshare -Urnm "$(command -v sh)" ../tools/vpn-test.sh inside "$PWD/$BIN" "$t"
    done
    exit
fi

DATA="$(mktemp -d)"
trap 'kill "$SERVER" 2>/dev/null || true; umount /run /etc 2>/dev/null || true; rm -rf "$DATA"' EXIT
# The server's namespace, held by a sleeping process.
unshare -n sleep 1200 &
SERVER=$!
sleep 0.5
server() { nsenter -t "$SERVER" -n "$@"; }

ip link set lo up
ip link add box0 type veth peer name srv0 netns "$SERVER"
ip addr add 192.168.50.2/24 dev box0
ip link set box0 up
ip route add default via 192.168.50.1 metric 100

umask 077
wg genkey > "$DATA/server"
wg genkey > "$DATA/box"
wg genpsk > "$DATA/psk"
server ip link set lo up
server ip addr add 192.168.50.1/24 dev srv0
server ip link set srv0 up
server ip addr add 198.51.100.1/32 dev lo      # its public address
server ip link add wgs type wireguard
server wg set wgs listen-port 51820 private-key "$DATA/server" \
    peer "$(wg pubkey < "$DATA/box")" preshared-key "$DATA/psk" allowed-ips 10.9.0.2/32
server ip addr add 10.9.0.1/24 dev wgs
server ip addr add 203.0.113.9/32 dev wgs      # "the internet", behind it
server ip link set wgs up
# Linux answers for all its addresses on every interface: refuse what is
# behind the tunnel when it comes from outside it.
server ip rule add pref 100 lookup local
server ip rule del pref 0
server ip rule add pref 10 iif srv0 to 10.9.0.0/24 blackhole
server ip rule add pref 11 iif srv0 to 203.0.113.0/24 blackhole

VPN_CONF="[Interface]
PrivateKey = $(cat "$DATA/box")
Address = 10.9.0.2/24
DNS = 10.9.0.1
[Peer]
PublicKey = $(wg pubkey < "$DATA/server")
PresharedKey = $(cat "$DATA/psk")
Endpoint = 198.51.100.1:51820
AllowedIPs = 0.0.0.0/0, ::/0"
export VPN_CONF
# netd writes /run/dns/resolv.conf: not this PC's. (NixOS has its programs
# under /run.)
mkdir "$DATA/run"
[ ! -e /run/current-system ] || ln -s "$(readlink -f /run/current-system)" "$DATA/run/current-system"
# Names are asked where /run/dns/resolv.conf says, as on the box.
mkdir "$DATA/etc"
ln -s /run/dns/resolv.conf "$DATA/etc/resolv.conf"
echo "hosts: files dns" > "$DATA/etc/nsswitch.conf"
echo "127.0.0.1 localhost" > "$DATA/etc/hosts"
mount --bind "$DATA/etc" /etc
mount --bind "$DATA/run" /run
export VPN_SERVER_PID="$SERVER"
# Time servers by address: the kill switch keeps names in anyway.
mkdir "$DATA/policy"
echo 'servers = ["192.0.2.123"]' > "$DATA/policy/time.toml"
MATTE_POLICY_DIR="$DATA/policy" MATTE_DATA_DIR="$DATA" MATTE_RUN_DIR="$DATA/run/matte" "$2" --ignored --exact "vpn::tests::$3" --nocapture
