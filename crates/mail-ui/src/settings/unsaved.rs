//! One rule for every editor page of Settings. A page with a Save button (a rule, a contact's
//! card, a new Space, an alias, the vacation reply) asks before it is left with changes, as
//! System Settings and Mail ask before a sheet's edits are lost. A page without one (an account,
//! a group, a Space, a signature) keeps each change as it is made or as its field is left, so it
//! is left without a word.
//!
//! A page with a Save button says what it holds with [`use_unsaved`]; whatever would take it off
//! screen (its back button, the sidebar, another window's request) goes through [`leave`], and
//! closing the window asks too (`Guard::may_close`, through `mail_ui_kit::ending::use_ending`).
//! Going back after Save or Delete does not: there is nothing left to lose.

use dioxus::prelude::*;
use mail_ui_kit::ending::{Ending, UnsavedQuestion};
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

    /// Whether the window may close now. While a page holds changes it may not: the question
    /// goes up, and Discard Changes calls `close`.
    pub(crate) fn may_close(mut self, close: impl Fn() + 'static) -> bool {
        match self.holding() {
            Edits::Kept => true,
            Edits::Unsaved => {
                self.parked.set(Some(Rc::new(close)));
                false
            }
        }
    }

    /// Take the question down with nothing given up: the person kept their changes, or the
    /// page that held them is gone. A quit that was waiting on it is off.
    fn withdraw(mut self, ending: Option<&Ending>) {
        self.parked.set(None);
        if let Some(ending) = ending {
            ending.kept_editing();
        }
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
    let ending = use_hook(try_consume_context::<Ending>);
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
        // A page that goes by another road, as one does once a save lands, takes the question
        // with it: what was parked would now act on the page under it.
        if guard.parked.try_peek().is_ok_and(|parked| parked.is_some()) {
            guard.withdraw(ending.as_ref());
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
    // A quit asked for while this question is up waits for it to be answered.
    let ending = use_hook(try_consume_context::<Ending>);
    use_effect({
        let ending = ending.clone();
        move || {
            let up = guard.parked.read().is_some();
            if let Some(ending) = &ending {
                ending.unsaved_question(if up {
                    UnsavedQuestion::Up
                } else {
                    UnsavedQuestion::Down
                });
            }
        }
    });
    use_drop({
        let ending = ending.clone();
        move || {
            if let Some(ending) = ending {
                ending.unsaved_question(UnsavedQuestion::Down);
            }
        }
    });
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
                    EventHandler::new(move |()| guard.withdraw(ending.as_ref())),
                ),
            ],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Edits, Guard, leave, use_unsaved};
    use dioxus::core::{NoOpMutations, VirtualDom};
    use dioxus::prelude::*;
    use mail_ui_kit::ending::{Ending, LastWindow, Ways};
    use std::cell::Cell;

    thread_local! {
        static OPEN: Cell<Option<Signal<bool>>> = const { Cell::new(None) };
        static GUARD: Cell<Option<Guard>> = const { Cell::new(None) };
    }

    #[component]
    fn Editor() -> Element {
        use_unsaved(|| Edits::Unsaved);
        rsx! {}
    }

    #[component]
    fn Page() -> Element {
        let guard = Guard::use_new();
        use_context_provider(|| guard);
        let open = use_signal(|| true);
        GUARD.set(Some(guard));
        OPEN.set(Some(open));
        rsx! {
            if open() {
                Editor {}
            }
        }
    }

    /// Save lands after Back was asked and pops the page: Discard must not then go back again.
    #[test]
    fn a_question_is_withdrawn_when_its_page_goes_some_other_way() {
        let mut dom = VirtualDom::new(Page);
        dom.rebuild_in_place();
        let guard = GUARD.get().expect("the page provides the guard");
        let mut open = OPEN.get().expect("the page holds its editor");

        dom.in_scope(ScopeId::APP, || {
            leave(|| panic!("went with changes unsaved"))
        });
        assert!(dom.in_scope(ScopeId::APP, || guard.parked.peek().is_some()));

        dom.in_scope(ScopeId::APP, || open.set(false));
        dom.render_immediate(&mut NoOpMutations);
        assert!(dom.in_scope(ScopeId::APP, || guard.parked.peek().is_none()));
    }

    /// A quit waits on the question; the page goes some other way, and so does the quit.
    #[tokio::test]
    async fn a_page_that_goes_with_the_question_up_takes_the_quit_with_it() {
        let (_dir, store) = mail_core::client::testing::seed::open().await;
        let runtime = tokio::runtime::Handle::current();
        let client = mail_core::client::Client::open(
            std::sync::Arc::new(store),
            mail_core::client::ClientConfig::new(runtime.clone()),
        );
        let ways = Ways {
            ask_to_end: Box::new(|| {}),
            end: Box::new(|| {}),
            open_window: Box::new(|| {}),
        };
        // Something else carries the mail, so a quit goes straight to closing the windows.
        let ending = Ending::new(client, runtime, LastWindow::Ends, || true, ways);
        ending.quit_requested();
        while !ending.quitting() {
            tokio::task::yield_now().await;
        }

        let mut dom = VirtualDom::new(Page).with_root_context(ending.clone());
        dom.rebuild_in_place();
        let mut open = OPEN.get().expect("the page holds its editor");
        dom.in_scope(ScopeId::APP, || leave(|| ()));
        dom.in_scope(ScopeId::APP, || open.set(false));
        dom.render_immediate(&mut NoOpMutations);
        assert!(!ending.quitting());
    }

    /// Closing the window over unsaved changes is held back until Discard, which closes it.
    #[test]
    fn a_window_with_unsaved_changes_closes_only_after_discard() {
        let mut dom = VirtualDom::new(Page);
        dom.rebuild_in_place();
        let guard = GUARD.get().expect("the page provides the guard");
        let mut open = OPEN.get().expect("the page holds its editor");
        let closed = std::rc::Rc::new(Cell::new(0));

        let close = {
            let closed = closed.clone();
            move || closed.set(closed.get() + 1)
        };
        assert!(!dom.in_scope(ScopeId::APP, || guard.may_close(close)));
        assert_eq!(closed.get(), 0);
        dom.in_scope(ScopeId::APP, || guard.discard());
        assert_eq!(closed.get(), 1);

        dom.in_scope(ScopeId::APP, || open.set(false));
        dom.render_immediate(&mut NoOpMutations);
        assert!(dom.in_scope(ScopeId::APP, || guard.may_close(|| ())));
    }
}
