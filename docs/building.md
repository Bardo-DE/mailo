# Building mailo

The minimum supported Rust is 1.98 (`rust-version` in `Cargo.toml`). `rust-toolchain.toml` pins
the compiler mailo is built and tested with, here and in CI (1.100.1); rustup takes it by itself.
There is no `.cargo/config.toml`: a plain clone builds, with the UI kit, anyview and the forks
`Cargo.toml` patches in fetched from GitHub at the revisions it pins.

```sh
cargo build --release -p mail-app      # produces target/release/mailo
```

- **Linux:** a C compiler and fontconfig headers (`libfontconfig1-dev` on Debian and Ubuntu,
  `fontconfig-devel` on Fedora). Wayland, X11, xkbcommon and the GPU drivers are opened at run
  time. `cargo test` also wants Noto CJK fonts (`fonts-noto-cjk`), as print tests check which
  regional face CJK mail is set in.
- **macOS:** Xcode's command line tools. `./packaging/macos/bundle.sh` makes `mailo.app` and the
  `.dmg` in `target/macos/`. It, `msi.ps1` and the Linux packaging need Python 3 and cargo-about
  0.9.3 (above).
- **Windows:** Visual Studio's build tools. `./packaging/windows/msi.ps1` builds with
  `--no-default-features` and makes the MSI with `cargo wix` and `packaging/windows/main.wxs`
  (WiX Toolset v3). It installs `mailo.exe`, for a terminal, and `mailow.exe`, which the Start
  menu and `mailto:` links run so that no console window opens.

The default features (`desktop`, `anyview`) add links to the UI kit desktop's own services and previews of every other kind of attachment;
the macOS and Windows packages are built without them.

The checks CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace          # or cargo test --workspace; no network needed
./scripts/check-boundary.sh            # the dependency boundary (scripts/boundary.toml)
./scripts/check-source.sh              # what the sources may say, apart from dependencies
./scripts/check-copy.sh                # the window's words live in crates/mail-ui-model/src/copy
cargo deny check licenses
```

`scripts/` holds more checks (dependencies, discarded errors, fork patches, builds without default
features); [CONTRIBUTING.md](../CONTRIBUTING.md) says what each holds.

Tests that need sockets are `#[ignore]`d and run by `./scripts/live-tests.sh` against local
servers.

## Crates

The workspace is 16 crates under `crates/`, none of them published. `scripts/check-boundary.sh`
holds what each may reach (the rules are in `scripts/boundary.toml`), and fails CI if a sans-I/O
crate reaches tokio, sqlx, dioxus, reqwest or keyring.

| Layer | Crate | For |
| --- | --- | --- |
| Pure: no socket, clock, disk or task | `mail-domain` | The vocabulary of accounts, messages, folders, rules, drafts and identifiers, and the formats read and written as bytes in, values out: MIME, iMIP and read receipts, vCard and iCalendar, mbox, Maildir, `.emlx`, Thunderbird and Takeout archives. |
| | `mail-proto` | Sans-I/O protocol machines for IMAP, POP3, SMTP and ManageSieve, and JMAP's requests and responses: bytes in, "what I need next" out. |
| | `mail-logic` | Decisions that need no I/O: how an instant is written, what an undo reverses, how a search line is read and ranked, what a filter means, and how a received message becomes what is read (untrusted HTML sanitised, the reply fold, the printed page). A clock or a store is passed in. |
| | `mail-discover` | Which servers an address's mail is on: the questions a lookup asks, and what the answers come to. |
| I/O | `mail-store` | SQLite through sqlx, FTS5, the outbox. The only crate that speaks SQL. |
| | `mail-net` | Sockets, TLS, DNS and HTTP clients. |
| | `mail-auth` | Keyrings, OAuth clients, sign-in and token renewal. |
| | `mail-backends` | What a server is asked, a protocol at a time, with no store. |
| | `mail-core` | Everything else the application does, with no window or terminal: `runtime` (the engines over those), `schedule` (the scheduler over the engines), `agent` (the per-user watch and desktop notifications) and `client` (the one door to mail for a front end). |
| | `mail-mcp` | An assistant's tools over the mail: a Model Context Protocol server on whatever pipe it is given (`mailo mcp`). |
| The program | `mail-os` | The process: the one tokio runtime, the environment and the platform's hand-offs. |
| | `mail-ui-model`, `mail-ui-kit`, `mail-ui` | The window, with no store in its dependencies. |
| | `mail-appkit` | macOS only: the one place that needs `unsafe`, for the AppKit delegate. |
| | `mail-app` | The `mailo` binary: the window's process and the command line (`cli`). |

Five libraries mailo is built on are published on crates.io and usable on their own:
`email-headers` (a message's header block), `email-crypto` (OpenPGP and S/MIME), `email-sanitize`
(untrusted email HTML made safe to show), `email-quote` (where a reply's quoted tail starts) and
`bimi` (the BIMI DNS record).
