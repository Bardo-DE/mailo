#!/usr/bin/env bash
# Publish a release from a folder of packages, update.json and update.json.sig. This is the one
# step that writes to GitHub.
#
#   CHANNEL=preview TAG=preview-80 BUILD=80 VERSION=… ./scripts/release-publish.sh out notes.md
#
# A preview is published at once, and the previews past the newest five go with their tags; a stable
# release is a draft. Publishing a tag again replaces its draft; a release that is published is
# never touched. Needs gh, signed in (GH_TOKEN, GH_REPO).
set -euo pipefail

dir="${1:?the folder to release}"
notes="${2:?the notes file}"
: "${CHANNEL:?}" "${TAG:?}" "${BUILD:?}" "${VERSION:?}"
commit="${GITHUB_SHA:-$(git rev-parse HEAD)}"
test -s "$dir/update.json.sig"

# The previews' build numbers, newest first.
previews() {
    gh release list --limit 100 --json tagName \
        --jq '[.[].tagName | select(startswith("preview-")) | ltrimstr("preview-") | tonumber] | sort | reverse | .[]'
}

case "$CHANNEL" in
    preview)
        # A run that finished late does not publish over a newer one.
        newest=$(previews | sed -n 1p)
        if [ -n "$newest" ] && [ "$newest" -gt "$BUILD" ]; then
            echo "preview $newest is already out; preview $BUILD is not published" >&2
            exit 0
        fi
        gh release create "$TAG" --target "$commit" --prerelease --title "Preview $BUILD" \
            --notes-file "$notes" "$dir"/*
        previews | tail -n +6 | while read -r old; do
            gh release delete "preview-$old" --cleanup-tag --yes
        done
        ;;
    stable)
        # GitHub lets one tag have several drafts, so the ones an earlier run of this tag left
        # are deleted first, by id. A published release of the tag stops the run.
        releases=$(gh api --paginate "repos/{owner}/{repo}/releases" \
            --jq ".[] | select(.tag_name == \"$TAG\") | \"\(.id) \(.draft)\"")
        if grep -q ' false$' <<<"$releases"; then
            echo "release-publish.sh: $TAG is already published" >&2
            exit 1
        fi
        while read -r id _; do
            [ -z "$id" ] || gh api --method DELETE "repos/{owner}/{repo}/releases/$id"
        done <<<"$releases"
        gh release create "$TAG" --verify-tag --draft --title "mailo $VERSION" \
            --notes-file "$notes" "$dir"/*
        ;;
    *)
        echo "release-publish.sh: unknown channel $CHANNEL" >&2
        exit 2
        ;;
esac
