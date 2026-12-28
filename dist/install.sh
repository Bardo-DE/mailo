#!/usr/bin/env bash
# Install mailo into the desktop from this checkout: build it in release, then put the binary, the
# desktop entry, the icon, the licences and the user unit that starts the sync daemon at login
# where the session reads them. Run as yourself; sudo asks once. Safe to run again.
#
#   dist/install.sh --dry-run    print every step, change nothing (not even a build)
#   dist/install.sh              do it
#
# Wants cargo, python3 and cargo-about (scripts/third-party-notices.py says how to install it).
# Installs to /usr/local (binary, desktop entry, icon, licences) and /etc/systemd/user (the sync
# daemon's unit, enabled for graphical-session.target, so it starts in any session). Not touched: your mail,
# ~/.config, the keyring, any other session's files. dist/uninstall.sh undoes it. Next: log in (or
# `systemctl --user start mailo-watch`), then add an account with `mailo account add you@example.org`.
#
# MAILO_BIN names the binary to install instead of the release build. MAILO_PREFIX and
# MAILO_UNIT_DIR redirect the destinations (a trial install into a scratch directory
# needs no sudo and no systemd manager).
set -euo pipefail
# shellcheck source=install-lib.sh
source "$(dirname "${BASH_SOURCE[0]}")/install-lib.sh"

usage() { sed -n '2,17p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; }
EXTRA_FLAGS="--no-build"
parse_flags "$@"
[ "$DRY" = 0 ] || echo "dry run: nothing below is executed"

step "1/5 checks"
refuse_root
command -v cargo >/dev/null || [ "${FLAG_no_build:-0}" = 1 ] || { echo "cargo not found" >&2; exit 1; }
for size in $ICON_SIZES; do
  [ -f "$(icon_src "$size")" ] || { echo "no icon at $(icon_src "$size")" >&2; exit 1; }
done
if [ -e "$HOME/.cargo/bin/mailo" ]; then
  note "WARNING: $HOME/.cargo/bin/mailo would come first on a login shell's PATH and shadow $BIN_DEST;"
  note "         remove it (rm $HOME/.cargo/bin/mailo) or a shell runs the old build"
fi
need_sudo

step "2/5 build mailo (release, from $ROOT)"
if [ "${FLAG_no_build:-0}" = 1 ]; then
  note "--no-build: using $BUILT"
else
  run cargo build --release --locked --manifest-path "$ROOT/Cargo.toml" -p mail-app --bin mailo
fi
[ "$DRY" = 1 ] || [ -x "$BUILT" ] || { echo "no binary at $BUILT" >&2; exit 1; }
run python3 "$ROOT/scripts/third-party-notices.py" "$NOTICES"

step "3/5 the binary, the desktop entry, the icon and the licences"
put 755 "$BUILT" "$BIN_DEST"
put 644 "$DIST/io.github.PoHsuanLai.mailo.desktop" "$DESKTOP_DEST"
put 644 "$ROOT/packaging/io.github.PoHsuanLai.mailo.metainfo.xml" "$METAINFO_DEST"
put 644 "$ROOT/LICENSE-MIT" "$LICENCE_DIR/LICENSE-MIT"
put 644 "$ROOT/LICENSE-APACHE" "$LICENCE_DIR/LICENSE-APACHE"
put 644 "$NOTICES" "$LICENCE_DIR/THIRD-PARTY-NOTICES.txt"
for size in $ICON_SIZES; do
  put 644 "$(icon_src "$size")" "$(icon_dest "$size")"
done

step "4/5 the sync daemon's user unit"
put 644 "$DIST/$UNIT_NAME" "$UNIT_DEST"

step "5/5 caches and the user manager"
if command -v update-desktop-database >/dev/null; then
  run ${SUDO:+"$SUDO"} update-desktop-database "$(dirname "$DESKTOP_DEST")"
fi
if command -v gtk-update-icon-cache >/dev/null && [ -f "$PREFIX/share/icons/hicolor/index.theme" ]; then
  run ${SUDO:+"$SUDO"} gtk-update-icon-cache -q -t "$PREFIX/share/icons/hicolor"
else
  note "no icon cache to refresh under $PREFIX/share/icons/hicolor"
fi
if command -v restorecon >/dev/null && [ -n "$SUDO" ]; then
  # shellcheck disable=SC2046 # one path per size
  asroot restorecon -F "$BIN_DEST" "$DESKTOP_DEST" "$METAINFO_DEST" "$LICENCE_DIR" $(for size in $ICON_SIZES; do icon_dest "$size"; done) "$UNIT_DEST"
fi
if manager_present; then
  # --global: every user's graphical-session.target wants the unit, whichever session starts it.
  asroot systemctl --global enable "$UNIT_NAME"
  run systemctl --user daemon-reload
else
  note "no systemd manager for $UNIT_DIR: the unit is in place but not enabled"
fi

step "done"
note "The sync daemon starts with your next graphical session. Now: systemctl --user start $UNIT_NAME"
note "Accounts: mailo account add you@example.org   (then open mailo from the launcher)"
