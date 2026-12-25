//! The `com.canonical.Unity.LauncherEntry` count: what the message says, apart from sending it.
//!
//! The protocol is one signal. An application emits `Update` on the session bus, from any object
//! path, with two arguments: its desktop entry as a URI (`application://<desktop file id>`) and a
//! dictionary of properties, of which the count is `count` (an `int64`) and whether a dock draws
//! it is `count-visible` (a boolean). A dock matches the URI against the entries it shows, and
//! forgets the count when the sender leaves the bus, so a closed mailo leaves no stale number.
//!
//! [`update`] builds the message and is pure; [`Bus`] is the seam it goes out through — the
//! session bus in the window (`launcher/session.rs`), a recorder in the tests.

use super::{Badge, Unread};
use mail_domain::app::BUNDLE_ID;

/// The interface the signal is emitted on.
pub const INTERFACE: &str = "com.canonical.Unity.LauncherEntry";

/// The signal's name.
pub const MEMBER: &str = "Update";

/// The object path it is emitted from. Docks read the interface and the URI, not the path; this
/// is libunity's shape, under mailo's own name.
pub const PATH: &str = "/com/canonical/unity/launcherentry/mailo";

/// One `Update`: the arguments of the signal, before any bus has touched them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    /// `application://<desktop file id>.desktop`.
    pub app_uri: String,
    /// The `count` property.
    pub count: i64,
    /// The `count-visible` property: false hides the badge, which is how zero is said.
    pub count_visible: bool,
}

/// The message that shows `unread` on mailo's launcher entry, which is named by [`BUNDLE_ID`]
/// in the packages and in the Flatpak alike.
///
/// Zero hides the badge rather than drawing a 0: an empty inbox is not news. A count beyond
/// `int64` (it cannot happen; SQLite's own counts are `int64`) is shown as the largest one.
pub fn update(unread: Unread) -> Update {
    Update {
        app_uri: format!("application://{BUNDLE_ID}.desktop"),
        count: i64::try_from(unread.0).unwrap_or(i64::MAX),
        count_visible: unread.0 > 0,
    }
}

/// Where an [`Update`] goes: the session bus, or a recorder.
///
/// Called on the thread that draws, so the real one only queues the message.
pub trait Bus: Send + Sync {
    fn emit(&self, update: Update);
}

/// The launcher entry as a [`Badge`]: each count becomes an [`Update`] for mailo's entry.
pub struct Unity<B> {
    bus: B,
}

impl<B> std::fmt::Debug for Unity<B> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unity").finish_non_exhaustive()
    }
}

impl<B: Bus> Unity<B> {
    pub fn new(bus: B) -> Self {
        Unity { bus }
    }
}

impl<B: Bus> Badge for Unity<B> {
    fn show(&self, unread: Unread) {
        self.bus.emit(update(unread));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn a_count_is_an_update_for_the_entry_and_zero_hides_it() {
        for (unread, count, visible) in [
            (0, 0, false),
            (1, 1, true),
            (1234, 1234, true),
            // Beyond what an `int64` holds.
            (u64::MAX, i64::MAX, true),
        ] {
            assert_eq!(
                update(Unread(unread)),
                Update {
                    app_uri: "application://io.github.PoHsuanLai.mailo.desktop".to_owned(),
                    count,
                    count_visible: visible,
                },
            );
        }
    }

    /// The installed entry and the Flatpak manifest are what a dock matches the URI against, so
    /// the id is read from them rather than trusted.
    #[test]
    fn the_ids_are_the_ones_packaging_installs() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging");
        // Both entries, the packages' and `dist/install.sh`'s, claim the window by its app id.
        for folder in [root.clone(), root.join("../dist")] {
            let entry = folder.join(format!("{BUNDLE_ID}.desktop"));
            let text = std::fs::read_to_string(&entry).expect("a desktop entry");
            let claims = format!("StartupWMClass={BUNDLE_ID}");
            assert!(text.lines().any(|line| line == claims), "{entry:?}");
            // The entry under the id before this one opens mailo too, and is in no menu.
            let old = std::fs::read_to_string(folder.join("org.bardo.Mail.desktop"))
                .expect("the entry under the old id");
            assert!(old.lines().any(|line| line == "NoDisplay=true"), "{old}");
            let opens = |text: &str| {
                text.lines()
                    .find(|l| l.starts_with("Exec="))
                    .map(str::to_owned)
            };
            assert_eq!(opens(&old), opens(&text));
        }
        let manifest = std::fs::read_to_string(root.join(format!("flatpak/{BUNDLE_ID}.yml")))
            .expect("the Flatpak manifest");
        assert!(
            manifest
                .lines()
                .any(|line| line.trim() == format!("app-id: {BUNDLE_ID}")),
            "the manifest's app id moved"
        );
        assert!(
            manifest.contains("/app/share/applications/${FLATPAK_ID}.desktop"),
            "the Flatpak no longer exports the entry under its app id"
        );
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<Update>>);

    impl Bus for &Recorder {
        fn emit(&self, update: Update) {
            self.0.lock().unwrap().push(update);
        }
    }

    #[test]
    fn each_count_shown_goes_out_as_one_update() {
        let bus = Recorder::default();
        let unity = Unity::new(&bus);
        unity.show(Unread(5));
        unity.show(Unread(0));
        assert_eq!(
            *bus.0.lock().unwrap(),
            [update(Unread(5)), update(Unread(0))]
        );
    }
}
