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
is not a name on the bus. There is no D-Bus activation file:
nothing yet needs a closed mailo to be started by a method call, because the watch starts it.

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
at the accounts again after each write and every 30 seconds, may not have noticed it yet. A watch that
stops hands fetching back within one interval, because the deferred poll is asked again and then
runs.

The mail the watch stores is not the window's doing. The store hears what another connection
commits (`mail_store::Store::hear_others`: it looks at SQLite's `PRAGMA data_version`, which its
own writes do not move, when the database's files are written to and every few seconds besides)
and says the store moved, so a list redraws when the watch wrote.
