//! Opening the window.
//!
//! The window reads seven values as root contexts: the client, the look, the Spaces, the provider
//! icons, where it opens, the directories it writes (when there are any), and where brand logos
//! are cached (when there is a cache directory). `native.rs` hands them over to the UI kit's Blitz
//! window.

use super::app::App;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::profile::ProfileId;
use mail_core::client::provider::icon::Loaded;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::space::Spaces;
use mail_ui_kit::view::Appearance;
use std::sync::Arc;
use ui_components::spawn::Spawner;
use ui_components::style::kit::{StyleHomes, Styles};
use ui_settings::{StyleFile, use_environment};

pub(super) mod gate;
pub(super) mod native;

/// What only the program makes for the window, and a test never has: the client every window reads
/// mail through, reaching servers as the program does, and whose mail it is, and, where the app
/// goes on after its last window (macOS), what keeps it so.
pub struct Program {
    pub client: Client,
    /// Another program's ask to open a conversation here names it (`handoff`).
    pub profile: ProfileId,
    /// The app's own watch and what it does when the last window closes.
    pub resident: Resident,
}

impl std::fmt::Debug for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Program")
            .field("client", &self.client)
            .field("profile", &self.profile)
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
    /// Whether this process is the one watching, which a window leaves scheduled fetching to.
    pub watching_here: fn() -> bool,
    /// Keeps the Dock's count with the launcher's badge, on a thread of its own, for as long as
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
            watching_here: || false,
            keep_badge: None,
        }
    }
}

/// What the window is opened with.
pub(super) struct Opening {
    pub program: Program,
    pub look: Appearance,
    pub spaces: Spaces,
    pub dirs: Option<WindowDirs>,
    pub start: mail_ui_model::ask::Open,
    pub icons: Loaded,
    /// Where brand logos are cached, when there is a cache directory.
    pub brand: Option<crate::reader::brand::BrandCache>,
    /// The settings files that are there and cannot be read, asked about before the window opens.
    pub found: gate::Found,
}

/// Launch the shell, already wearing `look` and `spaces`, open where `start` says. Returns when
/// the app ends: when the window closes, except on macOS, where mailo.app goes on until it is
/// quit (`crate::background`); or at once when it could not open (no runtime, no event loop).
pub fn run(
    program: Program,
    look: Appearance,
    spaces: Spaces,
    dirs: Option<WindowDirs>,
    start: mail_ui_model::ask::Open,
) -> Result<(), ui_blitz::LaunchError> {
    mail_ui_kit::add_account::record_opener(super::add_account::open_window);
    mail_ui_kit::program::record(
        program.profile.clone(),
        program.client.net().environment(),
        program.resident.watching_here,
    );
    let cache = mail_core::client::config::cache_dir();
    let icons = cache
        .as_ref()
        .map(|dir| mail_ui_kit::provider_chip::read(&dir.join("providers")))
        .unwrap_or_default();
    let brand = cache.map(|dir| crate::reader::brand::BrandCache(dir.join("bimi")));
    let found = gate::Found(dirs.as_ref().map(gate::found).unwrap_or_default());
    let opening = Opening {
        program,
        look,
        spaces,
        dirs,
        start,
        icons,
        brand,
        found,
    };
    native::run(opening)
}

pub use mail_ui_kit::program::DesktopSettings;

/// The launched window's root: the window's settings, then [`Shell`].
///
/// The settings are the desktop's, the UI kit's (`bardo/appearance.toml`, the same store the shell
/// and Settings use) and the desktop's preferences, both watched, as one signal `App`'s root
/// reads (`ui_settings::use_environment`), so a theme, accent or motion change restyles this
/// window while it runs; the person's own `style.css`, watched the same way and drawn after
/// the UI kit's and mailo's sheets unless "Use my styles" is off (CONSUMING.md section 12); and mailo's own settings
/// (`mail_ui_model::settings`), watched so a change made in the desktop's Settings app reaches the window. `main` migrated mailo's old appearance
/// file into the desktop's before the window opened (`appearance::adopt`). Only the launched
/// window watches; a test renders `App` (or [`Shell`]) without this and never touches the real
/// config directory.
#[component]
pub(super) fn ShellRoot() -> Element {
    let settings = DesktopSettings::current();
    let store = settings.store();
    let spawner: Arc<dyn Spawner> = Arc::new(ui_host_hooks::TokioSpawner::current());
    let environment = use_environment(store.clone(), settings.prefs.clone(), Arc::clone(&spawner));
    use_context_provider(|| environment);
    // The person's stylesheet, the desktop's `bardo/style.css`, allowed to name files in its own
    // folder. mailo reads no `style.css` of its own: `appearance::adopt` brought the one it had
    // into the desktop's folder, where it is now, and drawing the old copy too would apply it
    // twice.
    let mut styles = use_signal({
        let store = store.clone();
        move || Styles {
            desktop: store.load::<StyleFile>().value.0,
            homes: StyleHomes {
                desktop: store.dir(),
                ..StyleHomes::default()
            },
            ..Styles::default()
        }
    });
    use_future(move || {
        let store = store.clone();
        let spawner = Arc::clone(&spawner);
        async move {
            let mut watch = store.watch::<StyleFile>(&*spawner);
            while let Some(loaded) = watch.changed().await {
                styles.write().desktop = loaded.value.0;
            }
        }
    });
    use_context_provider(|| ReadSignal::new(styles));
    // mailo's own settings (`mailo/settings.toml`), watched the same way: Settings writes the same
    // file, and the window follows it.
    mail_ui_kit::prefs::use_window_settings();
    rsx! { gate::Gate {} }
}

/// The main window opened again, after the last one closed while mailo.app ran on (the Dock icon
/// clicked, a banner's conversation, a `mailto:` link: `crate::background`). [`ShellRoot`], but
/// at the inbox, whatever the launch was opened on, and past the damaged settings' question, which
/// the first window asked: what it carries in from outside comes through the hand-off's queue.
#[component]
pub(super) fn ReopenedRoot() -> Element {
    use_context_provider(mail_ui_model::ask::Open::raise);
    use_context_provider(gate::Found::default);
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
