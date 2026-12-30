#!/usr/bin/env bash
# What the sources may say: the greps that are not about Cargo dependencies.
#
# Which crate may depend on which is `scripts/boundary.toml`, checked by `scripts/check-boundary.sh`.
# This script holds the rest: the paths that may name anyview, the word lists that live in data, and
# what a library may do (start a runtime, read the environment, print, speak SQL).
#
# What `mail-logic` and `mail-discover` may call (the clock, fresh ids, the environment, the
# terminal) is their `clippy.toml` and `[lints]`: no tokio reaches them (`boundary.toml`), so they
# build no runtime. The same rules for the other libraries stay greps here, because they have
# tests and test doubles that start a runtime, read a variable or print, which clippy cannot
# tell from the library code.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

fail=0
# The window's parts: the kit, and the feature modules of `mail-ui` drawn over it.
FEATURES=(reader compose list settings)
WINDOW_SRC=(crates/mail-ui-kit/src)
for part in "${FEATURES[@]}"; do WINDOW_SRC+=("crates/mail-ui/src/$part"); done

# A feature module reaches neither another feature module nor the shell (`crate::ui`) that holds
# them: what one asks of another goes through the kit's intents and the shell's props, so each can
# be read, and changed, alone. Comment lines are not code.
for part in "${FEATURES[@]}"; do
  others=$(printf '%s\n' "${FEATURES[@]}" | grep -vx "$part" | paste -sd'|')
  if grep -rnE "crate::($others|ui|handoff)\b" "crates/mail-ui/src/$part" --include='*.rs' \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
    echo "mail-ui's $part reaches another feature module or the shell: go through the kit's intents or the shell's props (scripts/check-source.sh)"
    fail=1
  fi
done

# A class is a constant made of the sheet that has its rule (`css::reader_head`, stylance), so one
# with no rule does not compile; a quoted name would get past that. And a control or a vector is
# the UI kit's or one of the kit's own (`widgets`, `spaces`), never an element drawn raw. Test files are left out.
window_code() {
  grep -rnE "$1" crates/mail-ui/src crates/mail-ui-kit/src --include='*.rs' \
    | grep -vE '^[^:]*(_tests?|/tests?|/fixtures|/pictures)(/|\.rs|_)' \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'
}
if window_code '\bclass: *(if [^{]*\{ *)?"[^"{]|\b(classed|ExtraClass::parse|\.class)\("'; then
  echo "a class is named through its sheet's constants (css::..), never quoted: see scripts/check-source.sh"
  fail=1
fi
if window_code '^[[:space:]]*(button|input|select|textarea|svg) \{' | grep -v -E '^crates/mail-ui-kit/src/(widgets|spaces)/'; then
  echo "a raw control or vector: draw it with the UI kit, or as a widget of mail-ui-kit (scripts/check-source.sh)"
  fail=1
fi

# Within the window, anyview and its card are named by the reader's attachment code only
# (`mail-ui`'s `reader::reading`), behind the `anyview` feature: the strip's thumbnail, Peek's card, and the adapter
# between them.
if grep -rnE '\banyview(_card)?::' crates/mail-ui crates/mail-ui-kit crates/mail-ui-model crates/mail-app --include='*.rs' \
  | grep -vE '^crates/mail-ui/src/reader/reading/(anyview|thumb|peek/part)\.rs:|^crates/mail-app/tests/app/native_anyview\.rs:' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "anyview and anyview_card belong, in the window, to mail-ui's reader/reading/anyview.rs, thumb.rs and peek/part.rs: see scripts/check-source.sh"
  fail=1
fi

# What the rules below that name CORE_OWN hold: `mail-core`'s modules less the layers folded in
# from crates of their own (the client, the engines), and `mail-backends`, what a server is asked.
# The client comes under them with its rewrite (W4), the engines when the environment and their
# errors are handed down (W6, W7).
CORE_OWN=(crates/mail-backends/src)
for path in crates/mail-core/src/*; do
  case "${path##*/}" in client | runtime) ;; *) CORE_OWN+=("$path") ;; esac
done
# The I/O crates below `mail-core`, held to what a library may do.
BELOW=(crates/mail-net/src crates/mail-auth/src crates/mail-backends/src)

# `mail-core` returns values for a front-end to word, not the words of a terminal: a failure in mail-core is a `CoreError`, whose words are
# its `Display`, not a string handed about. Comment lines are not code.
if grep -rnE 'Result<.*, *String>' "${CORE_OWN[@]}" --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "a library must not return Result<_, String>: use its error type (the crate's error.rs)"
  fail=1
fi

# The libraries start no runtime and read no environment. The application (`mail_os::process`)
# owns the one tokio runtime and waits on `async` work there; `mail-core`, the crates below it and
# `mail-store` hand every operation that waits on a network or the keyring back as a future, and
# take what they need (the secrets, the environment, the clock) from the `Mail` handle.
# So no library source builds a runtime or blocks on one, and `mail-core` reads no variable and
# asks the operating system for no executable path. Comment lines are not code; code after a
# file's `#[cfg(test)]` line, and files named `tests.rs` or `*_tests.rs`, are tests. So is a crate's
# `testing` module (`testing.rs`, `testing/`): it is built only by the `testing` feature, which a
# crate turns on for its tests and the program never does (no library default names it, below).
library_code() { # <dir>...: "file:line: text" for every non-comment, non-test line
  local file
  while IFS= read -r file; do
    awk -v f="$file" '/^#\[cfg\(test\)\]/ { exit }
      $0 !~ /^[[:space:]]*\/\// { print f ":" NR ": " $0 }' "$file"
  done < <(find "$@" -name '*.rs' ! -name 'tests.rs' ! -name '*_tests.rs' ! -path '*/tests/*' \
    ! -name 'testing.rs' ! -path '*/testing/*')
}
# The composer's document (`mail_logic::editor`) and the reader (`mail_logic::reader`) are
# self-contained modules that the rest of `mail-logic` uses, never the reverse: each was a crate of
# its own, below the policy around it. The reader names no `crate::` path outside `crate::reader`
# but the clock (`crate::when`, how the printed page writes an hour) and never the editor; the
# editor sits on the reader, as it did, and names no other.
if library_code crates/mail-logic/src/editor crates/mail-logic/src/editor.rs \
  | grep -E 'crate::' | grep -vE 'crate::(editor|reader)\b'; then
  echo "crates/mail-logic/src/editor names a crate:: path outside crate::editor and crate::reader: the editor stays self-contained, logic uses it and never the reverse"
  fail=1
fi
if library_code crates/mail-logic/src/reader crates/mail-logic/src/reader.rs \
  | grep -E 'crate::' | grep -vE 'crate::(reader|when)\b'; then
  echo "crates/mail-logic/src/reader names a crate:: path outside crate::reader (and crate::when): the reader stays self-contained, logic and the editor use it and never the reverse"
  fail=1
fi
# `mail-core` names its own items and no one else's. A type or function of the crates without I/O
# (mail-logic, mail-domain, mail-proto, mail-discover and the email-*/bimi libraries) is named from
# the crate that defines it; a second path to it through `mail_core::` is how a caller loses track
# of which crate owns a decision. What mail-core passes on from the store, the wire, the secrets and
# the drivers is the fence (the program may not name those crates) and stays. Tests excluded.
if library_code "${CORE_OWN[@]}" \
  | grep -E 'pub use (mail_logic|mail_domain|mail_proto|mail_discover|email_[a-z]+|bimi|dav_proto)\b'; then
  echo "mail-core re-exports an item of a crate without I/O: callers name that crate instead"
  fail=1
fi
if library_code crates/mail-core/src "${BELOW[@]}" crates/mail-store/src \
  | grep -E 'new_current_thread|new_multi_thread|Runtime::new\(|runtime::Builder::new|OnceLock<.*Runtime>'; then
  echo "a library builds a tokio runtime: make the function async and let mail_os::process (crates/mail-os/src/process.rs) wait on it"
  fail=1
fi
# A task nobody holds is one no stop ends and no stop waits for: what is left going behind an
# operation is started through `mail::Background`, whose the client is. The notification's wait for
# its click ends with the notification, and the store's ear for other processes with the store.
if library_code crates/mail-core/src "${BELOW[@]}" crates/mail-store/src \
  | grep -vE '^crates/(mail-core/src/agent/notify/click|mail-store/src/others)\.rs:' \
  | grep -E '\btokio::spawn\('; then
  echo "a library starts a task nobody holds: start it with mail_core::mail::Background, or on a tracker of the client's"
  fail=1
fi
if library_code "${CORE_OWN[@]}" | grep -E '\bblock_on\('; then
  echo "a library blocks on a future: make the function async and let mail_os::process wait on it"
  fail=1
fi
# The desktop notification adapter (`agent/notify/desktop.rs`, behind the `desktop` feature) asks
# for the program's own path to relaunch it on a click; it is the one place.
if library_code "${CORE_OWN[@]}" | grep -vE '^crates/mail-core/src/agent/notify/desktop\.rs:' \
  | grep -E 'env::var(_os)?\(|env::current_exe\('; then
  echo "a library reads the environment: take it from mail_core::Environment, which mail-app builds in main"
  fail=1
fi
# The layers inside `mail-core`, each once a crate of its own. The engines (`runtime`) sit under
# the scheduler and name only themselves and the store's own reads and writes (`read`, `write`,
# `file`), which name nothing else of the crate. What is below the engines (`mail-net`,
# `mail-auth`, `mail-backends`) are crates, so what each may name is Cargo's. The
# background watch (`agent`) sits over the rest and is named by the client alone, and the client
# (`client`), over everything, is named by nothing in the crate. Tests included: a test of a layer
# uses what the layer may.
reaches_only() { # <dir> <allowed module alternation>: the lines naming a crate:: path outside them
  grep -rnE '(^|[^$])crate::' "$1" --include='*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' \
    | sed -E "s/crate::($2)\b//g" | grep -E '(^|[^$])crate::'
}
for layer in "runtime:runtime|read|write|file" "write:write|read|file" "read.rs:read" "file.rs:file"; do
  if reaches_only "crates/mail-core/src/${layer%%:*}" "${layer#*:}"; then
    echo "mail-core's ${layer%%:*} names a module above it (it may name ${layer#*:}): the engines sit under the scheduler (scripts/check-source.sh)"
    fail=1
  fi
done
if grep -rnE 'crate::client\b' crates/mail-core/src --include='*.rs' | grep -vE '^crates/mail-core/src/client/' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "a module of mail-core names crate::client: the client is over the rest of the crate, never under it"
  fail=1
fi
if grep -rnE 'crate::agent\b' crates/mail-core/src --include='*.rs' | grep -vE '^crates/mail-core/src/(agent|client)/' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "a module of mail-core other than the client names crate::agent: the background watch is over the rest"
  fail=1
fi
# What the crates over `mail-core` may name of it. The program's crates name no engine: they go
# through `Mail` and the client (that they name no crate below the core is `scripts/boundary.toml`'s). The window's crates
# name the client alone (`mail_core::client`), and a grouped `use mail_core::{...}` is not written
# there. Tests included.
if grep -rnPz 'mail_core\s*::\s*runtime\b|mail_core\s*::\s*\{(?:[^{}]|\{[^{}]*\})*\bruntime\b' \
  crates/mail-app --include='*.rs' -l; then
  echo "the program names mail-core's runtime: go through Mail and the client"
  fail=1
fi
if grep -rnE 'mail_core\b' crates/mail-ui crates/mail-ui-kit crates/mail-ui-model --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' | grep -vE 'mail_core::client\b' | grep .; then
  echo "the window names mail-core outside mail_core::client: everything it knows of mail comes through the client"
  fail=1
fi

# The command line (`mail_app::cli`) draws nothing: it names no other module of `mail-app` (the
# window, the background watch) but `crate::reach`, the one way every front-end reaches mail, and
# `crate::watch`, the one way a watch is set up, and nothing of the window's crates or the toolkit.
# `main.rs` is where it meets the window. Tests of the crate are not under this directory.
if reaches_only crates/mail-app/src/cli 'cli|reach|watch'; then
  echo "mail-app's cli names another module of mail-app: it stands alone, and main.rs is where the front-ends meet"
  fail=1
fi
if grep -rnE '\b(dioxus[a-z_]*|mail_ui|mail_ui_kit|ui_[a-z_]+|blitz[a-z_]*|anyview[a-z_]*)::' crates/mail-app/src/cli --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "mail-app's cli names the window or the toolkit: the command line draws nothing"
  fail=1
fi

# And no terminal: the command line is `mail_app::cli`. `mail-core` returns typed outcomes
# that the cli words, takes a credential as a parameter or a callback instead of asking a person
# at a tty, and prints nothing (it logs with `log::`). So no `print!`/`println!`/`eprint!`/
# `eprintln!`, no `writeln!`/`write!` to stdout or stderr, no `rpassword`, no `/dev/tty`.
if library_code crates/mail-core/src "${BELOW[@]}" \
  | grep -E '\b(e?print(ln)?!)\(|std::io::(stdout|stderr)\(|io::(stdout|stderr)\(|rpassword|/dev/tty'; then
  echo "a library touches the terminal: return a typed outcome and let the command line (mail_app::cli) word and print it (log:: is fine)"
  fail=1
fi
# Word lists are data, one home for each kind, read through a typed module with one matcher: the
# words that introduce a quote are email-quote's `attribution.toml` (`email_quote::is_attribution`),
# the tracking parameters `crates/mail-logic/tracking.toml`'s, the one-time-code words
# `crates/mail-logic/otp.toml`'s (`otp_words`), and the no-reply spellings
# `crates/mail-domain/no_reply.toml`'s. None is spelled as a string in library code.
if library_code crates/*/src \
  | grep -iE '"[^"]*(schrieb|schreef|escribi[oó]|escreveu|kirjoitti|napisał|skrev|scritto|a [eé]crit)[^"]*"|"(utm_source|utm_medium|utm_campaign|gclid|fbclid|msclkid|mc_eid|mkt_tok)"|"(verification|bestätigungscode|código|passcode|one-time)"|"(noreply|donotreply|do-not-reply)"'; then
  echo "a word list is spelled in code: add it to its toml (attribution, tracking, otp, no_reply) and read it through the module that owns it"
  fail=1
fi

# `mail-store` is the only crate that speaks SQL. Above it the store is a typed API (accounts,
# identities, labels, blobs, lookups by `Message-ID`, ...), and a test that needs a row no path of
# the program writes asks `mail_store::testing`. So `sqlx` is not a dependency of `mail-core`,
# or any app-side crate (dev-dependencies included: `forbid_direct` in
# `scripts/boundary.toml`), and no code above the store names it or the connection, which is
# private to the store. Comment lines are not code and are not counted.
if grep -rnE '\bsqlx(::|_)|\bSqlite(Pool|Connection)\b|\.connection\(\)' \
  crates/mail-core crates/mail-net crates/mail-auth crates/mail-backends crates/mail-mcp crates/mail-app crates/mail-os \
  crates/mail-ui-model crates/mail-ui-kit crates/mail-ui \
  --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "SQL above mail-store: add the typed call to mail_store (or a seeding helper to mail_store::testing) instead"
  fail=1
fi

# A library crate pays for nothing it was not asked for: its default features carry none of the
# platform keyring, the desktop's extras, the Secret Service or the test doubles. `mail-core`'s
# `pdf` is the default a plain user expects; the rest the
# program names. (`mail-app` is the program: its own `desktop` default is its build's choice.)
for crate in mail-domain mail-logic mail-store mail-proto mail-net mail-auth mail-backends mail-core; do
  if grep -E '^default[[:space:]]*=' "crates/$crate/Cargo.toml" | grep -E 'desktop|keyring|testing'; then
    echo "crates/$crate/Cargo.toml: a library's default features must not include desktop, keyring or testing"
    fail=1
  fi
done

# The process's one runtime, environment, Profile and OAuth clients (`mail_os::process`) are the
# program's: the command line and `main` reach them, and the window is handed
# what it needs (a `Mail` over the client) and never names them. No window crate, `mail-ui-model`
# included, names the module, alone or inside a grouped `use mail_os::{...}`.
if grep -rlPz 'mail_os\s*::\s*(process\b|\{(?:[^{}]|\{[^{}]*\})*\bprocess\b)' \
  crates/mail-ui crates/mail-ui-model crates/mail-ui-kit --include='*.rs'; then
  echo "the window names mail_os::process: that is the program's (crates/mail-os/src/process.rs); take what it needs from the client it is handed"
  fail=1
fi

# The reader draws blocks. A raw HTML sink in the UI would put a sender's markup
# in our document, which is what the block types exist to prevent.
if grep -rn "dangerous_inner_html" crates/mail-ui/src/ui/ "${WINDOW_SRC[@]}"; then
  echo "dangerous_inner_html is forbidden under the window's crates (crates/mail-ui/src/ui/ and its parts): the reader draws blocks, not raw markup"
  exit 1
fi

exit "$fail"
