//! Ending mailo while a message has not left.
//!
//! Every way out that ends the program comes to [`Ending`]: closing its last window where that
//! quits it ([`Ending::close_requested`]), and quitting it ([`Ending::quit_requested`]). While
//! mail is on its way out and nothing would carry it after ([`carried_after_quit`]), one window
//! asks first ([`AskBeforeQuitting`]). Each window takes part with [`use_ending`], which also
//! puts the window's own question (unsaved changes) before this one, never beside it.

mod question;

pub use question::{AskBeforeQuitting, use_ending};

use mail_core::client::Client;
use mail_core::client::Logged as _;
use mail_core::client::schedule::Schedule;
use mail_domain::DraftId;
use mail_ui_model::settings::WhileQuit;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::runtime::Handle;
use tokio::sync::watch;

/// What closing the last window does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastWindow {
    /// The program ends with it: Linux and Windows.
    Ends,
    /// The program goes on, with its own watch: macOS.
    Stays,
}

impl LastWindow {
    /// This build's.
    pub const HERE: LastWindow = if cfg!(target_os = "macos") {
        LastWindow::Stays
    } else {
        LastWindow::Ends
    };
}

/// Whether something else sends what waits once mailo is quit. `login` is "Check for mail when
/// quit" where the window has a login item to keep it; `watch` is who schedules now. A watch
/// running beside a program that stays is the program's own where there is a login item, and ends
/// with it.
pub fn carried_after_quit(login: Option<WhileQuit>, watch: Schedule, last: LastWindow) -> bool {
    let watched = watch == Schedule::Watch;
    match login {
        Some(wanted) => wanted == WhileQuit::On || (watched && last == LastWindow::Ends),
        None => watched,
    }
}

/// How the program is ended, which only the program knows.
pub struct Ways {
    /// Ask every window to close, as the person would, and end once all agree.
    pub ask_to_end: Box<dyn Fn() + Send + Sync>,
    /// End at once, asking no window.
    pub end: Box<dyn Fn() + Send + Sync>,
    /// Open a main window, where none is open.
    pub open_window: Box<dyn Fn() + Send + Sync>,
}

impl std::fmt::Debug for Ways {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ways").finish_non_exhaustive()
    }
}

/// One open window, as [`Ending`] knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowKey(u64);

/// Which window the question is best asked in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rank {
    /// The main window.
    Main,
    /// Any other.
    Other,
}

/// Where a way out stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Stage {
    /// Nobody is leaving.
    #[default]
    Idle,
    /// The question about waiting mail is being asked, or is up.
    Asking(WindowKey),
    /// It is settled: the windows are closing.
    Going,
}

#[derive(Debug, Default)]
struct State {
    windows: Vec<(WindowKey, Rank)>,
    opened: u64,
    stage: Stage,
    /// The window that has yet to look for mail, and ask. `Some(None)`: the next to open.
    asked: Option<Option<WindowKey>>,
    /// Whether a window's own question, about unsaved changes, is up.
    unsaved_up: bool,
    /// Whether the person has given up a window's unsaved changes to leave.
    discarded: bool,
}

/// The ways out of the program, as a root context every window shares.
#[derive(Clone)]
pub struct Ending(Arc<Inner>);

struct Inner {
    client: Client,
    runtime: Handle,
    last: LastWindow,
    carried: Box<dyn Fn() -> bool + Send + Sync>,
    ways: Ways,
    state: Mutex<State>,
    told: watch::Sender<()>,
}

impl std::fmt::Debug for Ending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Ending(..)")
    }
}

impl Ending {
    /// The ways out of a program over `client`, whose last window does `last`; `carried` says,
    /// as it is asked, whether something else would send what waits.
    pub fn new(
        client: Client,
        runtime: Handle,
        last: LastWindow,
        carried: impl Fn() -> bool + Send + Sync + 'static,
        ways: Ways,
    ) -> Ending {
        Ending(Arc::new(Inner {
            client,
            runtime,
            last,
            carried: Box::new(carried),
            ways,
            state: Mutex::default(),
            told: watch::Sender::new(()),
        }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The windows open now, in the order they opened.
    pub fn windows(&self) -> Vec<WindowKey> {
        self.state().windows.iter().map(|(key, _)| *key).collect()
    }

    fn register(&self, rank: Rank) -> WindowKey {
        let mut state = self.state();
        state.opened += 1;
        let key = WindowKey(state.opened);
        state.windows.push((key, rank));
        key
    }

    fn gone(&self, key: WindowKey) {
        let mut state = self.state();
        state.windows.retain(|(open, _)| *open != key);
        if state.stage == Stage::Asking(key) {
            state.stage = Stage::Idle;
        }
        if state.asked == Some(Some(key)) {
            state.asked = None;
        }
    }

    fn ask(&self, mut state: MutexGuard<'_, State>, window: Option<WindowKey>) {
        state.asked = Some(window);
        drop(state);
        self.0.told.send_replace(());
    }

    /// The person asked to close `window`: whether it closes now. Where closing it would end the
    /// program it stays, and ends the program once nothing is left to ask.
    pub fn close_requested(&self, window: WindowKey) -> bool {
        let state = self.state();
        match state.stage {
            Stage::Going => true,
            Stage::Asking(asking) if asking == window => false,
            _ if self.0.last == LastWindow::Stays || state.windows.len() > 1 => true,
            _ => {
                self.ask(state, Some(window));
                false
            }
        }
    }

    /// The person asked to quit the program.
    pub fn quit_requested(&self) {
        let state = self.state();
        match state.stage {
            Stage::Going => {
                drop(state);
                self.end();
            }
            // Already being asked.
            Stage::Asking(_) => {}
            Stage::Idle if state.unsaved_up => {}
            Stage::Idle => {
                let front = state
                    .windows
                    .iter()
                    .find(|(_, rank)| *rank == Rank::Main)
                    .or_else(|| state.windows.first())
                    .map(|(key, _)| *key);
                match front {
                    Some(window) => self.ask(state, Some(window)),
                    None => {
                        drop(state);
                        let ending = self.clone();
                        self.0.runtime.spawn(async move {
                            if ending.waiting().await.is_empty() {
                                ending.end();
                            } else {
                                ending.ask(ending.state(), None);
                                (ending.0.ways.open_window)();
                            }
                        });
                    }
                }
            }
        }
    }

    /// Whether `window` is the one asked to look for mail; answered once.
    fn take(&self, window: WindowKey) -> bool {
        let mut state = self.state();
        let taken = matches!(state.asked, Some(asked) if asked.is_none_or(|asked| asked == window));
        if taken {
            state.asked = None;
            state.stage = Stage::Asking(window);
        }
        taken
    }

    fn told(&self) -> watch::Receiver<()> {
        self.0.told.subscribe()
    }

    /// The messages that quitting now would leave unsent. None where something else carries them,
    /// and none where the store cannot be read: that must not hold the program open.
    async fn waiting(&self) -> Vec<DraftId> {
        if (self.0.carried)() {
            return Vec::new();
        }
        self.0
            .client
            .leaving()
            .await
            .or_log("looking for mail still to send")
            // Said above.
            .unwrap_or_default()
    }

    /// Nothing more to ask about mail: end the program. A window with unsaved changes still asks,
    /// unless they were already given up.
    fn end(&self) {
        let discarded = {
            let mut state = self.state();
            state.stage = Stage::Going;
            state.discarded
        };
        if discarded {
            (self.0.ways.end)();
        } else {
            (self.0.ways.ask_to_end)();
        }
    }

    /// The person kept a window's unsaved changes: a program that was ending is not.
    pub fn kept_editing(&self) {
        let mut state = self.state();
        if state.stage == Stage::Going {
            state.stage = Stage::Idle;
        }
    }

    /// The program is not ending after all.
    fn stays(&self) {
        let mut state = self.state();
        state.stage = Stage::Idle;
        state.discarded = false;
    }

    /// Whether the windows are closing because the program is.
    fn quitting(&self) -> bool {
        self.state().stage == Stage::Going
    }

    /// A window's own question, about unsaved changes, is up or down.
    pub fn unsaved_question(&self, up: bool) {
        self.state().unsaved_up = up;
    }

    /// The person gave up a window's unsaved changes to leave.
    fn gave_up_changes(&self) {
        self.state().discarded = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_is_carried_by_the_login_item_or_by_a_watch_that_outlives_mailo() {
        use LastWindow::{Ends, Stays};
        use Schedule::{Watch, Window};
        // (the login item's switch where there is one, who schedules, last window, carried)
        let cases = [
            (Some(WhileQuit::On), Window, Ends, true),
            (Some(WhileQuit::On), Window, Stays, true),
            (Some(WhileQuit::Off), Window, Ends, false),
            (Some(WhileQuit::Off), Watch, Ends, true),
            // The app's own watch, which quitting ends.
            (Some(WhileQuit::Off), Watch, Stays, false),
            (None, Watch, Ends, true),
            (None, Window, Ends, false),
        ];
        for (login, watch, last, want) in cases {
            assert_eq!(
                carried_after_quit(login, watch, last),
                want,
                "{login:?} {watch:?} {last:?}"
            );
        }
    }
}
