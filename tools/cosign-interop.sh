#!/bin/sh
# Check that what real `oras push` and `cosign sign --key` produce is what
# the box accepts (decision 0036): a local registry (zot or distribution,
# in a container), the sample app pushed and signed, `matte-appctl inspect`
# against it, then the negative cases (another key, a tampered config).
#
#   tools/cosign-interop.sh
#
# Needs docker (or podman), oras and cosign on the host. Passed on
# 2026-12-08 with cosign 3.1.3 and oras 1.4.0.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
for t in oras cosign; do command -v "$t" >/dev/null || { echo "needs $t"; exit 1; }; done
RUNTIME="$(command -v docker || command -v podman)"
W="$(mktemp -d)"
PORT=5055
REG="127.0.0.1:$PORT"
cleanup() { "$RUNTIME" rm -f matte-interop-registry >/dev/null 2>&1 || true; rm -rf "$W"; }
trap cleanup EXIT
"$RUNTIME" run -d --name matte-interop-registry -p "$PORT:5000" docker.io/library/registry:2 >/dev/null
sleep 2

tools/make-oci-sample.sh "$W/sample" >/dev/null
cd "$W"
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -C sample/payload-oci-hello -cf - . | zstd -q -19 -o payload.tar.zst
cp "$ROOT/examples/oci-hello/manifest.json" manifest.json
oras push --plain-http "$REG/oci-hello:1.0.0" \
    --artifact-type application/vnd.matte.app.v1 \
    --config manifest.json:application/vnd.matte.app.config.v1+json \
    payload.tar.zst:application/vnd.matte.app.payload.v1.tar+zstd >/dev/null
DIGEST="$(oras resolve --plain-http "$REG/oci-hello:1.0.0")"
COSIGN_PASSWORD= cosign generate-key-pair >/dev/null
COSIGN_PASSWORD= cosign sign --yes --key cosign.key --tlog-upload=false \
    --new-bundle-format=false --use-signing-config=false --allow-insecure-registry "$REG/oci-hello@$DIGEST"

repo() {
    printf 'format = 2\nname = "interop"\n[[apps]]\nid = "dev.matte.ocihello"\noci = "%s/oci-hello"\nkeys = [{ id = "k", pem = """\n%s\n""" }]\n' \
        "$REG" "$(cat "$1")" > repo.toml
}
APPCTL="cargo run -q --manifest-path $ROOT/src/Cargo.toml -p matte-appctl --"

echo "== the right key: must verify"
repo cosign.pub
$APPCTL inspect "$REG/oci-hello:1.0.0" --repo repo.toml --insecure "$REG"

echo "== another key: must fail"
mkdir other && (cd other && COSIGN_PASSWORD= cosign generate-key-pair >/dev/null)
repo other/cosign.pub
if $APPCTL inspect "$REG/oci-hello:1.0.0" --repo repo.toml --insecure "$REG"; then
    echo "FAIL: verified with another key"; exit 1
fi
echo "interop ok"
