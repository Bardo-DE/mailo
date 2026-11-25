#!/usr/bin/env bash
# mailo's [patch.crates-io] is the UI kit's fork block, exactly: the vello, anyrender and dioxus
# forks the UI kit builds its renderer with. A [patch] applies only at a workspace root, so every
# consumer that builds `ui-blitz` carries a copy, and a copy that drifts from the UI kit's builds a
# renderer the UI kit never tested.
#
# The block is checked against the UI kit's own `docs/fork-patches.toml` at the tag mailo pins (the
# checkout cargo already fetched, found through `cargo metadata`), with the UI kit's own
# `scripts/fork-patches.sh check`: never against a copy kept here.
set -euo pipefail
cd "$(dirname "$0")/.."

# `--locked`: a block edited without its lock (an entry dropped, a rev moved by hand) fails here.
if ! meta=$(cargo metadata --format-version 1 --locked 2>/dev/null); then
  echo "check-fork-patches: Cargo.lock does not match Cargo.toml; a [patch] entry changed without it?" >&2
  exit 1
fi
ds=$(printf '%s' "$meta" | python3 -c 'import json,sys
d=json.load(sys.stdin)
print(next(p["manifest_path"] for p in d["packages"] if p["name"]=="ui-components"))')
# crates/ui/ui-components/Cargo.toml in bardo's checkout: the UI kit's root is two directories up.
ui=$(dirname "$(dirname "$ds")")
if [ ! -x "$ui/scripts/fork-patches.sh" ]; then
  echo "check-fork-patches: the UI kit at $ui has no scripts/fork-patches.sh" >&2
  exit 1
fi
"$ui/scripts/fork-patches.sh" check "$PWD/Cargo.toml"
