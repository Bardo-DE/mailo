#!/usr/bin/env bash
# Every cross-component scenario in turn: a (dark mode), b (new mail, banner and badge), c (click
# opens the message), d (the daemon survives the window), e (the actions service starts mailo).
# Exit 0 only when all are green.
#
# Usage: dev/scenarios/all.sh [--build] [--compositor bardo|kwin]
#   --build                 build everything first, outside the jail (lib.sh's prebuild, and
#                           the compositor's tools through its dev/bootstrap.sh)
#   --compositor bardo      (the default) each scenario in its own jail
#                           (packaging/harness/jail.sh of the bardo checkout) on a headless bardo
#                           compositor it starts itself; nothing in the jail builds, so run --build first
#   --compositor kwin       each scenario directly, on the layer-shell host's headless KWin, building first
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
build=no compositor=bardo
while [ $# -gt 0 ]; do
  case "$1" in
    --build) build=yes; shift ;;
    --compositor) compositor=${2:?--compositor needs a value}; shift 2 ;;
    *) echo "all.sh: unknown argument $1" >&2; exit 64 ;;
  esac
done
case "$compositor" in bardo|kwin) ;; *) echo "all.sh: --compositor is bardo or kwin" >&2; exit 64 ;; esac

# lib.sh's prebuild and paths, in a subshell so its EXIT trap stays out of this shell; prints the
# paths the jail needs, one per line.
paths() {
  (
    # shellcheck source=dev/scenarios/lib.sh
    source "$here/lib.sh"
    trap - EXIT
    if [ "$build" = yes ]; then
      prebuild || { echo "all.sh: the build failed (see $OUT_DIR/build.log)" >&2; exit 3; }
      if [ "$compositor" = bardo ]; then
        (cd "$BARDO_COMPOSITOR_REPO" && dev/bootstrap.sh --build-only) >>"$OUT_DIR/build.log" 2>&1 \
          || { echo "all.sh: the compositor's tools did not build (see $OUT_DIR/build.log)" >&2; exit 3; }
      fi
    fi
    printf '%s\n' "$MAILO_TARGET" "$BARDO_SHELL_TARGET" "$BARDO_CHECKOUT" "$BARDO_COMPOSITOR_REPO" \
      "$BARDO_COMPOSITOR_TOOLS" "$BARDO_LAYER_SHELL_HOST_DEV"
  )
}
listed=$(paths) || exit 3
{ read -r mailo_target; read -r shell_target; read -r bardo_checkout; read -r compositor_repo
  read -r compositor_tools; read -r layer_shell_host_dev; } <<<"$listed"

if [ "$compositor" = bardo ]; then
  jail="${MAILO_JAIL:-$bardo_checkout/packaging/harness/jail.sh}"
  [ -x "$jail" ] || { echo "all.sh: the jail script $jail is missing" >&2; exit 3; }
  out="$mailo_target/scenarios/jailed"
  mkdir -p "$out"
  jail_env=(
    --env BARDO_SHELL_COMPOSITOR=bardo --env BARDO_SHELL_PREBUILT=1 --env SCN_PREBUILT=1
    --env "CARGO_TARGET_DIR=$shell_target" --env "MAILO_TARGET=$mailo_target"
    --env "MAILO_BARDO=$bardo_checkout" --env "BARDO_LAYER_SHELL_HOST_DEV=$layer_shell_host_dev"
    --env "BARDO_COMPOSITOR_REPO=$compositor_repo" --env "BARDO_COMPOSITOR_TOOLS=$compositor_tools"
  )
fi

status=0
for scenario in a-dark-mode b-new-mail c-click-opens d-daemon-survives e-intents; do
  echo "######## $scenario"
  if [ "$compositor" = bardo ]; then
    "$jail" --scratch "$out/$scenario" "${jail_env[@]}" -- "$here/$scenario.sh" </dev/null || status=1
  else
    BARDO_SHELL_COMPOSITOR=kwin "$here/$scenario.sh" || status=1
  fi
done
[ "$status" = 0 ] && echo "ALL SCENARIOS GREEN" || echo "A SCENARIO FAILED"
exit "$status"
