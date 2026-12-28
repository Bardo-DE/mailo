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

/// When a login item's watch first runs, once its switch is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginStarts {
    /// As it is registered: launchd starts the agent when it loads it (macOS).
    AtOnce,
    /// At the next login, and not before: the Run key (Windows).
    NextLogin,
}

impl LoginStarts {
    /// This build's.
    pub const HERE: LoginStarts = if cfg!(windows) {
        LoginStarts::NextLogin
    } else {
        LoginStarts::AtOnce
    };
}

/// Whether something else sends what waits once mailo is quit. `login` is "Check for mail when
/// quit" where the window has a login item to keep it, and `starts` when that item's watch first
/// runs; `watch` is who schedules now. A watch running beside a program that stays is the
/// program's own where there is a login item, and ends with it.
pub fn carried_after_quit(
    login: Option<WhileQuit>,
    starts: LoginStarts,
    watch: Schedule,
    last: LastWindow,
) -> bool {
    let watched = watch == Schedule::Watch;
    match login {
        Some(wanted) => {
            (wanted == WhileQuit::On && starts == LoginStarts::AtOnce)
                || (watched && last == LastWindow::Ends)
        }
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

/// Whether a window's own question, about unsaved changes, is up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UnsavedQuestion {
    #[default]
    Down,
    Up,
}

/// What the person has said of a window's unsaved changes on the way out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Changes {
    /// Nothing: a window that holds some still asks.
    #[default]
    Kept,
    /// Given up, to leave.
    GivenUp,
}

/// What to do if a quit that was asked for ends nothing.
type Stayed = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct State {
    windows: Vec<(WindowKey, Rank)>,
    opened: u64,
    stage: Stage,
    /// The window that has yet to look for mail, and ask. `Some(None)`: the next to open.
    asked: Option<Option<WindowKey>>,
    unsaved: UnsavedQuestion,
    changes: Changes,
    stayed: Option<Stayed>,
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
        // What was given up went with the window that held it.
        state.changes = Changes::Kept;
        if state.asked == Some(Some(key)) {
            state.asked = None;
        }
        if state.stage == Stage::Asking(key) {
            state.stage = Stage::Idle;
            let stayed = state.stayed.take();
            drop(state);
            if let Some(stayed) = stayed {
                stayed();
            }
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

    /// [`Ending::quit_requested`], for a quit that something was made ready for: `stayed` is
    /// called, once, if the program does not end after all.
    pub fn quit_requested_or(&self, stayed: impl FnOnce() + Send + 'static) {
        let mut state = self.state();
        // A question already up is answered for itself; this asks for nothing.
        if state.unsaved == UnsavedQuestion::Up {
            drop(state);
            stayed();
            return;
        }
        state.stayed = Some(Box::new(stayed));
        drop(state);
        self.quit_requested();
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
            Stage::Idle if state.unsaved == UnsavedQuestion::Up => {}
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
        let changes = {
            let mut state = self.state();
            state.stage = Stage::Going;
            state.changes
        };
        match changes {
            Changes::GivenUp => (self.0.ways.end)(),
            Changes::Kept => (self.0.ways.ask_to_end)(),
        }
    }

    /// A window's unsaved changes are not to be given up: the person kept them, or the page
    /// that held them went with the question still up. A program that was ending is not.
    pub fn kept_editing(&self) {
        let mut state = self.state();
        if state.stage != Stage::Going {
            return;
        }
        state.stage = Stage::Idle;
        let stayed = state.stayed.take();
        drop(state);
        if let Some(stayed) = stayed {
            stayed();
        }
    }

    /// The program is not ending after all.
    fn stays(&self) {
        let stayed = {
            let mut state = self.state();
            state.stage = Stage::Idle;
            state.changes = Changes::Kept;
            state.stayed.take()
        };
        if let Some(stayed) = stayed {
            stayed();
        }
    }

    /// Whether the windows are closing because the program is.
    pub fn quitting(&self) -> bool {
        self.state().stage == Stage::Going
    }

    /// A window's own question, about unsaved changes, is up or down.
    pub fn unsaved_question(&self, question: UnsavedQuestion) {
        self.state().unsaved = question;
    }

    /// The person gave up a window's unsaved changes to leave.
    fn gave_up_changes(&self) {
        self.state().changes = Changes::GivenUp;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn mail_is_carried_by_the_login_item_or_by_a_watch_that_outlives_mailo() {
        use LastWindow::{Ends, Stays};
        use LoginStarts::{AtOnce, NextLogin};
        use Schedule::{Watch, Window};
        // (the login item's switch where there is one, when its watch starts, who schedules,
        // last window, carried)
        let cases = [
            (Some(WhileQuit::On), AtOnce, Window, Ends, true),
            (Some(WhileQuit::On), AtOnce, Window, Stays, true),
            // Turned on in this session, its watch not yet started.
            (Some(WhileQuit::On), NextLogin, Window, Ends, false),
            (Some(WhileQuit::On), NextLogin, Watch, Ends, true),
            (Some(WhileQuit::Off), AtOnce, Window, Ends, false),
            (Some(WhileQuit::Off), AtOnce, Watch, Ends, true),
            // The app's own watch, which quitting ends.
            (Some(WhileQuit::Off), AtOnce, Watch, Stays, false),
            (None, AtOnce, Watch, Ends, true),
            (None, AtOnce, Window, Ends, false),
        ];
        for (login, starts, watch, last, want) in cases {
            assert_eq!(
                carried_after_quit(login, starts, watch, last),
                want,
                "{login:?} {starts:?} {watch:?} {last:?}"
            );
        }
    }

    /// An `Ending` over an empty store, and how often it asked the windows to end and ended
    /// without asking.
    async fn counted() -> (
        tempfile::TempDir,
        Ending,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
    ) {
        let (dir, store) = mail_core::client::testing::seed::open().await;
        let client = Client::open(
            Arc::new(store),
            mail_core::client::ClientConfig::new(Handle::current()),
        );
        let (asked, ended) = (Arc::default(), Arc::default());
        let count = |times: &Arc<AtomicUsize>| {
            let times = Arc::clone(times);
            Box::new(move || {
                times.fetch_add(1, Ordering::SeqCst);
            })
        };
        let ways = Ways {
            ask_to_end: count(&asked),
            end: count(&ended),
            open_window: Box::new(|| {}),
        };
        let ending = Ending::new(client, Handle::current(), LastWindow::Ends, || true, ways);
        (dir, ending, asked, ended)
    }

    #[tokio::test]
    async fn changes_given_up_with_one_window_say_nothing_about_the_next() {
        let (_dir, ending, asked, ended) = counted().await;
        ending.register(Rank::Main);
        let settings = ending.register(Rank::Other);
        // Discard Changes, which closes Settings.
        ending.gave_up_changes();
        assert!(ending.close_requested(settings));
        ending.gone(settings);
        ending.register(Rank::Other);

        ending.end();
        assert_eq!(asked.load(Ordering::SeqCst), 1, "Settings was not asked");
        assert_eq!(ended.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn discarding_in_the_last_window_ends_without_asking_again() {
        let (_dir, ending, asked, ended) = counted().await;
        let settings = ending.register(Rank::Other);
        ending.gave_up_changes();
        assert!(
            !ending.close_requested(settings),
            "held while mail is looked for"
        );
        ending.end();
        assert_eq!(ended.load(Ordering::SeqCst), 1);
        assert_eq!(asked.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn what_a_quit_made_ready_is_undone_once_when_the_program_stays() {
        let (_dir, ending, _, _) = counted().await;
        ending.register(Rank::Main);
        let undone = Arc::new(AtomicUsize::new(0));
        let undo = || {
            let undone = Arc::clone(&undone);
            move || {
                undone.fetch_add(1, Ordering::SeqCst);
            }
        };
        // Cancel at the question about mail.
        ending.quit_requested_or(undo());
        ending.stays();
        ending.stays();
        assert_eq!(undone.load(Ordering::SeqCst), 1);
        // Keep Editing at the question about unsaved changes.
        ending.quit_requested_or(undo());
        ending.end();
        ending.kept_editing();
        assert_eq!(undone.load(Ordering::SeqCst), 2);
        // Asked while that question is already up, which this quit does not answer.
        ending.unsaved_question(UnsavedQuestion::Up);
        ending.quit_requested_or(undo());
        assert_eq!(undone.load(Ordering::SeqCst), 3);
    }
}
