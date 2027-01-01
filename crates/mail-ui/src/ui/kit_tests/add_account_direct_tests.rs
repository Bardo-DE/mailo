//! Adding an account straight in the browser: which entry goes where, the add menu, what the toast
//! says, and the Space menu's Add Account end to end with a sign-in of the test's.

use crate::ui::fixtures::settle_quiet_seen;
use crate::ui::fixtures::{dispatching, empty, rebuild_settled};
use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_core::client::account::SignInError;
use mail_core::client::provider::Provider;
use mail_core::client::provider::icon::Loaded;
use mail_core::client::testing::core::{ClientRegistry, Environment};
use mail_domain::AuthPlan;
use mail_domain::OAuthIssuer;
use mail_domain::providers::Providers;
use mail_logic::account::Mode;
use mail_ui_kit::add_account::direct::{
    AddPick, AddRow, DirectSignIns, Entry, Retry, SignInDirectly, SignedIn, Signing, add_menu,
    entry, entry_for_plan, offered, picked, rows, told,
};
use mail_ui_kit::add_account::{AddAccountWindows, Ask, OpenAddAccount};
use std::sync::{Arc, Mutex};
use ui_components::prelude::{MenuImage, MenuItem};

fn with_clients(clients: &'static [OAuthIssuer]) -> impl Fn(&OAuthIssuer) -> bool {
    move |issuer| clients.contains(issuer)
}

/// Every provider mailo offers, with its issuer's client at hand and without: the ones that sign
/// in with a redirect go straight to the browser when they can, and every other one, or one with
/// no client, is the window.
#[test]
fn each_offered_provider_goes_where_its_sign_in_does() {
    // (provider id, where it goes with a client, where it goes without)
    const CASES: &[(&str, Entry, Entry)] = &[
        (
            "google",
            Entry::Redirect(OAuthIssuer::Google),
            Entry::Window,
        ),
        (
            "microsoft",
            Entry::Redirect(OAuthIssuer::Microsoft),
            Entry::Window,
        ),
        // An app password, a password or servers typed: a form, so the window.
        ("fastmail", Entry::Window, Entry::Window),
        ("icloud", Entry::Window, Entry::Window),
        ("yahoo", Entry::Window, Entry::Window),
        ("gmx", Entry::Window, Entry::Window),
        ("generic-imap", Entry::Window, Entry::Window),
    ];
    let specs: Vec<_> = mail_domain::providers::offered().collect();
    let ids: Vec<String> = specs.iter().map(|spec| spec.id.to_string()).collect();
    let listed: Vec<&str> = CASES.iter().map(|(id, _, _)| *id).collect();
    assert_eq!(
        ids, listed,
        "every offered provider has a row here, in order"
    );
    let every = with_clients(&[OAuthIssuer::Google, OAuthIssuer::Microsoft]);
    let none = with_clients(&[]);
    for (spec, (id, with, without)) in specs.iter().zip(CASES) {
        assert_eq!(entry(spec, &every), *with, "{id} with a client");
        assert_eq!(entry(spec, &none), *without, "{id} without a client");
    }
}

/// Signing an account in again follows the same rule, through the plan it was added with.
#[test]
fn an_account_signs_in_again_where_its_plan_says() {
    let now = jiff::Timestamp::now();
    let gmail = mail_domain::presets::gmail("you@gmail.com", now).plan.auth;
    let outlook = mail_domain::presets::microsoft_for("you@outlook.com", now)
        .plan
        .auth;
    let password = AuthPlan::Password {
        username: mail_domain::Username::SameAsAddress,
        sasl: Vec::new(),
    };
    let every = with_clients(&[OAuthIssuer::Google, OAuthIssuer::Microsoft]);
    let google_only = with_clients(&[OAuthIssuer::Google]);
    // (plan, clients, where it goes)
    type Case<'a> = (
        &'a str,
        &'a AuthPlan,
        &'a dyn Fn(&OAuthIssuer) -> bool,
        Entry,
    );
    let cases: [Case; 4] = [
        (
            "gmail",
            &gmail,
            &every,
            Entry::Redirect(OAuthIssuer::Google),
        ),
        (
            "outlook",
            &outlook,
            &every,
            Entry::Redirect(OAuthIssuer::Microsoft),
        ),
        ("outlook, no client", &outlook, &google_only, Entry::Window),
        ("password", &password, &every, Entry::Window),
    ];
    for (name, plan, clients, expect) in cases {
        assert_eq!(entry_for_plan(plan, clients), expect, "{name}");
    }
}

/// Each row's words and what it asks for.
fn told_rows(rows: &[AddRow]) -> Vec<(&str, AddPick)> {
    rows.iter()
        .map(|row| (row.label.as_str(), row.pick.clone()))
        .collect()
}

fn form(id: &str) -> AddPick {
    AddPick::Form(mail_domain::providers::by_id(id).unwrap().id.clone())
}

/// The menu: every provider offered, by name, each straight to the browser when it can be and to
/// its form otherwise, and any server last.
#[test]
fn the_add_menu_names_every_provider() {
    let google_only = with_clients(&[OAuthIssuer::Google]);
    let offered = rows(&Providers::default(), &google_only);
    assert_eq!(
        told_rows(&offered),
        [
            ("Google", AddPick::Redirect(OAuthIssuer::Google)),
            ("Microsoft", form("microsoft")),
            ("Fastmail", form("fastmail")),
            ("iCloud", form("icloud")),
            ("Yahoo Mail", form("yahoo")),
            ("GMX", form("gmx")),
            ("IMAP or POP3", form("generic-imap")),
        ]
    );
}

/// A provider wears its logo once it is cached and its letter until then; the row for any server
/// has none of its own.
#[test]
fn a_row_wears_its_providers_logo_or_its_letter() {
    let offered = rows(&Providers::default(), &with_clients(&[]));
    let icons = Loaded::default().with(
        Provider::Gmx,
        vec![(32, "data:image/png;base64,iVBORw0KGgo=".to_owned())],
    );
    let worn: Vec<String> = add_menu(&offered, &icons)
        .into_iter()
        .map(|item| match item {
            MenuItem::Item { image, .. } => match image {
                Some(MenuImage::Source(_)) => "logo".to_owned(),
                Some(MenuImage::Avatar(face)) => face.initial.to_string(),
                Some(MenuImage::Icon(_)) => "glyph".to_owned(),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(worn, ["G", "M", "F", "i", "Y", "logo", "glyph"]);
}

/// A provider the person added that signs in in the browser is a row like Google's.
#[test]
fn an_added_provider_with_a_sign_in_page_is_in_the_menu() {
    let row = r#"
        [[provider]]
        id = "home"
        name = "Home Server"
        addresses = ["home.example"]
        imap = { host = "imap.home.example", port = 993, tls = "implicit" }
        smtp = { host = "smtp.home.example", port = 465, tls = "implicit" }
        [provider.oauth]
        authorize = "https://login.home.example/authorize"
        token = "https://login.home.example/token"
        userinfo = "https://login.home.example/userinfo"
        scopes = ["mail"]
        client_id = "mailo-at-home"
    "#;
    let offered = rows(&Providers::with(row).unwrap(), &|_| true);
    let home = offered.iter().find(|row| row.label == "Home Server");
    assert!(
        matches!(home.map(|row| &row.pick), Some(AddPick::Redirect(_))),
        "{offered:?}"
    );
}

/// A sign-in that was made, with nothing refused.
fn you() -> SignedIn {
    SignedIn::Working("you@example.test".to_owned())
}

/// What the toast says at the end, and what its button offers.
#[test]
fn the_toast_says_how_it_ended_in_plain_words() {
    let google = OAuthIssuer::Google;
    let again = Mode::Again {
        address: "you@example.test".to_owned(),
    };
    type Case<'a> = (
        &'a str,
        Mode,
        Result<SignedIn, SignInError>,
        Option<(&'a str, Option<Retry>)>,
    );
    let cases: Vec<Case> = vec![
        (
            "added",
            Mode::Add,
            Ok(you()),
            Some(("Added you@example.test", None)),
        ),
        (
            "signed in again",
            again.clone(),
            Ok(you()),
            Some(("Signed in to you@example.test", None)),
        ),
        (
            "signed in, and refused mail access",
            Mode::Add,
            Ok(SignedIn::MailRefused {
                address: "you@example.test".to_owned(),
                reach: mail_domain::GraphReach::ReadAndSend,
                why: "Consent is required".to_owned(),
            }),
            Some((
                "Signed in to you@example.test, but Microsoft refused mail access. Consent is \
                 required.",
                Some(Retry::Direct {
                    issuer: google.clone(),
                    mode: again.clone(),
                    asker: None,
                }),
            )),
        ),
        (
            "closed in the browser",
            Mode::Add,
            Err(SignInError::Declined),
            Some(("Sign-in cancelled", None)),
        ),
        // Replaced by another pick, or never heard back from: nothing was on screen waiting.
        ("replaced", Mode::Add, Err(SignInError::Cancelled), None),
        ("too long", Mode::Add, Err(SignInError::TimedOut), None),
        (
            "no client",
            again.clone(),
            Err(SignInError::NoClient(google.clone())),
            Some((
                "Mail has no sign-in set up for Google.",
                Some(Retry::Window(Ask {
                    address: Some("you@example.test".to_owned()),
                    provider: None,
                    asker: None,
                })),
            )),
        ),
    ];
    for (name, mode, outcome, want) in cases {
        assert_eq!(
            told(google.clone(), &mode, None, &outcome),
            want.map(|(text, follow)| (text.to_owned(), follow)),
            "{name}"
        );
    }
}

/// A direct sign-in of the test's: it has the clients it is given, records each sign-in asked
/// for and waits until the test ends it.
struct Fake {
    clients: ClientRegistry,
    asked: Mutex<Vec<(OAuthIssuer, Mode)>>,
    end: Mutex<Option<tokio::sync::oneshot::Sender<Result<SignedIn, SignInError>>>>,
}

impl Fake {
    fn with(clients: ClientRegistry) -> Fake {
        Fake {
            clients,
            asked: Mutex::default(),
            end: Mutex::default(),
        }
    }
}

impl SignInDirectly for Fake {
    fn has_client(&self, issuer: &OAuthIssuer) -> bool {
        mail_core::client::testing::core::account::oauth_client(
            issuer,
            &Environment::default(),
            &self.clients,
        )
        .is_some()
    }

    fn sign_in(&self, issuer: OAuthIssuer, mode: Mode) -> Signing {
        self.asked.lock().unwrap().push((issuer, mode));
        let (end, ended) = tokio::sync::oneshot::channel();
        *self.end.lock().unwrap() = Some(end);
        Box::pin(async move { ended.await.unwrap_or(Err(SignInError::Cancelled)) })
    }
}

/// Keep `address` as a Google account, as the sign-in's add does (here with no sign-in to keep).
async fn keep_account(store: &mail_core::client::testing::Store, address: &str) {
    let now = jiff::Timestamp::now();
    let preset = mail_domain::presets::gmail(address, now);
    mail_core::client::testing::core::account::add_with_password(
        store,
        address,
        Some(&mail_logic::account::Setup::Discovered(Box::new(preset))),
        false,
        false,
        now,
        mail_core::client::testing::core::account::Credentials {
            password: None,
            saved: &ClientRegistry::default(),
            secrets: &mail_core::client::Vault::in_memory(),
            environment: &Environment::default(),
            on_url: &|_| {},
            signed: None,
        },
    )
    .await
    .expect("the account is kept");
}

/// What asked for the add-account window.
#[derive(Clone, Default)]
struct Windows(Arc<Mutex<Vec<Ask>>>);

impl OpenAddAccount for Windows {
    fn open(&self, ask: Ask) {
        self.0.lock().unwrap().push(ask);
    }
}

/// The Space menu's Add Account, as the window offers it now: its rows' words and what each
/// asks for.
fn add_rows(dom: &VirtualDom) -> Vec<(String, AddPick)> {
    dom.in_scope(ScopeId::APP, offered)
        .into_iter()
        .map(|row| (row.label, row.pick))
        .collect()
}

/// Pick the Add Account row named `name`, as the Space's menu does.
fn pick_add(dom: &VirtualDom, name: &str) {
    let rows = add_rows(dom);
    let pick = rows
        .iter()
        .find(|(title, _)| title == name)
        .map(|(_, pick)| pick.clone())
        .unwrap_or_else(|| panic!("no Add Account row is named {name:?}: {rows:?}"));
    dom.in_scope(ScopeId::APP, || picked(pick, None));
}

#[tokio::test]
async fn google_from_the_space_menu_signs_in_in_the_browser_with_no_window() {
    dispatching();
    let (store, _dir) = empty().await;
    let fake = Arc::new(Fake::with(mail_core::client::testing::fake_clients_for(&[
        OAuthIssuer::Google,
    ])));
    let windows = Windows::default();
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(DirectSignIns(fake.clone()))
        .with_root_context(AddAccountWindows(Arc::new(windows.clone())));
    let _ = rebuild_settled(&mut dom).await;
    settle_quiet_seen(&mut dom).await;

    pick_add(&dom, "Google");
    settle_quiet_seen(&mut dom).await;

    // The page is asked for once and no window is; nothing is drawn while it waits.
    assert_eq!(
        *fake.asked.lock().unwrap(),
        [(OAuthIssuer::Google, Mode::Add)]
    );
    assert!(
        windows.0.lock().unwrap().is_empty(),
        "a window was asked for"
    );
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains("Signing in with"),
        "a row waits for the browser: {page}"
    );

    // A second pick while it waits (the first page never came back) starts it afresh, and the
    // one it replaced ends without a word.
    dom.in_scope(ScopeId::APP, || {
        mail_ui_kit::add_account::direct::start(OAuthIssuer::Google, Mode::Add, None)
    });
    settle_quiet_seen(&mut dom).await;
    assert_eq!(
        *fake.asked.lock().unwrap(),
        [
            (OAuthIssuer::Google, Mode::Add),
            (OAuthIssuer::Google, Mode::Add)
        ],
        "the page was not opened again"
    );
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains("Sign-in cancelled"),
        "the replaced sign-in said so: {page}"
    );

    // The browser comes back: the account is in the store and the toast says so.
    keep_account(&store, "you@example.test").await;
    let end = fake.end.lock().unwrap().take().expect("the sign-in waits");
    end.send(Ok(you())).unwrap();
    let mut page = String::new();
    for _ in 0..10 {
        settle_quiet_seen(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains("Added you@example.test") {
            break;
        }
    }
    assert!(page.contains("Added you@example.test"), "no toast: {page}");
    assert!(
        windows.0.lock().unwrap().is_empty(),
        "a window was asked for"
    );
}

/// Closing the window ends the sign-in it was running: the next window does not find it waiting
/// and open the browser by itself.
#[tokio::test]
async fn closing_the_window_ends_its_sign_in() {
    dispatching();
    let (store, _dir) = empty().await;
    let fake = Arc::new(Fake::with(mail_core::client::testing::fake_clients_for(&[
        OAuthIssuer::Google,
    ])));
    let window = || {
        VirtualDom::new(crate::ui::app::App)
            .with_root_context(crate::ui::fixtures::client(&store))
            .with_root_context(DirectSignIns(fake.clone()))
            .with_root_context(AddAccountWindows(Arc::new(Windows::default())))
    };
    let mut dom = window();
    let _ = rebuild_settled(&mut dom).await;
    pick_add(&dom, "Google");
    settle_quiet_seen(&mut dom).await;
    drop(dom);

    let mut next = window();
    let _ = rebuild_settled(&mut next).await;
    settle_quiet_seen(&mut next).await;
    assert_eq!(
        fake.asked.lock().unwrap().len(),
        1,
        "it was asked for again"
    );
}

/// The page once a Google account added in the browser is told: asked for by the Space on screen,
/// or from outside the Spaces.
async fn added_by(asked_from: From) -> String {
    dispatching();
    let (store, _dir) = empty().await;
    let fake = Arc::new(Fake::with(mail_core::client::testing::fake_clients_for(&[
        OAuthIssuer::Google,
    ])));
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(DirectSignIns(fake.clone()))
        .with_root_context(AddAccountWindows(Arc::new(Windows::default())));
    let _ = rebuild_settled(&mut dom).await;
    settle_quiet_seen(&mut dom).await;
    dom.in_scope(crate::ui::fixtures::opened(), || {
        let asker = match asked_from {
            From::Space => Some(consume_context::<mail_ui_kit::space::Handle>().asker()),
            From::Outside => None,
        };
        mail_ui_kit::add_account::direct::start(OAuthIssuer::Google, Mode::Add, asker)
    });
    settle_quiet_seen(&mut dom).await;
    keep_account(&store, "you@example.test").await;
    let end = fake.end.lock().unwrap().take().expect("the sign-in waits");
    end.send(Ok(you())).unwrap();
    let mut page = String::new();
    for _ in 0..10 {
        settle_quiet_seen(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains("Added you@example.test") {
            break;
        }
    }
    assert!(page.contains("Added you@example.test"), "no toast: {page}");
    page
}

/// Where a sign-in was asked for.
enum From {
    Space,
    Outside,
}

/// An account goes to the Space that asked for it. One added from outside the Spaces (Settings)
/// has none to go to, and is added all the same.
#[tokio::test]
async fn an_account_goes_to_the_space_that_asked_for_it_or_none() {
    let tile = "aria-label=\"you@example.test\"";
    let here = added_by(From::Space).await;
    assert!(here.contains(tile), "not in the Space on screen: {here}");
    let nowhere = added_by(From::Outside).await;
    assert!(!nowhere.contains(tile), "put in a Space: {nowhere}");
}

#[tokio::test]
async fn a_provider_that_needs_a_form_and_one_without_a_client_open_the_window() {
    dispatching();
    let (store, _dir) = empty().await;
    let fake = Arc::new(Fake::with(mail_core::client::testing::fake_clients_for(&[
        OAuthIssuer::Google,
    ])));
    let windows = Windows::default();
    let mut dom = VirtualDom::new(crate::ui::app::App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(DirectSignIns(fake.clone()))
        .with_root_context(AddAccountWindows(Arc::new(windows.clone())));
    let _ = rebuild_settled(&mut dom).await;
    settle_quiet_seen(&mut dom).await;
    pick_add(&dom, "iCloud");
    settle_quiet_seen(&mut dom).await;
    let icloud = mail_domain::providers::by_id("icloud").map(|row| row.id.clone());
    assert_eq!(
        *windows.0.lock().unwrap(),
        [Ask {
            provider: icloud,
            ..Ask::default()
        }],
        "iCloud opens the window at its own form"
    );

    // Microsoft has no client here: no page, the window instead, which says why.
    dom.in_scope(ScopeId::APP, || {
        mail_ui_kit::add_account::direct::start(OAuthIssuer::Microsoft, Mode::Add, None);
    });
    settle_quiet_seen(&mut dom).await;
    assert!(fake.asked.lock().unwrap().is_empty(), "a page was opened");
    assert_eq!(
        windows.0.lock().unwrap().len(),
        2,
        "no window for Microsoft"
    );
}

/// A window whose root was not handed the program's sign-in (every test's, unless it hands a
/// recorder) offers no provider by name and has nothing to sign in with: Add Account and a sign-in again
/// open the add-account window, and nothing reaches a browser or an issuer.
#[tokio::test]
async fn a_root_without_the_programs_sign_in_offers_no_redirect_and_reaches_nothing() {
    dispatching();
    // (root, whether it hands a recorder for the add-account window)
    const CASES: &[(&str, bool)] = &[
        ("the main window, its store alone", false),
        ("the main window, with a recorder for the window", true),
    ];
    for (name, recorded) in CASES {
        let (store, _dir) = empty().await;
        let windows = Windows::default();
        let mut dom = VirtualDom::new(crate::ui::app::App)
            .with_root_context(crate::ui::fixtures::client(&store));
        if *recorded {
            dom = dom.with_root_context(AddAccountWindows(Arc::new(windows.clone())));
        }
        let _ = rebuild_settled(&mut dom).await;
        settle_quiet_seen(&mut dom).await;
        let offered = dom.in_scope(ScopeId::APP, offered);
        assert!(offered.is_empty(), "{name}: offered {offered:?}");
        // The keys' seams too: no lookup and no keyring of the user's.
        let looking = dom.in_scope(ScopeId::APP, || {
            let seams = mail_ui_kit::pgp::seams();
            (seams.lookup)(mail_ui_kit::live::client(), "ada@example.test".to_owned())
        });
        assert!(looking.await.is_err(), "{name}: a lookup was made");
        if !*recorded {
            continue;
        }
        // Add Account is the window, with no menu, and so is a sign-in asked for by name.
        dom.in_scope(ScopeId::APP, || picked(AddPick::List, None));
        settle_quiet_seen(&mut dom).await;
        dom.in_scope(ScopeId::APP, || {
            mail_ui_kit::add_account::direct::start(OAuthIssuer::Google, Mode::Add, None);
        });
        settle_quiet_seen(&mut dom).await;
        assert_eq!(
            *windows.0.lock().unwrap(),
            [Ask::default(), Ask::default()],
            "{name}: Add Account and Google each open the window"
        );
    }
}
