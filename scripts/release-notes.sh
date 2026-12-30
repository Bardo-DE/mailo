#!/usr/bin/env bash
# A release's notes, on stdout.
#
#   ./scripts/release-notes.sh stable [version]   CHANGELOG.md's section for the version
#   ./scripts/release-notes.sh preview            the commits since the preview before
#
# `stable` takes the version from the argument, or VERSION; it fails when CHANGELOG.md has no
# section `## [version]`, the section is empty, or it is still headed Unreleased.
# `preview` reads BUILD, needs the history and the `preview-N` tags, and lists what HEAD has that the
# newest preview below BUILD has not.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

unsigned="The builds are not signed by Apple or Microsoft (README, Get mailo)."

case "${1:-}" in
    stable)
        version="${2:-${VERSION:?the version}}"
        section=$(awk -v head="## [$version]" '
            index($0, head) == 1 { on = 1; print; next }
            on && /^## / { exit }
            on && /^\[[^]]+\]: / { next }
            on' CHANGELOG.md)
        if [ -z "$section" ]; then
            echo "CHANGELOG.md has no section ## [$version]" >&2
            exit 1
        fi
        if printf '%s\n' "$section" | head -n 1 | grep -qi unreleased; then
            echo "CHANGELOG.md still calls $version Unreleased: give it its date" >&2
            exit 1
        fi
        body=$(printf '%s\n' "$section" | tail -n +2)
        if ! printf '%s\n' "$body" | grep -q '[^[:space:]]'; then
            echo "CHANGELOG.md's section for $version is empty" >&2
            exit 1
        fi
        printf '%s\n\n%s\n' "$body" "$unsigned"
        ;;
    preview)
        build="${BUILD:?the build number}"
        before=$(git tag --merged HEAD --list 'preview-*' | sed 's/^preview-//' |
            awk -v build="$build" '/^[0-9]+$/ && $1 + 0 < build + 0' | sort -n | tail -n 1)
        if [ -n "$before" ]; then
            printf 'Changes since preview %s:\n\n' "$before"
            range="preview-$before..HEAD"
        else
            printf 'The newest changes:\n\n'
            range=HEAD
        fi
        # At most 50, so the notes stay within what a release holds. An `@name` in a subject
        # is quoted: notes that write it bare notify that person.
        git log --no-merges --max-count=50 --format='- %s (%h)' "$range" |
            sed -E 's/(^|[^[:alnum:]`])(@[[:alnum:]_/-]+)/\1`\2`/g'
        printf '\nBuilt from %s on master. %s\n' "$(git rev-parse HEAD)" "$unsigned"
        ;;
    *)
        echo "release-notes.sh: stable or preview" >&2
        exit 2
        ;;
esac
