#!/usr/bin/env bash
# What a run of .github/workflows/release.yml releases, as `key=value` lines on stdout.
#
#   REF=refs/heads/master REF_TYPE=branch BUILD=80 EVENT=push ./scripts/release-plan.sh
#
# Reads REF, REF_TYPE, BUILD, EVENT (by default GitHub's own variables) and PUBLISH (`true` to
# publish a run started by hand). A push publishes; a run by hand is a dry run unless PUBLISH.
# What is published needs MAILO_MICROSOFT_CLIENT_ID, or nobody could sign in to Outlook with it.
# A tag must be mail-app's version and have its section in CHANGELOG.md.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

ref="${REF:-$GITHUB_REF}"
ref_type="${REF_TYPE:-$GITHUB_REF_TYPE}"
event="${EVENT:-$GITHUB_EVENT_NAME}"
build="${BUILD:?the build number}"

publish=false
if [ "$event" = push ] || [ "${PUBLISH:-}" = true ]; then
    publish=true
fi

if [ "$publish" = true ] && [ -z "${MAILO_MICROSOFT_CLIENT_ID:-}" ]; then
    echo "MAILO_MICROSOFT_CLIENT_ID is not set: what this publishes could not sign in to Outlook" >&2
    exit 1
fi

# The version Cargo gives mail-app, as bundle.sh reads it, without resolving dependencies.
base=$(cargo metadata --no-deps --format-version 1 |
    jq -r '.packages[] | select(.name == "mail-app") | .version')

if [ "$ref_type" = tag ]; then
    name="${ref#refs/tags/}"
    if [ "$name" != "v$base" ]; then
        echo "the tag $name is not v$base, mail-app's version" >&2
        exit 1
    fi
    channel=stable version=$base tag=$name
    # Said now rather than after every package is built.
    ./scripts/release-notes.sh stable "$version" >/dev/null
else
    # A preview that is published is master's, whoever starts the run.
    if [ "$publish" = true ] && [ "$ref" != refs/heads/master ]; then
        echo "a preview is published from master, not $ref" >&2
        exit 1
    fi
    channel=preview version=$base-preview.$build tag=preview-$build
fi

# A package manager orders a preview before the release it leads to (`0.1.0~preview.N`), and after
# the one already out when Cargo.toml was not moved on since (`0.1.0+preview.N`).
if [ "$channel" = preview ] && git ls-remote --exit-code --tags origin "refs/tags/v$base" >/dev/null; then
    package=$base+preview.$build
else
    # tr, not ${version//-/~}: bash 5.2 expands a ~ in the replacement to $HOME.
    package=$(printf %s "$version" | tr - "~")
fi

printf '%s\n' "channel=$channel" "version=$version" "base=$base" "package=$package" \
    "tag=$tag" "build=$build" "publish=$publish"
echo "$channel $version ($tag, build $build, package $package, publish $publish)" >&2
