#!/usr/bin/env bash
# Fetch flatpak-builder-tools' flatpak-cargo-generator.py, at one commit and with one hash, into
# a folder to put on PATH. It needs python3 with aiohttp and tomlkit, and git.
#
#   ./packaging/flatpak/fetch-generator.sh <folder>
set -euo pipefail

commit=41c20aa10819cdb2a4f3ca171758a96d1955c018
sha256=0a2db6be87d75910facef28ab46d4d6460802e8419ab850d0caa6a364d26b380

dir="${1:?the folder to put it in}"
mkdir -p "$dir"
fetched=$(mktemp)
trap 'rm -f "$fetched"' EXIT
curl --fail --silent --show-error --location --output "$fetched" \
    "https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/$commit/cargo/flatpak-cargo-generator.py"
echo "$sha256  $fetched" | sha256sum --check --quiet
install -m 755 "$fetched" "$dir/flatpak-cargo-generator.py"
