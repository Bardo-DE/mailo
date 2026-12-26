//! The window's unread count, handed to the launcher (`mail_os::launcher`).
//!
//! Of every account, whatever Space is shown: the number is the app's, and a `mailo watch` or the
//! app on macOS that keeps it in the window's place counts the same. Counted when the store moves
//! (any write, a sync's included), off the frame, and handed on only when the number changed, so a write that leaves it alone
//! sends the dock nothing.

use dioxus::prelude::*;
use mail_os::launcher::{self, Launcher, Unread};
use mail_ui_kit::appearance::WindowDirs;

/// Keep the launcher's count. Does nothing in a window with no [`Launcher`], which is every test
/// that does not hand it a recorder.
pub(super) fn use_launcher_count() {
    let target = use_hook(try_consume_context::<Launcher>);
    let wanted = target.is_some();
    let settings = use_hook(|| {
        try_consume_context::<WindowDirs>()
            .as_ref()
            .map(mail_ui_kit::prefs::file_in)
    });
    let counted: Resource<Option<Unread>> = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::THREADS | mail_core::client::Watch::FOLDERS,
        );
        let settings = settings.clone();
        let client = mail_ui_kit::live::client();
        async move {
            if !wanted {
                return None;
            }
            let places = mail_ui_model::settings::badge_places(settings.as_ref());
            client
                .stored()
                .unread(
                    &mail_ui_kit::space::Scope::All,
                    places,
                    jiff::Timestamp::now(),
                )
                .await
                .map(launcher::Unread)
                // A count that failed is no count: the launcher keeps what it shows.
                .ok()
        }
    });
    let mut shown = use_signal(|| None::<Unread>);
    use_effect(move || {
        let Some(Some(unread)) = *counted.read() else {
            return;
        };
        if *shown.peek() == Some(unread) {
            return;
        }
        shown.set(Some(unread));
        if let Some(Launcher(badge)) = &target {
            badge.show(unread);
        }
    });
}
