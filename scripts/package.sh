#!/usr/bin/env bash
# Build mailo's packages: a .deb, an .rpm and a Flatpak.
#
#   ./scripts/package.sh            every format whose tool is installed
#   ./scripts/package.sh deb        one format: deb, rpm or flatpak
#
# Each format needs an external tool, and none of them is a dependency of the build:
#   deb      cargo install cargo-deb
#   rpm      cargo install cargo-generate-rpm
#   (all)    python3, and cargo-about for the third-party notices every package holds:
#            cargo install --locked --features cli cargo-about@0.9.3
#   flatpak  flatpak-builder, and flatpak-builder-tools' flatpak-cargo-generator.py on PATH
#            (packaging/flatpak/fetch-generator.sh <folder> fetches the one releases use),
#            which needs git and python3 with aiohttp and tomlkit; and the flathub remote for
#            this user (flatpak remote-add --user), where the runtime and SDK come from
# A missing tool is reported and that format skipped; the script fails only if a build that
# was attempted fails, or if a format named on the command line could not be attempted.
#
# The .deb and .rpm need a release build (`cargo build --release -p mail-app`), which this
# script makes once. The packages land in target/debian/, target/generate-rpm/ and
# target/flatpak/. MAILO_PACKAGE_VERSION, when set, is the .deb's and the .rpm's version in place
# of mail-app's (the release workflow's `0.1.0~preview.N`). The Flatpak is built with no
# MAILO_BUILD: its updates are not mailo's own to make. MAILO_MICROSOFT_CLIENT_ID, when set, is the
# client Microsoft accounts sign in with (crates/mail-auth/src/clients.rs).
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
target="${CARGO_TARGET_DIR:-$root/target}"

if [ "$#" -gt 0 ]; then
    wanted=("$@")
    named=yes
else
    wanted=(deb rpm flatpak)
    named=no
fi

missing=0
failed=0
built_release=no

have_cargo_tool() {
    cargo "$1" --version >/dev/null 2>&1 || cargo "$1" --help >/dev/null 2>&1
}

skip() {
    echo "package.sh: skipping $1: $2" >&2
    missing=$((missing + 1))
}

# The third-party notices every package holds, at the path the packaging metadata names. The
# three formats are built with mail-app's default features, so one file serves them.
made_notices=no
notices() {
    if [ "$made_notices" = no ]; then
        python3 scripts/third-party-notices.py packaging/licences/THIRD-PARTY-NOTICES.txt
        made_notices=yes
    fi
}

release() {
    if [ "$built_release" = no ]; then
        cargo build --release --locked -p mail-app --bin mailo
        built_release=yes
    fi
}

deb() {
    if ! have_cargo_tool deb; then
        skip deb "cargo-deb is not installed (cargo install cargo-deb)"
        return
    fi
    release
    notices
    cargo deb -p mail-app --no-build ${MAILO_PACKAGE_VERSION:+--deb-version "$MAILO_PACKAGE_VERSION"} ||
        failed=$((failed + 1))
}

rpm() {
    if ! have_cargo_tool generate-rpm; then
        skip rpm "cargo-generate-rpm is not installed (cargo install cargo-generate-rpm)"
        return
    fi
    release
    notices
    # cargo-generate-rpm does not strip; the release profile's binary is shipped as built.
    cargo generate-rpm -p crates/mail-app --target-dir "$target" \
        ${MAILO_PACKAGE_VERSION:+--set-metadata "version = \"$MAILO_PACKAGE_VERSION\""} ||
        failed=$((failed + 1))
}

flatpak() {
    if ! command -v flatpak-builder >/dev/null 2>&1; then
        skip flatpak "flatpak-builder is not installed"
        return
    fi
    if ! command -v flatpak-cargo-generator.py >/dev/null 2>&1; then
        skip flatpak "flatpak-cargo-generator.py is not on PATH (flatpak-builder-tools, cargo/)"
        return
    fi
    local manifest=packaging/flatpak/io.github.PoHsuanLai.mailo.yml
    # Made out here: the sandbox builds offline and has no cargo-about.
    notices
    flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json ||
        { failed=$((failed + 1)); return; }
    # The sandbox has none of this environment, so what mailo is built with goes in as a file.
    printf '%s' "${MAILO_MICROSOFT_CLIENT_ID:-}" > packaging/flatpak/microsoft-client-id
    mkdir -p "$target/flatpak"
    flatpak-builder --user --force-clean --install-deps-from=flathub \
        --repo="$target/flatpak/repo" "$target/flatpak/build" "$manifest" ||
        { failed=$((failed + 1)); return; }
    # --runtime-repo: installing the bundle fetches the runtime from there.
    # `command`: this function has the program's name.
    command flatpak build-bundle --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo \
        "$target/flatpak/repo" "$target/flatpak/mailo.flatpak" \
        io.github.PoHsuanLai.mailo || failed=$((failed + 1))
}

for format in "${wanted[@]}"; do
    case "$format" in
        deb) deb ;;
        rpm) rpm ;;
        flatpak) flatpak ;;
        *)
            echo "package.sh: unknown format $format (deb, rpm or flatpak)" >&2
            exit 2
            ;;
    esac
done

if [ "$failed" -gt 0 ]; then
    echo "package.sh: $failed build(s) failed" >&2
    exit 1
fi
if [ "$named" = yes ] && [ "$missing" -gt 0 ]; then
    exit 1
fi
