//! The reader and what sits with it, as either window draws them.
//!
//! A reply sits under its thread; a new message or a forward is a page that stands in for the
//! reader. The first window's reader column and a conversation's own window differ only in what
//! `place` says and in whether a conversation can be missing.
//!
//! A function rather than a component: a scope of its own between the window and the reader
//! leaves the reader's `Move to…` menu open after Esc in the window's tests, one render pass
//! short, so the column is drawn in the caller's scope.

use super::{Reader, ReaderIn};
use dioxus::prelude::*;
use mail_domain::ThreadId;
use mail_ui_kit::composing::Composing;
use mail_ui_kit::view::Shell;
use ui_components::components::overlays::empty_state::{EmptyForm, EmptyState};

/// Draw the open conversation with the reply under it, or the composer's page, or, with nothing
/// open, the empty state.
pub fn reading_column(
    open: Option<ThreadId>,
    shell: Signal<Shell>,
    place: ReaderIn,
    composing: Option<Composing>,
) -> Element {
    // The one message opened from a list of single messages, in the window's reader only: a
    // conversation's own window shows it whole.
    let only = match place {
        ReaderIn::Pane => shell.read().focus(),
        ReaderIn::Window => None,
    };
    // The reader is keyed by its conversation (a key holds only in a list, so a list of one):
    // another conversation is another reader, and nothing one holds, what was unfolded, asked
    // for, found out or waiting to be marked, is there for the next.
    match (composing, open) {
        (Some(Composing { reply: true, page }), Some(thread)) => rsx! {
            for thread in [thread] {
                Reader { key: "{thread}", thread, shell, tools: true, place, only, {page.clone()} }
            }
        },
        (Some(Composing { page, .. }), _) => page,
        (None, Some(thread)) => rsx! {
            for thread in [thread] {
                Reader { key: "{thread}", thread, shell, tools: true, place, only }
            }
        },
        (None, None) => rsx! {
            EmptyState { form: EmptyForm::Empty, title: mail_ui_model::copy::empty::NO_MESSAGE_SELECTED }
        },
    }
}
