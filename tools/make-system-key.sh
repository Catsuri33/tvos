#!/bin/sh
# Make the system signing key pair (decision 0054) and put each half where
# it goes:
#
#   tools/make-system-key.sh [key id]
#
# 1. A random password, then `cosign generate-key-pair` with it: an ECDSA
#    P-256 key, cosign's default and the only kind the box accepts
#    (decision 0036). The private key is encrypted with the password.
# 2. Both halves of the secret go to GitHub Actions with `gh secret set`:
#    COSIGN_SYSTEM_KEY (the encrypted private key) and
#    COSIGN_SYSTEM_PASSWORD. release.yml and nightly.yml sign with them.
#    They are read from stdin, never put on a command line.
# 3. The public key goes into the image as
#    external/board/common/rootfs-overlay/etc/matte/update-keys/<id>.pem,
#    checked to be a P-256 key first. The id defaults to the month
#    (2026-12); a later rotation adds a key with another id.
# 4. A copy of the private key and its password stays outside the
#    repository, in $MATTE_KEY_DIR (default ~/.local/share/matte/system-key,
#    mode 0700), to sign by hand or to set the secret again. Keep a backup
#    somewhere safe: losing it means rotating to a new key in a release.
#
# Refuses to run if that folder already holds a key, or if the id is
# already in update-keys/: nothing is overwritten. Needs cosign, gh
# (signed in, with access to the repository's secrets) and openssl.
set -eu
# -h, --help: print the header above and exit.
help() { sed -n '2,/^[^#]/s/^# \{0,1\}//p' "$0"; exit 0; }
case "${1:-}" in -h|--help) help ;; esac
for t in cosign gh openssl; do command -v "$t" >/dev/null || { echo "needs $t" >&2; exit 1; }; done

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ID="${1:-$(date -u +%Y-%m)}"
case "$ID" in *[!A-Za-z0-9._-]*|"") echo "the key id $ID can't be a file name" >&2; exit 2 ;; esac
KEYS="$ROOT/external/board/common/rootfs-overlay/etc/matte/update-keys"
PUB="$KEYS/$ID.pem"
DIR="${MATTE_KEY_DIR:-$HOME/.local/share/matte/system-key}"
[ ! -e "$PUB" ] || { echo "$PUB already exists" >&2; exit 1; }
[ ! -e "$DIR/cosign.key" ] || { echo "$DIR/cosign.key already exists: not making another" >&2; exit 1; }

# The repository the secrets go to: this checkout's GitHub remote.
REPO="$(cd "$ROOT" && gh repo view --json nameWithOwner -q .nameWithOwner)"
echo "repository: $REPO"

# 1. The key pair, made in the private folder.
mkdir -p "$DIR"
chmod 0700 "$DIR"
umask 077
PASSWORD="$(openssl rand -base64 32)"
printf '%s\n' "$PASSWORD" > "$DIR/password"
(cd "$DIR" && COSIGN_PASSWORD="$PASSWORD" cosign generate-key-pair --output-key-prefix cosign >/dev/null)
echo "key pair: $DIR/cosign.key (encrypted), $DIR/cosign.pub"

# The box takes P-256 only: check before anything leaves this machine.
openssl pkey -pubin -in "$DIR/cosign.pub" -noout -text | grep -q 'prime256v1' \
    || { echo "cosign.pub is not a P-256 key" >&2; exit 1; }

# 2. The secrets, from stdin.
gh secret set COSIGN_SYSTEM_KEY -R "$REPO" < "$DIR/cosign.key"
printf '%s' "$PASSWORD" | gh secret set COSIGN_SYSTEM_PASSWORD -R "$REPO"
echo "secrets set on $REPO: COSIGN_SYSTEM_KEY, COSIGN_SYSTEM_PASSWORD"

# 3. The public key, into the image.
umask 022
cp "$DIR/cosign.pub" "$PUB"
chmod 0644 "$PUB"
echo "public key: ${PUB#"$ROOT"/}"
echo "back up $DIR somewhere safe; commit the public key."
