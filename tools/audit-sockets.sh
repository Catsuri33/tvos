#!/bin/sh
# On a booted box (or the QEMU image's serial shell): the listening
# sockets an app sharing the host network could reach (decision 0037).
# Fails on an abstract Unix socket or a TCP/UDP listener not listed here.
#
#   sh /usr/share/matte/audit-sockets.sh [--allow-udp PORT]...
#   (or pipe this file to sh)
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
# Expected: no abstract sockets, no TCP listener, and on UDP only DHCP's
# client (68) and WireGuard (51820: the kernel's, every packet
# authenticated). --allow-udp adds a port (the QEMU image's Wi-Fi testbed
# runs a DHCP server on 67).
ALLOWED_UDP="68 51820"
while [ $# -gt 0 ]; do
    case "$1" in
        --allow-udp) [ $# -ge 2 ] || { echo "usage: audit-sockets.sh [--allow-udp PORT]..." >&2; exit 2; }
                     ALLOWED_UDP="$ALLOWED_UDP $2"; shift 2 ;;
        --allow-udp=*) ALLOWED_UDP="$ALLOWED_UDP ${1#*=}"; shift ;;
        *) echo "usage: audit-sockets.sh [--allow-udp PORT]..." >&2; exit 2 ;;
    esac
done
bad=0
# /proc/net/unix: path column; '@' starts an abstract name. Listening = 01.
awk 'NR > 1 && $6 == "01" && $8 ~ /^@/ { print $8 }' /proc/net/unix | sort -u | while read -r s; do
    echo "FAIL abstract socket listening: $s"
    echo x > /tmp/.audit-bad
done
for f in /proc/net/tcp /proc/net/tcp6; do
    [ -f "$f" ] || continue
    # State 0A = LISTEN; local port is hex after the colon.
    awk 'NR > 1 && $4 == "0A" { split($2, a, ":"); print a[2] }' "$f" | while read -r hex; do
        echo "FAIL TCP listener on port $((0x$hex))"
        echo x > /tmp/.audit-bad
    done
done
for f in /proc/net/udp /proc/net/udp6; do
    [ -f "$f" ] || continue
    awk 'NR > 1 { split($2, a, ":"); print a[2] }' "$f" | sort -u | while read -r hex; do
        port=$((0x$hex))
        case " $ALLOWED_UDP " in *" $port "*) ;; *) echo "FAIL UDP socket on port $port"; echo x > /tmp/.audit-bad ;; esac
    done
done
if [ -f /tmp/.audit-bad ]; then rm -f /tmp/.audit-bad; exit 1; fi
echo "audit ok: no abstract or unexpected network listeners"
