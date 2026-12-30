//! Signing in straight in the browser, from the main window, with no window of mailo's own.
//!
//! On the web, "Sign in with Google" goes to Google's page and comes back signed in. A provider
//! whose accounts sign in with an OAuth redirect needs nothing more here either, so Add Account in
//! the sidebar, in the Space's menu and in Settings is a small menu of every provider mailo
//! offers, each by its name and logo. A pick goes to the provider's page in the browser, or opens
//! the add-account window at its form ([`entry`] decides, from its sign-in and whether a client is
//! at hand).
//!
//! The sign-in itself is `mail_core::client::account::sign_in_with`. What is here is its one-at-a-time
//! state ([`Phase`], shared by every window on the event loop's thread) and what the main window
//! says when it ends ([`DirectSignInWatch`]): a toast, and an account added joining the Space it
//! was added from (`Join`), as the add-account window does.
//!
//! Nothing is drawn while it waits. mailo cannot see the browser: a page that never comes back (a
//! tab closed, an organisation's "Need admin approval") would leave a spinner up until [`WAIT`]
//! runs out. So a pick while one waits starts it afresh, and a sign-in that was replaced or ran out
//! of time ends without a word; one that worked, or was declined in the browser, says so.

use mail_core::client::Client;
use mail_core::client::survive;
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;

use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::account::direct::WAIT;
use mail_core::client::account::{Added, Mode, Outcome, SignInError};
use mail_core::client::provider::Provider;
use mail_core::client::provider::icon::Loaded;
use mail_domain::providers::{self, ProviderId, Providers, SignIn};
use mail_domain::{AuthPlan, GraphReach, OAuthIssuer};
use mail_ui_model::add_account::choices;
use tokio::sync::watch;
use ui_components::components::content::avatar::{AvatarFace, AvatarSize};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

use super::{Ask, Join};
use crate::fetching::Fetching;
use crate::motion::{Deed, Follow};
use crate::need::Needing;
use crate::provider_chip::{self, MarkAt, logo, mark_of};
use crate::space::Spaces;

/// Where an add-account entry goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// Straight to the issuer's page in the browser.
    Redirect(OAuthIssuer),
    /// The add-account window, for a provider that needs a form (a password, an app password,
    /// servers typed), or one whose sign-in cannot start here.
    Window,
}

/// Where `provider`'s accounts are added: in the browser when they sign in with an OAuth redirect
/// and `has_client` says the issuer's client is at hand; in the window otherwise, whose form for it
/// explains a missing client.
pub fn entry(provider: &providers::Provider, has_client: &dyn Fn(&OAuthIssuer) -> bool) -> Entry {
    match provider.sign_in() {
        SignIn::Browser(issuer) => redirect_if(issuer, has_client),
        SignIn::AppPassword | SignIn::Password => Entry::Window,
    }
}

/// Where an account already here goes to sign in again: by the same rule, through the plan it
/// was added with.
pub fn entry_for_plan(auth: &AuthPlan, has_client: &dyn Fn(&OAuthIssuer) -> bool) -> Entry {
    match auth {
        AuthPlan::OAuth { issuer, .. } => redirect_if(issuer.clone(), has_client),
        AuthPlan::Password { .. } => Entry::Window,
    }
}

fn redirect_if(issuer: OAuthIssuer, has_client: &dyn Fn(&OAuthIssuer) -> bool) -> Entry {
    if has_client(&issuer) {
        Entry::Redirect(issuer)
    } else {
        Entry::Window
    }
}

/// What a row of the add menu asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddPick {
    /// Sign in with this issuer in the browser.
    Redirect(OAuthIssuer),
    /// The add-account window at this provider's form.
    Form(ProviderId),
    /// The add-account window at its list.
    List,
}

/// A row of the add menu: a provider mailo offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddRow {
    pub pick: AddPick,
    pub label: String,
    /// Whose logo it wears; none for the row that takes any server.
    pub provider: Option<Provider>,
}

/// A row for each provider mailo offers, in the add-account window's order and words.
pub fn rows(providers: &Providers, has_client: &dyn Fn(&OAuthIssuer) -> bool) -> Vec<AddRow> {
    choices(providers)
        .into_iter()
        .zip(providers.offered())
        .map(|(choice, provider)| AddRow {
            pick: match entry(provider, has_client) {
                Entry::Redirect(issuer) => AddPick::Redirect(issuer),
                Entry::Window => AddPick::Form(choice.id.clone()),
            },
            provider: (!choice.is_other()).then(|| Provider::by_id(&choice.id)),
            label: choice.listed_as(),
        })
        .collect()
}

/// The add menu's items for `rows`: each provider by its logo among `icons`, or by its letter while
/// none is cached.
pub fn add_menu(rows: &[AddRow], icons: &Loaded) -> Vec<MenuItem<AddPick>> {
    rows.iter()
        .map(|row| {
            let image = match row.provider {
                None => MenuImage::Icon(Icon::Mail),
                Some(provider) => logo(icons, provider, MarkAt::Menu).map_or_else(
                    || {
                        let face = mark_of(provider).avatar(AvatarSize::Size16);
                        MenuImage::Avatar(AvatarFace {
                            initial: row.label.chars().next().unwrap_or(face.initial), // a name is never empty
                            ..face
                        })
                    },
                    MenuImage::Source,
                ),
            };
            MenuItem::new(row.pick.clone(), row.label.clone()).with_image(image)
        })
        .collect()
}

/// A direct sign-in, as the world is reached for one: a root context. The launched program's
/// root hands the real one ([`DirectSignIns::real`]); a test hands a recorder, or none, and a
/// window without one offers no provider by name and opens the add-account window instead, so a
/// test's window can never reach a browser or an issuer.
#[derive(Clone)]
pub struct DirectSignIns(pub Arc<dyn SignInDirectly>);

impl DirectSignIns {
    /// The program's: `clients`, the system browser, the keyring and `client`. For the launched
    /// window's root alone.
    pub fn real(client: Client, needing: Needing) -> DirectSignIns {
        DirectSignIns(Arc::new(Real { client, needing }))
    }
}

/// What a direct sign-in that was made came to, for the account at the address it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignedIn {
    /// Added, or signed in again.
    Working(String),
    /// The account is here and signed in, and Microsoft refused it mail all the same.
    MailRefused {
        address: String,
        reach: GraphReach,
        why: String,
    },
}

impl SignedIn {
    /// The address that signed in.
    pub fn address(&self) -> &str {
        match self {
            SignedIn::Working(address) | SignedIn::MailRefused { address, .. } => address,
        }
    }

    fn of(added: Added) -> SignedIn {
        let address = added.address;
        match added.outcome {
            Outcome::MailRefused { reach, why, .. } => SignedIn::MailRefused {
                address,
                reach,
                why,
            },
            // The password outcomes are never a browser sign-in's.
            Outcome::PasswordStored { .. }
            | Outcome::SendingRefused { .. }
            | Outcome::PasswordMissing { .. }
            | Outcome::SignedIn { .. }
            | Outcome::NeedsClientId { .. } => SignedIn::Working(address),
        }
    }
}

/// A sign-in under way: what it came to, or why there is none. Dropping it cancels the sign-in
/// and frees its listener.
pub type Signing = Pin<Box<dyn Future<Output = Result<SignedIn, SignInError>> + Send>>;

/// How a direct sign-in reaches the world: the program's OAuth clients, the browser, the keyring
/// and the client in the program, a recorder in a test.
pub trait SignInDirectly: Send + Sync + 'static {
    /// The providers an account can be at.
    fn providers(&self) -> Arc<Providers> {
        Arc::default()
    }
    /// Whether an OAuth client for `issuer` is at hand.
    fn has_client(&self, issuer: &OAuthIssuer) -> bool;
    /// Open `issuer`'s page and wait for it: `mode`'s account added or signed in again.
    fn sign_in(&self, issuer: OAuthIssuer, mode: Mode) -> Signing;
}

impl std::fmt::Debug for DirectSignIns {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectSignIns")
    }
}

/// The program's: its OAuth clients, the system browser, the keyring and `client`.
struct Real {
    client: Client,
    needing: Needing,
}

impl SignInDirectly for Real {
    fn providers(&self) -> Arc<Providers> {
        self.client.net().providers()
    }

    fn has_client(&self, issuer: &OAuthIssuer) -> bool {
        self.client.net().has_oauth_client(issuer)
    }

    fn sign_in(&self, issuer: OAuthIssuer, mode: Mode) -> Signing {
        let client = self.client.clone();
        let needing = self.needing.clone();
        Box::pin(async move {
            let net = client.net();
            let signing = net.sign_in(
                issuer,
                mode,
                mail_core::client::SignIn {
                    // Said from the sign-in's own task: this future may be let go of after the
                    // credential came back, by Cancel or another pick.
                    kept: Arc::new(move |account| needing.signed_in(account.clone())),
                    browse: Arc::new(|url: &str| webbrowser::open(url)),
                    wait: WAIT,
                    now: Timestamp::now(),
                },
            );
            survive("the browser sign-in", signing)
                .await
                // A sign-in that panicked is one that never came back.
                .unwrap_or(Err(SignInError::Cancelled))
                .map(SignedIn::of)
        })
    }
}

/// The direct sign-in this window may start: its root's, and none when the root handed none.
/// Never a real one made up here: only the launched program's root has the real one, so a test's
/// window that forgot to hand a recorder reaches nothing.
fn runner() -> Option<DirectSignIns> {
    try_consume_context::<DirectSignIns>()
}

/// The rows of the add menu now. Empty when no direct sign-in can start here, and then "+" opens
/// the window.
pub fn offered() -> Vec<AddRow> {
    match runner() {
        Some(runner) => rows(&runner.0.providers(), &|issuer| runner.0.has_client(issuer)),
        None => Vec::new(),
    }
}

/// What a direct sign-in is doing, for every window.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    /// The browser is open, and the main window waits for it.
    Waiting {
        run: u64,
        issuer: OAuthIssuer,
        mode: Mode,
        join: Join,
    },
    /// It ended: what it came to, or why there is nothing.
    Ended {
        run: u64,
        issuer: OAuthIssuer,
        mode: Mode,
        join: Join,
        outcome: Result<SignedIn, SignInError>,
    },
}

thread_local! {
    /// The one direct sign-in, as every window sees it. Windows share the event loop's thread.
    static PHASE: watch::Sender<Phase> = watch::channel(Phase::Idle).0;
    /// The number of the last sign-in started.
    static RUNS: Cell<u64> = const { Cell::new(0) };
    /// Whether this thread's main window is watching ([`DirectSignInWatch`]), and so whether a
    /// sign-in started here will be run and heard.
    static WATCHED: RefCell<u32> = const { RefCell::new(0) };
}

fn phase_now() -> Phase {
    PHASE.with(|phase| phase.borrow().clone())
}

/// Sign in with `issuer` in the browser: `mode`'s account added, joining the Space `join` names,
/// or signed in again. Call it from an event handler, in any window.
///
/// One at a time: a pick while one waits replaces it, quietly (its page may never come back), and
/// opens the page again. With no client for the issuer, or nothing here to run a direct sign-in,
/// the window opens instead, and says why.
pub fn start(issuer: OAuthIssuer, mode: Mode, join: Join) {
    let ready = runner().is_some_and(|runner| runner.0.has_client(&issuer))
        && WATCHED.with(|watched| *watched.borrow() > 0);
    if !ready {
        super::request(window_ask(&mode, join));
        return;
    }
    let run = RUNS.with(|runs| {
        runs.set(runs.get() + 1);
        runs.get()
    });
    // A sign-in still waiting stops once it is no longer the one waiting (`drive`).
    PHASE.with(|phase| {
        let _ = phase.send_replace(Phase::Waiting {
            run,
            issuer,
            mode,
            join,
        });
    });
}

/// End the waiting sign-in (`run`'s, when named) with `outcome`. A sign-in that has already ended
/// is left as it ended.
fn end_with(run: Option<u64>, outcome: Result<SignedIn, SignInError>) {
    PHASE.with(|phase| {
        let _ = phase.send_if_modified(|now| {
            let Phase::Waiting {
                run: waiting,
                issuer,
                mode,
                join,
                ..
            } = now
            else {
                return false;
            };
            if run.is_some_and(|run| run != *waiting) {
                return false;
            }
            let ended = Phase::Ended {
                run: *waiting,
                issuer: issuer.clone(),
                mode: mode.clone(),
                join: *join,
                outcome,
            };
            *now = ended;
            true
        });
    });
}

/// What the window opens with for `mode`: the Space an account added joins, or the address of
/// an account being signed in again, which joins none.
fn window_ask(mode: &Mode, join: Join) -> Ask {
    match mode {
        Mode::Add => Ask {
            join,
            ..Ask::default()
        },
        Mode::Again { address } => Ask {
            address: Some(address.clone()),
            provider: None,
            join: Join::Nowhere,
        },
    }
}

/// What a toast's button does after a sign-in that did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Retry {
    /// The same direct sign-in again.
    Direct {
        issuer: OAuthIssuer,
        mode: Mode,
        join: Join,
    },
    /// The add-account window, which says what is missing.
    Window(Ask),
}

impl Retry {
    /// The button's words.
    pub fn label(&self) -> &'static str {
        match self {
            Retry::Direct { .. } => mail_ui_model::copy::controls::TRY_AGAIN,
            Retry::Window(_) => "Use Add Account\u{2026}",
        }
    }
}

/// Do what a toast's button offered. Call it from an event handler.
pub fn retry(retry: Retry) {
    match retry {
        Retry::Direct { issuer, mode, join } => start(issuer, mode, join),
        Retry::Window(ask) => super::request(ask),
    }
}

/// What the toast says when a sign-in ends, and what its button offers; nothing for one that was
/// replaced by another or ran out of time, which nothing on screen was waiting for.
pub fn told(
    issuer: OAuthIssuer,
    mode: &Mode,
    join: Join,
    outcome: &Result<SignedIn, SignInError>,
) -> Option<(String, Option<Retry>)> {
    Some(match outcome {
        Err(SignInError::Cancelled | SignInError::TimedOut) => return None,
        Ok(SignedIn::MailRefused {
            address,
            reach,
            why,
        }) => (
            mail_ui_model::copy::toasts::mail_refused(address, *reach, why),
            Some(Retry::Direct {
                issuer,
                mode: Mode::Again {
                    address: address.clone(),
                },
                join,
            }),
        ),
        Ok(SignedIn::Working(address)) => {
            let text = match mode {
                Mode::Add => format!("Added {address}"),
                Mode::Again { .. } => format!("Signed in to {address}"),
            };
            (text, None)
        }
        Err(SignInError::Declined) => ("Sign-in cancelled".to_owned(), None),
        // Nothing to try again here: the window explains what is missing and offers the rest.
        Err(why @ (SignInError::NoClient(_) | SignInError::NotMail(_))) => {
            (why.to_string(), Some(Retry::Window(window_ask(mode, join))))
        }
        Err(why) => (
            why.to_string(),
            Some(Retry::Direct {
                issuer,
                mode: mode.clone(),
                join,
            }),
        ),
    })
}

/// The direct sign-in's phase, as a signal of this window's.
pub fn use_phase() -> Signal<Phase> {
    let mut phase = use_signal(phase_now);
    use_future(move || async move {
        let mut heard = PHASE.with(|phase| phase.subscribe());
        loop {
            let now = heard.borrow_and_update().clone();
            if *phase.peek() != now {
                phase.set(now);
            }
            if heard.changed().await.is_err() {
                return;
            }
        }
    });
    phase
}

/// The main window's side of a direct sign-in: it runs the one that is asked for, and says how
/// it ended. Mounted once, at the main window's root, for as long as the window is open; draws
/// nothing.
#[component]
pub fn DirectSignInWatch(spaces: Signal<Spaces>) -> Element {
    use_hook(|| WATCHED.with(|watched| *watched.borrow_mut() += 1));
    // The sign-in this window runs ends with it. Left waiting, the next window to open would find
    // it and open the browser again.
    let running = use_hook(|| Rc::new(Cell::new(None)));
    use_drop({
        let running = running.clone();
        move || {
            WATCHED.with(|watched| *watched.borrow_mut() -= 1);
            if let Some(run) = running.get() {
                end_with(Some(run), Err(SignInError::Cancelled));
            }
        }
    });
    let phase = use_phase();
    let runner = use_hook(runner);
    // A sign-in that ended before this window opened is not this window's to say.
    let before = use_hook(|| match phase_now() {
        Phase::Ended { run, .. } => run,
        Phase::Idle | Phase::Waiting { .. } => 0,
    });
    let started = use_hook(|| CopyValue::new(before));
    let heard = use_hook(|| CopyValue::new(before));
    use_effect(move || {
        let now = phase();
        match now {
            Phase::Waiting {
                run, issuer, mode, ..
            } if run > *started.peek() => {
                let mut started = started;
                started.set(run);
                running.set(Some(run));
                match runner.clone() {
                    Some(runner) => {
                        spawn(drive(runner, run, issuer, mode));
                    }
                    None => end_with(Some(run), Err(SignInError::NoClient(issuer))),
                }
            }
            Phase::Ended {
                run,
                issuer,
                mode,
                join,
                outcome,
            } if run > *heard.peek() => {
                let mut heard = heard;
                heard.set(run);
                spawn(async move { settle(spaces, issuer, &mode, join, &outcome).await });
            }
            _ => {}
        }
    });
    rsx! {}
}

/// Run sign-in `run` until it ends, or until something else ends it (Cancel).
async fn drive(runner: DirectSignIns, run: u64, issuer: OAuthIssuer, mode: Mode) {
    let signing = runner.0.sign_in(issuer, mode);
    let mut heard = PHASE.with(|phase| phase.subscribe());
    let outcome = tokio::select! {
        outcome = signing => outcome,
        // Ended here (Cancel): whoever ended it said how. Dropping `signing` stops it.
        () = left(&mut heard, run) => return,
    };
    end_with(Some(run), outcome);
}

/// Resolves once sign-in `run` is no longer the one waiting.
async fn left(heard: &mut watch::Receiver<Phase>, run: u64) {
    loop {
        if !matches!(&*heard.borrow_and_update(), Phase::Waiting { run: now, .. } if *now == run) {
            return;
        }
        if heard.changed().await.is_err() {
            return std::future::pending().await;
        }
    }
}

/// Say how sign-in ended, and draw what it added: an account added joins the Space `join` names,
/// if any, and one signed in, new or here already, is tried with what it signed in with. Every
/// window reads it as the client says the store moved.
async fn settle(
    mut spaces: Signal<Spaces>,
    issuer: OAuthIssuer,
    mode: &Mode,
    join: Join,
    outcome: &Result<SignedIn, SignInError>,
) {
    if let Ok(signed) = outcome
        && let Some(account) = super::account_at(signed.address()).await
    {
        if *mode == Mode::Add {
            super::into_scope(&mut spaces, account.clone(), join);
        }
        if let Some(fetching) = try_consume_context::<Fetching>() {
            fetching.signed_in(account);
        }
    }
    if let Some((text, offer)) = told(issuer, mode, join, outcome) {
        let follow = offer.map_or(Follow::Nothing, |again| {
            Follow::Do(Deed::new(again.label(), move |_, _| retry(again.clone())))
        });
        crate::motion::tell(text, follow);
    }
}

/// The add menu, hung from `anchor`, the control that was pressed: every provider mailo offers, and
/// a pick does what it says; an account added joins the Space `join` names.
#[component]
pub fn AddMenu(
    anchor: Option<MountedRef>,
    rows: Vec<AddRow>,
    join: Join,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        Menu::<AddPick> {
            placement: MenuPlacement::default(),
            anchor: crate::menu::anchor_for(anchor, None),
            items: add_menu(&rows, &provider_chip::current()),
            onpick: move |pick: AddPick| {
                picked(pick, join);
                on_close.call(());
            },
            onclose: on_close,
        }
    }
}

/// Do what a row of the add menu says, the account added joining the Space `join` names. Call
/// it from an event handler.
pub fn picked(pick: AddPick, join: Join) {
    match pick {
        AddPick::Redirect(issuer) => start(issuer, Mode::Add, join),
        AddPick::Form(provider) => super::request(Ask {
            provider: Some(provider),
            ..window_ask(&Mode::Add, join)
        }),
        AddPick::List => super::request(window_ask(&Mode::Add, join)),
    }
}

/// The add menu's way in, for a control that adds an account: the menu of providers
/// (`open_menu` is told its rows), or the window where there is none. An account added joins the
/// Space `join` names.
pub fn add_from(join: Join, mut open_menu: impl FnMut(Vec<AddRow>)) {
    let offered = offered();
    if offered.is_empty() {
        picked(AddPick::List, join);
    } else {
        open_menu(offered);
    }
}

/// Sign `address`'s account in again: straight in the browser when its plan signs in with a
/// redirect whose client is at hand, else in the window with the address typed. Call it from an
/// event handler.
pub fn again(address: String) {
    let client = crate::live::client();
    let runner = runner();
    // At the root: the menu this is picked from is gone before the plan is read.
    dioxus::core::spawn_forever(async move {
        let plan = crate::data::account_rows(&client)
            .await
            .into_iter()
            .find(|row| row.address == address)
            .map(|row| row.plan.auth);
        let entry = match (plan, runner) {
            (Some(auth), Some(runner)) => {
                entry_for_plan(&auth, &|issuer| runner.0.has_client(issuer))
            }
            _ => Entry::Window,
        };
        match entry {
            Entry::Redirect(issuer) => start(issuer, Mode::Again { address }, Join::Nowhere),
            Entry::Window => super::open_for(address),
        }
    });
}
