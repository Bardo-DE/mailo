# mailo on Linux

What mailo does in a desktop session, for someone running it or packaging it.

## Checking mail with no window open

`mailo watch` fetches every account for as long as it runs, with IMAP IDLE where the server offers
it, announces new mail and keeps the unread count on the launcher. One runs at a time for each
profile: a second exits at once, saying so. While one runs, the window leaves scheduled fetching to
it and keeps only what a person asks for.

A message set to send later leaves only while a window or `mailo watch` is running.

`dist/install.sh` installs `mailo-watch.service`, a systemd user unit that runs it from
`graphical-session.target`, and enables it for every user; `dist/uninstall.sh` reverses that. The
`.deb`, `.rpm`, Flatpak and Arch packages do not install the unit: to have it, copy
`dist/mailo-watch.service` to `~/.config/systemd/user/`, set `ExecStart` to where mailo is
installed, and run `systemctl --user enable --now mailo-watch`.

## What the desktop sees

| To | What |
| --- | --- |
| The notification server (`org.freedesktop.Notifications`) | App name `mailo`, the sender and subject, a default action, `category=email.arrived`, `desktop-entry=io.github.PoHsuanLai.mailo` |
| The launcher or dock (`com.canonical.Unity.LauncherEntry`) | The number of unread conversations on `io.github.PoHsuanLai.mailo.desktop` |

Do Not Disturb is the desktop's: mailo posts ordinary notifications.

Clicking a notification opens the conversation in the running window, which owns
`io.github.PoHsuanLai.mailo` on the session bus (`org.freedesktop.Application`), and passes it the
click's activation token so a Wayland compositor lets the window take focus. With no window
running, one is started. There is no D-Bus activation file.

If mailo cannot start, it says why in a window; when its own window is what cannot start, that
dialog is `zenity`'s, and without it the reason is only in the log.

## Looks and settings

Settings are `settings.toml` in `~/.config/mailo/`, and a `style.css` beside it is laid over the
window's own; both are followed while a window runs. Light or dark, reduced motion and higher
contrast come from the settings portal.
