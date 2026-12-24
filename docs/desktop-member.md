# mailo as a member of the desktop

mailo is not a standalone app on a desktop that runs the session (the bardo shell, or any other that
reaches `graphical-session.target`). This page says what it does there, what it reads, what it
emits, and where each part is tested. Nothing here needs the shell to know anything about mailo.

## What starts at login

`dist/mailo-watch.service`, a systemd user unit `WantedBy=graphical-session.target`, runs
`mailo watch`: one sync engine for every account, IDLE where the server offers it, with or without
a window. `dist/install.sh` installs it into `/etc/systemd/user` and enables it for every user's
graphical session (`systemctl --global enable`); `dist/uninstall.sh` reverses it.

`mailo watch` takes a per-user lock (`mail_core::agent::ipc::watching`, an advisory file lock under the
name `mailo-watch`), and a second one exits 0 saying so: a person typing it in a terminal while the
unit runs must not make every message announce twice, and a unit that starts while one runs by
hand must not restart in a loop.

## What it emits

| To | How | Where |
| --- | --- | --- |
| The notification server | `org.freedesktop.Notifications.Notify`: app name `mailo`, icon `mailo`, summary the sender, body the subject, action `default`, hints `category=email.arrived`, `desktop-entry=org.bardo.Mail`, `x-mailo-thread`, `x-mailo-account` | `mail-core/src/agent/notify/desktop.rs` |
| The dock | `com.canonical.Unity.LauncherEntry.Update("application://org.bardo.Mail.desktop", {count, count-visible})`, every account's unread conversations (the inbox, or the followed folders too, as Settings says), read when the store is written to, at most every 2 s, and said again every minute | `mail-app/src/cli/session.rs`, `mail-os/src/launcher/` |

With a watch running, the window leaves the launcher count to it (`mail_core::agent::ipc::watching::running`):
a dock forgets a count when its sender leaves the bus, so a count sent by a window would vanish when
it closed. With no watch, the window shows the count of its own Space, as before.

Do Not Disturb is the shell's (`notifications.dnd`): the server withholds the banner and keeps the
notification in its centre, and exposes no property for a client to read, so mailo posts ordinary
notifications and has nothing to check.

## What a click does

The server emits `ActivationToken(id, token)`, then `ActionInvoked(id, "default")`. One listener
in the watch (`notify/click.rs`) hears both for the notifications it showed and starts
`mailo open <thread>` with the token in `XDG_ACTIVATION_TOKEN` and `DESKTOP_STARTUP_ID`.

`mailo open <thread>` first asks a running window (`mail_os::handoff`): the window owns
`io.github.PoHsuanLai.mailo` on the session bus and answers `org.freedesktop.Application`, and
`Open(["mailo:thread/<id>"], {"activation-token": token})` opens the conversation in that window, where
the person is already reading, and raises the window: the request keeps the token
(`ask::ActivationToken`) and the window hands it to the UI kit's
`use_window_handle().focus_with_token(token)`, which on Wayland is xdg-activation's `activate` for the
window's surface (the only way a compositor lets a window that exists take the keyboard; on X11, with
no token, or without xdg-activation it is a plain focus). A token is good once, so of several URIs in
one `Open` only the first request carries it. Only when no window answers does `mailo open` open one.
The name is the Flatpak's app id; the desktop entry's id (`org.bardo.Mail`, the window's `app_id`)
is the intents app's, which `mailo intents` owns. There is no D-Bus activation file:
nothing yet needs a closed mailo to be started by a method call, because the watch starts it.

## What it answers

`mailo intents` is mailo as a provider for the desktop's intent router (the actions service, `bardo-actiond`), the
way a companion, the launcher or `bardo-do mail` ask it to do something without its window. It owns
`org.bardo.Mail` on the session bus and serves `org.bardo.IntentProvider1` at
`/org/bardo/IntentProvider1` (`crates/mail-app/src/intents`). The router starts it by D-Bus
activation (`dbus-1/services/org.bardo.Mail.service`, installed by `dist/install.sh` and by the
packages) and it stays until the bus goes away; a second one finds the name taken and exits 0.
Where systemd runs the bus, the service file's `SystemdService=` starts it as the user unit
`org.bardo.Mail.service` (`dist/systemd`, `packaging/systemd`; installed, never enabled), so the
router, which knows a caller by its unit or app scope and never by a bus name, knows it by that
unit. The window is known by the scope a launcher starts it in, `app-<launcher>-org.bardo.Mail-<n>.scope`,
because the desktop entry is `org.bardo.Mail.desktop` and the window's `app_id` is the same.

The manifest, `dist/intents/org.bardo.Mail.toml`, installed under `$XDG_DATA_DIRS/bardo/intents/`,
declares three kinds, `mail.thread`, `mail.draft` and `mail.contact`, and these actions:

| Action | Effect | Takes | Undo |
| --- | --- | --- | --- |
| `mail.thread.search` | read | `query`, in mailo's own search language | |
| `mail.thread.read` | read | one conversation; the answer is its text, labelled untrusted mail | |
| `mail.thread.open` | read (hidden) | one conversation, shown in the window: the launcher's Enter | |
| `mail.contact.search` | read | `query`, a name or an address | |
| `mail.contact.open` | read (hidden) | one person; a new message to them in the window: the launcher's Enter | |
| `mail.thread.archive`, `star`, `unstar` | undoable write | conversations | token |
| `mail.thread.label`, `unlabel` | undoable write | conversations, `label` (must exist) | token |
| `mail.thread.snooze` | undoable write | conversations, `until` | token |
| `mail.draft.create` | undoable write | `to`, `subject`, `body`, `from`, any of them | token discards it |
| `mail.message.send` | outbound | `to`, `body`, `subject`, `from`; `DryRun` shows the message | token takes it back to a draft |

The conversation actions are `mail_core::act`, which the window acts with too: the same patch, the
same work queued for the server, the same undo. An undo token names an entry of the provider's own
`UndoStack`, or a draft to discard or unsend (`stack-7`, `discard-<id>`, `unsend-<id>`); the stack is
in memory, so a token does not outlive the provider, and it is not the window's Cmd+Z stack, which is
the window's process. A send is queued as the window queues one, so it can be taken back until the
outbox has delivered it, which with a watch running is soon.

Decisions:

- **No dependency on the actions crates.** The router's crates are in a repository that is not public and mailo
  is. The wire is small, so `intents/wire` writes out the JSON forms the router uses (adjacently
  tagged enums, ids and units as bare strings and numbers), `intents/serve.rs` serves the interface
  with zbus, and tests hold both to the router: the served introspection equals
  `IntentProvider1.xml`, which is the router's file; each form is pinned to the router's text; and the
  manifest is checked by `agent-eval --check-app` where a bardo checkout is at hand.
- **A process of its own, not the window.** Activation has to work with no window, and a closed mailo
  has to be able to archive mail. So `Context` answers a private window looking at nothing, and
  `Summon` declines; a window that answers its own `Context` is a later step (the name is owned by
  one process).
- **Only the router calls.** Every member but `Summon` is refused for a caller that does not own
  `org.bardo.Intents1`, so a process that knows mailo's bus name gets no way round the gate.
- **The window hears what the provider writes**, as it hears every other process's commit (below).

### What the launcher finds without asking

The router answers the launcher's searches from an index the apps push to, so typing in the
launcher starts nothing. The window keeps mail's part of it (`mail_os::desktop_search`,
over `mail_core::findable`); `mailo intents` pushes nothing, being started for one request and gone.

- **What.** The 5,000 newest conversations that are not only in Trash or Spam (`mail.thread`: the
  subject, the other people latest sender first, their names and addresses and the labels as
  words), and the first 2,000 people the composer offers (`mail.contact`: the name, the address, a
  card's other addresses and organisation). Keyed as the intents key them; found in every Space.
  Mail's own search box stays the way to search what the mail says.
- **When.** `Reset` with a fresh epoch and everything, in batches of 500, once the window's store is
  open and whenever `org.bardo.Intents1` comes onto the bus; then, when the store is written to
  (`Store::subscribe`), what moved since the last push, at most once every two seconds. A push the
  router refuses as `Malformed` (it restarted, or forgot mail) is a `Reset` and everything again.
- **Without a router** nothing is read or pushed, and a debug line says so; the window shows nothing.
- **Who is pushing.** The router knows the window by its scope, which carries the desktop entry's id
  (above), so the push is mail's own only because the entry is `org.bardo.Mail.desktop`.

## What it reads

Nothing of the desktop's settings. The look is mailo's own, `[appearance]` and `[region]` in
`mailo/settings.toml`, with the person's `mailo/style.css` over it, both followed while a window
runs. Light or dark, reduced motion and higher contrast come from the settings portal, as for any
app. Until the first start with a look of its own mailo followed `bardo/appearance.toml` and
`bardo/style.css`: that start copies them once (`settings::bring_look`), and writes neither.

`mailo --write-schema <dir>` writes the schema of `settings.toml`, which the package installs so the
desktop's Settings app can draw a Mail page. It writes the same file mailo's own Settings does.

## Building against a UI kit checkout

`Cargo.toml` names the UI kit (`Bardo-DE/ui`) by tag. To build against a checkout, patch that git
source in an uncommitted `.cargo/config.toml`, one line for each of its crates that is being changed:

```toml
[patch."https://github.com/Bardo-DE/ui"]
ui-components = { path = "../ui/crates/ui/ui-components" }
ui-blitz = { path = "../ui/crates/ui/ui-blitz" }
ui-harness = { path = "../ui/crates/ui/ui-harness" }
```

## The scenarios

`dev/scenarios/` runs the real binaries against the real shell (`bardo-shell`) on a headless compositor (bardo's compositor in
the jail, or the layer-shell host's headless KWin), with a private bus, a scratch HOME and a fake IMAP server (`scripts/live-imapd.py`, which pushes a
message dropped into `$MAILO_EXTRA_MAIL` to whoever is idling). Credentials in a scenario are
plain files in the scratch tree: a debug build reads `MAILO_TEST_SECRETS_DIR` instead of the
keyring (`mail-auth/src/vault/scenario.rs`, compiled out of release builds).

- `a-dark-mode.sh`: mailo's settings file changes, a running window turns dark.
- `b-new-mail.sh`: a message arrives; a banner and a badge.
- `c-click-opens.sh`: the banner's click opens the message, with and without a window running.
- `d-daemon-survives.sh`: the window closes; the daemon and the badge carry on.
- `e-intents.sh`: the installed D-Bus service starts `mailo intents` on a bus of its own, and only the
  router's name may call it. No window or mail server.
- `all.sh` runs them in turn: `dev/scenarios/all.sh --build` builds everything outside the jail
  (nothing in it calls cargo or the network), then runs each scenario in its own jail on bardo's compositor;
  `--compositor kwin` runs them directly on the headless KWin instead.

## Who fetches when a watch runs

The window and the watch would be two writers on one SQLite file, and two writers sometimes end a
pass with `database is locked` (`busy_timeout` is five seconds). So where a watch runs
(`mail_core::agent::ipc::watching::running`, asked each time, since a watch may start or stop while
a window is open) the window leaves scheduled fetching to it and keeps only what a person asks for
(`mail-core/src/schedule/delegate.rs`):

| Event | With a watch | Without |
| --- | --- | --- |
| a poll or a timer's wake | not run; asked again one interval later | run |
| a push from the server | dropped; the window holds no IDLE connection of its own | run |
| Sync, a folder opened, a send that came due, signing in again | run | run |
| an account that has never fetched anything | run | run |

The last row is for an account just added: the person is looking at it, and the watch, which looks
at the accounts again after each write and every 30 seconds, may not have noticed it yet. A watch that stops hands fetching back within one
interval, because the deferred poll is asked again and then runs.

The mail the watch stores is not the window's doing. The store hears what another connection
commits (`mail_store::Store::hear_others`: it looks at SQLite's `PRAGMA data_version`, which its
own writes do not move, when the database's files are written to and every few seconds besides)
and says the store moved, so a list redraws when the watch wrote.
