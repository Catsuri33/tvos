#!/bin/sh
# Push a system release to a registry and sign it (decision 0054): one
# manifest per board, an image index tagged with the version, cosign
# signatures on the index and every manifest.
#
#   tools/push-system.sh [--plain-http] [--alias TAG] <repository> <version> <dir>
#
# <dir> holds one folder per board (intel, amd, nvidia, rpi3, rpi4, rpi5),
# each with rootfs.squashfs and the kernel layer: matte.efi on the PC
# boards, kernel.tar on the Pis (both made by the boards' post-image
# scripts). A manifest has artifactType application/vnd.matte.system.v1,
# the annotations org.matte.board and org.opencontainers.image.version,
# and two layers:
#   application/vnd.matte.system.rootfs.squashfs   rootfs.squashfs, as is
#   application/vnd.matte.system.kernel            matte.efi
#   application/vnd.matte.system.kernel.tar        kernel.tar
#
# Signed with the key in $COSIGN_SYSTEM_KEY (a cosign.key's contents; its
# password in $COSIGN_PASSWORD) unless $COSIGN_SYSTEM_KEY is empty: then
# the release is pushed unsigned, and no box will take it.
# --alias adds a moving tag (latest, beta, nightly) for people browsing the
# registry; boxes never read those.
#
# Needs oras, jq, and cosign to sign. CI runs it; it works from a laptop
# signed in to the registry (oras login, cosign login) as well.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
PLAIN=""
ALIASES=""
while [ $# -gt 0 ]; do
    case "$1" in
        -h|--help) help ;;
        --plain-http) PLAIN="--plain-http"; shift ;;
        --alias) ALIASES="$ALIASES $2"; shift 2 ;;
        *) break ;;
    esac
done
[ $# -eq 3 ] || { echo "usage: $0 [--plain-http] [--alias TAG] <repository> <version> <dir>" >&2; exit 2; }
REPO="$1"; VERSION="$2"; DIR="$3"
for t in oras jq; do command -v "$t" >/dev/null || { echo "needs $t" >&2; exit 1; }; done

ENTRIES="[]"
for board_dir in "$DIR"/*/; do
    board=$(basename "$board_dir")
    case "$board" in
        intel|amd|nvidia) arch=amd64; kernel=matte.efi; ktype=application/vnd.matte.system.kernel ;;
        rpi3|rpi4|rpi5)   arch=arm64; kernel=kernel.tar; ktype=application/vnd.matte.system.kernel.tar ;;
        *) echo "skipping $board_dir: not a board" >&2; continue ;;
    esac
    for f in rootfs.squashfs "$kernel"; do
        [ -f "$board_dir/$f" ] || { echo "$board_dir$f is missing" >&2; exit 1; }
    done
    echo "== $board"
    # A tag per board, needed by oras; it isn't a version a box takes
    # (its prerelease part names no channel).
    (cd "$board_dir" && oras push $PLAIN \
        --artifact-type application/vnd.matte.system.v1 \
        --annotation "org.matte.board=$board" \
        --annotation "org.opencontainers.image.version=$VERSION" \
        "$REPO:$VERSION-$board" \
        "rootfs.squashfs:application/vnd.matte.system.rootfs.squashfs" \
        "$kernel:$ktype" >/dev/null)
    desc=$(oras manifest fetch $PLAIN --descriptor "$REPO:$VERSION-$board")
    ENTRIES=$(printf '%s' "$ENTRIES" | jq --argjson d "$desc" --arg a "$arch" --arg b "$board" \
        '. + [{mediaType: $d.mediaType, digest: $d.digest, size: $d.size,
               platform: {architecture: $a, os: "linux"},
               annotations: {"org.matte.board": $b}}]')
done
[ "$(printf '%s' "$ENTRIES" | jq length)" -gt 0 ] || { echo "no board in $DIR" >&2; exit 1; }

INDEX=$(mktemp)
trap 'rm -f "$INDEX"' EXIT
printf '%s' "$ENTRIES" | jq --arg v "$VERSION" \
    '{schemaVersion: 2, mediaType: "application/vnd.oci.image.index.v1+json",
      artifactType: "application/vnd.matte.system.v1",
      manifests: ., annotations: {"org.opencontainers.image.version": $v}}' > "$INDEX"
oras manifest push $PLAIN --media-type application/vnd.oci.image.index.v1+json \
    "$REPO:$VERSION" "$INDEX" >/dev/null
DIGEST=$(oras manifest fetch $PLAIN --descriptor "$REPO:$VERSION" | jq -r .digest)
echo "$REPO:$VERSION is $DIGEST"

if [ -n "${COSIGN_SYSTEM_KEY:-}" ]; then
    command -v cosign >/dev/null || { echo "needs cosign" >&2; exit 1; }
    # Simple signing, no transparency log: what the box reads (decision
    # 0036's addendum). --recursive: the index and each board's manifest,
    # the one a box checks.
    ALLOW=""
    [ -n "$PLAIN" ] && ALLOW="--allow-insecure-registry --allow-http-registry"
    cosign sign --yes --recursive --key env://COSIGN_SYSTEM_KEY \
        --tlog-upload=false --use-signing-config=false --new-bundle-format=false \
        $ALLOW "$REPO@$DIGEST"
else
    echo "COSIGN_SYSTEM_KEY is empty: pushed unsigned, no box will install it" >&2
fi

for a in $ALIASES; do
    oras tag $PLAIN "$REPO@$DIGEST" "$a" >/dev/null
    echo "$REPO:$a → $VERSION"
done
