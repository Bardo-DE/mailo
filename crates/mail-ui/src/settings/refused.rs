//! What Settings could not do, said in one dialog whichever page asked for it.
//!
//! A page of Settings says a failure only so. The same work asked for from the main window (⌘K's
//! Import Contacts) has no such dialog to say it in, and says it in the toast as the rest of
//! that window does.

use dioxus::prelude::*;
use mail_ui_kit::common::Problem;
use mail_ui_kit::motion::{Follow, tell};

/// The failure up in this Settings window: its title, and why.
#[derive(Debug, Clone, Copy)]
struct Refused(Signal<Option<(&'static str, String)>>);

/// Hold the window's failures: once, at its root, which draws [`SayRefused`].
pub(super) fn use_refused() {
    use_context_provider(|| Refused(Signal::new(None)));
}

/// Say that something was not done: `title` over `why`.
pub(crate) fn say(title: &'static str, why: String) {
    match try_consume_context::<Refused>() {
        Some(Refused(mut said)) => said.set(Some((title, why))),
        None => tell(why, Follow::Nothing),
    }
}

/// The dialog, while there is a failure to say.
#[component]
pub(super) fn SayRefused() -> Element {
    let Refused(mut said) = use_context();
    let Some((title, why)) = said() else {
        return rsx! {};
    };
    rsx! { Problem { title, why, onclose: move |()| said.set(None) } }
}
