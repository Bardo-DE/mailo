#!/usr/bin/env bash
# A fallible result in a library crate is never turned into nothing in silence.
#
# `let _ = <must_use value>` and `.ok();` as a statement are the compiler's: clippy's
# `let_underscore_must_use` and `unused_result_ok` (workspace lints) fail the build, and each
# `#[expect]` that allows one carries its reason.
#
# What the compiler cannot see is `.ok()` and `unwrap_or_default()` inside an expression, where an
# error becomes `None` or an empty value. In mail-logic, mail-accounts, mail-net, mail-secrets,
# mail-runtime, mail-agent, mail-core, mail-proto, mail-store and mail-client each of them is
# propagated with `?`, recorded where the person sees it, logged with `Logged::or_log` /
# `or_log_default` (mail-runtime/src/error.rs), or says in a `// ` comment on the line or the
# line above why nothing is lost (a channel send at shutdown, best-effort cleanup, a parse whose
# failure means "not this kind", a missing map entry that defaults).
#
# Tests are not checked: files named tests.rs or *_tests.rs, the test-support testing.rs and
# testing/, anything under a tests/ directory, and everything after a `#[cfg(test)]` that opens a
# `mod`. Plain bash, grep and awk: nothing here builds.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

CRATES=(mail-logic mail-accounts mail-net mail-secrets mail-runtime mail-agent mail-core mail-proto mail-store mail-client)
PATTERN='\.ok\(\)|unwrap_or_default\(\)'

found=$(
  for crate in "${CRATES[@]}"; do
    find "crates/$crate/src" -name '*.rs' ! -name 'tests.rs' ! -name '*_tests.rs' \
      ! -name 'testing.rs' ! -path '*/testing/*' ! -path '*/tests/*' -print0 \
      | xargs -0 -r env PAT="$PATTERN" awk '
          FNR == 1 { prev = ""; intest = 0 }
          prev ~ /^[[:space:]]*#\[cfg\(test\)\]/ && $0 ~ /^[[:space:]]*(pub(\([a-z]+\))? )?mod / { intest = 1 }
          !intest && $0 ~ ENVIRON["PAT"] && index($0, "// ") == 0 && index(prev, "// ") == 0 {
            print FILENAME ":" FNR ": " $0
          }
          { prev = $0 }'
  done
)

if [ -n "$found" ]; then
  echo "$found"
  echo
  echo "These lines turn an error into nothing without saying why: propagate it with ?, record it where the person sees it, log it with Logged::or_log, or say in a // comment on the line or the line above why ignoring it is right"
  exit 1
fi
echo "no silent discards in ${CRATES[*]}"
