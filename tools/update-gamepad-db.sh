#!/bin/sh
# Update policy/gamepads/gamecontrollerdb.txt from SDL's controller database
# (github.com/mdqinc/SDL_GameControllerDB): its Linux entries only, with
# the commit they come from in the header. Decision 0064.
#   tools/update-gamepad-db.sh          the latest commit
#   tools/update-gamepad-db.sh <commit> that commit
# Then run `just test -p matte-input` and look at `git diff --stat`.
# Needs curl and git (to name the latest commit).
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac

REPO=https://github.com/mdqinc/SDL_GameControllerDB
DIR="$(cd "$(dirname "$0")/.." && pwd)/policy/gamepads"
COMMIT=${1:-$(git ls-remote "$REPO" HEAD | cut -c1-12)}
RAW=https://raw.githubusercontent.com/mdqinc/SDL_GameControllerDB/$COMMIT
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

curl -fsSL -o "$TMP/db.txt" "$RAW/gamecontrollerdb.txt"
curl -fsSL -o "$DIR/LICENSE" "$RAW/LICENSE"
{
    echo "# SDL's game controller database, its Linux entries only: which control of"
    echo "# a controller is which (src/lib/input/src/sdl.rs, decision 0064)."
    echo "# From $REPO at $COMMIT"
    echo "# (zlib licence: LICENSE next to this file). Update with"
    echo "# tools/update-gamepad-db.sh."
    grep 'platform:Linux' "$TMP/db.txt"
} >"$DIR/gamecontrollerdb.txt"
echo "$(grep -vc '^#' "$DIR/gamecontrollerdb.txt") Linux entries from $COMMIT"
