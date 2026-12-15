#!/bin/sh
# The Xbox Wireless Adapter's firmware (decision 0063), for real: devd
# downloads every model's cabinet from Microsoft (policy/xbox-adapter.toml),
# takes the firmware out, checks its SHA-256 and saves it, in a temporary
# folder. Needs the internet. Run it when Microsoft's links may have moved.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
cd "$(dirname "$0")/../src"
MATTE_POLICY_DIR="$PWD/../policy" exec cargo test -p matte-devd real_download -- --ignored --nocapture
