//! Handing an ask to the mailo window that is already running: both ends.
//!
//! A click on a new-mail banner, or `mailo open <thread>` from anywhere, should open the message
//! in the window the person has, not start a second program. The running window claims
//! [`BUNDLE_ID`] on the session bus and answers `org.freedesktop.Application` ([`serve`]):
//! `Open(uris, platform_data)`, and `Activate` for the window alone; the activation token of the
//! click rides in `platform_data["activation-token"]`. [`deliver`] calls it: it answers whether a
//! running window took the ask. What an ask is, and how it is written as a URI, is
//! `mail-ui-model`'s; what the window does with one is `mail-ui`'s. Here are the URIs and the
//! token as text ([`Asked`]), so `mailo open` and the intents hand over an ask without the window.
//!
//! The name is the app id mailo's Flatpak already has, because a D-Bus name needs a dot and the
//! desktop entry's own id (`mailo`) has none. macOS has no session bus and listens on a Unix
//! socket instead (`socket.rs`), and hears there too what AppKit tells the application itself (a
//! URL opened with it, its Dock icon clicked again: [`hear_reopen`]). Windows has neither: there
//! [`deliver`] answers `false` and [`serve`] serves nothing.
//!
//! Each Profile's window is reached apart: the default Profile's at [`BUNDLE_ID`], another's at a
//! name and path of its own ([`name_of`], [`path_of`]; on macOS a socket of its own). So
//! `mailo --profile work` hands to the work window, or opens one, and never to another Profile's.

use mail_core::client::profile::ProfileId;
use mail_domain::app::{BUNDLE_ID, HANDOFF_PATH};

#[cfg(not(any(target_os = "macos", windows)))]
mod bus;
#[cfg(not(any(target_os = "macos", windows)))]
pub use bus::{Serving, deliver, serve};

#[cfg(target_os = "macos")]
mod socket;
#[cfg(target_os = "macos")]
pub use socket::{Serving, deliver, hear_reopen, serve};

#[cfg(windows)]
mod none;
#[cfg(windows)]
pub use none::{Serving, deliver, serve};

/// What the running window was asked from outside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    /// The URIs of the asks; none asks for the window alone.
    pub uris: Vec<String>,
    /// The activation token of the click that asked, when there is one. Never empty.
    pub token: Option<String>,
}

/// Where only the application's own events say the Dock icon was clicked again (macOS), there is
/// nothing to hear.
#[cfg(not(target_os = "macos"))]
pub fn hear_reopen(_again: impl Fn() + 'static) -> bool {
    true
}

/// The bus name `profile`'s window owns: [`BUNDLE_ID`] for the default Profile, the name the
/// desktop entry, the Flatpak and a launcher know; `<BUNDLE_ID>.p<id>` for another.
pub fn name_of(profile: &ProfileId) -> String {
    if profile.is_default() {
        BUNDLE_ID.to_owned()
    } else {
        format!("{BUNDLE_ID}.p{}", profile.as_str())
    }
}

/// Where `profile`'s window answers `org.freedesktop.Application`: [`HANDOFF_PATH`], or below it
/// for a Profile other than the default.
pub fn path_of(profile: &ProfileId) -> String {
    if profile.is_default() {
        HANDOFF_PATH.to_owned()
    } else {
        format!("{HANDOFF_PATH}/p{}", profile.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::app::DESKTOP_ID;

    fn work() -> ProfileId {
        ProfileId::try_from("1a2b3c4d".to_owned()).expect("a profile id")
    }

    /// Whom a second `mailo` hands to, by its Profile: the default's window at the name it always
    /// had, another's at its own.
    #[test]
    fn the_handoff_is_addressed_by_the_profile() {
        let default = ProfileId::default();
        assert_eq!(name_of(&default), BUNDLE_ID);
        assert_eq!(path_of(&default), HANDOFF_PATH);
        assert_eq!(name_of(&work()), format!("{BUNDLE_ID}.p1a2b3c4d"));
        assert_eq!(path_of(&work()), format!("{HANDOFF_PATH}/p1a2b3c4d"));
        let other = ProfileId::try_from("0000beef".to_owned()).expect("a profile id");
        assert_ne!(name_of(&work()), name_of(&other));
    }

    /// The shell knows an app on the bus by the names its entry lists, so each entry mailo
    /// installs (the package's and `dist/install.sh`'s) names the ones the program owns, and the
    /// two say the same.
    #[test]
    fn each_entry_names_the_bus_names_the_program_owns() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let want = (format!("{BUNDLE_ID};{DESKTOP_ID};"), DESKTOP_ID.to_owned());
        for entry in [
            "packaging/org.bardo.Mail.desktop",
            "dist/org.bardo.Mail.desktop",
        ] {
            let text = std::fs::read_to_string(root.join(entry)).expect(entry);
            let key = |name: &str| {
                text.lines()
                    .find_map(|line| line.strip_prefix(name)?.strip_prefix('='))
                    .unwrap_or_default()
                    .to_owned()
            };
            assert_eq!(
                (key("X-Bardo-BusNames"), key("X-Bardo-IntentsApp")),
                want,
                "{entry}"
            );
        }
    }
}
