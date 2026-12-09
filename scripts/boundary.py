"""Check the rules of scripts/boundary.toml against `cargo metadata` (JSON on stdin). Exit 1 on any broken rule.

Run through scripts/check-boundary.sh; see the header of boundary.toml for what the rules mean.
"""
import fnmatch
import json
import subprocess
import sys
import tomllib

table = tomllib.load(open(sys.argv[1], "rb"))
meta = json.load(sys.stdin)

pkgs = {p["id"]: p for p in meta["packages"]}
members = {i: pkgs[i] for i in meta["workspace_members"]}
ws = {p["name"] for p in members.values()}
errors = []

# Declared dependencies of each member: the Cargo.toml lists, optional and target-specific ones
# included. Self edges (a dev-dependency that turns on the crate's own feature) are not edges.
declared = {
    p["name"]: {dep["name"] for dep in p["dependencies"] if dep["name"] != p["name"]}
    for p in members.values()
}

# Reachability, as `cargo tree` follows it: every kind of edge, and the features that crate alone
# turns on (a workspace-wide `cargo metadata` unifies them, which would charge `mail-ui-model` with
# the dioxus that `mail-ui` asks `ui-settings` for).
def tree(*args):
    return subprocess.run(["cargo", "tree", "-e", "normal,build,dev", *args],
                          capture_output=True, text=True)


reached = {}  # crate -> names of every package it reaches


def reach(name):
    if name not in reached:
        out = tree("-p", name, "--prefix", "none", "--format", "{p}")
        if out.returncode != 0:
            errors.append(f"cargo tree -p {name} failed: {out.stderr.strip().splitlines()[-1:]}")
        reached[name] = {line.split()[0] for line in out.stdout.splitlines() if line.strip()} - {name}
    return reached[name]


for group in table.get("forbid", []):
    for name in group["crates"]:
        if name not in ws:
            errors.append(f"[[forbid]] names {name}, which is not a workspace crate")
            continue
        for target in sorted(t for t in reach(name)
                             if any(fnmatch.fnmatchcase(t, pat) for pat in group["reach_none"])):
            if target == name:
                continue
            why = tree("-p", name, "-i", target, "--prefix", "none", "--format", "{p}").stdout
            via = " <- ".join(dict.fromkeys(l.split()[0] for l in why.splitlines() if l.strip()))
            errors.append(f"{name} reaches {target}, which it may not (reverse chain: {via})")

for group in table.get("forbid_direct", []):
    for name in group["crates"]:
        if name not in ws:
            errors.append(f"[[forbid_direct]] names {name}, which is not a workspace crate")
            continue
        for dep in sorted(declared[name]):
            for pat in group["names"]:
                if fnmatch.fnmatchcase(dep, pat):
                    errors.append(f"{name} declares {dep} (matches {pat}), which it may not")

if errors:
    print("dependency boundary broken (scripts/boundary.toml):")
    for e in errors:
        print("  " + e)
    sys.exit(1)

print(f"dependency boundary holds: {len(ws)} crates; "
      f"{len(table.get('forbid', []))} reach rules and {len(table.get('forbid_direct', []))} direct rules clear")
