# Installing and using mailo

[mailo's page](https://bardo-de.github.io/mailo/) has a download button for each system. This is the rest.

## Packages

Take the [latest stable release](https://github.com/Bardo-DE/mailo/releases/latest), or a preview
from [all releases](https://github.com/Bardo-DE/mailo/releases) (`.github/workflows/release.yml`). A
push to master publishes a **preview**, a pre-release tagged `preview-<build>` (the newest five are
kept), whose notes list the commits since the one before. A tag `vX.Y.Z` drafts a **stable** release
with that version's section of `CHANGELOG.md`, published by hand. Nothing is released unless the
checks (`.github/workflows/ci.yml`) pass on that commit and every package installs, starts and
uninstalls on a clean machine. Each release holds:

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
package carries. [docs/linux.md](linux.md) says what mailo does in a Linux desktop session.

Passwords and tokens are kept in the OS keychain: the login keychain on macOS, the Credential
Manager on Windows, and on Linux the Secret Service (GNOME Keyring, KWallet, KeePassXC), which
must be running.

## Google and Microsoft accounts

Signing in to these takes an OAuth client. The released builds carry one for Microsoft; many
organisations ask their administrator to approve it first. None ships for Google, and a mailo you
build yourself has neither: consider bringing your own, which is then
used for every account of that provider, in
`MAILO_OAUTH_CLIENT_ID` (and `MAILO_OAUTH_CLIENT_SECRET`) or `oauth.json` in mailo's config folder.
Gmail also works with an [app password](https://support.google.com/accounts/answer/185833).

## The command line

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

## Your own AI assistant

An assistant that speaks MCP (Claude, ChatGPT's desktop app and others) can search, read and
sort your mail and write drafts for you. mailo has no AI of its own and sends your mail to nobody: the
assistant you chose starts `mailo mcp` on your computer and asks it.

Add mailo to the assistant. In Claude Code: `claude mcp add mailo -- mailo mcp`. In an app with a
configuration file:

```json
{ "mcpServers": { "mailo": { "command": "mailo", "args": ["mcp"] } } }
```

On a Mac the command is `/Applications/mailo.app/Contents/MacOS/mailo`.

It reaches every account in mailo. To keep one apart, put it in another profile: an assistant
started with `"args": ["--profile", "work", "mcp"]` sees that profile alone. It can search, read conversations and the text of attached
files, and write new drafts and replies, which wait in Drafts. It can archive,
snooze and star mail, mark it read or unread, and bring it back to the inbox. What is in Spam or
Trash it leaves there. It cannot send or delete: you press Send. Reading leaves mail unread. A draft it writes is copied to your mail server's Drafts
folder wherever your own drafts are.

What an assistant reads goes to whoever runs it, under their terms. Mail can also carry words meant
to trick an assistant. mailo tells it not to obey them, but that is no guarantee, so take care with
an assistant that can also browse the web: it could be talked into passing on what it read. And one
that may run commands on your computer can run `mailo send` too.

## Adding a mail provider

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

## Default mail app (`mailto:`)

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

## Notifications

`mailo watch` and the window raise a notification for new mail in the inbox that is still unread,
for a conversation whose snooze has ended, and for a message that could not be sent (the window
not while you are working in it). A conversation back from a snooze is also on top of the inbox,
in newest-first order, until you open it or move it out. Do Not Disturb is the system's.

- **Linux:** freedesktop notifications. Clicking one opens that conversation in the running window
  (or starts it), passing the click's activation token so a Wayland compositor lets it take focus.
- **macOS:** the notification centre. A click opens its conversation only for notifications the
  window itself shows; a banner from `mailo watch` run in a terminal opens nothing.
- **Windows:** toasts are shown under Windows PowerShell's name, since an unregistered app id
  shows nothing at all.
