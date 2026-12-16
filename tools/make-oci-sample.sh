#!/bin/sh
# Build the sample sandboxed apps (decisions 0035 to 0039) as signed OCI
# artifacts: examples/oci-hello (an animation, the drives listed),
# examples/oci-escape (escape probes), examples/hello-sandboxed (Slint and
# the design system), examples/gamepad-sandboxed (the controllers in full)
# and examples/realtime-stream-sandboxed (a game-like stream, its clip made
# by its make-clip.sh: needs ffmpeg with libx264). Each is built static,
# packed into an OCI layout <out>/<name> at tag 1.0.0 (with its share/
# folder as /app/share), and a repository file (format 2) holding the
# development key lists them all.
#
#   tools/make-oci-sample.sh [out]        (default: output/oci-sample)
#
# Then, on a box or in QEMU with <out> on it (tools/qemu-apps.py):
#   matte-appctl install oci:<out>/oci-hello:1.0.0 --repo <out>/matte-repo.toml
# The key is a development key made here (key.pem stays in <out>); real
# releases are signed by CI with cosign (docs/apps/oci-publishing.md).
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/output/oci-sample}"
mkdir -p "$OUT"
APPCTL="cargo run -q --manifest-path $ROOT/src/Cargo.toml -p matte-appctl --"
[ -f "$OUT/key/key.pem" ] || $APPCTL keygen "$OUT/key" >/dev/null

{
    echo "format = 2"
    echo 'name = "Sample apps (development key)"'
} > "$OUT/matte-repo.toml"

for name in oci-hello oci-escape hello-sandboxed gamepad-sandboxed realtime-stream-sandboxed; do
    EX="$ROOT/examples/$name"
    (cd "$EX" && RUSTFLAGS="-C target-feature=+crt-static" \
        cargo build -q --release --target x86_64-unknown-linux-gnu)
    BIN="$EX/target/x86_64-unknown-linux-gnu/release/$name"
    if objdump -p "$BIN" | grep -q NEEDED; then
        echo "$name isn't static: the payload has no libraries"; exit 1
    fi
    STAGE="$OUT/payload-$name"
    rm -rf "$STAGE" "$OUT/$name"
    mkdir -p "$STAGE/app/bin"
    cp "$BIN" "$STAGE/app/bin/$name"
    # Files the app reads (a clip), made once by the example's own script.
    if [ -x "$EX/make-clip.sh" ] && [ ! -d "$EX/share" ]; then "$EX/make-clip.sh"; fi
    if [ -d "$EX/share" ]; then cp -r "$EX/share" "$STAGE/app/share"; fi
    id=$(sed -n 's/.*"id": "\([^"]*\)".*/\1/p' "$EX/manifest.json")
    BANNER=""
    [ -f "$EX/banner.png" ] && BANNER="--banner $EX/banner.png"
    $APPCTL pack "$EX/manifest.json" "$STAGE" "$OUT/$name" --tag 1.0.0 \
        --key "$OUT/key/key.pem" --reference "ghcr.io/richarddorian/$name" $BANNER >/dev/null
    {
        echo "[[apps]]"
        echo "id = \"$id\""
        echo "oci = \"ghcr.io/richarddorian/$name\""
        sed -n 's/.*"\(name\|color\)": \("[^"]*"\).*/\1 = \2/p' "$EX/manifest.json"
        echo "summary = \"A sample sandboxed app\""
        printf 'keys = [{ id = "dev", pem = """\n%s\n""" }]\n' "$(cat "$OUT/key/key.pub")"
    } >> "$OUT/matte-repo.toml"
done
for name in oci-hello oci-escape hello-sandboxed gamepad-sandboxed realtime-stream-sandboxed; do
    $APPCTL inspect "oci:$OUT/$name:1.0.0" --repo "$OUT/matte-repo.toml" | grep -E "^(artifact|signature)"
done
