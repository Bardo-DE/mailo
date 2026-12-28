//! Opening the window.
//!
//! The window reads six values as root contexts: the client, the Spaces, the provider icons,
//! where it opens, the directories it writes (when there are any), and where brand logos
//! are cached (when there is a cache directory). `native.rs` hands them over to the UI kit's Blitz
//! window.

use super::app::App;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::profile::Profiles;
use mail_core::client::provider::icon::Loaded;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::space::Spaces;
use std::sync::Arc;

pub(super) mod gate;
pub(super) mod native;
pub(super) mod stopped;

/// What only the program makes for the window, and a test never has: the client every window reads
/// mail through, reaching servers as the program does, and whose mail it is, and, where the app
/// goes on after its last window (macOS), what keeps it so.
pub struct Program {
    pub client: Client,
    /// The profiles there are, and which this window is of: another program's ask to open a
    /// conversation here names it (`handoff`).
    pub profiles: Profiles,
    /// The app's own watch and what it does when the last window closes.
    pub resident: Resident,
    /// What Report a Problem reads and opens.
    pub report: ReportSource,
}

/// What Report a Problem needs from the program, as a root context: its version, the recent
/// log its logger holds (cleaned as it was kept), and the browser. A window without one, as a
/// test draws it, has no log and opens nothing.
#[derive(Clone)]
pub struct ReportSource {
    pub version: &'static str,
    pub log: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    pub browse: Arc<dyn mail_ui_kit::original::Browse>,
}

impl ReportSource {
    /// The recent log lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        (self.log)()
    }
}

impl std::fmt::Debug for ReportSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportSource")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program")
            .field("client", &self.client)
            .field("profiles", &self.profiles)
            .finish_non_exhaustive()
    }
}

/// How the app stays after its window, which only the program knows: on macOS it goes on with no
/// window open, checking for mail, until it is quit, and is the one that does it whether a window
/// is open or not (`crate::background` in `mail-app`).
#[derive(Clone)]
pub struct Resident {
    /// Whether the app goes on with no window open.
    pub stays: bool,
    /// Keeps the Dock's count with the launcher's badge, in a task of its own, for as long as
    /// the process runs. Only where the app [`stays`](Resident::stays).
    pub keep_badge: Option<KeepBadge>,
}

/// What keeps the Dock's count with the badge the window found.
pub type KeepBadge = Arc<dyn Fn(Arc<dyn mail_os::launcher::Badge>) + Send + Sync>;

impl std::fmt::Debug for Resident {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resident")
            .field("stays", &self.stays)
            .finish_non_exhaustive()
    }
}

impl Resident {
    /// What the app does when its last window closes: on macOS it stays, for as long as it runs
    /// (a linger too long to add to any instant never ends, `ui_blitz::LastWindowClosed`), and ⌘Q
    /// or the Dock's Quit ends it; elsewhere it ends.
    pub fn last_window(&self) -> ui_blitz::LastWindowClosed {
        if self.stays {
            ui_blitz::LastWindowClosed::StayFor(std::time::Duration::MAX)
        } else {
            ui_blitz::LastWindowClosed::Exit
        }
    }

    /// An app that ends with its window and watches nothing itself, as a test's, and every
    /// platform but macOS.
    pub fn ends_with_the_window() -> Resident {
        Resident {
            stays: false,
            keep_badge: None,
        }
    }
}

/// What the window is opened with.
pub(super) struct Opening {
    pub program: Program,
    pub spaces: Spaces,
    pub dirs: Option<WindowDirs>,
    pub start: mail_ui_model::ask::Open,
    pub icons: Loaded,
    /// Where brand logos are cached, when there is a cache directory.
    pub brand: Option<crate::reader::brand::BrandCache>,
    /// The settings files that are there and cannot be read, asked about before the window opens.
    pub found: gate::Found,
}

/// Launch the shell, already wearing `spaces`, open where `start` says. Returns when
/// the app ends: when the window closes, except on macOS, where mailo.app goes on until it is
/// quit (`crate::background`); or at once when it could not open (no runtime, no event loop).
pub fn run(
    program: Program,
    spaces: Spaces,
    dirs: Option<WindowDirs>,
    start: mail_ui_model::ask::Open,
) -> Result<(), ui_blitz::LaunchError> {
    mail_ui_kit::add_account::record_opener(super::add_account::open_window);
    let cache = mail_core::client::config::cache_dir();
    let icons = cache
        .as_ref()
        .map(|dir| mail_ui_kit::provider_chip::read(&dir.join("providers")))
        .unwrap_or_default();
    let brand = cache.map(|dir| crate::reader::brand::BrandCache(dir.join("bimi")));
    let found = gate::Found(dirs.as_ref().map(gate::found).unwrap_or_default());
    let opening = Opening {
        program,
        spaces,
        dirs,
        start,
        icons,
        brand,
        found,
    };
    native::run(opening)
}

/// The launched window's root: the window's settings, then [`Shell`].
///
/// The settings are mailo's own (`mail_ui_model::settings`), over what the system prefers of the
/// look, both watched, so a theme, accent or motion change restyles this
/// window while it runs, wherever it was made; and the person's own `style.css`, watched the same
/// way and drawn after the UI kit's and mailo's sheets unless "Use my custom styles file" is off. Only
/// the launched window watches; a test renders `App` (or [`Shell`]) without this and never touches the real
/// config directory.
#[component]
pub(super) fn ShellRoot() -> Element {
    #[cfg(target_os = "macos")]
    use_hook(menu_bar);
    // Above the damaged settings' question, which the window may be closed at.
    crate::ui::handoff::use_queue();
    // After the queue, whose application delegate this adds to.
    #[cfg(target_os = "macos")]
    use_hook(hear_quit);
    mail_ui_kit::prefs::use_window_settings();
    mail_ui_kit::look::use_styles();
    rsx! { gate::Gate {} }
}

/// The Mac menu bar's File and Window menus, which ⌘W and ⌘M belong to. From the first window's
/// root: by then winit has made the menu bar, and there is one for every window after it.
#[cfg(target_os = "macos")]
fn menu_bar() {
    use mail_ui_model::copy::menus;
    let added = mail_appkit::menus::add(mail_appkit::menus::Words {
        file: menus::FILE,
        close: menus::CLOSE_WINDOW,
        window: menus::WINDOW,
        minimize: menus::MINIMIZE,
        zoom: menus::ZOOM,
        all_to_front: menus::BRING_ALL_TO_FRONT,
    });
    if !added {
        log::warn!("no menu bar to add File and Window to: ⌘W and ⌘M do nothing");
    }
}

/// Quit, from the menu, ⌘Q or the Dock, goes by [`Ending`](mail_ui_kit::ending::Ending) rather
/// than ending mailo where it stands.
#[cfg(target_os = "macos")]
fn hear_quit() {
    let Some(ending) = try_consume_context::<mail_ui_kit::ending::Ending>() else {
        return;
    };
    let heard = mail_appkit::hear_quit(move || {
        ending.quit_requested();
        true
    });
    if !heard {
        log::warn!("quitting is not heard: no application delegate");
    }
}

/// The main window opened again, after the last one closed while mailo.app ran on (the Dock icon
/// clicked, a banner's conversation, a `mailto:` link: `crate::background`). [`ShellRoot`], but
/// at the inbox, whatever the launch was opened on: what it carries in from outside comes through
/// the hand-off's queue. The damaged settings are looked for again, since the window before may
/// have been closed at the question; answered, they were set aside and none are found.
#[component]
pub(super) fn ReopenedRoot() -> Element {
    use_context_provider(mail_ui_model::ask::Open::raise);
    use_context_provider(|| {
        let dirs = try_consume_context::<WindowDirs>();
        gate::Found(dirs.as_ref().map(gate::found).unwrap_or_default())
    });
    rsx! { ShellRoot {} }
}

/// Holds the icon cache in a signal so a refresh can replace it, and names the window's host.
///
/// The files were read once, before the first frame. The signal is what a later refresh
/// writes; the chips subscribe to it. The host is what the window's focus, scroll and clipboard
/// asks go to (`ui/host`): Blitz's.
#[component]
fn Shell() -> Element {
    let loaded = try_consume_context::<Loaded>().unwrap_or_default();
    let icons = use_signal(|| loaded);
    use_context_provider(|| icons);
    mail_ui_kit::provider_chip::use_fetch_missing(icons);
    mail_ui_kit::host::use_window_host();
    rsx! { App {} }
}

#[cfg(test)]
mod tests {
    use super::Resident;
    use std::time::{Duration, Instant};

    #[test]
    fn an_app_that_stays_never_ends_by_itself_and_one_that_does_not_ends_with_its_window() {
        let stays = Resident {
            stays: true,
            ..Resident::ends_with_the_window()
        };
        assert_eq!(
            stays.last_window(),
            ui_blitz::LastWindowClosed::StayFor(Duration::MAX)
        );
        // The linger is too long to add to any instant, which is what makes ui-blitz run for ever.
        assert!(Instant::now().checked_add(Duration::MAX).is_none());
        assert_eq!(
            Resident::ends_with_the_window().last_window(),
            ui_blitz::LastWindowClosed::Exit
        );
    }
}
