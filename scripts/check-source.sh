#!/usr/bin/env bash
# What the sources may say: the greps and ratchets that are not about Cargo dependencies.
#
# Which crate may depend on which is `scripts/boundary.toml`, checked by `scripts/check-boundary.sh`.
# This script holds the rest: words the lower crates may not use, the paths that may name anyview,
# the files still listed in the ratchets, symbols that moved to the accounts service, and what a library may do
# (start a runtime, read the environment, print, speak SQL).
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

fail=0
# The crates the window is made of, for the one rule that reads their sources.
FEATURES=(mail-ui-reader mail-ui-compose mail-ui-list mail-ui-settings)
WINDOW_SRC=(crates/mail-ui-kit/src)
for crate in "${FEATURES[@]}"; do WINDOW_SRC+=("crates/$crate/src"); done

# Within the window, anyview is named by the reader's attachment code only
# (`mail-ui-reader`'s `reading`), behind the `anyview` feature: the strip's thumbnail, Peek's card, and the adapter
# between them.
if grep -rnE '\banyview_(core|peek)\b' crates --include='*.rs' \
  | grep -vE '^crates/mail-ui-reader/src/reading/(anyview|thumb|peek/part)\.rs:|^crates/mail-app/tests/app/native_anyview\.rs:' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "anyview_core and anyview_peek belong to mail-ui-reader's reading/anyview.rs, thumb.rs and peek/part.rs: see scripts/check-source.sh"
  fail=1
fi

# The crates below the window name no part of it: what a sidebar, a toast, a sheet or a button
# shows is the window's to decide, so a lower crate says what happened and what a count is of,
# never where or how it is drawn. Comments are held to it too, and a word that is a domain term
# somewhere (a stylesheet, a window of time) is rephrased there, not listed. Left out: `mail-agent`'s `notify/`,
# where "toast" is the operating system's own word, the one MIME type that ends in `.sheet`, and
# the SQL migrations, which are applied
# files and not edited. Words are matched in lower case; a capitalised one is caught in comments.
# One more is left out: a word directly after `<` or `</` is an HTML element's name (`<button>`,
# the HTML standard's word, not the window's), which the reader's sanitizer and its tests must
# name.
UI_WORDS='sidebar|toast|toolbar|dialog|modal|popover|tooltip|pane|button|sheet'
LOWER_CRATES=(crates/mail-logic crates/mail-accounts crates/mail-core crates/mail-client crates/mail-store/src crates/mail-store/tests crates/mail-net crates/mail-secrets crates/mail-runtime crates/mail-agent)
if grep -rnP "(?<!<)(?<!</)\\b($UI_WORDS)s?\\b" "${LOWER_CRATES[@]}" --include='*.rs' \
  | grep -vE '^crates/mail-core/src/notify(/|\.rs)|^crates/mail-agent/src/notify(/|\.rs)|openxmlformats-officedocument'; then
  echo "a crate below the window names a part of the window: say what happened and let mail-ui word it"
  fail=1
fi
CAPS='Sidebar|Toast|Toolbar|Dialog|Modal|Popover|Tooltip|Pane|Button|Sheet'
if grep -rnP "^[^:]+:[0-9]+:\\s*//.*(?<!<)(?<!</)\\b($CAPS)s?\\b" "${LOWER_CRATES[@]}" --include='*.rs' \
  | grep -vE '^crates/mail-core/src/notify(/|\.rs)|^crates/mail-agent/src/notify(/|\.rs)'; then
  echo "a crate below the window names a part of the window in a comment: say what happened and let mail-ui word it"
  fail=1
fi

# `mail-core` returns values for a front-end to word, not the words of a terminal. Two habits
# still stand in the way, and each is held by an allowlist of the files that have not been
# converted yet: a file is listed to be fixed, never to be excused, and a line comes off the
# list when its file is converted. The check fails both ways: an unlisted file with the habit,
# and a listed file without it.
#
#   scripts/core-prose-allowlist.txt          a string naming a `mailo <subcommand>` to run
#   scripts/core-result-string-allowlist.txt  `Result<String, String>`: prose out, prose error
#
# Comment lines are not code and are not counted.
ratchet() { # <list file> <extended regex> <what the pattern finds>
  local list="$1" pattern="$2" what="$3" found listed bad=0
  found=$(grep -rEn "$pattern" crates/mail-core/src --include='*.rs' \
    | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' | cut -d: -f1 | sort -u)
  listed=$(grep -vE '^[[:space:]]*(#|$)' "$list" | sort -u)
  while IFS= read -r file; do
    [ -z "$file" ] && continue
    if ! grep -qxF "$file" <<<"$listed"; then
      echo "$file: $what, and it is not in $list"
      grep -nE "$pattern" "$file" | grep -vE '^[0-9]+:[[:space:]]*//' | head -3
      bad=1
    fi
  done <<<"$found"
  while IFS= read -r file; do
    [ -z "$file" ] && continue
    if ! grep -qxF "$file" <<<"$found"; then
      echo "$file: listed in $list but it no longer has the habit: remove the line"
      bad=1
    fi
  done <<<"$listed"
  return "$bad"
}
ratchet scripts/core-prose-allowlist.txt 'mailo [a-z]' \
  "mail-core code names a terminal command (mailo <subcommand>)" || fail=1
ratchet scripts/core-result-string-allowlist.txt 'Result<String, String>' \
  "mail-core returns Result<String, String>" || fail=1
# And no other `Result<_, String>` either: a failure in mail-core is a `CoreError`, whose words are
# its `Display`, not a string handed about. Comment lines are not code.
if grep -rnE 'Result<.*, *String>' crates/mail-core/src --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "mail-core must not return Result<_, String>: use CoreError (crates/mail-core/src/error.rs)"
  fail=1
fi

# The libraries start no runtime and read no environment. The application (`mail_os::process`)
# owns the one tokio runtime and waits on `async` work there; `mail-core`, `mail-net`, `mail-secrets`, `mail-runtime`, `mail-agent` and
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
# (mail-logic, mail-domain, mail-proto, mail-accounts and the email-*/bimi libraries) is named from
# the crate that defines it; a second path to it through `mail_core::` is how a caller loses track
# of which crate owns a decision. What mail-core passes on from the store, the wire, the secrets and
# the drivers is the fence (the program may not name those crates) and stays. Tests excluded.
if library_code crates/mail-core/src \
  | grep -E 'pub use (mail_logic|mail_domain|mail_proto|mail_accounts|mail_mime|mail_pim|mail_archive|email_[a-z]+|bimi|dav_proto)\b'; then
  echo "mail-core re-exports an item of a crate without I/O: callers name that crate instead"
  fail=1
fi
if library_code crates/mail-accounts/src crates/mail-logic/src crates/mail-core/src crates/mail-net/src crates/mail-secrets/src crates/mail-runtime/src crates/mail-agent/src crates/mail-store/src crates/mail-client/src \
  | grep -E 'new_current_thread|new_multi_thread|Runtime::new\(|runtime::Builder::new|OnceLock<.*Runtime>'; then
  echo "a library builds a tokio runtime: make the function async and let mail_os::process (crates/mail-os/src/process.rs) wait on it"
  fail=1
fi
if library_code crates/mail-accounts/src crates/mail-logic/src crates/mail-core/src | grep -E '\bblock_on\('; then
  echo "mail-core blocks on a future: make the function async and let mail_os::process wait on it"
  fail=1
fi
# The desktop notification adapter (`notify/desktop.rs`, behind the `desktop` feature) asks for the
# program's own path to relaunch it on a click; it is the one place.
if library_code crates/mail-accounts/src crates/mail-logic/src crates/mail-core/src crates/mail-agent/src | grep -vE '^crates/mail-agent/src/notify/desktop\.rs:' \
  | grep -E 'env::var(_os)?\(|env::current_exe\('; then
  echo "mail-core or mail-agent reads the environment: take it from mail_core::Environment, which mail-app builds in main"
  fail=1
fi
# And no terminal: the command line is `mail-cli`. `mail-core` returns typed outcomes
# that the cli words, takes a credential as a parameter or a callback instead of asking a person
# at a tty, and prints nothing (it logs with `log::`). So no `print!`/`println!`/`eprint!`/
# `eprintln!`, no `writeln!`/`write!` to stdout or stderr, no `rpassword`, no `/dev/tty`.
if library_code crates/mail-accounts/src crates/mail-logic/src crates/mail-core/src \
  | grep -E '\b(e?print(ln)?!)\(|std::io::(stdout|stderr)\(|io::(stdout|stderr)\(|rpassword|/dev/tty'; then
  echo "mail-core touches the terminal: return a typed outcome and let mail-cli word and print it (log:: is fine)"
  fail=1
fi
# Names that moved to the accounts service, or went with the types they named, must not creep back in. mailo
# keeps an account's secrets in `mail_secrets::Vault`, under an `Entry` (an account and a `Slot`),
# as `account_core`'s `Credential`, and names the issuers of its OAuth clients with `account_provider`'s `Issuer`; the account id and the
# issuers a mail account signs in with are `mail_domain`'s own (`AccountId`, `OAuthIssuer`), converted
# at one seam (`mail-accounts`), and its signing keys are `mail_domain::signing`'s. So there is no
# `mail_domain::Credential`, `SecretKey` or `SecretPurpose` to import; no `AccountId` minted from a
# UUID by a method (`mail_domain::id::new_account_id` and `account_id_from_uuid` do it); and no key
# held as a `SecretPurpose` or a `Credential`.
#
# Then what went with account secrets: mailo's own `Secrets` trait, `KeyringSecrets` and
# `MapSecrets`, the `secrets` module they lived in, and the signing methods the one trait carried
# (`get_signing`, `put_signing`, `forget_signing`). And what the one concrete `Vault` replaced: the
# `AccountSecrets` and `SigningStore` traits with their `NoKeyring`, `KeyringSigningStore` and
# `platform_secrets`, and `mail_secrets::block_on`.
#
# Then what went with account discovery: the preset table's lookup by address
# (`presets::preset_for`, `preset_for_mail_exchanger`, which provider an address belongs to is
# the accounts service's provider files' `matching` now, and what is built-in is `mail_core::discover::known`),
# the personal-Microsoft test (`is_personal_microsoft`; `issuer_named` stays in mailo: account-discover
# hands over the document's issuer as data, the mapping to a preset is mailo's), and the two modules
# that held discovery: `mail_proto::discover` (what each answer meant) and `mail_runtime::discover` (the search, over reqwest and hickory), which are
# `account_discover`'s now, over `mail_runtime::lookup`'s two seams.
#
# Then what went with OAuth: the four modules (`mail_runtime::oauth`, `signin`, `renewal`,
# `loopback`, and inside the crate `crate::oauth` and the like) and the types they held
# (`OAuthRegistry`, `Registration`, `Renewal`, `Loopback`, `Pending`, `Freshness`, the
# `oauth2` crate). PKCE, the loopback listener, the exchanges and the client registry are
# `account_oauth`'s; keeping a token fresh is `mail_runtime::tokens`, behind `TokenSource`.
#
# Then what went with the add-account sheet: its three modules (`add_account::flow`, `sheet` and
# `copy`, the machine, the sheet drawn over it and the words for its refusals) and the sheet itself
# (`AddAccountSheet`), with the `Shell::adding` it was open by. The machine is the accounts service's
# (`account_sheet`), run by the service `account_client_inproc` hosts, and the window is `add_account::window`, drawn
# with `ui-shell::accounts`.
FORBIDDEN_SYMBOLS='\bOAuthRegistry\b|\bmail_(runtime|secrets|net|engine)::adopt\b|\bmail_app::adoption\b|\bunadopted_accounts\b|\bmark_secrets_adopted\b|\bmail_(runtime|secrets|net|engine)::(oauth|signin|renewal|loopback)\b|\bmail_(runtime|secrets|net|engine)::\{[^}]*\b(oauth|signin|renewal|loopback|Renewal|Registration|Loopback)\b|\bmail_(runtime|secrets|net|engine)::(Renewal|Registration|Loopback)\b|\bcrate::(oauth|signin|renewal|loopback)\b|\bsignin::(http_client|renew|graph_token|default_path)\b|\boauth2::|\bwith_renewal\b|\bAccountId::(from_uuid|generate)\b|\bSecretPurpose::(AddressBook|OpenPgp|Smime)\b|\bCredential::(OpenPgp|SmimeKey)\b|\bmail_domain::(Credential|SecretKey|SecretPurpose)\b|\bMapSecrets\b|\bmail_(runtime|secrets|net|engine)::(KeyringSecrets|Secrets|MapSecrets|secrets)\b|\bmail_(runtime|secrets|net|engine)::\{[^}]*\b(KeyringSecrets|Secrets|MapSecrets)\b|\bdyn Secrets\b|\bAccountSecrets\b|\bSigningStore\b|\bNoKeyring\b|\bKeyringSigningStore\b|\bplatform_secrets\b|\bmail_secrets::block_on\b|\b(get|put|forget)_signing\b|\bcrate::secrets\b|\bpresets::preset_for\b|\bpresets::\{[^}]*\bpreset_for\b|\bpreset_for\(|\bpreset_for_mail_exchanger\b|\bis_personal_microsoft\b|\bmail_proto::discover\b|\bmail_(runtime|secrets|net|engine)::discover\b|\bmail_(proto|runtime|secrets|net|engine)::\{[^}]*\bdiscover\b|\badd_account::(flow|sheet|copy)\b|\bAddAccountSheet\b|\bshell\.(read|write)\(\)\.adding\b'
if grep -rnE "$FORBIDDEN_SYMBOLS" crates --include='*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "a symbol that moved to the accounts service (or was deleted with its type) is back: see FORBIDDEN_SYMBOLS in scripts/check-source.sh"
  fail=1
fi

# Provider facts are `crates/mail-domain/providers.toml`'s, read through `mail_domain::providers`:
# a provider's hosts, domains, OAuth issuers and Graph addresses are not spelled in library code.
# (`mail-domain`'s `presets.rs` still holds Graph's host for `mail-secrets`, which another change
# moves; its test ties the constants to the file, and the name `graph.microsoft.com` is left out of
# this pattern until they go.)
if library_code crates/mail-domain/src crates/mail-logic/src crates/mail-proto/src crates/mail-core/src crates/mail-accounts/src crates/mail-ui-model/src crates/mail-runtime/src crates/mail-client/src \
  | grep -vE '^crates/mail-domain/src/providers\.rs:' \
  | grep -iE '"[^"]*\b(gmail|googlemail|office365|outlook|hotmail|yahoo|icloud|fastmail|messagingengine|gmx|accounts\.google|microsoftonline)\.(com|de|net|fm)\b'; then
  echo "a provider's host or domain is spelled in code: add it to crates/mail-domain/providers.toml and read it through mail_domain::providers"
  fail=1
fi

# Word lists are data, one home for each kind, read through a typed module with one matcher: the
# words that introduce a quote are `crates/email-quote/attribution.toml`'s (`email_quote::is_attribution`),
# the tracking parameters `crates/mail-logic/tracking.toml`'s, the one-time-code words
# `crates/mail-logic/otp.toml`'s (`otp_words`), and the no-reply spellings
# `crates/mail-domain/no_reply.toml`'s. None is spelled as a string in library code.
if library_code crates/*/src \
  | grep -iE '"[^"]*(schrieb|schreef|escribi[oó]|escreveu|kirjoitti|napisał|skrev|scritto|a [eé]crit)[^"]*"|"(utm_source|utm_medium|utm_campaign|gclid|fbclid|msclkid|mc_eid|mkt_tok)"|"(verification|bestätigungscode|código|passcode|one-time)"|"(noreply|donotreply|do-not-reply)"'; then
  echo "a word list is spelled in code: add it to its toml (attribution, tracking, otp, no_reply) and read it through the module that owns it"
  fail=1
fi

# Linked mode is gone: mailo keeps its own accounts and credentials, and no account is the desktop
# accountd's. The link (`mail_runtime::link`, its secrets and tokens, `Link`, `Accountd`), the
# `granted` plan, the held accounts it set aside and the app's `accountd` module are not to come
# back by name; accountd's sign-in help, when it comes, is a sign-in like any other.
LINKED_SYMBOLS='\b(account_dbus|ui_desktop)\b|\bmail_(runtime|secrets|net|engine|core)::link\b|\bLinkedSecrets\b|\bLinkedTokens\b|\bAuthPlan::Granted\b|\bset_granted_only\b|\bheld_accounts\b|\bHELD_LINE\b|\bcrate::accountd\b|\bmail_app::accountd\b|\binstall_link\b'
if grep -rnE "$LINKED_SYMBOLS" crates --include='*.rs' | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "linked mode is gone: see LINKED_SYMBOLS in scripts/check-source.sh"
  fail=1
fi

# `mail-store` is the only crate that speaks SQL. Above it the store is a typed API (accounts,
# identities, labels, blobs, lookups by `Message-ID`, ...), and a test that needs a row no path of
# the program writes asks `mail_store::testing`. So `rusqlite` is not a dependency of `mail-core`,
# `mail-runtime` or any app-side crate (dev-dependencies included: `forbid_direct` in
# `scripts/boundary.toml`), and the store's connection, which is
# private to it, is not reached for by name: `.connection()`, `.reader()`, and the testing
# `raw_connection` that only `mail-store`'s own tests use. Comment lines are not
# code and are not counted.
if grep -rnE '\brusqlite\b|\.connection\(\)|\.reader\(\)|\braw_connection\b' \
  crates/mail-core crates/mail-net crates/mail-secrets crates/mail-runtime crates/mail-agent crates/mail-app crates/mail-cli crates/mail-intents crates/mail-os --include='*.rs' \
  | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//'; then
  echo "SQL above mail-store: add the typed call to mail_store (or a seeding helper to mail_store::testing) instead"
  fail=1
fi

# A library crate pays for nothing it was not asked for: its default features carry none of the
# platform keyring, the desktop's extras, the Secret Service or the test doubles. `email-crypto`'s
# halves and `mail-core`'s `pdf` and `mail-agent`'s `desktop` are the defaults a plain user expects; the rest the
# program names. (`mail-app` is the program: its own `desktop` default is its build's choice.)
for crate in mail-domain mail-mime email-headers bimi email-crypto mail-archive mail-pim email-sanitize email-quote mail-logic mail-store mail-proto mail-net mail-secrets mail-runtime mail-agent mail-core; do
  if grep -E '^default[[:space:]]*=' "crates/$crate/Cargo.toml" | grep -E 'desktop|keyring|oo7|testing'; then
    echo "crates/$crate/Cargo.toml: a library's default features must not include desktop, keyring, oo7 or testing"
    fail=1
  fi
done

# The process's one runtime, environment, Profile and OAuth clients (`mail_os::process`) are the
# program's: the command line, the intents provider and `main` reach them, and the window is handed
# what it needs (a `Mail` over the client) and never names them. No window crate, `mail-ui-model`
# included, names the module, alone or inside a grouped `use mail_os::{...}`.
if grep -rlPz 'mail_os\s*::\s*(process\b|\{(?:[^{}]|\{[^{}]*\})*\bprocess\b)' \
  crates/mail-ui crates/mail-ui-model crates/mail-ui-kit crates/mail-ui-reader crates/mail-ui-compose crates/mail-ui-list crates/mail-ui-settings --include='*.rs'; then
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
