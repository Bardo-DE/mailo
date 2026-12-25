#!/usr/bin/env bash
# Sign update.json, writing <file>.sig beside it.
#
#   MAILO_UPDATE_KEY="$(cat key.pem)" ./scripts/release-sign.sh out/update.json
#
# The signature is over the file's bytes as published, Ed25519 (raw 64 bytes, base64). It is
# checked against the public key the app holds (packaging/update-key.pub), so a secret that is
# not the app's key fails here, not in every app.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
manifest="${1:?the manifest}"
: "${MAILO_UPDATE_KEY:?the private key, PEM}"

umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
printf '%s\n' "$MAILO_UPDATE_KEY" >"$work/key"
openssl pkeyutl -sign -rawin -inkey "$work/key" -in "$manifest" -out "$work/raw"
{
    printf '\x30\x2a\x30\x05\x06\x03\x2b\x65\x70\x03\x21\x00'
    base64 -d <"$root/packaging/update-key.pub"
} >"$work/pub.der"
openssl pkeyutl -verify -rawin -pubin -keyform DER -inkey "$work/pub.der" \
    -in "$manifest" -sigfile "$work/raw"
base64 -w0 "$work/raw" >"$manifest.sig"
