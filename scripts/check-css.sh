#!/usr/bin/env bash
# The window's stylesheets keep the rule in docs/design-language.md (Stylelint) and one layout of
# the text (Biome). `--fix` writes the layout. Needs node and npm, which nothing else here does.
set -euo pipefail
cd "$(dirname "$0")/.."

tools=scripts/css
if ! cmp -s "$tools/package-lock.json" "$tools/node_modules/.installed-lock"; then
  npm ci --prefix "$tools" --ignore-scripts --no-audit --no-fund --silent
  cp "$tools/package-lock.json" "$tools/node_modules/.installed-lock"
fi

mapfile -t sheets < <(git ls-files --cached --others --exclude-standard 'crates/*.css')
[ "${#sheets[@]}" -gt 0 ] || { echo "check-css: found no stylesheet"; exit 1; }

biome=(format --config-path="$tools")
[ "${1:-}" = "--fix" ] && biome+=(--write)
failed=0
"$tools/node_modules/.bin/biome" "${biome[@]}" "${sheets[@]}" || failed=1
"$tools/node_modules/.bin/stylelint" --config "$tools/stylelint.config.mjs" "${sheets[@]}" || failed=1
exit "$failed"
