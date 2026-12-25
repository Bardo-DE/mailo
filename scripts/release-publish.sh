#!/usr/bin/env bash
# Publish a release from a folder of packages, update.json and update.json.sig. This is the one
# step that writes to GitHub.
#
#   CHANNEL=daily TAG=daily-80 BUILD=80 VERSION=… ./scripts/release-publish.sh out notes.md
#
# A daily is published at once, and the dailies past the newest five go with their tags; a stable
# release is a draft, and is never removed here. Needs gh, signed in (GH_TOKEN, GH_REPO).
set -euo pipefail

dir="${1:?the folder to release}"
notes="${2:?the notes file}"
: "${CHANNEL:?}" "${TAG:?}" "${BUILD:?}" "${VERSION:?}"
commit="${GITHUB_SHA:-$(git rev-parse HEAD)}"
test -s "$dir/update.json.sig"

# The dailies' build numbers, newest first.
dailies() {
    gh release list --limit 100 --json tagName \
        --jq '[.[].tagName | select(startswith("daily-")) | ltrimstr("daily-") | tonumber] | sort | reverse | .[]'
}

case "$CHANNEL" in
    daily)
        # A run that finished late does not publish over a newer one.
        newest=$(dailies | sed -n 1p)
        if [ -n "$newest" ] && [ "$newest" -gt "$BUILD" ]; then
            echo "daily $newest is already out; daily $BUILD is not published" >&2
            exit 0
        fi
        gh release create "$TAG" --target "$commit" --prerelease --title "Daily $BUILD" \
            --notes-file "$notes" "$dir"/*
        dailies | tail -n +6 | while read -r old; do
            gh release delete "daily-$old" --cleanup-tag --yes
        done
        ;;
    stable)
        gh release create "$TAG" --verify-tag --draft --title "mailo $VERSION" \
            --notes-file "$notes" "$dir"/*
        ;;
    *)
        echo "release-publish.sh: unknown channel $CHANNEL" >&2
        exit 2
        ;;
esac
