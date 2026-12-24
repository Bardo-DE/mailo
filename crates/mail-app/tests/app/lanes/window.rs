//! The window every lane drives: the real `mail_ui::ui::native::root` over a store seeded in a
//! `TempDir`, on the harness's virtual clock, with every seam that would reach the desktop
//! replaced by a recorder.
//!
//! - the print dialog records each PDF it is handed and answers Cancelled;
//! - the file dialog answers what the lane put in [`Window::answer`] and records each ask;
//! - files the window saves land in a scratch directory ([`Window::saves`]);
//! - a link clicked in a message is recorded rather than opened, and the frames fetch nothing;
//! - desktop notifications are recorded;
//! - the window's wall clock follows the harness's, so a reminder comes due in one `advance`.
//!
//! Nothing here reads or touches the real store, config, keyring, downloads or network.

use mail_core::Store;
use mail_logic::notify::{Notification, Notifier};
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::clock::WallClock;
use mail_ui_kit::configured::Configured;
use mail_ui_kit::files::SaveDir;
use mail_ui_kit::original::{Browse, Fetch, Original};
use mail_ui_kit::pick::{Ask as DialogAsk, Dialogs};
use std::path::PathBuf;
use ui_blitz::{PrintOutcome, RootContexts};
use ui_components::prelude::*;
use ui_harness::{Clock, Harness, HarnessConfig, Viewport};
use ui_host_hooks::FocusFallback;

pub use super::look::{panel_row, panel_settled, parsed, queued, row_of};
pub use super::seed::{INBOX, account, deliver, hours_ago};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use super::drive::{Drive, Key};
use super::hands;
pub use super::hands::ms;
use super::look::row;
use super::seed::seeded;

const VIEW: Viewport = Viewport {
    width: 1280,
    height: 860,
    scale_percent: 100,
};

/// A lock that a panicking lane cannot leave unusable for the asserts after it.
fn held<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Every PDF the print dialog was handed: its bytes and its title.
pub type Printed = Arc<Mutex<Vec<(Vec<u8>, String)>>>;

/// The file dialog: what each ask is answered with, and every ask it was handed.
#[derive(Clone, Default)]
pub struct Picker {
    answer: Arc<Mutex<Vec<PathBuf>>>,
    asked: Arc<Mutex<Vec<DialogAsk>>>,
}

impl Picker {
    fn dialogs(&self) -> Dialogs {
        let answer = Arc::clone(&self.answer);
        let asked = Arc::clone(&self.asked);
        Dialogs::with_answer(move |ask, _start| {
            held(&asked).push(ask);
            held(&answer).clone()
        })
    }
}

/// Every link the window opened in the browser.
#[derive(Default)]
pub struct Opened(Mutex<Vec<String>>);

impl Browse for Opened {
    fn open(&self, url: &str) {
        held(&self.0).push(url.to_owned());
    }
}

/// Every saved file the window opened, or showed in its folder: `"open"` or `"reveal"`, and
/// the file.
pub type Launched = Arc<Mutex<Vec<(&'static str, PathBuf)>>>;

fn file_opener(launched: &Launched) -> mail_ui_kit::downloads::Opener {
    let opened = Arc::clone(launched);
    let revealed = Arc::clone(launched);
    mail_ui_kit::downloads::Opener::new(
        move |path| {
            held(&opened).push(("open", path.to_owned()));
            Ok(())
        },
        move |path| {
            held(&revealed).push(("reveal", path.to_owned()));
            Ok(())
        },
    )
}

/// The frames' network: fetches nothing, as a person who never consented to remote images.
struct Offline;

impl Fetch for Offline {
    fn get(&self, _: String, _: Box<dyn FnOnce(Vec<u8>) + Send>) {}
}

/// What the window asked the desktop to say.
#[derive(Default)]
pub struct Notices(Mutex<Vec<Notification>>);

impl Notifier for Notices {
    fn show(&self, notification: &Notification) {
        held(&self.0).push(notification.clone());
    }
}

/// What the login item was asked: `"register"` or `"unregister"`, in order. Never the system's.
#[derive(Default)]
pub struct LoginItem(Mutex<Vec<&'static str>>);

impl LoginItem {
    /// What it was asked, in order.
    pub fn asked(&self) -> Vec<&'static str> {
        held(&self.0).clone()
    }
}

impl mail_os::login_item::LoginItem for LoginItem {
    fn register(&self) -> Result<mail_os::login_item::Registered, String> {
        held(&self.0).push("register");
        Ok(mail_os::login_item::Registered::Done)
    }

    fn unregister(&self) -> Result<(), String> {
        held(&self.0).push("unregister");
        Ok(())
    }
}

/// What every window of the lane's app is handed alike: the store, its directories, the
/// configuration count they share, the file dialog, where files are saved and the login item.
#[derive(Clone)]
struct Shared {
    store: Arc<Store>,
    runtime: tokio::runtime::Handle,
    dirs: WindowDirs,
    configured: Configured,
    dialogs: Dialogs,
    saves: SaveDir,
    login: Arc<LoginItem>,
    clients: Clients,
}

/// Every client a lane's windows opened, held weakly: a window that is gone takes its client with
/// it, and [`Clients::gone`] says whether it did. A client that outlives its window keeps its
/// threads (`mailo-read-*`, `mailo-act`, `mailo-clock`, ...) for the rest of the run, so a run of
/// many lanes ends with hundreds of them competing for the machine.
#[derive(Clone, Default)]
pub struct Clients(Arc<Mutex<Vec<mail_core::client::WeakClient>>>);

impl Clients {
    fn open(
        &self,
        store: Arc<Store>,
        runtime: tokio::runtime::Handle,
    ) -> mail_core::client::Client {
        let client =
            mail_core::client::Client::open(store, mail_core::client::ClientConfig::new(runtime));
        held(&self.0).push(client.downgrade());
        client
    }

    /// How many of the clients are still alive.
    pub fn alive(&self) -> usize {
        held(&self.0)
            .iter()
            .filter(|client| client.upgrade().is_some())
            .count()
    }

    /// Wait for every client to be gone, and fail naming how many are not.
    pub fn gone(&self) {
        let deadline = Instant::now() + super::settle::WAIT_BOUND;
        while self.alive() > 0 && Instant::now() < deadline {
            std::thread::sleep(ms(10));
        }
        assert_eq!(
            self.alive(),
            0,
            "a window was dropped and its client was not: something it gave the client holds a \
             strong clone of it (an Arc cycle), so the client's threads never stop"
        );
    }
}

/// Dropped last, after the window's harness: a lane that leaves its client running fails here.
struct NoClientLeft(Clients);

impl Drop for NoClientLeft {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.0.gone();
        }
    }
}

impl Shared {
    fn contexts(&self) -> RootContexts {
        mail_ui::ui::native::contexts(
            self.clients
                .open(Arc::clone(&self.store), self.runtime.clone()),
            mail_ui_kit::view::Appearance::default(),
            None,
            Some(self.dirs.clone()),
            mail_ui_model::ask::Open::raise(),
        )
        .with(self.configured.clone())
        .with(self.dialogs.clone())
        .with(self.saves.clone())
        .with(mail_os::login_item::LoginItems(self.login.clone()))
    }
}

/// The window and everything a lane reads back.
pub struct Window {
    pub harness: Harness,
    pub store: Arc<Store>,
    /// A client of the lane's own, whose calls read what the window stored.
    pub client: mail_core::client::Client,
    shared: Shared,
    picker: Picker,
    opened: Arc<Opened>,
    launched: Launched,
    printed: Printed,
    notices: Arc<Notices>,
    clock: WallClock,
    /// How far [`Window::jump`] has moved the wall clock past the harness's, in seconds.
    jumped: Arc<AtomicI64>,
    dir: tempfile::TempDir,
    /// Last, so it is dropped after the harness and the clients it held.
    _left: NoClientLeft,
}

impl Window {
    /// The clients this window opened (and the Settings windows it opened).
    pub fn clients(&self) -> Clients {
        self.shared.clients.clone()
    }

    /// The window over the seeded store, which `seed` adds to first, first rows drawn.
    pub async fn open(seed: impl AsyncFnOnce(&Store)) -> Window {
        Window::open_at(jiff::Timestamp::now(), seed).await
    }

    /// [`Window::open`], its wall clock starting at `base` rather than now: a lane whose
    /// expectations are dates holds the clock fixed, so no daylight-saving change falls inside it.
    pub async fn open_at(base: jiff::Timestamp, seed: impl AsyncFnOnce(&Store)) -> Window {
        Window::open_with(base, seed, |_, contexts| contexts).await
    }

    /// [`Window::open_at`], the main window also handed what `with` adds to its contexts, given
    /// the lane's scratch directory (the window's config is its `config`).
    pub async fn open_with(
        base: jiff::Timestamp,
        seed: impl AsyncFnOnce(&Store),
        with: impl FnOnce(&std::path::Path, RootContexts) -> RootContexts,
    ) -> Window {
        let dir = tempfile::tempdir().expect("a temp dir");
        let store = seeded(dir.path()).await;
        seed(&store).await;
        std::fs::create_dir_all(dir.path().join("saves")).expect("a saves directory");
        std::fs::create_dir_all(dir.path().join("files")).expect("a files directory");
        let picker = Picker::default();
        let opened = Arc::new(Opened::default());
        let printed = Printed::default();
        let launched = Launched::default();
        let notices = Arc::new(Notices::default());
        let jumped = Arc::new(AtomicI64::new(0));
        // Read first on the harness's thread, where the UI kit's clock is the virtual one.
        let origin: Arc<OnceLock<Instant>> = Arc::new(OnceLock::new());
        let clock = WallClock::new({
            let jumped = Arc::clone(&jumped);
            move || {
                let since = base_machine::time::clock::since(
                    *origin.get_or_init(base_machine::time::clock::now),
                );
                base + jiff::SignedDuration::try_from(since).unwrap_or_default()
                    + jiff::SignedDuration::from_secs(jumped.load(Ordering::Relaxed))
            }
        });
        let printer = mail_ui::reader::print::Printer::with_dialog({
            let printed = Arc::clone(&printed);
            move |pdf, title| {
                held(&printed).push((pdf.to_vec(), title.to_owned()));
                Ok(PrintOutcome::Cancelled)
            }
        });
        let original = Original::new(Arc::new(Offline), opened.clone());
        let dirs = WindowDirs {
            config: dir.path().join("config"),
            state: dir.path().join("state"),
        };
        let clients = Clients::default();
        let shared = Shared {
            clients: clients.clone(),
            store: Arc::clone(&store),
            runtime: tokio::runtime::Handle::current(),
            dirs,
            configured: Configured::default(),
            dialogs: picker.dialogs(),
            saves: SaveDir(dir.path().join("saves")),
            login: Arc::default(),
        };
        let contexts = shared
            .contexts()
            .with(printer)
            .with(clock.clone())
            .with(file_opener(&launched))
            .with(mail_ui::ui::native::Notices(notices.clone()));
        let contexts = with(dir.path(), contexts);
        let config = HarnessConfig::new(VIEW)
            .with_focus_fallback(FocusFallback::Ancestor)
            .with_clock(Clock::Virtual)
            .with_contexts(contexts)
            .with_net(original.net())
            .with_frame_links(original.links())
            .with_contexts(original.contexts());
        let mut harness = Harness::new(mail_ui::ui::native::root, config);
        harness.advance(ms(300));
        // The lane's own way into the store, not a window's: [`Clients`] counts the windows' only.
        let client = mail_core::client::Client::open(
            Arc::clone(&store),
            mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
        );
        let mut window = Window {
            harness,
            store,
            client,
            shared,
            picker,
            opened,
            launched,
            printed,
            notices,
            clock,
            jumped,
            dir,
            _left: NoClientLeft(clients),
        };
        window.until("the inbox's rows are drawn", |h| {
            h.count(".list .ds-thread") > 0
        });
        window
    }

    /// Close the window at once, as quitting does. Hands back the lane's own client, which still
    /// reads the store, and the directory that holds it.
    pub fn close(self) -> (mail_core::client::Client, tempfile::TempDir) {
        let Window {
            harness,
            client,
            dir,
            _left,
            ..
        } = self;
        drop(harness);
        drop(_left);
        (client, dir)
    }

    /// Open Settings on `page` beside this window and let `steps` drive it, on a thread of its
    /// own as every window has one (a window's host is per thread). The main window catches up
    /// with what Settings changed once it is advanced again.
    pub fn in_settings(&mut self, page: &str, steps: impl FnOnce(&mut Harness) + Send) {
        let shared = self.shared.clone();
        std::thread::scope(|scope| {
            scope
                .spawn(move || {
                    let mut settings = super::settings::open_at(shared.contexts(), page);
                    steps(&mut settings);
                })
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        });
        self.harness.advance(ms(100));
    }

    /// Wait for `done`, as [`hands::until`].
    pub fn until(&mut self, what: &str, done: impl Fn(&Harness) -> bool) {
        hands::until(&mut self.harness, what, done);
    }

    /// Move the window's wall clock `by` on at once, as days passing with the window left open.
    /// The harness's own clock does not move, so no timer runs on the way: a timer the window
    /// set before sees the new time when it next fires.
    pub fn jump(&self, by: jiff::SignedDuration) {
        self.jumped.fetch_add(by.as_secs(), Ordering::Relaxed);
    }

    /// The window's own now, which follows the harness's clock.
    pub fn now(&self) -> jiff::Timestamp {
        self.clock.now()
    }

    /// Answer the file dialog's next asks with `paths`.
    pub fn answer(&self, paths: Vec<PathBuf>) {
        *held(&self.picker.answer) = paths;
    }

    /// Every ask the file dialog was handed.
    pub fn asked(&self) -> Vec<DialogAsk> {
        held(&self.picker.asked).clone()
    }

    /// What the login item was asked, in order.
    pub fn login_asked(&self) -> Vec<&'static str> {
        self.shared.login.asked()
    }

    /// The login item every window of the lane is handed, to wait on from a Settings window.
    pub fn login_item(&self) -> Arc<LoginItem> {
        Arc::clone(&self.shared.login)
    }

    /// Every link opened in the browser.
    pub fn opened(&self) -> Vec<String> {
        held(&self.opened.0).clone()
    }

    /// Every saved file opened, or shown in its folder, from Downloads.
    pub fn launched(&self) -> Vec<(&'static str, PathBuf)> {
        held(&self.launched).clone()
    }

    /// The window's directories: its config, and its state, where the Downloads list is stored.
    pub fn dirs(&self) -> WindowDirs {
        self.shared.dirs.clone()
    }

    /// Every PDF handed to the print dialog.
    pub fn printed(&self) -> Vec<(Vec<u8>, String)> {
        held(&self.printed).clone()
    }

    /// Every notification shown.
    pub fn notices(&self) -> Vec<Notification> {
        held(&self.notices.0).clone()
    }

    /// Where the window saves files.
    pub fn saves(&self) -> PathBuf {
        self.dir.path().join("saves")
    }

    /// Deliver `raw` into the Inbox from another connection to the store, as `mailo watch`
    /// does in its own process: the window hears of it by the store's data version.
    pub async fn arrives(&self, uidl: &str, raw: &str) {
        let watch = self.second_connection().await;
        deliver(&watch, uidl, raw).await;
    }

    /// Another connection to the store, as `mailo` in a terminal opens: the window hears of
    /// what it writes by the store's data version.
    pub async fn second_connection(&self) -> Store {
        Store::open(&self.dir.path().join("mail.db"))
            .await
            .expect("a second connection to the store")
    }

    /// Write `bytes` as `name` in a scratch directory a dialog can answer with.
    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.dir.path().join("files").join(name);
        std::fs::write(&path, bytes).expect("a scratch file");
        path
    }

    // --- Reading what the window shows ------------------------------------------------------

    /// Wait, as [`Window::until`] does, for the store to say `done`.
    pub async fn until_stored(
        &mut self,
        what: &str,
        done: impl AsyncFn(&mail_core::client::Client) -> bool,
    ) {
        let deadline = Instant::now() + super::settle::WAIT_BOUND;
        while !done(&self.client).await {
            assert!(Instant::now() < deadline, "{what}\n{}", self.harness.html());
            self.harness.advance(ms(10));
            tokio::time::sleep(ms(1)).await;
        }
    }

    /// Wait for the print dialog to have been handed `count` printouts.
    pub fn until_printed(&mut self, what: &str, count: usize) {
        let printed = Arc::clone(&self.printed);
        hands::until(&mut self.harness, what, move |_| {
            held(&printed).len() >= count
        });
    }

    /// Wait for Downloads to have opened or shown `count` files in all.
    pub fn until_launched(&mut self, what: &str, count: usize) {
        let launched = Arc::clone(&self.launched);
        hands::until(&mut self.harness, what, move |_| {
            held(&launched).len() >= count
        });
    }

    /// The centre of `selector`, which must be drawn.
    pub fn centre(&self, selector: &str) -> Point {
        hands::centre(&self.harness, selector)
    }

    /// The text of `selector`, or nothing.
    pub fn text(&self, selector: &str) -> String {
        hands::text(&self.harness, selector)
    }

    /// The subjects of the list's rows, top to bottom ([`subjects_of`]).
    pub fn subjects(&self) -> Vec<String> {
        subjects_of(&self.harness)
    }

    // --- Doing what a person does -----------------------------------------------------------

    /// Click `selector` once it is drawn where it stands.
    pub fn click(&mut self, selector: &str) {
        hands::click(&mut self.harness, selector);
    }

    /// Type `text`, a newline as Enter.
    pub fn type_text(&mut self, text: &str) {
        hands::type_text(&mut self.harness, text);
    }

    /// Press `key` `times` times with `held` down.
    pub fn press(&mut self, held: &[Key], key: Key, times: usize) {
        hands::press(&mut self.harness, held, key, times);
    }

    /// Open the row whose subject is `subject`, clicking the start of its subject line.
    pub fn open_subject(&mut self, subject: &str) {
        let what = format!("a row reads {subject:?}");
        self.until(&what, |h| row_of(h, subject).is_some());
        let n = row_of(&self.harness, subject).unwrap_or_default();
        let line = format!("{} .ds-thread-sub", row(n));
        let rect = self
            .harness
            .rect(&line)
            .unwrap_or_else(|| panic!("{line} is not drawn"));
        self.harness.click(Point {
            x: Px(rect.origin.x.0 + 24.0),
            y: Px(rect.origin.y.0 + rect.size.height.0 / 2.0),
        });
        let what = format!("the reader shows {subject:?}");
        self.until(&what, |h| {
            h.text_of(".reader")
                .is_some_and(|text| text.contains(subject))
        });
    }

    /// Pick `name` in the open menu once it stands where it is drawn.
    pub fn menu_item(&mut self, name: &str) {
        hands::menu_item(&mut self.harness, name);
    }

    /// Pick `name` in the open menu's submenu `parent`.
    pub fn submenu_item(&mut self, parent: &str, name: &str) {
        hands::submenu_item(&mut self.harness, parent, name);
    }
}

/// The subjects of the list's rows in `harness`, top to bottom.
pub fn subjects_of(harness: &ui_harness::Harness) -> Vec<String> {
    (1..=harness.count(".list .ds-list-item"))
        .map(|n| hands::text(harness, &format!("{} .ds-thread-sub", row(n))))
        .filter(|subject| !subject.is_empty())
        .collect()
}
