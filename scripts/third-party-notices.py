#!/usr/bin/env python3
"""Write the third-party notices a package of mailo ships beside LICENSE-MIT and LICENSE-APACHE.

    scripts/third-party-notices.py OUTPUT [cargo feature flags of the build]

The Rust crates' licence texts are gathered by cargo-about (packaging/licences/about.toml); the
fonts' and icons' come from the UI kit's checkout, and the other compiled-in data's from
packaging/licences/. The list is for this machine's target and the feature flags given, which
are the build's own. Anything that cannot be found is a failure, and then nothing is written.

Needs cargo-about, at the version below:

    cargo install --locked --features cli cargo-about@0.9.3
"""

import json
import re
import subprocess
import sys
from pathlib import Path

CARGO_ABOUT = "0.9.3"
# The version of two-face whose syntax and theme licences packaging/licences/ holds.
TWO_FACE = "0.5.3"

ROOT = Path(__file__).resolve().parent.parent
LICENCES = ROOT / "packaging" / "licences"


def fail(why):
    sys.exit(f"third-party-notices.py: {why}")


def said(command):
    try:
        ran = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE)
    except (OSError, subprocess.CalledProcessError) as why:
        fail(f"{' '.join(command)}: {why}")
    return ran.stdout.decode("utf-8")


def read(path):
    return path.read_text(encoding="utf-8")


def main():
    if len(sys.argv) < 2:
        fail("the file to write")
    output = Path(sys.argv[1]).resolve()
    features = sys.argv[2:]

    install = f"cargo install --locked --features cli cargo-about@{CARGO_ABOUT}"
    try:
        version = said(["cargo", "about", "--version"]).split()[-1]
    except SystemExit:
        fail(f"cargo-about is not installed: {install}")
    if version != CARGO_ABOUT:
        fail(f"cargo-about {version} is installed, not {CARGO_ABOUT}: {install}")

    host = re.search(r"^host: (\S+)$", said(["rustc", "-vV"]), re.MULTILINE).group(1)
    output.parent.mkdir(parents=True, exist_ok=True)
    crates = output.with_name(output.name + ".crates")
    said(
        ["cargo", "about", "generate", "--locked", "--fail"]
        + ["--config", str(LICENCES / "about.toml")]
        + ["--manifest-path", str(ROOT / "crates" / "mail-app" / "Cargo.toml")]
        + ["--target", host, "--output-file", str(crates)]
        + features
        + [str(LICENCES / "notices.hbs")]
    )
    parts = [read(crates)]
    crates.unlink()

    packages = json.loads(said(["cargo", "metadata", "--format-version", "1", "--locked"]))
    kit = [p for p in packages["packages"] if p["name"] == "ui-style"]
    if len(kit) != 1:
        fail("the UI kit's ui-style crate is not in the build")
    assets = Path(kit[0]["manifest_path"]).parent / "assets"
    for title, folder, pattern in (
        ("Font", "fonts", "OFL-*.txt"),
        ("Icon set", "icons", "LICENSE-*.txt"),
    ):
        texts = sorted((assets / folder).glob(pattern))
        if not texts:
            fail(f"no {pattern} in {assets / folder}")
        for text in texts:
            parts.append(f"\n{title}: {text.stem.split('-', 1)[1]}\n\n{read(text)}")

    parts.append("\n" + read(LICENCES / "bundled-data.txt"))

    # The syntaxes and themes a preview colours code with, where the build has that preview.
    for found in set(re.findall(r"^  two-face (\S+)", parts[0], re.MULTILINE)):
        if found.split("+")[0] != TWO_FACE:
            fail(
                f"the build has two-face {found}, and packaging/licences/ holds {TWO_FACE}'s "
                "acknowledgements: take generated/acknowledgements_full.md from that release"
            )
        parts.append(
            "\nSyntax definitions and themes (two-face)\n\n"
            + read(LICENCES / f"two-face-{TWO_FACE}.md")
        )

    output.write_text("".join(parts), encoding="utf-8", newline="\n")
    print(f"third-party-notices.py: {output}")


if __name__ == "__main__":
    main()
