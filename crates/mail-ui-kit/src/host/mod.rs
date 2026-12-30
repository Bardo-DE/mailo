//! What the window asks of whatever draws it: focus, a scroll, the clipboard.
//!
//! Every such request goes through [`Host`], as a typed [`Ask`], and nowhere else. There is no
//! script engine: the launched window names [`Host::Native`] (`native.rs`), which answers each
//! ask in the Blitz document.
//!
//! Tests hand the window a [`Recorder`] as its `Host`: every ask is kept, in order, and none is
//! run, so a test asserts "the window asked to focus the find field" without a window.

use crate::motion::{Follow, tell};
use dioxus::core::provide_root_context;
use dioxus::prelude::*;

mod native;

/// When a field is focused, relative to the render that draws it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// After the next frame, once the render that opened it has reached the page.
    NextFrame,
    /// After the task that is running, once a menu's pick has been drawn.
    AfterTask,
}

/// One thing the window asks of its host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Give the keyboard back to the window, `.app`, so the next letter is a shortcut again.
    FocusApp,
    /// Focus the first element `selector` matches, `when` it is there.
    Focus { selector: &'static str, when: When },
    /// Focus the first element a selector made as the window runs matches, once it is there.
    FocusBuilt(String),
    /// Focus the first element `selector` matches, now, with its whole text selected, so the
    /// first key typed replaces it: the search panel ⌘K summons.
    FocusAll(&'static str),
    /// Bring the first element `selector` matches into the middle of its scroller, after the
    /// render that moved it.
    ScrollIntoView(&'static str),
    /// Put text on the clipboard.
    Copy(String),
}

/// Whatever draws the window, as a root context.
///
/// The launched window provides [`Host::Native`] ([`use_window_host`]). A test that renders
/// `App` alone provides none, and its asks go nowhere.
#[derive(Debug, Clone, Default)]
pub enum Host {
    /// No host: a window drawn without one, as a test draws it. Each ask is dropped.
    #[default]
    Absent,
    /// Blitz: each ask is answered in the document, with no script.
    Native(native::Blitz),
    /// A test's recorder: each ask is kept and none is run.
    #[cfg(any(test, feature = "testing"))]
    Recording(Recorder),
}

/// Name the launched window's host, once, above `App`: Blitz's. It is the whole window's, at
/// the root: a task that outlives its component (a write's answer) asks from there.
pub fn use_window_host() {
    use_hook(|| provide_root_context(Host::Native(native::Blitz::new())));
}

impl Host {
    /// The host the window was handed, or none.
    fn current() -> Host {
        try_consume_context::<Host>().unwrap_or_default()
    }

    /// Hand `ask` to the current host.
    pub fn ask(ask: Ask) {
        match Host::current() {
            Host::Absent => {}
            Host::Native(blitz) => blitz.ask(ask),
            #[cfg(any(test, feature = "testing"))]
            Host::Recording(recorder) => recorder.0.borrow_mut().push(ask),
        }
    }

    /// `.app`, the element the keyboard lands on, has mounted. Blitz keeps its handle, to give
    /// it the keyboard back later, and gives it the keyboard now.
    pub fn app_mounted(event: MountedEvent) {
        if let Host::Native(blitz) = Host::current() {
            blitz.mounted(event.data());
        }
    }

    /// Give the keyboard back to the window, `.app`.
    pub fn focus_app() {
        Host::ask(Ask::FocusApp);
    }

    /// Focus the element `selector` matches, now, selecting its whole text.
    pub fn focus_all(selector: &'static str) {
        Host::ask(Ask::FocusAll(selector));
    }

    /// Focus the element `selector` matches after the next frame: a sheet's field, once the
    /// render that opened the sheet is in the page.
    pub fn focus_next_frame(selector: &'static str) {
        Host::ask(Ask::Focus {
            selector,
            when: When::NextFrame,
        });
    }

    /// Focus the element `selector` matches, a selector that counts to one of a row's parts.
    pub fn focus_built(selector: String) {
        Host::ask(Ask::FocusBuilt(selector));
    }

    /// Focus the element `selector` matches once the running task is done: a field a menu's
    /// pick opened.
    pub fn focus_after_task(selector: &'static str) {
        Host::ask(Ask::Focus {
            selector,
            when: When::AfterTask,
        });
    }

    /// Scroll the element `selector` matches into the middle of its scroller.
    pub fn scroll_into_view(selector: &'static str) {
        Host::ask(Ask::ScrollIntoView(selector));
    }

    /// Put `text` on the clipboard; a clipboard that will not take it is said in the toast.
    pub fn copy(text: &str) {
        if Host::put(text) == Copied::No {
            not_copied();
        }
    }

    /// [`Host::copy`], saying `said` in the toast once the text is there.
    pub fn copy_saying(text: &str, said: &str) {
        match Host::put(text) {
            Copied::Yes => tell(said.to_owned(), Follow::Nothing),
            Copied::No => not_copied(),
        }
    }

    /// Put `text` on the clipboard, for a caller that says itself what came of it.
    pub fn put(text: &str) -> Copied {
        match Host::current() {
            Host::Absent => Copied::Yes,
            Host::Native(_) => native::put(text),
            #[cfg(any(test, feature = "testing"))]
            Host::Recording(recorder) => {
                recorder.0.borrow_mut().push(Ask::Copy(text.to_owned()));
                Copied::Yes
            }
        }
    }
}

/// Whether the clipboard took what it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Copied {
    Yes,
    No,
}

/// Say that the clipboard did not take what was copied.
pub(crate) fn not_copied() {
    tell(
        mail_ui_model::copy::toasts::NOT_COPIED.to_owned(),
        Follow::Nothing,
    );
}

/// A host that keeps every ask, in order, and runs none: the test double.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Default)]
pub struct Recorder(std::rc::Rc<std::cell::RefCell<Vec<Ask>>>);

#[cfg(any(test, feature = "testing"))]
impl Recorder {
    /// The host to give the window as its root context.
    pub fn host(&self) -> Host {
        Host::Recording(self.clone())
    }

    /// Everything asked so far.
    pub fn asked(&self) -> Vec<Ask> {
        self.0.borrow().clone()
    }
}
