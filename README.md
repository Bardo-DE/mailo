# mailo

mailo is a desktop mail client written in Rust. It keeps your mail in a local SQLite database,
talks to servers over IMAP, POP3, JMAP and Microsoft Graph, sends over SMTP, JMAP or Graph, and
draws its window with [the UI kit](https://github.com/Bardo-DE/bardo) (Blitz and wgpu; there is no
webview). One binary, `mailo`, is both the window (no arguments) and a command line (anything
else), over the same store.

This is the 0.1.0 line. It is developed and tested mostly on macOS and Linux; the Windows build is
the least exercised.

## Features

**Accounts and protocols**

- IMAP, POP3 (with a leave-on-server choice), JMAP, Microsoft Graph, and local-only accounts that
  have no server.
- Sending over SMTP, JMAP `EmailSubmission` or Graph `sendMail`.
- OAuth sign-in for Google and Microsoft accounts, with an OAuth client id of your own: no
  registered client id ships with mailo yet. Give one in `MAILO_OAUTH_CLIENT_ID` (and `MAILO_OAUTH_CLIENT_SECRET`
  where the client has a secret), in the accounts service's `clients.toml`
  (`$XDG_CONFIG_HOME/bardo/accounts/clients.toml`), or in mailo's `oauth.json` in its config folder.
  Passwords and PLAIN/LOGIN-style SASL for the rest. Server settings are discovered from the
  address where possible.
- Offline use: actions are queued in an outbox and replayed when the server is reachable.
- `mailo watch` fetches continuously without a window, waiting on IMAP IDLE or JMAP's event stream where the server offers one and polling otherwise.

**Reading and writing**

- HTML mail is sanitised; remote images are blocked until you allow them (per message or per
  trusted sender). Read receipts are never sent unless you answer one or set Settings › Reading
  to ask or always.
- Threaded conversations, labels and folders, stars, archive, undo for most actions.
- Compose with signatures, templates, reply and forward, attachments, spell check, and
  `mailto:` links (RFC 6068).
- Send later (`mailo send --at`, taken back with `mailo unsend`), snooze, and follow-up reminders.
- One-click and mailto `List-Unsubscribe`.
- Import from mbox, Maildir, `.eml`, Apple Mail (an export or its `.emlx` files) and a
  Thunderbird profile; export; printing (PDF through the system print dialog); BIMI sender logos.

**Search and rules**

- Full-text search over the local store (SQLite FTS5), plus server-side search where the protocol
  has it.
- Rules that run in mailo. Where the server offers ManageSieve, rules can be pushed to it, and an
  away reply (`mailo vacation`) is set there. A JMAP account's away reply is its server's own
  vacation response, and a Microsoft account that reads through Graph gets Exchange's automatic
  replies. Gmail and Microsoft offer no ManageSieve, so those accounts have local rules only, and
  Gmail and Microsoft over IMAP have no vacation reply.

**Encryption**

- OpenPGP (RFC 4880/9580 via rPGP): generate and import keys, sign, encrypt, verify, Autocrypt,
  and key lookup through WKD.
- S/MIME: import PKCS#12 certificates, sign, encrypt, decrypt, verify, and a trust list.

**Contacts and calendar**

- Contacts: a local address book, vCard import and export, and CardDAV sync.
- Calendar invitations in mail: shown in the reader, answered on request with an iTIP `REPLY`,
  saved as `.ics`, added to a calendar, and countered with a proposed new time (`COUNTER`).
  Add to Calendar goes to EventKit on a Mac and to the default calendar application elsewhere; an
  answer then updates an event already in the calendar, and a cancellation can take it out
  (Settings › General › Calendar). Nothing touches a calendar until a button is pressed. There is
  no CalDAV sync and no calendar view; mailo is not a calendar.

## Install

Take mailo from [the releases](https://github.com/Bardo-DE/mailo/releases)
(`.github/workflows/release.yml`). Every push to master publishes a **daily**, a pre-release tagged
`daily-<build>` (the newest five are kept); a tag `vX.Y.Z` drafts a **stable** release, published
by hand. Each release holds:

| OS | Package |
| --- | --- |
| macOS (Apple silicon) | `mailo-<version>.dmg` holding `mailo.app`, and the zip the updater takes |
| Debian, Ubuntu | `mailo-<version>-amd64.deb` |
| Fedora | `mailo-<version>-x86_64.rpm` |

and `update.json`, the signed manifest the app's updater reads (each file's SHA-256, signed with
the Ed25519 key whose public half is `packaging/update-key.pub`). A daily's packages are versioned
`<version>~daily.<build>`, so a package manager orders it before the release it leads to. The
Windows MSI (`mailo-x86_64.msi`) is not released yet: take it from a CI run's artifacts (the
`package` job of `.github/workflows/ci.yml`).

```sh
sudo apt install ./mailo-*.deb          # Debian, Ubuntu
sudo dnf install ./mailo-*.rpm          # Fedora
```

The macOS and Windows packages are unsigned. macOS says the developer cannot be verified: open
mailo once from Finder with Control-click, Open. Windows SmartScreen warns about an unrecognised
app: More info, Run anyway.

`./scripts/package.sh` also builds a Flatpak (`packaging/flatpak/`) if `flatpak-builder` is
installed; CI does not publish one. `dist/install.sh` installs from a checkout into `/usr/local`
along with a systemd user unit, `mailo-watch.service`, that runs `mailo watch` from login
(`dist/install.sh --dry-run` prints every step; `dist/uninstall.sh` removes it again, and leaves
your mail and settings).

Passwords and tokens are kept in the OS keychain: the login keychain on macOS, the Credential
Manager on Windows, and on Linux the Secret Service (GNOME Keyring, KWallet, KeePassXC), which
must be running.

## Build from source

The minimum supported Rust is 1.92 (`rust-version` in `Cargo.toml`). The repository has no
`rust-toolchain.toml`; CI uses current stable. There is no `.cargo/config.toml`: a plain clone
builds, with the UI kit, the accounts service, and anyview fetched from GitHub at the revisions `Cargo.toml`
pins.

```sh
cargo build --release -p mail-app      # produces target/release/mailo
```

- **Linux:** a C compiler and fontconfig headers (`libfontconfig1-dev` on Debian and Ubuntu,
  `fontconfig-devel` on Fedora). Wayland, X11, xkbcommon and the GPU drivers are opened at run
  time. `cargo test` also wants Noto CJK fonts (`fonts-noto-cjk`), as print tests check which
  regional face CJK mail is set in.
- **macOS:** Xcode's command line tools. `./packaging/macos/bundle.sh` makes `mailo.app` and the
  `.dmg` in `target/macos/`.
- **Windows:** Visual Studio's build tools. CI builds the release with
  `--no-default-features`, then `cargo wix --package mail-app` with `packaging/windows/main.wxs`
  makes the MSI (WiX Toolset v3).

The default features (`desktop`, `anyview`) add links to the UI kit desktop's own services;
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

Tests that need sockets are `#[ignore]`d and run by `./scripts/live-tests.sh` against local
servers.

## Using it

```sh
mailo account add you@example.org     # `mailo account` and the help list OAuth and manual hosts
mailo watch                           # fetch continuously, with notifications
mailo                                 # open the window
```

Run `mailo` with an unknown command to print the full command list.

### Default mail app (`mailto:`)

`mailo mailto:someone@example.org?subject=Hello` opens a composer holding what the link asks for
(`to`, `cc`, `bcc`, `subject`, `body`; other fields are ignored). Nothing is sent until you send it.

- **macOS:** the installed `mailo.app` is registered for `mailto:`. At a launch with an account,
  mailo asks once whether to become the default mail app, and Settings > General shows the current
  handler with a Make Default button; the system confirms the change. A link opened while mailo is
  running is handed to that window. A copy run from a terminal is not a bundle and cannot be chosen.
- **Linux:** the desktop entry (`packaging/org.bardo.Mail.desktop`, installed by the packages) registers the
  handler. Choose it in your desktop's settings, or with
  `xdg-mime default org.bardo.Mail.desktop x-scheme-handler/mailto`. A running window is reached over D-Bus.
- **Windows:** the MSI registers mailo for `mailto:`; choose it in Default apps. There is no
  hand-off to a running window, so a link starts a new mailo.

### Notifications

`mailo watch` and the window raise a notification for new mail in the inbox that is still unread.
Do Not Disturb is the system's.

- **Linux:** freedesktop notifications. Clicking one opens that conversation in the running window
  (or starts it), passing the click's activation token so a Wayland compositor lets it take focus.
- **macOS:** the notification centre. A click opens its conversation only for notifications the
  window itself shows; a banner from `mailo watch` run in a terminal opens nothing.
- **Windows:** toasts are shown under Windows PowerShell's name, since an unregistered app id
  shows nothing at all.

On a desktop running the UI kit's intent router, `mailo intents` lets an agent or `bardo-do mail`
search, read, archive, star, label and snooze conversations and write or send mail, without the
window (`docs/desktop-member.md`).

## Crates

The workspace is nine crates under `crates/`. The sans-I/O crates never open a socket, read a
clock or spawn a task, and `scripts/check-boundary.sh` fails CI if one of them reaches tokio,
rusqlite, dioxus, reqwest or keyring (the table of allowed dependencies is `scripts/boundary.toml`).

Published libraries (each package is named `mailo-*`; its folder keeps the `crates/mail-*` name):

| Crate | For |
| --- | --- |
| `mailo-domain` (`crates/mail-domain`) | The vocabulary: accounts, messages, folders, rules, drafts, identifiers. Pure data and functions. |
| `mailo-headers` (`crates/mail-headers`) | What a message's header block says: its fields as bytes, legacy 8-bit charsets, `List-Unsubscribe`, `Authentication-Results`, read-receipt requests and `mailto:` links, with limits on what it reads. |
| `mailo-bimi` (`crates/mail-bimi`) | The BIMI DNS record, and the rule that says whether a message may show its sender's logo. |
| `mailo-crypto` (`crates/mail-crypto`) | OpenPGP and S/MIME (behind features), and the mark-certificate check behind BIMI logos: bytes in, values out. |
| `mailo-archive` (`crates/mail-archive`) | mbox, Maildir, `.emlx`, Thunderbird and Takeout archives, read and written without touching a file. |
| `mailo-proto` (`crates/mail-proto`) | Sans-I/O protocol machines for IMAP, POP3, SMTP, ManageSieve, and JMAP's requests and responses: bytes in, "what I need next" out. |
| `mailo-pim` (`crates/mail-pim`) | vCard, iCalendar invitations and the WebDAV/CardDAV conversation, as text in and values out. |
| `mailo-editor` (`crates/mail-editor`) | The composer's rich-text document as pure edits: operations, undo, markdown shortcuts, slash commands, and writers to HTML and `format=flowed`. |
| `mailo-sanitize` (`crates/mail-sanitize`) | Untrusted email HTML made safe to show: an allowlist sanitizer on ammonia, a CSS scrub that removes everything that fetches or runs, and limits on what it reads. |
| `mailo-quote` (`crates/mail-quote`) | Where the quoted tail of a reply starts, in plain text and HTML, and the line that introduces it ("On Monday, Ada wrote:") in many languages. No dependencies. |
| `mailo-reader` (`crates/mail-reader`) | How a received message becomes what is read in mailo: mailo's policy over the two above, HTML lowered to blocks, plain text, the reader's frame, the script a message is written in, and the printed page. |
| `mailo-logic` (`crates/mail-logic`) | The decisions that need no I/O: how an instant is written for a reader, what an undo reverses, how a typed time and a typed search line are read, ranked and marked, what the junk filter's words say, when a rule may send on its own, and what a filter means. A clock or a store is passed in, never reached for. |

Not published, app-side: `mailo-mime` (`crates/mail-mime`: MIME parsing and building into mailo's domain values, iMIP and read-receipt answers), `mail-accounts` (where mailo's mail types meet the accounts service's: the
conversions between them, and the decisions over what the service says, as discovery's answers,
the add-account sheet's draft, which provider an address is on and the invitation's calendar; pure), `mail-store` (SQLite, FTS5, the outbox), `mail-net` (sockets, TLS, DNS and
the HTTP clients, with the lookups that are one fetch; no store), `mail-secrets` (the keyrings, the
OAuth clients, sign-in and token renewal; no store), `mail-runtime` (the protocol drivers over
them, and the BIMI and key lookups), `mail-engine` (the engines and the scheduler that run an
account's passes and outbox over the drivers), `mail-agent` (the per-user watch's lock and door, and the
desktop notifications that announce new mail), `mail-core` (everything the application does, with no window or terminal),
`mail-client` (the one door to mail: values already read, kept read as the store changes, and the
calls the window makes), `mail-ui` (the window, with no store in its dependencies), `mail-appkit`
(macOS only: the one place that needs `unsafe`, for the AppKit delegate), `mail-edge` (the
process's runtime, environment and Profile, as `mail-core` is handed them), `mail-cli` (the command
line), `mail-intents` (what the desktop's intent router asks of mailo over D-Bus) and `mail-app` (the
`mailo` binary: it makes the client and hands it to the window, and starts the command line or the
intents provider).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md), the rules the code is written to. A contribution should
pass the checks above.

## Licence

MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
