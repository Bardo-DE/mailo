#!/usr/bin/env bash
# Install mailo's Flatpak bundle for this user, start it, and uninstall it. Needs flatpak with
# the flathub remote (for the runtime), Xvfb, xdotool and dbus-run-session.
#
#   ./packaging/smoke/flatpak.sh <bundle> <mailo version>
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
bundle="${1:?the bundle}"
version="${2:?the mailo version}"
id=io.github.PoHsuanLai.mailo

fail() {
    echo "flatpak.sh: $1" >&2
    exit 1
}

flatpak install --user -y --noninteractive "$bundle"
said=$(flatpak run --user "$id" --version)
[ "$said" = "mailo $version" ] || fail "mailo --version says '$said', not 'mailo $version'"

files="$(flatpak info --user --show-location "$id")/files"
[ -x "$files/bin/mailo" ] || fail "bin/mailo is not there"
[ -s "$files/share/applications/$id.desktop" ] || fail "the desktop entry is not there"
for licence in LICENSE-MIT LICENSE-APACHE THIRD-PARTY-NOTICES.txt; do
    [ -s "$files/share/licenses/$id/$licence" ] || fail "$licence is not there"
done
for size in 16 32 48 64 128 256 512; do
    [ -s "$files/share/icons/hicolor/${size}x${size}/apps/$id.png" ] || fail "the ${size}px icon is not there"
done

# `flatpak run` finds the installation under HOME, so this keeps the runner's.
runtime=$(mktemp -d)
XDG_RUNTIME_DIR="$runtime" dbus-run-session -- "$here/window.sh" flatpak run --user "$id"
flatpak kill "$id" 2>/dev/null || true

flatpak uninstall --user -y --noninteractive "$id"
if flatpak info --user "$id" >/dev/null 2>&1; then
    fail "it is still installed"
fi
echo "flatpak.sh: installed, started and uninstalled"
