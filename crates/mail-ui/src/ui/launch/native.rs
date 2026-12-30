//! The window: the UI kit's `ui-blitz`, Blitz drawn with wgpu. The only frontend.
//!
//! The six values the window reads reach it as root contexts through
//! `AppConfig::with_context`, the same call a test makes through `HarnessConfig`
//! ([`contexts`]). Nothing is passed through a global.
//!
//! `ui-blitz` registers the fonts itself, holds and places the focus (`ui_blitz::focus`), and
//! runs no script, so there is no keep-focus script, no "nothing mounted" note and no debug probe.

use super::{Opening, Shell, ShellRoot};
use dioxus::prelude::*;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::ending::{Ending, LastWindow, LoginStarts, Ways, carried_after_quit};
use mail_ui_kit::fetching::delegate::{Delegate, WatchLock};
use mail_ui_kit::fetching::live::Listener;
use mail_ui_kit::original::Original;
use mail_ui_kit::space::Spaces;
use ui_blitz::{AppConfig, AppId, RootContexts};

/// The main window's title, which the system's window lists show.
pub(super) const TITLE: &str = "mailo";

/// The main window's size as it opens, the first time and each time it is opened again.
fn size() -> ui_blitz::WindowSize {
    ui_blitz::WindowSize::new(1200, 800).with_least(480, 400)
}

/// How long the quit waits for what was typed last to reach the store, and for the server's answer
/// to a message it has just been given.
const WRITTEN_WITHIN: std::time::Duration = std::time::Duration::from_secs(15);

/// Open the window on Blitz.
///
/// The reader's Original frames are sealed documents whose network and links are mailo's
/// ([`Original::window`], `ui/original`): a frame gets inline `data:`, and a remote image only
/// when the reader has consented to that thread's images and the frame is that message's. The
/// window's own document keeps its `file:` and `data:` and is refused everything else, so the
/// Reader view's consented images are fetched by mailo on "Show images" and drawn as `data:`
/// (`reading/remote.rs`). A link clicked in a frame opens in the browser.
pub(super) fn run(opening: Opening) -> Result<(), ui_blitz::LaunchError> {
    let Opening {
        program,
        spaces,
        dirs,
        start,
        icons,
        brand,
        found,
    } = opening;
    // What earlier runs' Open left in the temporary folder, cleared off the thread that draws.
    std::thread::spawn(crate::reader::reading::sweep_left_open);
    // Where the settings are, for what the quit removes.
    let quit_root = dirs.as_ref().map(mail_ui_kit::prefs::file_in);
    // The program's one runtime: the window's tasks run on it, and so does everything else.
    let runtime = program.client.net().runtime();
    // Whether they are on is asked as each is said (`follow_up::speaking`), so Settings' switch
    // takes effect without a restart.
    // Which mailboxes, which sound and which accounts are muted are read as well, for the same
    // reason (`settings::Notices`).
    let notices = dirs.as_ref().map(|dirs| {
        let desktop =
            mail_os::desktop::connect_in_window(&runtime, program.profiles.current().clone());
        mail_ui_kit::notices::Notices(std::sync::Arc::new(mail_ui_model::settings::Notices::new(
            Box::new(move |notification, sound| desktop.show_with(notification, sound)),
            Some(mail_ui_kit::prefs::file_in(dirs)),
        )))
    });
    // And the login item's switch, read as the window opens.
    let while_quit = dirs
        .as_ref()
        .map(mail_ui_kit::prefs::file_in)
        .map(|root| mail_ui_model::settings::load(&root).sync.while_quit);
    // The one client every window reads mail through, reaching the servers as the program does.
    let super::Program {
        client,
        profiles,
        resident,
        report,
    } = program;
    let profile = profiles.current().clone();
    // Held past the windows: what they were still writing as they closed is waited for.
    let quit_client = client.clone();
    // Whose watch the window asks about before it schedules any fetching of its own.
    let lock = WatchLock {
        profile: profile.clone(),
        environment: client.net().environment(),
    };
    let original = Original::window(runtime.clone());
    // How the window reaches the world for a sign-in, for keys and for a removal's keyring: the
    // real ones, here and only here. A test's root (`contexts`) has none of them, and a window
    // without one reaches nothing (`add_account::DirectSignIns`, `pgp::seams`, Settings'
    // account page): no browser, no issuer, no keyring, no dialog.
    let needing = mail_ui_kit::need::Needing::default();
    let sign_ins = crate::ui::add_account::DirectSignIns::real(client.clone(), needing.clone());
    let keys = mail_ui_kit::pgp::Seams::real(&client);
    let removals = crate::ui::settings::AccountSeams::real();
    // The keys the person chose, as the windows open: the UI kit lays them over the system's keymap
    // for every window, so they are the keymap's own chords. A change made in Settings reaches
    // the running windows through `Keys::set_overrides` (`frame::use_followed_configuration`).
    let chosen = dirs
        .as_ref()
        .map(|dirs| mail_ui_kit::keymap::load(&dirs.config).overrides());
    // How the app opens its main window again, from a thread that is not the window's.
    let app = ui_blitz::AppHandle::new();
    let stays = resident.stays;
    // The login item's platform, where this window has one: the item is the machine's one and
    // watches the default Profile.
    let items = mail_os::login_item::platform().filter(|_| profile.is_default());
    // Every way out of the program, and what is asked on it while mail has not left.
    let ending = {
        let carried_by = dirs.as_ref().map(mail_ui_kit::prefs::file_in);
        let has_items = items.is_some();
        let delegate = Delegate::server(lock.clone());
        let last = if stays {
            LastWindow::Stays
        } else {
            LastWindow::Ends
        };
        let carried = move || {
            let login = has_items.then(|| {
                carried_by
                    .as_ref()
                    .map(|file| mail_ui_model::settings::load(file).sync.while_quit)
                    // No settings to read: the switch is off, as a new one is.
                    .unwrap_or_default()
            });
            carried_after_quit(login, LoginStarts::HERE, (delegate.0)(), last)
        };
        let (asks, ends, opens) = (app.clone(), app.clone(), app.clone());
        let ways = Ways {
            ask_to_end: Box::new(move || {
                if let Err(why) = asks.ask_to_quit() {
                    log::warn!("quitting: {why}");
                }
            }),
            end: Box::new(move || {
                if let Err(why) = ends.quit() {
                    log::warn!("quitting: {why}");
                }
            }),
            open_window: Box::new(move || {
                if let Err(why) = opens.open_window(
                    ui_blitz::WindowSpec::new(TITLE, size()),
                    super::ReopenedRoot,
                ) {
                    log::warn!("opening a window to ask before quitting: {why}");
                }
            }),
        };
        Ending::new(client.clone(), runtime.clone(), last, carried, ways)
    };
    let config = AppConfig::new(TITLE, size())
        .with_runtime(runtime.clone())
        .with_last_window(resident.last_window())
        .with_handle(app.clone())
        .with_app_id(AppId(mail_domain::app::BUNDLE_ID.to_owned()))
        .with_net(original.net())
        .with_frame_links(original.links())
        // ⌘+, ⌘− and ⌘0 are the reader's text size (`reading.text_zoom`), as in Mail, kept in
        // the settings: blitz-shell would otherwise zoom the whole window on them before the
        // window hears them, and forget it at the next launch. Its Alt+D, Alt+H and Alt+T
        // overlays go with them, which leaves those keys to the window too.
        .with_shell_keys(ui_blitz::ShellKeys::App)
        .with_contexts(window_contexts(client.clone(), Some(spaces), dirs, start))
        .with_context(original.consent())
        .with_context(original.pill())
        .with_context(original.menus())
        .with_context(original.clicked_images())
        .with_context(original.images())
        .with_context(sign_ins)
        .with_context(Delegate::server(lock.clone()))
        .with_context(Listener::server(&client, lock.clone()))
        .with_context(keys)
        .with_context(removals)
        .with_context(profiles)
        // Another profile's window is a mailo of its own. A test's window has none to start.
        .with_context(mail_ui_kit::profiles::OpenProfile(std::sync::Arc::new(
            mail_os::profile_window::open,
        )))
        .with_context(report)
        .with_context(ending)
        .with_context(icons)
        .with_context(found)
        // The count of the configuration files a window writes (key bindings, Spaces).
        .with_context(mail_ui_kit::configured::Configured::default())
        // And the page the Settings window shows next, which ⌘K and the composer turn it to.
        .with_context(mail_ui_kit::settings_at::SettingsAsked::default())
        // And who needs to sign in again, which only the first window knows and Settings shows.
        .with_context(needing);
    let config = match chosen {
        Some(chosen) => config.with_keymap_overrides(chosen),
        None => config,
    };
    let config = match brand {
        Some(brand) => config.with_context(brand),
        None => config,
    };
    // The unread count on the dock or the Dash. Only the launched window has one; a test hands
    // its own recorder or none. With a `mailo watch` running (the session's sync daemon) the
    // watch is the one voice: it counts every account, and it keeps the count when this window
    // closes, which a dock would otherwise forget along with this window's connection. On macOS
    // the Dock tile is the app's, and the app is the one voice, in a task of its own, whether
    // a window is open or not and whoever watches: no other process can badge it.
    // Elsewhere the desktop entry has one count, which is the default Profile's: another's window
    // says none.
    let config = match mail_os::launcher::platform(&runtime) {
        Some(launcher) if stays => {
            if let Some(keep) = &resident.keep_badge {
                keep(launcher.0);
            }
            config
        }
        Some(launcher)
            if profile.is_default()
                && !mail_core::client::watching::running(&profile, &lock.environment) =>
        {
            config.with_context(launcher)
        }
        _ => config,
    };
    // "Check for mail when quit": where the system keeps `mailo watch` to start at login. Only
    // the launched app has one; a test's window has none, so no test registers a login item.
    // Handed the switch as it stands once now, so an item made by a mailo since moved names the
    // program where it is. The item is the machine's one and watches the default Profile, so only
    // that Profile's window has the switch.
    let config = match items {
        Some(items) => {
            if while_quit == Some(mail_ui_model::settings::WhileQuit::On) {
                let kept = items.clone();
                // Off the thread that draws: `launchctl` and SMAppService take their time.
                let started = std::thread::Builder::new()
                    .name("mailo-login-item".to_owned())
                    .spawn(move || {
                        if let Err(why) = mail_os::login_item::apply(&*kept.0, true) {
                            log::warn!("mail is not checked at login: {why}");
                        }
                    });
                if let Err(why) = started {
                    log::warn!("mail is not checked at login: {why}");
                }
            }
            config.with_context(items)
        }
        None => config,
    };
    // The mailo installed, for the window that updates it.
    let config = match mail_os::update::Running::here().filter(|_| profile.is_default()) {
        Some(running) => config.with_context(running),
        None => config,
    };
    // Which application opens email links, and the system's question to make it mailo. Only an
    // installed mailo.app has one; a test's window has none, so no test changes the real handler.
    let config = match mail_os::mail_handler::platform() {
        Some(handlers) => config.with_context(handlers),
        None => config,
    };
    // The calendar invitations are added to: EventKit on a Mac, the default calendar application
    // elsewhere. A test's window has none, so no test reaches a real calendar.
    let config = match crate::reader::calendar::platform() {
        Some(calendars) => config.with_context(calendars),
        None => config,
    };
    // Another program's ask to open a conversation here (a banner's click, `mailo open`). Where
    // the app stays with no window open, one that comes with no main window opens one again, as
    // the Dock icon does.
    let config = match crate::handoff::serve(&profile, &runtime) {
        Some(requests) => {
            if stays {
                requests.open_with(move || {
                    app.open_window(
                        ui_blitz::WindowSpec::new(TITLE, size()),
                        super::ReopenedRoot,
                    )
                    .is_ok()
                });
            }
            config.with_context(requests)
        }
        None => config,
    };
    // A reminder that comes back is said on the desktop too, while notifications are on: the
    // setting `mailo watch` reads. A test's window has none (`contexts`), so no test raises one.
    let config = match notices {
        Some(notices) => config.with_context(notices),
        None => config,
    };
    let ran = ui_blitz::launch(ShellRoot, config);
    quit_client.shutdown(WRITTEN_WITHIN);
    // The last window closed: the copies Open wrote go now, unedited, when the setting says so,
    // as it says by then.
    clean_up_at_quit(quit_root.as_ref());
    // A newer mailo staged while this one ran takes its place now, and opens when it was asked to.
    crate::ui::update::at_quit();
    ran
}

/// What the quit removes: the copies Open wrote, unedited, when the setting under `root` says so.
/// No settings to ask, nothing removed.
fn clean_up_at_quit(root: Option<&mail_ui_model::settings::SettingsFile>) {
    if let Some(root) = root {
        mail_ui_kit::downloads::unedited::remove_on_quit(
            mail_ui_model::settings::load(root)
                .attachments
                .remove_unedited,
        );
    }
}

#[cfg(test)]
mod quit_tests {
    use super::clean_up_at_quit;
    use mail_ui_kit::downloads::unedited;
    use mail_ui_model::settings::RemoveUnedited;

    /// The quit asks the settings under its root, and removes the recorded copies only under When
    /// Mailo Quits; with no settings to ask it removes nothing.
    #[test]
    fn the_quit_removes_unedited_copies_only_when_the_setting_says_so() {
        let _alone = unedited::RUN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let root = scratch.path().join("mailo-open-test");
        std::fs::create_dir_all(&root).expect("Open's folder");
        let config = scratch.path().join("config");
        std::fs::create_dir_all(&config).expect("the config folder");
        let settings = mail_ui_model::settings::SettingsFile::in_dir(&config);
        let copy = root.join("plans.txt");
        std::fs::write(&copy, b"plans").expect("a copy");
        unedited::record(&root, &copy, mail_domain::MessageId::generate());

        clean_up_at_quit(None);
        assert!(copy.exists(), "removed with no settings to ask");
        for setting in [RemoveUnedited::Never, RemoveUnedited::AfterMessageIsDeleted] {
            mail_ui_model::settings::change(&settings, |all| {
                all.attachments.remove_unedited = setting
            })
            .expect("the setting is written");
            clean_up_at_quit(Some(&settings));
            assert!(copy.exists(), "removed at quit under {setting:?}");
        }
        mail_ui_model::settings::change(&settings, |all| {
            all.attachments.remove_unedited = RemoveUnedited::WhenMailoQuits;
        })
        .expect("the setting is written");
        clean_up_at_quit(Some(&settings));
        assert!(!copy.exists(), "kept at quit under When Mailo Quits");
    }
}

/// The root contexts the window reads, for `AppConfig` or `HarnessConfig::with_contexts`: the
/// client, the Spaces, where the window opens, and the directories it writes, when there
/// are any. Without directories the window keeps its choices in memory and writes no file; `None`
/// for the Spaces is a first run over the store's accounts, as a window with nothing stored has.
///
/// The provider icons and the brand logo cache are left out: a test has no cache to read them
/// from, and the window then draws each provider's letter and each sender's initial. A test that
/// wants logos adds a `BrandCache` of its own.
///
/// A window built from these never syncs: each account's pass ends at once having fetched
/// nothing, so a test's window reaches no server and no keyring, and an account of its fixture
/// is never found wanting a sign-in it was never going to get. The launched window passes for
/// real.
pub fn contexts(
    client: mail_core::client::Client,
    spaces: Option<Spaces>,
    dirs: Option<WindowDirs>,
    start: mail_ui_model::ask::Open,
) -> RootContexts {
    contexts_passing(
        client,
        spaces,
        dirs,
        start,
        mail_ui_kit::fetching::Passer::idle().0,
    )
}

/// [`contexts`] with `pass` run for each account's pass in place of the idle one: a test that
/// needs the first fetch to be in a state it can hold (still running, say) lends a pass that
/// stays there, where the idle one ends at once and the window moves on between two looks.
pub fn contexts_passing(
    client: mail_core::client::Client,
    spaces: Option<Spaces>,
    dirs: Option<WindowDirs>,
    start: mail_ui_model::ask::Open,
    pass: mail_core::client::fetch::Pass,
) -> RootContexts {
    window_contexts(client, spaces, dirs, start).with(mail_ui_kit::fetching::Passer(pass))
}

/// [`contexts`] as the launched window has them: its passes go to the servers.
fn window_contexts(
    client: mail_core::client::Client,
    spaces: Option<Spaces>,
    dirs: Option<WindowDirs>,
    start: mail_ui_model::ask::Open,
) -> RootContexts {
    let looks = mail_ui_kit::cache::looks();
    // The accounts and saved views read before the first window asks, so its first frame has its
    // places: kept for as long as the windows are, by their root.
    let primed = Primed {
        _accounts: client.live(mail_core::client::query::Accounts),
        _views: client.live(mail_core::client::query::Views),
    };
    // Waited for, here and now, for a moment at most: a window opened before they are read would
    // draw its first frame without its places. A read that fails or is slow is not waited on
    // further; the window shows what it has and the places arrive with the next frame.
    primed._accounts.wait_for(PRIMED_WITHIN);
    primed._views.wait_for(PRIMED_WITHIN);
    let mut contexts = RootContexts::new()
        .with(client)
        .with(primed)
        .with(start)
        // The one cache of rendered bodies every reader and the warming share, and the one set
        // of per-message lookups they and the opened bodies come from.
        .with(mail_ui_kit::cache::frames(looks.clone()))
        .with(looks);
    if let Some(spaces) = spaces {
        contexts = contexts.with(spaces);
    }
    match dirs {
        Some(dirs) => contexts.with(dirs),
        None => contexts,
    }
}

/// How long the launch waits for the first reads of the accounts and the saved views.
const PRIMED_WITHIN: std::time::Duration = std::time::Duration::from_secs(2);

/// Values the client reads before a window asks for them, held so they stay read.
#[derive(Clone, Debug)]
struct Primed {
    _accounts: mail_core::client::Live<Vec<mail_core::client::query::Account>>,
    _views: mail_core::client::Live<Vec<mail_domain::View>>,
}

/// The launched window's root, with its watch on the settings, for a test that changes
/// them: hand it scratch directories in [`contexts`] and a fixed [`mail_ui_kit::look::System`]
/// beside them, so it never reads or watches the real `~/.config` or the session bus.
pub fn live_root() -> Element {
    rsx! { super::ShellRoot {} }
}

/// The window as a test drives it: everything the launched window draws, but not its watch on
/// the settings directory, so a test never reads or watches the real `~/.config`. Hand it to
/// `ui_blitz::Harness` with [`contexts`], and with an [`Original`]'s `harness` for frames held
/// as the window holds them.
pub fn root() -> Element {
    rsx! { Shell {} }
}
