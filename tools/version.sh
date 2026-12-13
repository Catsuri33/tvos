#!/bin/sh
# The system's version, in one place: [workspace.package] in src/Cargo.toml.
# Everything reads it from there: every crate (CARGO_PKG_VERSION), the
# Buildroot package (matte.mk), the image's /etc/matte/version
# (post-build.sh), the nightly's number.
#
#   tools/version.sh            print it
#   tools/version.sh <version>  set it: src/Cargo.toml and the workspace's
#                               crates in src/Cargo.lock (builds use
#                               --locked)
#
# <version> is semver (https://semver.org): MAJOR.MINOR.PATCH, then
# optionally -PRERELEASE and +BUILD. CI sets the release tag
# (0.3.0-beta.4) or the nightly's (0.3.0-nightly.20261213) before it
# builds; the change is never committed.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TOML="$ROOT/src/Cargo.toml"
LOCK="$ROOT/src/Cargo.lock"

current() {
    awk '/^\[/ { s = ($0 == "[workspace.package]") }
         s && /^version = "/ { gsub(/^version = "|"$/, ""); print; exit }' "$TOML"
}

if [ $# -eq 0 ]; then
    v=$(current)
    [ -n "$v" ] || { echo "no version in [workspace.package] of $TOML" >&2; exit 1; }
    echo "$v"
    exit 0
fi
[ $# -eq 1 ] || { echo "usage: tools/version.sh [version]" >&2; exit 2; }
NEW="$1"

# semver.org's grammar: numbers without leading zeros, dot-separated
# identifiers of [0-9A-Za-z-], numeric prerelease ones without leading
# zeros either.
N='(0|[1-9][0-9]*)'
ID='([0-9]*[A-Za-z-][0-9A-Za-z-]*|0|[1-9][0-9]*)'
BUILD='[0-9A-Za-z-]+'
if ! printf '%s\n' "$NEW" | grep -Eqx "$N\.$N\.$N(-$ID(\.$ID)*)?(\+$BUILD(\.$BUILD)*)?"; then
    echo "tools/version.sh: $NEW is not a semver version (X.Y.Z[-pre][+build])" >&2
    exit 1
fi

# Cargo.toml: the version line of [workspace.package] only.
tmp="$TOML.tmp.$$"
awk -v v="$NEW" '/^\[/ { s = ($0 == "[workspace.package]") }
     s && /^version = "/ && !done { print "version = \"" v "\""; done = 1; next }
     { print }' "$TOML" > "$tmp"
mv "$tmp" "$TOML"

# Cargo.lock: the workspace's crates are the packages without a source.
tmp="$LOCK.tmp.$$"
awk -v v="$NEW" '
    function flush() { for (i = 1; i <= n; i++) print buf[i]; n = 0 }
    function bump() { if (!src) for (i = 1; i <= n; i++) if (buf[i] ~ /^version = "/) buf[i] = "version = \"" v "\"" }
    /^\[\[package\]\]$/ { flush(); inpkg = 1; src = 0 }
    /^$/ && inpkg { bump(); flush(); inpkg = 0; print; next }
    inpkg { if ($0 ~ /^source = /) src = 1; buf[++n] = $0; next }
    { print }
    END { if (inpkg) bump(); flush() }' "$LOCK" > "$tmp"
mv "$tmp" "$LOCK"

[ "$(current)" = "$NEW" ] || { echo "tools/version.sh: $TOML still says $(current)" >&2; exit 1; }
echo "$NEW"
