#!/usr/bin/env bash
# Install mailo.app from the .dmg into /Applications, start it, and remove it; and check that the
# updater's zip holds the same app. On a Mac that is thrown away afterwards.
#
#   ./packaging/smoke/macos.sh <dmg> <zip> <mailo version> <build>
#
# What it proves: the app's seal (ad hoc) holds, its binary runs, and started with no account it
# opens a window and is alive some seconds later. Gatekeeper is not tried: a file a browser did
# not download carries no quarantine mark.
set -euo pipefail

dmg="${1:?the .dmg}"
zip="${2:?the .zip}"
version="${3:?the mailo version}"
build="${4:?the build number}"
app=/Applications/mailo.app
work=$(mktemp -d)
program=

fail() {
    echo "macos.sh: $1" >&2
    [ -f "$work/program.log" ] && cat "$work/program.log" >&2
    exit 1
}

finish() {
    [ -z "$program" ] || kill "$program" 2>/dev/null || true
    [ ! -d "$work/mount/mailo.app" ] || hdiutil detach "$work/mount" >/dev/null || true
}
trap finish EXIT

# The files, the versions and the seal of the app at $1.
check() {
    local file said
    for file in Contents/MacOS/mailo Contents/Info.plist Contents/Resources/mailo.icns \
        Contents/Resources/LICENSE-MIT Contents/Resources/LICENSE-APACHE \
        Contents/Resources/THIRD-PARTY-NOTICES.txt \
        Contents/Library/LaunchAgents/io.github.PoHsuanLai.mailo.watch.plist; do
        [ -s "$1/$file" ] || fail "$1/$file is not there"
    done
    codesign --verify --strict "$1"
    said=$(plutil -extract CFBundleShortVersionString raw -o - "$1/Contents/Info.plist")
    [ "$said" = "$version" ] || fail "$1 is version $said, not $version"
    said=$(plutil -extract CFBundleVersion raw -o - "$1/Contents/Info.plist")
    [ "$said" = "$build" ] || fail "$1 is build $said, not $build"
    said=$("$1/Contents/MacOS/mailo" --version)
    [ "$said" = "mailo $version" ] || fail "mailo --version says '$said', not 'mailo $version'"
}

[ ! -e "$app" ] || fail "$app is there before installing"
mkdir "$work/mount" "$work/zip" "$work/home"
hdiutil attach -nobrowse -readonly -mountpoint "$work/mount" "$dmg"
ditto "$work/mount/mailo.app" "$app"
hdiutil detach "$work/mount"
check "$app"
ditto -x -k "$zip" "$work/zip"
check "$work/zip/mailo.app"

cat >"$work/window.swift" <<'SWIFT'
import CoreGraphics
let pid = Int(CommandLine.arguments[1])!
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
let shown = windows.contains {
    $0[kCGWindowOwnerPID as String] as? Int == pid && $0[kCGWindowLayer as String] as? Int == 0
}
print(shown ? "shown" : "none")
SWIFT
swiftc -o "$work/window" "$work/window.swift"

HOME="$work/home" CFFIXED_USER_HOME="$work/home" "$app/Contents/MacOS/mailo" >"$work/program.log" 2>&1 &
program=$!
shown=
for _ in $(seq 60); do
    kill -0 "$program" 2>/dev/null || fail "it ended before showing a window"
    if [ "$("$work/window" "$program")" = shown ]; then
        shown=yes
        break
    fi
    sleep 1
done
[ -n "$shown" ] || fail "no window after 60 seconds"
sleep 10
kill -0 "$program" 2>/dev/null || fail "it ended after showing its window"
! grep -q panicked "$work/program.log" || fail "it panicked"
kill "$program"
wait "$program" 2>/dev/null || true
program=

# There is no uninstaller: removing the app is uninstalling it.
rm -rf "$app"
[ ! -e "$app" ] || fail "$app could not be removed"
echo "macos.sh: installed, started and removed"
