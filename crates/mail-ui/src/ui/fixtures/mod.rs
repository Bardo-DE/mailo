//! The components, actually executed.
//!
//! Everything else about the shell is tested through `view.rs` and `reader.rs`, which are
//! free of Dioxus on purpose. That leaves the components themselves — and a component can
//! fail in ways those tests cannot see: a panic in `rsx!`, a context that is not there, or
//! a hook called somewhere the rules of hooks forbid. A `VirtualDom` runs them with no
//! window, which is the only part of this that ever needed one.

mod dom;
mod events;
mod reference;
mod row_menu;
mod settle;
mod store;

/// The throwaway certificate authority S/MIME tests make their certificates with: the one
/// `mail_domain::mime`'s tests and `tests/app/smime.rs` use, so all three build fixtures the same way
/// (`email_crypto::testing::smime`).
pub(in crate::ui) use email_crypto::testing::smime as smime_support;

thread_local! {
    /// The scope of the window last opened on this thread ([`opened`]).
    static OPENED: std::cell::Cell<Option<dioxus::dioxus_core::ScopeId>> = const { std::cell::Cell::new(None) };
}

/// Said by the window once what it opens on is read: the scope under `App` that holds the
/// window's own contexts (fetching, the composer's desk).
pub(in crate::ui) fn opened_here(scope: dioxus::dioxus_core::ScopeId) {
    OPENED.set(Some(scope));
}

/// The scope that holds the window's own contexts, once the window last opened on this thread
/// has read what it opens on.
pub(in crate::ui) fn opened() -> dioxus::dioxus_core::ScopeId {
    OPENED
        .get()
        .expect("the window has opened: settle it after its first frame")
}

/// The one set of bounds the window's tests read keys, certificates and messages under.
pub(in crate::ui) fn limits() -> email_crypto::Limits {
    email_crypto::Limits::default()
}

pub(in crate::ui) use dom::{
    FakeKey, INSIDE_THE_SHELL, Seen, click, deliver, dispatching, drain, drain_seen, key, later,
    markup, press, reader_markup, rebuild_into, right_click, root_attr, thread_like,
};
pub(in crate::ui) use events::{FakePointer, PRIMARY, Scripts, chord, pointer, type_into};
pub(in crate::ui) use reference::{Work, work};
pub(in crate::ui) use row_menu::{
    listed_subjects, menu_names, open_row_menu, pick_named, pick_until, row_action, row_named,
    settle,
};
pub(in crate::ui) use settle::{
    rebuild_settled, settle_for, settle_quiet, settle_quiet_seen, settle_until, settle_until_read,
    step_clock, step_clock_until_read,
};
pub(in crate::ui) use store::{
    acct_account, another_client, client, empty, fetched, fetched_inbox, gmail_caps,
    held_and_remote, holding, identify, inbox_query, kept_blob, provider_label, put_folders,
    realistic, seeded,
};
