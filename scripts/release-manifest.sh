#!/usr/bin/env bash
# Write <dir>/update.json over a release's packages in <dir>, once all of them are there.
#
#   VERSION=… CHANNEL=preview TAG=preview-80 BUILD=80 ./scripts/release-manifest.sh out
#
# The manifest names the files a mailo's updater knows (crates/mail-os/src/update/manifest.rs)
# and, for Linux, the x86_64 packages. GITHUB_SHA, or the checkout's HEAD, is its commit.
set -euo pipefail

dir="${1:?the folder holding the packages}"
: "${VERSION:?}" "${CHANNEL:?}" "${TAG:?}" "${BUILD:?}"
commit="${GITHUB_SHA:-$(git rev-parse HEAD)}"
cd "$dir"

for name in "mailo-$VERSION.dmg" "mailo-$VERSION-macos-arm64.zip" \
    "mailo-$VERSION-amd64.deb" "mailo-$VERSION-arm64.deb" \
    "mailo-$VERSION-x86_64.rpm" "mailo-$VERSION-aarch64.rpm" \
    "mailo-$VERSION-x86_64.msi" "mailo-$VERSION-x86_64.flatpak"; do
    if [ ! -s "$name" ]; then
        echo "release-manifest.sh: $name is missing" >&2
        exit 1
    fi
done

file() {
    jq -n --arg name "$1" --arg sha256 "$(sha256sum "$1" | cut -d' ' -f1)" \
        --argjson size "$(stat -c %s "$1")" '{name: $name, sha256: $sha256, size: $size}'
}

jq -n \
    --argjson build "$BUILD" --arg version "$VERSION" --arg channel "$CHANNEL" \
    --arg tag "$TAG" --arg commit "$commit" \
    --argjson macos "$(file "mailo-$VERSION-macos-arm64.zip")" \
    --argjson deb "$(file "mailo-$VERSION-amd64.deb")" \
    --argjson rpm "$(file "mailo-$VERSION-x86_64.rpm")" \
    '{build: $build, version: $version, channel: $channel, tag: $tag, commit: $commit,
      files: {macos_arm64: $macos, deb_amd64: $deb, rpm_x86_64: $rpm}}' >update.json
cat update.json
