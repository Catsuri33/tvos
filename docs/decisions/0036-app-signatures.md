# 0036: App signatures: cosign with keys from the repository

**Decision.** Every sandboxed app (decision 0035) is signed with cosign,
key-based: `cosign sign --key cosign.key --tlog-upload=false <ref>@<digest>`.
No keyless signing, no Fulcio, no Rekor: a box checks a signature offline
with one public key. The keys are in the app repository (`matte-repo.toml`,
decision 0028), never in the artifact or the registry. Verification is
`matte-app-trust` (`src/lib/app-trust`).

**Keys in `matte-repo.toml` format 2.** Each `[[apps]]` entry of a sandboxed
app gets its OCI reference and its keys:

```toml
format = 2

[[apps]]
id = "dev.dimmarr.jellyfin"
oci = "ghcr.io/dimmarr/tvos-jellyfin"
keys = [
  { id = "2026-12", pem = """
-----BEGIN PUBLIC KEY-----
MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE...
-----END PUBLIC KEY-----
""" },
  { id = "2025-01", revoked = true, pem = "..." },
]
```

- **Key type:** ECDSA P-256 (`SubjectPublicKeyInfo` PEM), cosign's default
  for `cosign generate-key-pair`. Nothing existed before, so nothing else
  had to be supported. Any other algorithm or curve in the PEM is refused.
- **Per app, not per publisher.** A key signs one `id`. A publisher with two
  apps lists its key twice: the cost is a few lines, the gain is that the
  `id` → key lookup can't be widened by mistake.
- **Rotation:** list the new key next to the old one; both verify.
  **Revocation:** `revoked = true`. A revoked key verifies nothing, at
  install or at launch, so an app signed only with it stops launching until
  it is updated. Taking a key out of the list does the same.
- An entry with `oci` and no usable key is skipped with its reason, as
  every bad entry (decision 0028).
- A box reads the keys from the repository the app was installed from and
  keeps a copy (`/data/appd/keys.json`) so launches don't need the network.
  The copy follows the repository on every refresh. Each app store hands
  over its own repositories, and its apps are checked with those only
  (decision 0060).
- **Format 1 repositories** still load, with their apps installable through
  the old path only until phase 6.

**The signature.** Cosign's simple signing: an OCI artifact attached to the
app's manifest digest, found as an OCI 1.1 *referrer*
(`artifactType: application/vnd.dev.cosign.artifact.sig.v1+json`) or, on a
registry without the referrers API, at the tag `sha256-<hex>.sig`. Its
layer is the payload (`application/vnd.dev.cosign.simplesigning.v1+json`):

```json
{"critical":{"identity":{"docker-reference":"ghcr.io/..."},
             "image":{"docker-manifest-digest":"sha256:..."},
             "type":"cosign container image signature"},"optional":null}
```

and its annotation `dev.cosignproject.cosign/signature` is the base64
ASN.1 DER ECDSA signature over the SHA-256 of those exact bytes.

cosign 3 writes a Sigstore bundle (`application/vnd.dev.sigstore.bundle.v0.3+json`)
by default instead. Until the bundle is supported (its content was not
available to test against), CI signs with `--new-bundle-format=false`, and
a bundle-only signature is refused as "no signature" rather than guessed
at.

**What is checked, in this order** (none of the payload is downloaded
before the end):

1. The OCI manifest, its signature artifact and the config blob are
   fetched; the config blob's SHA-256 must be the one in the manifest.
2. The config blob is parsed strictly; its `id` is not trusted yet.
3. The repository's keys for that `id` (not revoked) are the only ones
   tried. None: refused.
4. The signature layer's digest must match its descriptor. Its signature
   must verify with one of those keys, its `type` must be
   `cosign container image signature`, and its
   `docker-manifest-digest` must equal the SHA-256 of the OCI manifest
   bytes actually fetched. `docker-reference` is informational, not
   checked: an app can move registries without being signed again.
5. Then the payload is downloaded, its digest checked while it streams,
   before it is unpacked.

A signature that is valid but by another app's key fails at step 3/4,
because that key is never tried.

**At launch** the stored manifest and signature (decision 0038) are
checked again with the keys the box has now, and the payload's fs-verity
digest against the one recorded at install.

**Implementation.** The `sigstore` crate was looked at: its cosign
verification goes through its OCI client and its own trust root types,
async, with Rekor and Fulcio code we don't want on a box. Key-based
verification is one ECDSA check, so `matte-app-trust` does it on RustCrypto
(`p256`, `ecdsa`, `sha2`, `spki`, `base64ct`): no hand-written
cryptography, digests compared in constant time (`subtle`), no algorithm
negotiation.

**Tested without cosign.** The cosign binary wasn't available where this
was written, so tests make cosign's format themselves (same payload,
same annotation, same DER signature). `tools/cosign-interop.sh` checks the
real `cosign sign` output against `matte-appctl inspect` once cosign is
installed.

**Not yet.** TUF-style freshness (a revocation reaches a box only when it
refreshes the repository), signing the repository file itself, keyless.

**Addendum (2026-12-08): checked against real cosign.** `tools/cosign-interop.sh`
passed with cosign 3.1.3 and oras 1.4.0: an artifact pushed by oras and
signed by `cosign sign --key` verifies with the repository's key, and
fails with another. cosign 3 needs `--use-signing-config=false` next to
`--tlog-upload=false`, and warns that `--new-bundle-format=false` (simple
signing) will be removed in a future version. Before that, the box must
read Sigstore bundles signed with a key (the bundle's message signature
over the manifest digest, no transparency log), or CI must pin a cosign
version that still signs this way.
