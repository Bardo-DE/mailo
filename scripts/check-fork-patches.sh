#!/usr/bin/env bash
# mailo's [patch.crates-io] follows the UI kit's: the vello, anyrender and dioxus forks it builds
# its renderer with. A [patch] applies only at a workspace root, so every consumer that builds
# `ui-blitz` carries a copy, and a copy that drifts from the kit's builds a renderer the kit never
# tested.
#
# The block is checked against the root `Cargo.toml` of the UI kit's checkout cargo already fetched
# for the tag mailo pins (found through `cargo metadata`), never against a copy kept here:
#   - every entry of the kit's for a package mailo builds is in mailo's block, identical;
#   - an entry the kit does not have is another crate of a fork repository the kit pins, at the same
#     rev (mailo builds more of the dioxus fork than the kit does).
set -euo pipefail
cd "$(dirname "$0")/.."

# `--locked`: a block edited without its lock (an entry dropped, a rev moved by hand) fails here.
if ! meta=$(cargo metadata --format-version 1 --locked 2>/dev/null); then
  echo "check-fork-patches: Cargo.lock does not match Cargo.toml; a [patch] entry changed without it?" >&2
  exit 1
fi
# Python 3.11+ (tomllib). CI has no uv, only python3.
if command -v uv >/dev/null 2>&1; then py=(uv run --no-project python -I); else py=(python3 -I); fi
printf '%s' "$meta" | "${py[@]}" -c '
import json, pathlib, sys, tomllib

meta = json.load(sys.stdin)
ui = next(p["manifest_path"] for p in meta["packages"] if p["name"] == "ui-components")
root = pathlib.Path(ui).parent
while not (root / "Cargo.toml").is_file() or "workspace" not in tomllib.loads((root / "Cargo.toml").read_text()):
    if root.parent == root:
        sys.exit(f"check-fork-patches: no workspace root above {ui}")
    root = root.parent

def block(path):
    return tomllib.loads(path.read_text()).get("patch", {}).get("crates-io", {})

theirs, ours = block(root / "Cargo.toml"), block(pathlib.Path("Cargo.toml"))
built = {p["name"] for p in meta["packages"]}
pinned = {(e.get("git"), e.get("rev")) for e in theirs.values() if "git" in e}
repos = {git for git, _ in pinned}

errors = []
for name, entry in sorted(theirs.items()):
    if name in built and ours.get(name) != entry:
        errors.append(f"{name}: the UI kit patches it as {entry}, mailo as {ours.get(name)}")
for name, entry in sorted(ours.items()):
    if name in theirs:
        continue
    git, rev = entry.get("git"), entry.get("rev")
    if git not in repos:
        errors.append(f"{name}: patched from {git}, a repository the UI kit does not patch from")
    elif (git, rev) not in pinned:
        errors.append(f"{name}: {git} at {rev}, not the rev the UI kit pins")

if errors:
    print(f"fork-patches: Cargo.toml and the UI kit at {root}:")
    print("\n".join("  " + e for e in errors))
    sys.exit(1)
print(f"fork-patches: {len(ours)} entries follow the UI kit ({len(theirs)} at {root.name})")
'
