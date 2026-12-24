#!/usr/bin/env bash
# Every library crate builds on its own with nothing switched on. A headless or third-party user names the features it wants, so none of them
# may be needed by accident.
#
# One invocation per crate, deliberately: with `--workspace` cargo unifies features across the
# members, and `mail-app` switches on everything, so a crate that quietly needs a feature of its
# own would still build. Cargo compiles; this is the `nodef` stage of the gate.
set -euo pipefail
cd "$(dirname "$0")/.."
# A warning here fails the check, as `-D warnings` fails clippy: a crate built alone, without the
# features the workspace turns on for it, is where an item used only under a feature shows up
# unused. Read from cargo's output rather than set in RUSTFLAGS, which would rebuild everything.
warned=0
check() {
  local out
  out=$(cargo check "$@" --message-format short 2>&1) || { echo "$out"; exit 1; }
  if grep -E "^[^ ]+: warning: |^warning: .*(unused|never|dead)" <<<"$out" | grep -v "generated [0-9]* warning"; then
    warned=1
  fi
}

for crate in mail-domain mail-logic mail-store mail-proto mail-net mail-auth mail-backends mail-core mail-appkit; do
  echo "nodef: $crate"
  check -p "$crate" --no-default-features
done

echo "nodef: mail-domain --tests"
check -p mail-domain --no-default-features --tests

# Each crate's test doubles (`testing`) build with nothing else on: the core's without the
# platform keyring and the bus, and the others' without whatever the workspace turns on for them.
for crate in mail-domain mail-store mail-net mail-auth mail-core; do
  echo "nodef: $crate --features testing"
  check -p "$crate" --no-default-features --features testing
done
if [ "$warned" = 1 ]; then
  echo "a crate built without its features warns: fix the warnings above (often an item only a feature uses: put it under that feature)"
  exit 1
fi
