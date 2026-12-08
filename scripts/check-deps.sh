#!/usr/bin/env bash
# Every third-party dependency that two or more crates name is declared once, in the root
# `[workspace.dependencies]`, and the crates say `workspace = true`: one version, one place to
# change it. A dependency only one crate names stays inline in that crate. Path dependencies are
# not third-party and are not looked at here. Unused dependencies are `cargo shear`'s.
#
# A feature names only what the crate builds with: `dep/feature` (or `dep:dep`) where `dep` is a
# dev-dependency alone turns nothing on in a normal build, so the program silently goes without.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

# Python 3.11+ (tomllib). CI has no uv, only python3.
if command -v uv >/dev/null 2>&1; then py=(uv run --no-project python -I); else py=(python3 -I); fi
"${py[@]}" - <<'PY'
import collections
import glob
import sys
import tomllib

KINDS = ("dependencies", "dev-dependencies", "build-dependencies")


def tables(manifest):
    for kind in KINDS:
        if kind in manifest:
            yield kind, manifest[kind]
    for target, body in manifest.get("target", {}).items():
        for kind in KINDS:
            if kind in body:
                yield f"{target} {kind}", body[kind]


inline = collections.defaultdict(set)
dev_only = []
for path in sorted(glob.glob("crates/*/Cargo.toml")):
    crate = path.split("/")[1]
    with open(path, "rb") as f:
        manifest = tomllib.load(f)
    built, dev = set(), set()
    for kind, deps in tables(manifest):
        (dev if kind.endswith("dev-dependencies") else built).update(deps)
    for feature, enables in manifest.get("features", {}).items():
        for item in enables:
            dep = item.removeprefix("dep:").split("/")[0].removesuffix("?")
            if item != dep and dep in dev and dep not in built:
                dev_only.append(f"{crate}: feature `{feature}` names `{item}`, a dev-dependency only")
    for _, deps in tables(manifest):
        for name, spec in deps.items():
            if isinstance(spec, dict) and (spec.get("workspace") or "path" in spec):
                continue
            package = spec.get("package", name) if isinstance(spec, dict) else name
            inline[package].add(crate)

if dev_only:
    print("check-deps: a feature turns on what only the tests build with:")
    print("\n".join("  " + line for line in dev_only))
    sys.exit(1)
bad = {name: crates for name, crates in inline.items() if len(crates) >= 2}
if bad:
    print("check-deps: declared inline in two or more crates; move each to [workspace.dependencies]:")
    for name, crates in sorted(bad.items()):
        print(f"  {name}: {', '.join(sorted(crates))}")
    sys.exit(1)
print(f"check-deps: ok ({len(inline)} dependencies declared inline, each by one crate)")
PY
