#!/bin/sh
# Check a kernel .config for what the app sandbox needs (decision 0037).
#   tools/check-kernel.sh <path/to/.config>     (default: /proc/config.gz)
# Fails, listing them, when a required option is missing; prints the
# optional ones that are missing and what is lost without them.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
CONFIG="${1:-/proc/config.gz}"
case "$CONFIG" in
    *.gz) TEXT="$(zcat "$CONFIG")" ;;
    *) TEXT="$(cat "$CONFIG")" ;;
esac

has() {
    printf '%s\n' "$TEXT" | grep -q "^CONFIG_$1=[ym]"
}

missing=0
for opt in NAMESPACES USER_NS PID_NS IPC_NS UTS_NS CGROUPS MEMCG CGROUP_PIDS \
           CGROUP_SCHED SECCOMP SECCOMP_FILTER EROFS_FS BLK_DEV_LOOP FS_VERITY \
           MEMFD_CREATE TMPFS FILE_LOCKING; do
    if ! has "$opt"; then
        echo "MISSING (required): CONFIG_$opt"
        missing=1
    fi
done

# Optional: (option, what is lost without it).
while IFS='|' read -r opt lost; do
    [ -n "$opt" ] || continue
    has "$opt" || echo "missing (optional): CONFIG_$opt: $lost"
done <<'OPTIONAL'
SECURITY_LANDLOCK|abstract Unix sockets are not scoped per app (Landlock ABI 6, kernel 6.12+)
QUOTA|no disk limit on apps' data and cache
CGROUP_FREEZER|cgroup v1 freezer only; v2's cgroup.freeze is in core since 5.2
BPF_SYSCALL|no later per-app network policy (cgroup socket hooks)
CGROUP_BPF|no later per-app network policy (cgroup socket hooks)
OPTIONAL

if printf '%s\n' "$TEXT" | grep -q '^CONFIG_LSM='; then
    printf '%s\n' "$TEXT" | grep '^CONFIG_LSM=' | grep -q landlock ||
        echo "missing (optional): landlock in CONFIG_LSM (or lsm=landlock on the command line)"
fi

if [ "$missing" -ne 0 ]; then
    echo "the app sandbox can't run on this kernel"
    exit 1
fi
echo "ok: the app sandbox can run on this kernel"
