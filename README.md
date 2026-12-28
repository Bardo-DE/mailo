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
- OAuth sign-in for Google and Microsoft accounts, with an OAuth client id of your own, since none
  ships with mailo ([Google and Microsoft accounts](#google-and-microsoft-accounts)). Passwords and
  PLAIN/LOGIN-style SASL for the rest. Server settings are discovered from the address where
  possible.
- Offline use: actions are queued in an outbox and replayed when the server is reachable.
- `mailo watch` fetches continuously without a window. It waits on IMAP IDLE, JMAP's event stream
  or, through a relay you deploy (`relay/`), Microsoft Graph's change notifications, and polls
  otherwise.

**Reading and writing**

- HTML mail is sanitised; remote images are blocked until you allow them (per message or per
  trusted sender). Read receipts are never sent unless you answer one or set Settings › Privacy
  to ask or always.
- Protect Mail Activity (Settings › Privacy): remote images can be fetched through a relay
  (go-camo, or the Worker in [`relay/image`](relay/image/README.md)) or a proxy, so senders see
  its address and not yours.
- HTML mail is drawn dark in a dark window, unless you keep it light.
- A warning on a message that imitates someone or whose link goes elsewhere than it says, and
  Report Phishing.
- Threaded conversations, labels and folders, stars, archive, undo for most actions, and marks on
  what you replied to or forwarded.
- Compose with signatures, templates, reply and forward, attachments, spell check, and
  `mailto:` links (RFC 6068). Drafts are shared with the server's Drafts folder, except on
  POP3.
- Send later (`mailo send --at`, taken back with `mailo unsend`), snooze, and follow-up reminders.
  A message leaves only while mailo is running: the window, `mailo watch`, or, on macOS and Windows,
  **Check for mail when quit**.
- One-click and mailto `List-Unsubscribe`.
- Import from mbox, Maildir, `.eml`, Apple Mail (an export or its `.emlx` files) and a
  Thunderbird profile; export; printing (PDF through the system print dialog).
- BIMI sender logos, once you add the mark certificate authorities' root certificates as
  `bimi-roots.pem` in mailo's config folder; none ships with mailo, and the setting for logos
  appears only once the file is there.

**Search and rules**

- Full-text search over the local store (SQLite FTS5), attachments' names and words included, plus
  server-side search where the protocol has it.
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

- Contacts: a local address book, vCard import and export, and sync with Google, Microsoft and any
  CardDAV server.
- Calendar invitations in mail: shown in the reader, answered on request with an iTIP `REPLY`,
  saved as `.ics`, added to a calendar, and countered with a proposed new time (`COUNTER`).
  Add to Calendar goes to EventKit on a Mac and to the default calendar application elsewhere; an
  answer then updates an event already in the calendar, and a cancellation can take it out
  (Settings › General › Calendar). Nothing touches a calendar until a button is pressed. There is
  no CalDAV sync and no calendar view; mailo is not a calendar.

## Install

Take the [latest stable release](https://github.com/Bardo-DE/mailo/releases/latest), or a preview
from [all releases](https://github.com/Bardo-DE/mailo/releases) (`.github/workflows/release.yml`). A push to master publishes a **preview**, a pre-release tagged
`preview-<build>` (the newest five are kept), whose notes list the commits since the one before. A
tag `vX.Y.Z` drafts a **stable** release with that version's section of `CHANGELOG.md`, published
by hand. Nothing is released unless the checks (`.github/workflows/ci.yml`) pass on that commit
and every package installs, starts and uninstalls on a clean machine. Each release holds:

| OS | Package |
| --- | --- |
| macOS 11 or newer (Apple silicon) | `mailo-<version>.dmg` holding `mailo.app`, and the zip the updater takes |
| Ubuntu 24.04 or newer, Debian 13 or newer (glibc 2.39) | `mailo-<version>-amd64.deb`, `mailo-<version>-arm64.deb` |
| Fedora and other RPM systems with glibc 2.39 or newer | `mailo-<version>-x86_64.rpm`, `mailo-<version>-aarch64.rpm` |
| Windows 10 or newer (x64) | `mailo-<version>-x86_64.msi` |
| Any Linux with Flatpak (x86_64) | `mailo-<version>-x86_64.flatpak` |

and `update.json`, the signed manifest the app's updater reads (the SHA-256 of the files it
names, signed with the Ed25519 key whose public half is `packaging/update-key.pub`). Only
`mailo.app` updates itself. A preview's `.deb` and `.rpm` are versioned `<version>~preview.<build>`,
so a package manager orders it before the release it leads to.

```sh
sudo apt install ./mailo-*.deb          # Debian, Ubuntu
sudo dnf install ./mailo-*.rpm          # Fedora
flatpak install --user ./mailo-*.flatpak  # Flatpak; the runtime comes from Flathub
```

The macOS and Windows packages are unsigned.

- **macOS 15 or newer:** open mailo and let macOS refuse it, then go to System Settings › Privacy &
  Security and press **Open Anyway** ([Apple's instructions](https://support.apple.com/en-us/102445)).
- **macOS 14 or older:** Control-click `mailo.app` in Finder and choose Open.
- **Windows:** SmartScreen warns about an unrecognised app: More info, Run anyway.

`./scripts/package.sh` builds the `.deb`, `.rpm` and Flatpak from a checkout.
`dist/install.sh` installs from a checkout into `/usr/local`
along with a systemd user unit, `mailo-watch.service`, that runs `mailo watch` from login
(`dist/install.sh --dry-run` prints every step; `dist/uninstall.sh` removes it again, and leaves
your mail and settings). Both need Python 3 and
`cargo install --locked --features cli cargo-about@0.9.3`, which write the third-party notices each
package carries. [docs/linux.md](docs/linux.md) says what mailo does in a Linux desktop session.

Passwords and tokens are kept in the OS keychain: the login keychain on macOS, the Credential
Manager on Windows, and on Linux the Secret Service (GNOME Keyring, KWallet, KeePassXC), which
must be running.

## Google and Microsoft accounts

Signing in to Google or Microsoft takes an OAuth client id, which says which program is asking.
None ships with mailo, so you register one of your own, once. Without one, Gmail can still be added
with an [app password](https://support.google.com/accounts/answer/185833): choose Google in Add
Account, type your address and continue, and when Google sign-in cannot start, take
**Use App Password**. Microsoft accounts have no such route.

### Google

1. In the [Google Cloud console](https://console.cloud.google.com/), make a project, turn on the
   Gmail API (and the CardDAV API for contacts), and set up the OAuth consent screen.
2. Create an OAuth client id of type **Desktop app**. There is no redirect address to register:
   mailo listens on `http://127.0.0.1` at a port of the moment.
3. Note its client id and client secret; Google wants both.

The scopes are `https://mail.google.com/` and `email`, plus
`https://www.googleapis.com/auth/carddav` for contacts. While the project's publishing status is
**Testing**, add your address as a test user, and expect to sign in again every seven days.
**In production** has no such limit; Google then warns, as you sign in, that it has not verified
the app.

### Microsoft

1. In the [Microsoft Entra admin center](https://entra.microsoft.com/), under App registrations,
   register an application. To use an outlook.com or hotmail address, pick the account type that
   includes personal Microsoft accounts.
2. Under Authentication, add the **Mobile and desktop applications** platform. Its redirect
   address is `http://127.0.0.1`, which the portal's box refuses: add it in the app's manifest, as
   an entry of `replyUrlsWithType`. Any port then matches.
3. Note the application (client) id. There is no secret.

A work or school account is read and sends through Microsoft Graph, with the delegated permissions
`Mail.ReadWrite`, `MailboxFolder.ReadWrite`, `Mail.Send`, `MailboxSettings.ReadWrite`, `User.Read`
and `offline_access`, and `Contacts.Read` for contacts. Your organisation may require an
administrator's consent. A personal account uses IMAP and SMTP:
`https://outlook.office.com/IMAP.AccessAsUser.All`,
`https://outlook.office.com/SMTP.Send`, `offline_access`, `openid` and `User.Read`.

### Where to put it

In `oauth.json` in mailo's config folder, with the rows you need:

```json
{
  "registrations": [
    { "issuer": "google", "client_id": "…", "client_secret": "…" },
    { "issuer": "microsoft", "client_id": "…" }
  ]
}
```

| System | File |
| --- | --- |
| Linux | `~/.config/mailo/oauth.json` (under `$XDG_CONFIG_HOME` if set) |
| Linux, Flatpak | `~/.var/app/io.github.PoHsuanLai.mailo/config/mailo/oauth.json` |
| macOS | `~/Library/Application Support/mailo/oauth.json` |
| Windows | `%APPDATA%\mailo\oauth.json` |

A Microsoft row takes work and school accounts only, unless it also names these addresses, which a
personal account needs:

```json
"endpoints": {
  "auth": "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
  "token": "https://login.microsoftonline.com/common/oauth2/v2.0/token"
}
```

`MAILO_OAUTH_CLIENT_ID` and `MAILO_OAUTH_CLIENT_SECRET` in the environment override the file for
the provider you are signing in to, and are written to it once the account is added. Then add the
account in the window, or with `mailo account add you@gmail.com`.

## Build from source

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
features); [CONTRIBUTING.md](CONTRIBUTING.md) says what each holds.

Tests that need sockets are `#[ignore]`d and run by `./scripts/live-tests.sh` against local
servers.

## Using it

```sh
mailo account add you@example.org     # `mailo account` and the help list OAuth and manual hosts
mailo profile add Work                # a second set of mail and accounts: mailo --profile Work …
mailo watch                           # fetch continuously, with notifications
mailo completions bash                # tab completion, for zsh, fish, elvish and PowerShell too
mailo                                 # open the window
```

`mailo --help` lists every command and `mailo <command> --help` says what each takes. Almost
everything the window does has one: filing and labelling, drafts, contacts, rules, accounts, and
`mailo settings` for each of its settings. `mailo sync` exits 1 when any account could not be
synced.

If mailo cannot start, it says why in a window. On Linux, when its own window is what cannot start,
that message needs `zenity`.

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
- **Linux:** the desktop entry (`packaging/io.github.PoHsuanLai.mailo.desktop`, installed by the packages) registers the
  handler. Choose it in your desktop's settings, or with
  `xdg-mime default io.github.PoHsuanLai.mailo.desktop x-scheme-handler/mailto`. A running window is reached over D-Bus.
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

## Crates

The workspace is 15 crates under `crates/`, none of them published. `scripts/check-boundary.sh`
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
| The program | `mail-os` | The process: the one tokio runtime, the environment and the platform's hand-offs. |
| | `mail-ui-model`, `mail-ui-kit`, `mail-ui` | The window, with no store in its dependencies. |
| | `mail-appkit` | macOS only: the one place that needs `unsafe`, for the AppKit delegate. |
| | `mail-app` | The `mailo` binary: the window's process and the command line (`cli`). |

Five libraries mailo is built on are published on crates.io and usable on their own:
`email-headers` (a message's header block), `email-crypto` (OpenPGP and S/MIME), `email-sanitize`
(untrusted email HTML made safe to show), `email-quote` (where a reply's quoted tail starts) and
`bimi` (the BIMI DNS record).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md), the rules the code is written to. A contribution should
pass the checks above.

## Licence

MIT or Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`. Every package carries
both, and `THIRD-PARTY-NOTICES.txt` with the licences of the libraries, fonts and data built into
mailo (`scripts/third-party-notices.py`).
