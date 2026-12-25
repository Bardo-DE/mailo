#!/usr/bin/env bash
# Start a program on a virtual X display and see that its window comes up and it goes on running.
#
#   dbus-run-session -- ./packaging/smoke/window.sh <command>...
#
# Needs Xvfb and xdotool. What it proves: the program starts with no account, opens a visible
# window of mailo's class (io.github.PoHsuanLai.mailo), and is alive some seconds later without a panic. It
# does not look at what is drawn.
set -euo pipefail

work=$(mktemp -d)
export DISPLAY=:99
unset WAYLAND_DISPLAY
Xvfb "$DISPLAY" -screen 0 1280x800x24 >"$work/xvfb.log" 2>&1 &
xvfb=$!
program=
finish() {
    [ -z "$program" ] || kill "$program" 2>/dev/null || true
    kill "$xvfb" 2>/dev/null || true
}
trap finish EXIT

failed() {
    echo "window.sh: $1" >&2
    cat "$work/program.log" >&2 || true
    exit 1
}

for _ in $(seq 30); do
    xdotool getmouselocation >/dev/null 2>&1 && break
    sleep 1
done

"$@" >"$work/program.log" 2>&1 &
program=$!

shown=
for _ in $(seq 90); do
    kill -0 "$program" 2>/dev/null || failed "it ended before showing a window"
    if xdotool search --onlyvisible --class io.github.PoHsuanLai.mailo >/dev/null 2>&1; then
        shown=yes
        break
    fi
    sleep 1
done
[ -n "$shown" ] || failed "no window after 90 seconds"
sleep 10
kill -0 "$program" 2>/dev/null || failed "it ended after showing its window"
if grep -q panicked "$work/program.log"; then
    failed "it panicked"
fi
cat "$work/program.log"
echo "window.sh: the window is up and the program is running"
