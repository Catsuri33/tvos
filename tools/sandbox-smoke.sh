#!/bin/sh
# Run the app sandbox's spec (decision 0037) with an OCI runtime on the
# development host, rootless, and try to escape from inside. The payload is
# the Buildroot target rootfs (it has a shell and busybox), not an erofs.
#
#   tools/sandbox-smoke.sh [runtime]       (default: crun, else runc)
#
# Rootless differs from the box: no cgroup limits (the host's systemd owns
# the cgroup tree; resources are dropped from the spec here) and the app's
# uid is yours. Everything else is the spec appd writes. On the box itself
# the same probes run as tests/apps/escape.sh.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RUNTIME="${1:-$(command -v crun || command -v runc)}"
TARGET="$ROOT/output/qemu/target"
[ -x "$TARGET/bin/busybox" ] || { echo "no $TARGET (just image)"; exit 1; }
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
mkdir -p "$W/data" "$W/cache" "$W/sockets" "$W/state" "$W/bundle" "$W/other-app"
echo secret > "$W/other-app/token"
touch "$W/sockets/ui.sock" "$W/sockets/lifecycle.sock"
cp "$ROOT/tests/apps/escape.sh" "$W/data/escape.sh"

for net in no yes; do
    perms='"ui"'
    [ "$net" = yes ] && perms='"network"'
    cat > "$W/manifest.json" <<EOF
{"schemaVersion":1,"id":"dev.matte.escape","version":"1.0.0","name":"Escape",
 "entrypoint":["/bin/sh","/data/escape.sh","$net"],"arch":"x86_64",
 "min_api":{"ui":1},"permissions":[$perms],"limits":{"memory_mib":64,"pids":32}}
EOF
    (cd "$ROOT/src" && cargo run -q -p matte-sandbox --example print-spec -- \
        "$W/manifest.json" "$(id -u)" "$TARGET" "$W/data" "$W/cache" "$W/sockets") |
        python3 -c '
import json, sys
s = json.load(sys.stdin)
# Rootless on a desktop: the host owns cgroups, and only your own uid can
# be mapped (as root inside, with no capability, like the root
# mapping on the box, where the app itself runs as 1000).
del s["linux"]["resources"]
del s["linux"]["cgroupsPath"]
me = int(sys.argv[1])
s["linux"]["uidMappings"] = [{"containerID": 0, "hostID": me, "size": 1}]
s["linux"]["gidMappings"] = [{"containerID": 0, "hostID": me, "size": 1}]
s["process"]["user"] = {"uid": 0, "gid": 0}
s["process"]["args"].append("0")
json.dump(s, sys.stdout, indent=1)' "$(id -u)" > "$W/bundle/config.json"
    echo "== network permission: $net"
    "$RUNTIME" --root "$W/state" run --bundle "$W/bundle" "matte-escape-$$-$net"
done
