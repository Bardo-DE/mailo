# mailo

mailo is a desktop mail client written in Rust. It keeps your mail in a local SQLite database,
talks to servers over IMAP, POP3, JMAP and Microsoft Graph, sends over SMTP, JMAP or Graph, and
draws its window with [the UI kit](https://github.com/Bardo-DE/ui) (Blitz and wgpu; there is no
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
  where the client has a secret), or in mailo's `oauth.json` in its
  config folder. Clients set up in the bardo desktop's `clients.toml` are copied there once.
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
builds, with the UI kit and anyview fetched from GitHub at the revisions `Cargo.toml`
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

Tests that need sockets are `#[ignore]`d and run by `./scripts/live-tests.sh` against local
servers.

## Using it

```sh
mailo account add you@example.org     # `mailo account` and the help list OAuth and manual hosts
mailo watch                           # fetch continuously, with notifications
mailo                                 # open the window
```

Run `mailo` with an unknown command to print the full command list.

### Adding a mail provider

mailo knows the large providers and looks the rest up. To have another in the Add Account list, and
found without a lookup, name it in `providers.toml` in mailo's config folder (`~/.config/mailo/` on
Linux):

```toml
[[provider]]
id = "example"
name = "Example Mail"
addresses = ["example.org"]           # the domains its addresses are at
exchangers = ["mx.example.org"]       # optional: domains whose mail it receives
passwords = "app_only"                # optional: it wants an app password
imap = { host = "imap.example.org", port = 993, tls = "implicit" }
smtp = { host = "smtp.example.org", port = 465, tls = "implicit" }   # or "start_tls_required"
```

A provider that signs in in the browser also needs a program registered with it (its redirect is
this computer, `http://127.0.0.1`), and the row says where:

```toml
[provider.oauth]
authorize = "https://login.example.org/authorize"
token = "https://login.example.org/token"
userinfo = "https://login.example.org/userinfo"   # says which address signed in
scopes = ["openid", "email", "offline_access"]    # as the provider names them, with its mail one
client_id = "..."
client_secret = "..."                             # optional: only if it gave you one
parameters = [["prompt", "consent"]]              # optional: added to the sign-in page's address
```

Its mail servers must take the sign-in as `XOAUTH2`, and the address it answers with must be at one of
the row's `addresses`.

If the row is taken out later, its account stays and says its sign-in is not set up.

The file only adds: a row that names a provider mailo already knows, one of its domains or servers,
or a server or sign-in page without TLS is refused, and then none of the file is used. It is read when mailo starts.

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

The workspace is 31 crates under `crates/`. The sans-I/O crates never open a socket, read a
clock or spawn a task, and `scripts/check-boundary.sh` fails CI if one of them reaches tokio,
rusqlite, dioxus, reqwest or keyring (the rules are in `scripts/boundary.toml`).

Libraries for crates.io, each usable on its own:

| Crate | For |
| --- | --- |
| `email-headers` (`crates/email-headers`) | What a message's header block says: its fields as bytes, legacy 8-bit charsets, `List-Unsubscribe`, `Authentication-Results`, read-receipt requests and `mailto:` links, with limits on what it reads. |
| `bimi` (`crates/bimi`) | The BIMI DNS record, and the rule that says whether a message may show its sender's logo. |
| `email-crypto` (`crates/email-crypto`) | OpenPGP and S/MIME (behind features), and the mark-certificate check behind BIMI logos: bytes in, values out. |
| `email-sanitize` (`crates/email-sanitize`) | Untrusted email HTML made safe to show: an allowlist sanitizer on ammonia, a CSS scrub that removes everything that fetches or runs, and limits on what it reads. |
| `email-quote` (`crates/email-quote`) | Where the quoted tail of a reply starts, in plain text and HTML, and the line that introduces it ("On Monday, Ada wrote:") in many languages. No dependencies. |

Not published, mailo's own, pure (no socket, clock, disk or task): `mail-domain` (the vocabulary of accounts, messages, folders, rules, drafts, identifiers, as pure data and functions; and the formats read and written as bytes in, values out: MIME parsing and building, iMIP and read-receipt answers in `mime`, vCard and iCalendar invitations in `pim`, and mbox, Maildir, `.emlx`, Thunderbird and Takeout archives in `archive`, read and written without touching a file), `mail-proto` (Sans-I/O protocol machines for IMAP, POP3, SMTP, ManageSieve, and JMAP's requests and responses: bytes in, "what I need next" out), `mail-logic` (The decisions that need no I/O: how an instant is written for a reader, what an undo reverses, how a typed time and a typed search line are read, ranked and marked, what the junk filter's words say, when a rule may send on its own, what a filter means, and how a received message becomes what is read (`mail_logic::reader`: untrusted HTML sanitized over `email-sanitize` and lowered to blocks, the reply fold over `email-quote`, the reader's frame and the printed page). A clock or a store is passed in, never reached for) and `mail-discover` (which servers an address's mail is on: the questions a lookup asks, and what the answers come to).

Not published, with effects: `mail-store` (SQLite, FTS5, the outbox), `mail-net` (the sockets, TLS, DNS and HTTP clients), `mail-auth` (the keyrings, OAuth clients, sign-in and token renewal), `mail-backends` (what a server is asked, a protocol at a time, with no store), and `mail-core` (everything else the application does, with no window or terminal, in layers: `runtime` the engines over those; `agent` the per-user watch and the desktop notifications; and `client`, the window's one door to mail: values already read, kept read as the store changes, and the calls the window makes).

Not published, the program: `mail-os` (the process: the one tokio runtime, the environment, and the platform's hand-offs), `mail-ui-model`, `mail-ui-kit` and `mail-ui` (the window, with no store in its dependencies), `mail-appkit` (macOS only: the one place that needs `unsafe`, for the AppKit delegate), and `mail-app` (the `mailo` binary: the window's process, the command line (`cli`) and what the desktop's intent router asks of mailo over D-Bus (`intents`)).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md), the rules the code is written to. A contribution should
pass the checks above.

## Licence

MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
