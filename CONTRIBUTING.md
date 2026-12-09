# Contributing

How mailo's code is written, and the checks that hold it there. If a rule here blocks you, say
so in the pull request rather than working around it.

## Crate layering

Effects live at the edges, and the layering encodes that:

- `mail-domain`, `mail-mime`, `email-headers`, `bimi`, `email-crypto`, `mail-archive`, `mail-proto`, `mail-pim`, `email-sanitize`, `email-quote` and `mail-logic` are pure. They reach no socket, clock,
  disk, runtime or window. When one seems to need an effect, the effect belongs to the caller:
  `Op::apply` returns a `RemoteIntent` rather than performing one, and `Machine::feed` returns an
  `IoNeed` rather than satisfying it.
- `mail-accounts` is pure too, and is the one place mailo's mail types (`AccountId`, `OAuthIssuer`,
  `mail_proto::Credential`) are converted to and from the accounts service's, and where the
  decisions over what the service says live: discovery, the add-account sheet's draft, which
  provider an address is on, the sign-in's errors and the invitation's calendar. The pure crates
  above, `mail-logic` included, name nothing of the service (`scripts/boundary.toml` holds them to it).
- `mail-store` may touch the disk, and is the only crate that speaks SQL.
- `mail-net`, `mail-secrets`, `mail-runtime` and the engines (`mail_core::engine`) are what open a socket,
  spawn a task or read the clock: `mail-net` is the wire (connections, TLS, DNS, HTTP) and
  `mail-secrets` the credentials, and neither names `mail-store`; `mail-runtime` is the protocol
  drivers over them, and `mail_core::engine` the engines and scheduler over the drivers (no driver names
  `mail-core`).
- `mail-core` drives them and may use tokio, but has no window and no terminal in it.
- `mail-client` is the one door to mail: logic only, no window, over `mail-core` and `mail-store`.
- `mail-ui` draws the window over a `mail-client`; its dependencies name no `mail-core`,
  `mail-store`, `mail-net`, `mail-secrets` or `mail-runtime`.
- `mail-app` is the program: it makes the client, hands it to the window, and holds the terminal
  (`cli`). The window and the terminal never name each other: a helper both want belongs in
  `mail-core`.

The libraries start no runtime, read no environment variable and keep no process-wide state.
Their I/O is `async`, and `mail_os::process` builds the one runtime and records the environment, handing
them in through `mail_core::Mail`.

## The frozen interface

`crates/mail-domain/src/**` and `crates/mail-proto/src/machine.rs` are the interface every other
crate codes against. A change to a public signature, a public field or variant, or a `#[serde]`
attribute there is a deliberate, reviewed change across the workspace, never a side effect of
other work.

## Design rules

- **Make illegal states unrepresentable.** Newtype every identifier and unit (`AccountId`, not
  `Uuid`). A closed set is an enum, not a string. No `bool` in domain state and no `bool`
  parameters: `send(Confirm::Yes)`, not `send(true)`. Prefer an empty collection to
  `Option<Vec<T>>`.
- **Parse, don't validate.** Untrusted input becomes a type that cannot be wrong, once, at the
  boundary. A fallible constructor returns `Result`; one that cannot fail returns `Self`.
- **Traits are seams.** A trait earns its place when two implementations are swapped at that
  boundary (`Store`, `Backend`). Closed vocabulary (`Op`, `Filter`, `RemoteRef`) is an
  exhaustive enum, so a new variant lists every site that must change.
- **Data apart from logic.** A type's own `impl` holds construction, derivation and accessors;
  a decision about several values is a free function or lives with the type that owns it.
- Keep functions short enough to hold in your head. Prefer returning a new value to mutating an
  argument.

## Derives

Public types derive `Debug, Clone, PartialEq, Eq, Serialize, Deserialize`, in that order, then
`Copy` (one word or smaller), `Hash` (IDs and map keys), `PartialOrd, Ord` (only where the order
means something) and `Default` (only where a default is meaningful). No floats in domain types.
A type that holds a password or token implements `Debug` by hand, redacted.

## Serde and persisted types

The serde form of a persisted type (`AccountPlan`, `RemoteRef`, `ProtoOp`, `SyncCursor`, `Patch`,
`View`, …) is a schema: changing it is a migration, not a refactor.

- Enums with data are adjacently tagged: `#[serde(tag = "kind", content = "v", rename_all =
  "snake_case")]`. Fieldless enums are `rename_all = "snake_case"`.
- Never `deny_unknown_fields` on a persisted type.
- A field added later carries `#[serde(default)]` when the default is right. Where it is not (an
  empty recipient list would be a message that silently goes nowhere), the field is mandatory and
  the reason is written beside the fixture.
- Every persisted type has a round-trip test in `crates/mail-domain/tests/domain/serde.rs` and a
  frozen fixture in `crates/mail-domain/tests/fixtures/`. Add fixtures; never edit one.
- `#[non_exhaustive]` goes on growing public enums and structs in the library crates (error
  enums first), never on a persisted type and never on a closed vocabulary.

## Errors

One `error.rs` per crate, built with `thiserror`, carrying the cause a caller can act on as a
field. Every error type implements `mail_domain::Retryable`, because the outbox must choose
between backing off, asking for reauthentication and giving up.

- No `anyhow` below `mail-net`, `mail-secrets`, `mail-runtime` and the engines (`mail_core::engine`).
- No `unwrap()` or `expect()` outside tests unless a comment on the line proves the invariant.
- `panic!` is for programmer error only. Malformed mail is never a panic: every byte from the
  network is hostile.

## Time

`now: jiff::Timestamp` is an argument. There is no `Clock` trait and no `Timestamp::now()` in the
pure crates (`mail-domain`, `mail-mime`, `email-headers`, `bimi`, `email-crypto`, `mail-archive`,
`mail-proto`, `mail-pim`, `email-sanitize`, `email-quote`, `mail-logic` and `mail-accounts`), and
`mail-logic` and `mail-accounts` hold it with clippy's `disallowed-methods` (their `clippy.toml`),
tests included: tests use fixed instants. `std::time::Duration` is for configured intervals,
`jiff::Span` for arithmetic on a `Timestamp` or `Zoned`.

## Naming

Enums read as values (`ReadState::Unread`). No `get_` prefix. Wire vocabulary stays out of domain
names (`ArchiveMeans::DropInbox`, not `GmailStyle`).

## Modules and files

One concept per file; a file over ~400 lines wants splitting. `lib.rs` declares modules and
re-exports the public surface, and holds no definitions. Public items carry a doc comment saying
what they mean, not what they are.

## Tests

Run them with [cargo-nextest](https://nexte.st), and the doctests separately, since nextest does
not run them:

```sh
cargo nextest run --workspace
cargo test --doc --workspace
```

- Unit tests sit beside the code in `#[cfg(test)] mod tests`; integration tests are under
  `crates/<crate>/tests/`.
- Table-driven wherever there is more than one case, and a failure names its case.
- `proptest` is required for two properties: `Op::apply` then its inverse restores the state, and
  `Filter::fit` agrees with the SQL the store compiles it to.
- Protocol tests are byte transcripts (`crates/mail-proto/tests/traces/FORMAT.md`).
- No test touches the network. Live tests are `#[ignore]`d and run by `./scripts/live-tests.sh`,
  which starts the servers they need from committed scripts.
- A conclusion about what the user sees is checked in the real window: `ui_harness::Harness`
  drives Blitz headlessly (`crates/mail-app/tests/app/native_harness.rs`).

### An assertion that was already true proves nothing

Assert the difference an action makes, not a state it happens to be compatible with: read the
quantity before, act, compare (`drafts_before + 1`, not `> 0`). If an assertion could move above
the line that does the work and still pass, it tests nothing. Likewise, ask the program for the
thing under test instead of restating it in the test. Be wary of every `>`, `<`, `is_empty`,
`is_some`, `contains` and `!`.

## Substrings are not tokens

A domain, a capability atom, a status code and a word are tokens. Match them at their boundaries,
never with `contains`, `starts_with` or `ends_with`: `ends_with("office365.com")` matches
`evil-office365.com`, and `contains("MOVE")` matches `REMOVE`. Use the helper that exists
(`imap::has_capability`, whole-label domain comparison). Before reading a server's prose at all,
ask what the protocol already said: a `NO` to `LOGIN` is a rejected credential whatever its text.

## The checks

All of these must pass before a change is merged:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --doc --workspace
for s in scripts/check-*.sh; do bash "$s"; done
```

- `check-boundary.sh`: `scripts/boundary.toml` lists what a group of crates may never reach, through
  any chain (`[[forbid]]`), or name in their own `Cargo.toml` (`[[forbid_direct]]`): the pure crates no tokio, rusqlite, dioxus, reqwest, keyring or bus; `mail-core` nothing
  that draws; the lower crates no anyview; `mail-net` and `mail-secrets` no `mail-store`; no driver
  crate `mail-core`; the window's kit and feature crates nothing above or beside them. The app
  crates and the window's crates name no store, runtime, engine or wire crate.
- `check-source.sh`: the greps over sources that are not dependencies: no part of the window named
  in the lower crates, anyview's paths, no runtime, environment read or terminal in `mail-core` and
  the libraries under it, no `Result<_, String>` in `mail-core`, no SQL above `mail-store`, and the
  word lists that live in data. What `mail-logic` and `mail-accounts` may call (a clock, a fresh
  id, the environment, the terminal) is clippy's: their `clippy.toml` and `[lints]`.
- Test binaries are named in each crate's `Cargo.toml` (`autotests = false` and a `[[test]]` for
  each): a new test file is a module of a binary that is already there, not another binary.
- `check-discards.sh`: in the library crates, an `.ok()` or `unwrap_or_default()` with no comment
  on or above its line fails. A fallible result is propagated, shown to the person, logged with
  `Logged::or_log`, or ignored with a reason. A discarded `let _ =` or `.ok();` statement is
  clippy's (`let_underscore_must_use`, `unused_result_ok`): the `#[expect]` that allows one carries
  its `reason`, as every `#[allow]` does (`allow_attributes_without_reason`).
- `check-copy.sh`: visible string literals under `crates/mail-ui/src/ui` outside `crates/mail-ui-model/src/copy/` are
  counted against `scripts/copy-literals.txt`.
- `check-fork-patches.sh`: the `[patch.crates-io]` block follows bardo's root block at the pinned tag: every
  entry for a package mailo builds is identical, and an extra entry is a fork crate at the rev bardo pins.
- `check-nodef.sh`: every library crate builds with no default features.
- `check-deps.sh`: a third-party dependency that two or more crates name is declared once in the root
  `[workspace.dependencies]` and used with `workspace = true`; one named by a single crate stays inline.
  CI also runs `cargo shear`, which fails on a dependency a crate does not use.

A ratchet (`copy-literals.txt`) fails when a count rises, and also when it falls until the list is
updated to match: the list only shrinks.

## Comments and copy

Comments are plain declarative English: what a thing is, or why it is that way. State the
invariant or the reason, not the history of how the code got here, and no ticket numbers. Cite
behaviour, not another client's source: "Gmail answers `X`", pointing at a trace, not
"taken from mbsync". A quirk without a trace is a rumour.

Every word the window shows lives in `crates/mail-ui-model/src/copy/`, one module per kind. Title
Case for buttons, menu items, tooltips, titles and accessible names; sentence case for sentences.
Ellipsis is `…` and the apostrophe `’`. `docs/design-language.md` has the rest.

## CSS

mailo's stylesheets (`crates/mail-ui/src/ui/style/*.css`) say where things go, never how they
look: every colour, size, radius, weight, shadow and duration is a the UI kit token, every control a
the UI kit component. The style tests hold four coherence rules:

1. mailo's stylesheet lints clean at the UI kit's `Profile::Strict`, spacing included.
2. The rendered window has no class nothing styles, no raw control, no raw vector and no literal
   colour in a `style`.
3. A value or component the UI kit lacks is requested from the UI kit, never written as a literal or
   patched here. An exception in `ui/style/exceptions.rs` names its selector and its reason.
4. Motion is the UI kit's, timed by the UI kit's motion clock, never by an `animationend` event.

## Borrowing from other projects

mailo is `MIT OR Apache-2.0`. Permissive code (MIT, Apache-2.0, BSD) may be copied with
attribution. Weak copyleft (MPL, LGPL) may be depended on, never pasted: MPL's unit is the file.
Strong copyleft (GPL, AGPL, EUPL) may be read for facts and never copied. Reduce what you read to
a sentence about what a server does, close the file, and implement from the sentence.
