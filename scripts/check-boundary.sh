#!/usr/bin/env bash
# The dependency boundary: scripts/boundary.toml lists what a crate may never reach or name
# (tokio from a pure crate, dioxus from the core), followed through every chain of dependencies
# and checked against `cargo metadata` and `cargo tree`.
#
# The greps over the sources that are not about dependencies are scripts/check-source.sh.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

# Only stdout is JSON: a warning cargo prints on stderr must not end up in it.
err=$(mktemp)
trap 'rm -f "$err"' EXIT
meta=$(cargo metadata --format-version 1 --no-deps --locked 2>"$err") || {
  echo "cargo metadata failed:"
  tail -20 "$err"
  exit 1
}
# Python 3.11+ (tomllib). CI has no uv, only python3.
if command -v uv >/dev/null 2>&1; then py=(uv run --no-project python -I); else py=(python3 -I); fi
printf '%s' "$meta" | "${py[@]}" scripts/boundary.py scripts/boundary.toml
