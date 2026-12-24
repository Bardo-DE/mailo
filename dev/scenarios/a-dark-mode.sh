#!/usr/bin/env bash
# Scenario (a): a dark-mode switch restyles a running mailo.
#
# The real window, on a headless compositor, draws by its own settings
# (`$XDG_CONFIG_HOME/mailo/settings.toml`). The file is changed from outside while the window runs,
# as another window or an editor changes it, and the window's own pixels are read back through the
# compositor's screenshot:
#
#   1. The desktop's old `bardo/appearance.toml` (dark) and no look of mailo's own: the window
#      starts dark, `mailo/settings.toml` now holds the look, and the desktop's file is byte for
#      byte what it was.
#   2. mailo's settings say light: the window turns light, with no restart.
#   3. They say dark again: the window turns dark.
#   4. mailo wrote nothing to the desktop's file in all that.
#
# The harness test (`tests/app/native_live_look.rs`) proves the restyle in the document; this
# proves the whole path: the file watch in a real process, the real renderer, the real pixels.
#
# Usage: dev/scenarios/a-dark-mode.sh
set -uo pipefail
# shellcheck source=dev/scenarios/lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/lib.sh"

OLD_FILE=$'version = 1\n\n[appearance]\ntheme = "dark"\n'
DARK_FILE=$'[appearance]\ntheme = "dark"\n'
LIGHT_FILE=$'[appearance]\ntheme = "light"\n'

# Bright with the interface drawn on it (a blank white frame is a window that has not painted yet).
bright() { [ "$(screen_luminance "$1")" -gt 150 ] && [ "$(screen_detail "$1")" -gt 4 ]; }
dim() { [ "$(screen_luminance "$1")" -lt 100 ] && [ "$(screen_detail "$1")" -gt 4 ]; }

build_all
ensure_compositor
new_session

mkdir -p "$CONFIG/bardo" "$CONFIG/mailo"
printf '%s' "$OLD_FILE" >"$CONFIG/bardo/appearance.toml"
untouched() { printf '%s' "$OLD_FILE" | cmp -s - "$CONFIG/bardo/appearance.toml"; }

start_window
check "1. starts dark from the desktop's old file" wait_for 60 dim start
check "1. mailo's settings now hold the look" grep -q 'theme = "dark"' "$CONFIG/mailo/settings.toml"
check "1. the desktop's file is untouched" untouched

printf '%s' "$LIGHT_FILE" >"$CONFIG/mailo/settings.toml"
check "2. the settings say light: the running window turns light" wait_for 30 bright light
printf '%s' "$DARK_FILE" >"$CONFIG/mailo/settings.toml"
check "3. the settings say dark: the running window turns dark" wait_for 30 dim dark

check "4. mailo wrote nothing to the desktop's file" untouched
check "4. the window is still the one it started" kill -0 "$WINDOW_PID"
finish "dark mode restyles a running mailo"
