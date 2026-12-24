//! One rule for every editor page of Settings. A page with a Save button (a rule, a contact's
//! card, a new Space, an alias, the vacation reply) asks before it is left with changes, as
//! System Settings and Mail ask before a sheet's edits are lost. A page without one (an account,
//! a group, a Space, a signature) keeps each change as it is made or as its field is left, so it
//! is left without a word.
//!
//! A page with a Save button says what it holds with [`use_unsaved`]; whatever would take it off
//! screen (its back button, the sidebar, another window's request) goes through [`leave`].
//! Going back after Save or Delete does not: there is nothing left to lose.

use dioxus::prelude::*;
use mail_ui_model::copy;
use std::rc::Rc;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;

/// What a page with a Save button holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Edits {
    /// Nothing that leaving would lose.
    Kept,
    /// Changes Save has not kept.
    Unsaved,
}

type Asked = Rc<dyn Fn() -> Edits>;

/// The window's pages with a Save button, and where the person was going when one of them held
/// changes.
#[derive(Clone, Copy)]
pub(crate) struct Guard {
    editors: CopyValue<Vec<(ScopeId, Asked)>>,
    parked: Signal<Option<Rc<dyn Fn()>>>,
}

impl Guard {
    /// The hook: one per Settings window, provided as a context.
    pub(crate) fn use_new() -> Guard {
        Guard {
            editors: use_hook(|| CopyValue::new(Vec::new())),
            parked: use_signal(|| None),
        }
    }

    /// Whether any page on screen holds changes.
    fn holding(&self) -> Edits {
        match self
            .editors
            .read()
            .iter()
            .any(|(_, edits)| edits() == Edits::Unsaved)
        {
            true => Edits::Unsaved,
            false => Edits::Kept,
        }
    }

    fn keep_editing(mut self) {
        self.parked.set(None);
    }

    fn discard(mut self) {
        let go = self.parked.write().take();
        if let Some(go) = go {
            go();
        }
    }
}

/// Say what this page holds: `edits` is asked when something would leave it.
pub(crate) fn use_unsaved(edits: impl Fn() -> Edits + 'static) {
    let guard = try_use_context::<Guard>();
    let at = use_hook(dioxus::core::current_scope_id);
    if let Some(guard) = guard {
        let mut editors = guard.editors;
        let mut editors = editors.write();
        editors.retain(|(other, _)| *other != at);
        editors.push((at, Rc::new(edits)));
    }
    use_drop(move || {
        let Some(mut guard) = guard else { return };
        // The window closing drops the list before the page; then nobody is left to ask.
        if let Ok(mut editors) = guard.editors.try_write() {
            editors.retain(|(other, _)| *other != at);
        }
    });
}

/// `go`, unless a page on screen holds changes: then it waits for [`AskBeforeLeaving`].
pub(crate) fn leave(go: impl Fn() + 'static) {
    match try_consume_context::<Guard>() {
        Some(mut guard) if guard.holding() == Edits::Unsaved => guard.parked.set(Some(Rc::new(go))),
        Some(_) | None => go(),
    }
}

/// The question, while somewhere to go is waiting on it.
#[component]
pub(crate) fn AskBeforeLeaving() -> Element {
    let guard = use_context::<Guard>();
    if guard.parked.read().is_none() {
        return rsx! {};
    }
    rsx! {
        Alert {
            title: copy::confirm::DISCARD_CHANGES,
            message: Some(TextLine::from(copy::confirm::CHANGES_NOT_SAVED)),
            style: AlertStyle::Critical,
            buttons: vec![
                AlertButton::new(
                    copy::controls::DISCARD_CHANGES,
                    AlertRole::Destructive,
                    EventHandler::new(move |()| guard.discard()),
                ),
                AlertButton::new(
                    copy::controls::KEEP_EDITING,
                    AlertRole::Cancel,
                    EventHandler::new(move |()| guard.keep_editing()),
                ),
            ],
        }
    }
}
