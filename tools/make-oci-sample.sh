#!/bin/sh
# Build examples/oci-hello as a sandboxed app (decisions 0035 to 0039):
# static, packed as a signed OCI artifact into an OCI layout, with a
# repository file (format 2) holding its development key.
#
#   tools/make-oci-sample.sh [out]        (default: output/oci-sample)
#
# Then, on a box or in QEMU with the layout and the repository file on it:
#   tvos-appctl install oci:<out>/oci:1.0.0 --repo <out>/tvos-repo.toml
# The key is a development key made here (key.pem stays in <out>); real
# releases are signed by CI with cosign (docs/apps/oci-publishing.md).
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/output/oci-sample}"
EX="$ROOT/examples/oci-hello"
mkdir -p "$OUT"
(cd "$EX" && RUSTFLAGS="-C target-feature=+crt-static" \
    cargo build -q --release --locked --target x86_64-unknown-linux-gnu)
BIN="$EX/target/x86_64-unknown-linux-gnu/release/oci-hello"
if objdump -p "$BIN" | grep -q NEEDED; then
    echo "oci-hello isn't static: the payload has no libraries"; exit 1
fi
STAGE="$OUT/payload"
rm -rf "$STAGE" "$OUT/oci"
mkdir -p "$STAGE/app/bin"
cp "$BIN" "$STAGE/app/bin/oci-hello"
APPCTL="cargo run -q --manifest-path $ROOT/src/Cargo.toml -p tvos-appctl --"
[ -f "$OUT/key/key.pem" ] || $APPCTL keygen "$OUT/key" >/dev/null
$APPCTL pack "$EX/manifest.json" "$STAGE" "$OUT/oci" --tag 1.0.0 \
    --key "$OUT/key/key.pem" --reference ghcr.io/richarddorian/oci-hello
{
    echo "format = 2"
    echo 'name = "OCI sample (development key)"'
    echo "[[apps]]"
    echo 'id = "dev.tvos.ocihello"'
    echo 'oci = "ghcr.io/richarddorian/oci-hello"'
    printf 'keys = [{ id = "dev", pem = """\n%s""" }]\n' "$(cat "$OUT/key/key.pub")"
} > "$OUT/tvos-repo.toml"
$APPCTL inspect "oci:$OUT/oci:1.0.0" --repo "$OUT/tvos-repo.toml"
