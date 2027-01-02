//! The Settings window, over the reference fixture and a temporary config directory: ⌘, and the
//! foot menu ask for it, ⌘K's entries ask for it on their page, each schema key is a row whose control
//! writes `settings.toml`, and every page draws in the window. The Account page
//! is `account`'s (`account/tests.rs`).

use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, Work, chord, click, dispatching, drain_seen, rebuild_into,
    settle_quiet_seen, work,
};
use crate::ui::settings::settings_root;
use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_ui_kit::settings_at::{OpenSettings, SettingsAt, SettingsWindows};
use mail_ui_kit::view::PageId;
use mail_ui_model::settings::{BrandLogos, LoadRemoteImages, MailSettings, Spelling};
use std::sync::{Arc, Mutex};

/// What the renders drew until the dom was quiet: the effects a render queued, then the reads and
/// writes that landed from tasks. The pages fill from resources, so a test looks after this and
/// not after the first render.
pub(in crate::ui) async fn settled(dom: &mut VirtualDom) -> Seen {
    drain_seen(dom).merge(settle_quiet_seen(dom).await)
}

/// The Settings window over `built`, on `page`.
pub(in crate::ui) async fn opened_on(built: &Work, page: PageId) -> (VirtualDom, Seen) {
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone());
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    if page == PageId::GENERAL {
        return (dom, seen);
    }
    let label = page_of(page).name();
    let seen = click(&mut dom, seen.one("aria-label", label)).merge(settled(&mut dom).await);
    (dom, seen)
}

/// The last drawn of `account`'s tiles, over whatever page `seen` came to.
pub(in crate::ui) fn tile(seen: &Seen, account: &str) -> dioxus::core::ElementId {
    *seen
        .all("aria-label", account)
        .last()
        .unwrap_or_else(|| panic!("no tile for {account}"))
}

/// The Settings window over `built`, asked onto `page`, with all it has drawn.
async fn asked_onto(built: &Work, page: PageId) -> (VirtualDom, Seen) {
    dispatching();
    let asked = mail_ui_kit::settings_at::SettingsAsked::default();
    asked.ask(SettingsAt::Page(page));
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked);
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    (dom, seen)
}

/// The page `id` names.
fn page_of(id: PageId) -> &'static dyn crate::settings::window::page::Page {
    crate::settings::window::PAGES
        .iter()
        .copied()
        .find(|page| page.id() == id)
        .unwrap_or_else(|| panic!("{id:?} is not in PAGES"))
}

/// The Settings window over `built`, on Privacy's trusted senders, pushed from their row.
async fn trusted_senders(built: &Work) -> (VirtualDom, Seen) {
    let (mut dom, seen) = opened_on(built, PageId::PRIVACY).await;
    let seen =
        click(&mut dom, seen.one("id", "privacy-pane-open-trusted")).merge(settled(&mut dom).await);
    (dom, seen)
}

/// What `settings.toml` in the fixture's config directory holds now.
fn stored(built: &Work) -> MailSettings {
    mail_ui_model::settings::load(&mail_ui_model::settings::SettingsFile::in_dir(
        &built.dirs.config,
    ))
}

/// The windows the main window asked for, each with where it asked it to be.
#[derive(Default)]
pub(in crate::ui) struct Asked(Mutex<Vec<Option<SettingsAt>>>);

impl Asked {
    /// Every ask so far, in order.
    pub(in crate::ui) fn asks(&self) -> Vec<Option<SettingsAt>> {
        self.0.lock().map(|asks| asks.clone()).unwrap_or_default()
    }
}

impl OpenSettings for Asked {
    fn open(&self, at: Option<SettingsAt>) {
        if let Ok(mut asks) = self.0.lock() {
            asks.push(at);
        }
    }
}

/// The main window over `built`, its Settings window a recorder.
async fn main_window(built: &Work) -> (VirtualDom, Seen, Arc<Asked>) {
    dispatching();
    let asked = Arc::new(Asked::default());
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(SettingsWindows(asked.clone()));
    let seen = crate::ui::fixtures::rebuild_settled(&mut dom).await;
    (dom, seen, asked)
}

#[tokio::test]
async fn command_comma_and_the_foot_menu_ask_for_the_settings_window() {
    let built = work().await;
    let (mut dom, seen, asked) = main_window(&built).await;
    let _ = chord(
        &mut dom,
        ",",
        crate::ui::fixtures::PRIMARY,
        dioxus::core::ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    assert_eq!(asked.asks(), [None], "⌘, asked for nothing");
    let opened = click(
        &mut dom,
        seen.one("aria-label", mail_ui_model::copy::aria::SIDEBAR_MENU),
    );
    let opened = crate::ui::fixtures::settle(&mut dom, opened);
    crate::ui::fixtures::pick_named(&mut dom, &opened, mail_ui_model::copy::menus::SETTINGS).await;
    assert_eq!(
        asked.asks(),
        [None, None],
        "the menu's Settings asked for nothing"
    );
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains("data-page=\"General\""),
        "Settings was drawn in the main window: {page}"
    );
}

/// Every key of the schema is a row of one page, but those left on purpose: among them the trusted
/// senders and the muted accounts, lists drawn by rows of their own. No key is on two pages.
#[test]
fn every_schema_key_is_on_one_page_or_left_to_detent_on_purpose() {
    let named: Vec<&str> = crate::settings::window::PAGES
        .iter()
        .flat_map(|page| page.sections().iter())
        .flat_map(|section| section.lines.iter())
        .filter_map(|line| match line {
            crate::settings::window::pages::Line::Key(path)
            | crate::settings::window::pages::Line::Folder(path)
            | crate::settings::window::pages::Line::Accent(path)
            | crate::settings::window::pages::Line::TextSize(path)
            | crate::settings::window::pages::Line::Spelling(path)
            | crate::settings::window::pages::Line::Address(path) => Some(*path),
            crate::settings::window::pages::Line::TrustedSenders
            | crate::settings::window::pages::Line::BlockedSenders
            | crate::settings::window::pages::Line::DefaultMail
            | crate::settings::window::pages::Line::Vips
            | crate::settings::window::pages::Line::RelayKey
            | crate::settings::window::pages::Line::OtherKeys
            | crate::settings::window::pages::Line::SendFrom
            | crate::settings::window::pages::Line::Calendar => None,
        })
        .collect();
    let left = [
        "reading.trusted_image_senders",
        "reading.senders_not_warned",
        "notifications.muted_accounts",
        "calendar.default",
        "compose.send_from",
    ];
    for key in mail_ui_model::settings::schema().key {
        let path = key.path.0.as_str();
        let times = named.iter().filter(|named| **named == path).count();
        assert!(
            times == usize::from(!left.contains(&path)),
            "{path} is named on {times} pages"
        );
    }
    for path in named {
        assert!(
            mail_ui_model::settings::schema()
                .key
                .iter()
                .any(|key| key.path.0 == path),
            "a page names {path}, which the schema has not"
        );
    }
}

/// A self-signed certificate made for the tests, standing for a mark authority's root: with it
/// as the person's `bimi-roots.pem`, Viewing draws Brand logos.
const TEST_ROOT: &str = "\
-----BEGIN CERTIFICATE-----\n\
MIIBlTCCATugAwIBAgIUOCT2Am6KdTnXYfCTneIau0XndmYwCgYIKoZIzj0EAwIw\n\
HzEdMBsGA1UEAwwUbWFpbG8gdGVzdCBtYXJrIHJvb3QwIBcNMjYxMjI4MTg0OTQz\n\
WhgPMjEyNjEyMDQxODQ5NDNaMB8xHTAbBgNVBAMMFG1haWxvIHRlc3QgbWFyayBy\n\
b290MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAE2Snj8EpcUC5PbAF9KpqQppXU\n\
R5ZM4gdyoM5H77fzpSzOyLsa3gKCUbryWsMdN727Jm5qHd1aVYleMvk9EX4nzaNT\n\
MFEwHQYDVR0OBBYEFE8/ToyzBBeFSm5chYmxHn21qGZcMB8GA1UdIwQYMBaAFE8/\n\
ToyzBBeFSm5chYmxHn21qGZcMA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0EAwID\n\
SAAwRQIgZZVtpNkHG+DGL9ZnWaMh/MzIR/YCCCfxg9d2ES1spX0CIQCtB6XNa27i\n\
QthdHE5qSK1M5Cw4q28bwV6pskRzkjKZXQ==\n\
-----END CERTIFICATE-----\n\
";

/// Brand logos is drawn only where there is a root to check a logo against.
#[tokio::test]
async fn brand_logos_is_drawn_only_with_a_root_to_check_against() {
    let built = work().await;
    let (dom, _) = opened_on(&built, PageId::VIEWING).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Prefer plain text"),
        "Viewing is drawn: {page}"
    );
    assert!(!page.contains("Brand logos"), "{page}");

    std::fs::write(built.dirs.config.join("bimi-roots.pem"), TEST_ROOT).expect("the roots");
    let (dom, _) = opened_on(&built, PageId::VIEWING).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("Brand logos"), "{page}");
}

/// The pages' controls each write `settings.toml`: two switches, on the pages that hold them.
#[tokio::test]
async fn page_controls_write_settings_toml() {
    let built = work().await;
    std::fs::write(built.dirs.config.join("bimi-roots.pem"), TEST_ROOT).expect("the roots");
    let (mut dom, seen) = opened_on(&built, PageId::VIEWING).await;
    assert_eq!(
        stored(&built).reading.brand_logos,
        BrandLogos::Off,
        "before: brand logos"
    );
    // A row and its switch both carry the key's label: the switch is the checkable one in it.
    click(
        &mut dom,
        seen.after("aria-label", "Brand logos", "aria-checked")[0],
    );
    assert_eq!(
        stored(&built).reading.brand_logos,
        BrandLogos::On,
        "the brand logos switch"
    );
    let (mut dom, seen) = opened_on(&built, PageId::COMPOSING).await;
    click(
        &mut dom,
        seen.after("aria-label", "Check spelling", "aria-checked")[0],
    );
    assert_eq!(
        stored(&built).compose.spelling,
        Spelling::Off,
        "the check spelling switch"
    );
}

/// A login item that records what it is asked, and refuses when told to.
#[derive(Default)]
struct LoginRecorder {
    asked: Mutex<Vec<&'static str>>,
    refuse: bool,
}

impl LoginRecorder {
    fn asked(&self) -> Vec<&'static str> {
        self.asked
            .lock()
            .map(|asked| asked.clone())
            .unwrap_or_default()
    }
}

impl mail_os::login_item::LoginItem for LoginRecorder {
    fn register(&self) -> Result<mail_os::login_item::Registered, String> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push("register");
        }
        if self.refuse {
            Err("Operation not permitted".to_owned())
        } else {
            Ok(mail_os::login_item::Registered::Done)
        }
    }

    fn unregister(&self) -> Result<(), String> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push("unregister");
        }
        Ok(())
    }
}

/// The Settings window over `built` on General, its login item `item`.
async fn general_with_login(built: &Work, item: Arc<LoginRecorder>) -> (VirtualDom, Seen) {
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(mail_os::login_item::LoginItems(item));
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    (dom, seen)
}

/// "Check for mail when quit" is off until it is turned on, and each turn of its switch is
/// handed to the login item: on registers `mailo watch` at login, off unregisters it.
#[tokio::test]
async fn check_for_mail_when_quit_registers_and_unregisters_the_login_item() {
    use mail_ui_model::settings::WhileQuit;
    let built = work().await;
    let item = Arc::new(LoginRecorder::default());
    let (mut dom, seen) = general_with_login(&built, item.clone()).await;
    assert_eq!(
        stored(&built).sync.while_quit,
        WhileQuit::Off,
        "off as it ships"
    );
    let switch = seen.after("aria-label", "Check for mail when quit", "aria-checked")[0];
    click(&mut dom, switch);
    assert_eq!(stored(&built).sync.while_quit, WhileQuit::On);
    // The login item is asked off the thread that draws, so it is asked once the window settles.
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    assert_eq!(item.asked(), ["register"]);
    click(&mut dom, switch);
    assert_eq!(stored(&built).sync.while_quit, WhileQuit::Off);
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    assert_eq!(item.asked(), ["register", "unregister"]);
}

/// A login item the system would not keep turns the switch off again, and says why.
#[tokio::test]
async fn a_login_item_the_system_refuses_leaves_the_switch_off_and_says_so() {
    use mail_ui_model::settings::WhileQuit;
    let built = work().await;
    let item = Arc::new(LoginRecorder {
        refuse: true,
        ..LoginRecorder::default()
    });
    let (mut dom, seen) = general_with_login(&built, item.clone()).await;
    let switch = seen.after("aria-label", "Check for mail when quit", "aria-checked")[0];
    click(&mut dom, switch);
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    assert_eq!(item.asked(), ["register"]);
    assert_eq!(stored(&built).sync.while_quit, WhileQuit::Off);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(mail_ui_model::copy::titles::LOGIN_ITEM_NOT_CHANGED)
            && page.contains("Operation not permitted"),
        "{page}"
    );
}

/// A window with no login item (Linux's, where the installed unit checks mail whatever a switch
/// says, and a window the launch did not make) draws no "Check for mail when quit" at all.
#[tokio::test]
async fn without_a_login_item_there_is_no_switch() {
    let built = work().await;
    let (dom, _) = opened_on(&built, PageId::GENERAL).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("Also search on the server"),
        "General is drawn: {page}"
    );
    assert!(!page.contains("Check for mail when quit"), "{page}");
}

/// Each page, by the sidebar's row, and a line only that page draws.
const PAGES: &[(PageId, &str)] = &[
    (PageId::ACCOUNT, "Remove Account"),
    (PageId::SIGNATURES, "id=\"signatures-pane\""),
    (PageId::RULES, "id=\"rules-pane-new\""),
    (PageId::VACATION, "id=\"vacation-pane\""),
    (PageId::GENERAL, "Also search on the server"),
    (PageId::CONTACTS, "id=\"contacts-pane-new\""),
    (PageId::SPACES, mail_ui_model::copy::controls::NEW_SPACE_ROW),
    (PageId::PROFILES, "id=\"profiles-pane\""),
    (PageId::COMPOSING, "Check spelling"),
    (PageId::VIEWING, "Prefer plain text"),
    (PageId::NOTIFICATIONS, "aria-label=\"Notifications\""),
    (PageId::PRIVACY, "Load remote images"),
    (PageId::JUNK_MAIL, "Filter junk mail"),
    (PageId::KEYBOARD, "Change the key for"),
];

#[tokio::test]
async fn every_page_is_drawn_in_the_window_from_its_sidebar_row() {
    let built = work().await;
    assert_eq!(
        PAGES.iter().map(|(page, _)| *page).collect::<Vec<_>>(),
        crate::settings::window::PAGES
            .iter()
            .map(|page| page.id())
            .collect::<Vec<_>>(),
        "a page has no case here"
    );
    for (page, drawn) in PAGES {
        let (dom, _seen) = opened_on(&built, *page).await;
        let markup = dioxus_ssr::render(&dom);
        assert!(
            markup.contains(&format!("data-page=\"{}\"", page_of(*page).name())),
            "{page:?} is not the page shown: {markup}"
        );
        assert!(
            markup.contains(drawn),
            "{page:?} drew no {drawn:?}: {markup}"
        );
    }
}

/// The accounts with a server, as the fixture has them.
async fn served(built: &Work) -> Vec<mail_ui_kit::data::AccountRow> {
    mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .filter(|row| !row.is_local())
        .collect()
}

/// The name under the tiles: the account the per-account pages are of.
fn named(page: &str) -> &str {
    page.split("class=\"account-picked\"")
        .nth(1)
        .and_then(|rest| rest.split_once('>'))
        .and_then(|(_, rest)| rest.split_once('<'))
        .map_or("", |(name, _)| name)
}

/// Whether the tiles stand back, as they do on a page of mailo's as a whole.
fn dimmed(page: &str) -> bool {
    page.split("aria-label=\"Accounts\"")
        .nth(1)
        .and_then(|rest| rest.split_once('>'))
        .is_some_and(|(tag, _)| tag.contains("data-dimmed"))
}

/// Every page is listed whatever is shown. A page of an account's opens on the first account,
/// says which it is, and turns to another by its tile; the account pressed stays from page to page.
/// On a page of mailo's the tiles stand back.
#[tokio::test]
async fn a_tile_turns_an_account_s_page_to_its_account_and_stands_back_on_mailo_s() {
    use crate::settings::window::page::Covers;
    let built = work().await;
    let rows = served(&built).await;
    let (first, other) = (rows[0].shown(), rows[1].shown());
    for page in crate::settings::window::PAGES {
        let (mut dom, seen) = asked_onto(&built, page.id()).await;
        let markup = dioxus_ssr::render(&dom);
        for listed in crate::settings::window::PAGES {
            assert!(
                markup.contains(&format!("aria-label=\"{}\"", listed.name())),
                "{} is not listed on {}",
                listed.name(),
                page.name()
            );
        }
        let whole = page.covers() == Covers::Mailo;
        assert_eq!(dimmed(&markup), whole, "{}: {markup}", page.name());
        assert_eq!(named(&markup), first, "{}", page.name());

        let _ = click(&mut dom, tile(&seen, &other)).merge(settled(&mut dom).await);
        let markup = dioxus_ssr::render(&dom);
        assert_eq!(named(&markup), other, "{}", page.name());
        assert!(!dimmed(&markup), "{}: {markup}", page.name());
        // From a page of mailo's, a tile opens its account's own page.
        let turned = if whole { "Account" } else { page.name() };
        assert!(
            markup.contains(&format!("data-page=\"{turned}\"")),
            "{}: not turned to {turned}: {markup}",
            page.name()
        );
        let row = seen.one("aria-label", mail_ui_model::copy::titles::RULES);
        let _ = click(&mut dom, row).merge(settled(&mut dom).await);
        assert_eq!(named(&dioxus_ssr::render(&dom)), other, "{}", page.name());
    }
}

/// A rule's page being written stays through a press on its own account's tile, and is closed
/// when that account goes: what was typed for one account is never kept on another.
#[tokio::test]
async fn a_rule_s_page_stays_for_its_account_and_goes_with_it() {
    let built = work().await;
    let rows = served(&built).await;
    let first = rows[0].shown();
    let (mut dom, seen) = asked_onto(&built, PageId::RULES).await;
    let new = seen.one("id", "rules-pane-new");
    let seen = seen
        .merge(click(&mut dom, new))
        .merge(settled(&mut dom).await);
    let open = |dom: &VirtualDom| dioxus_ssr::render(dom).contains("id=\"rules-pane-back-detail\"");
    assert!(open(&dom), "{}", dioxus_ssr::render(&dom));

    let own = tile(&seen, &first);
    let mut seen = seen
        .merge(click(&mut dom, own))
        .merge(settled(&mut dom).await);
    assert!(open(&dom), "the tile of its own account closed it");

    crate::ui::fixtures::client(&built.store)
        .net()
        .remove_account(rows[0].id.clone())
        .await
        .unwrap_or_else(|why| panic!("{why:?}"));
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(80),
        std::time::Duration::from_secs(10),
        |dom| named(&dioxus_ssr::render(dom)) == rows[1].shown() && !open(dom),
    )
    .await;
    let page = dioxus_ssr::render(&dom);
    assert_eq!(named(&page), rows[1].shown());
    assert!(!open(&dom), "a rule's page is left open: {page}");
}

/// With no account a page of an account's says so beside an Add Account….
#[tokio::test]
async fn a_per_account_page_with_no_account_offers_to_add_one() {
    let (store, _dir) = crate::ui::fixtures::empty().await;
    dispatching();
    for page in crate::settings::window::PAGES {
        if page.covers() == crate::settings::window::page::Covers::Mailo {
            continue;
        }
        let asked = mail_ui_kit::settings_at::SettingsAsked::default();
        asked.ask(mail_ui_kit::settings_at::SettingsAt::Page(page.id()));
        let mut dom = VirtualDom::new(settings_root)
            .with_root_context(crate::ui::fixtures::client(&store))
            .with_root_context(asked);
        let _ = rebuild_into(&mut dom).merge(settled(&mut dom).await);
        let markup = dioxus_ssr::render(&dom);
        assert!(
            markup.contains(mail_ui_model::copy::empty::ADD_AN_ACCOUNT_FIRST),
            "{}: {markup}",
            page.name()
        );
    }
}

#[tokio::test]
async fn each_trusted_sender_is_a_row_whose_remove_stops_its_images() {
    let built = work().await;
    let mut settings = MailSettings::default();
    settings.reading.remote_images = LoadRemoteImages::Trusted;
    settings.reading.trusted_image_senders = vec![
        "news@example.test".to_owned(),
        "bob@example.test".to_owned(),
    ];
    mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config)
        .save(&settings)
        .unwrap_or_else(|why| panic!("{why:?}"));
    let (mut dom, seen) = trusted_senders(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("news@example.test"), "{page}");
    assert!(
        !page.contains("[\"news@example.test\""),
        "the list is drawn as its raw value too: {page}"
    );
    click(
        &mut dom,
        seen.one(
            "aria-label",
            &mail_ui_model::copy::aria::stop_loading_images("news@example.test"),
        ),
    );
    assert_eq!(
        stored(&built).reading.trusted_image_senders,
        ["bob@example.test"]
    );
}

#[tokio::test]
async fn trusting_senders_with_none_yet_says_there_are_none() {
    let built = work().await;
    let mut settings = MailSettings::default();
    settings.reading.remote_images = LoadRemoteImages::Trusted;
    mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config)
        .save(&settings)
        .unwrap_or_else(|why| panic!("{why:?}"));
    let (dom, _) = trusted_senders(&built).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(mail_ui_model::copy::empty::NO_TRUSTED_SENDERS),
        "{page}"
    );
}

/// Viewing's folder row: Choose… writes the folder the dialog answered as the one Save writes
/// into, and Use Downloads puts the default back. The dialog is the test's: no real one opens.
#[tokio::test]
async fn choose_sets_the_downloads_folder_and_use_downloads_clears_it() {
    use mail_ui_kit::pick::{Ask, Dialogs};
    let built = work().await;
    let folder = tempfile::tempdir().unwrap_or_else(|why| panic!("a temp dir: {why}"));
    let (dialogs, asked) = Dialogs::answering(vec![folder.path().to_path_buf()]);
    let (mut dom, seen) = opened_on(&built, PageId::VIEWING).await;
    dom.provide_root_context(dialogs);
    assert_eq!(stored(&built).attachments.downloads_folder, "", "before");

    let mut seen = click(
        &mut dom,
        seen.one("id", crate::settings::window::pages::CHOOSE_FOLDER_ID),
    );
    let wanted = folder.path().display().to_string();
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        std::time::Duration::from_millis(150),
        std::time::Duration::from_secs(10),
        |_| stored(&built).attachments.downloads_folder == wanted,
    )
    .await;
    assert_eq!(
        asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(ask, _)| *ask)
            .collect::<Vec<_>>(),
        [Ask::Folder]
    );
    let seen = seen.merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(&wanted),
        "the row does not show the folder: {page}"
    );

    click(
        &mut dom,
        seen.one("id", crate::settings::window::pages::USE_DOWNLOADS_ID),
    );
    assert_eq!(
        stored(&built).attachments.downloads_folder,
        "",
        "after Use Downloads"
    );
}

/// The addresses of the VIPs the store holds.
async fn held(client: &mail_core::client::Client) -> Vec<String> {
    client
        .query()
        .listed_vips()
        .await
        .unwrap_or_else(|why| panic!("the VIPs could not be read: {why:?}"))
        .into_iter()
        .map(|vip| vip.address)
        .collect()
}

/// Render until the store holds exactly `want` as VIPs, for at most `bound` of the machine's own
/// time.
async fn until_held(
    dom: &mut VirtualDom,
    seen: &mut Seen,
    client: &mail_core::client::Client,
    want: &[&str],
    bound: std::time::Duration,
) {
    let started = std::time::Instant::now();
    while held(client).await != want {
        assert!(
            started.elapsed() < bound,
            "the store did not come to hold {want:?} within {bound:?}"
        );
        crate::ui::fixtures::settle_for(dom, seen, std::time::Duration::from_millis(100)).await;
    }
}

/// Notifications › VIPs: a person pinned in a Space is offered until added, a VIP is a row whose Remove
/// takes the mark off, and the store is what both write.
#[tokio::test]
async fn the_vips_page_offers_the_pinned_people_and_removes_a_vip() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let (mut dom, seen) = opened_on(&built, PageId::NOTIFICATIONS).await;
    let seen = click(
        &mut dom,
        seen.one(
            "id",
            &crate::settings::window::pages::vips_row(page_of(PageId::NOTIFICATIONS).name()),
        ),
    )
    .merge(settled(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(mail_ui_model::copy::empty::NO_VIPS), "{page}");
    assert!(
        page.contains(mail_ui_model::copy::headers::PINNED_IN_SPACES),
        "{page}"
    );
    let dana = "dana@example.com";
    // The store is written from a task: the test waits for it, then for the page that reads the
    // store again.
    let mut seen = click(
        &mut dom,
        seen.one("aria-label", &mail_ui_model::copy::aria::add_vip(dana)),
    )
    .merge(settled(&mut dom).await);
    let bound = std::time::Duration::from_secs(10);
    until_held(&mut dom, &mut seen, &client, &[dana], bound).await;
    let seen = seen.merge(settled(&mut dom).await);
    assert_eq!(held(&client).await, [dana]);
    let page = dioxus_ssr::render(&dom);
    assert!(
        !page.contains(&mail_ui_model::copy::aria::add_vip(dana)),
        "she is still offered: {page}"
    );
    let mut seen = seen;
    click(
        &mut dom,
        seen.one("aria-label", &mail_ui_model::copy::aria::remove_vip(dana)),
    );
    until_held(&mut dom, &mut seen, &client, &[], bound).await;
    assert!(held(&client).await.is_empty());
}

#[tokio::test]
async fn turning_to_another_page_leaves_a_pushed_page_behind() {
    let built = work().await;
    let asked = mail_ui_kit::settings_at::SettingsAsked::default();
    asked.ask(SettingsAt::Page(PageId::PRIVACY));
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked.clone());
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    click(&mut dom, seen.one("id", "privacy-pane-open-trusted"));
    asked.ask(SettingsAt::Page(PageId::VIEWING));
    for _ in 0..20 {
        let quiet = std::time::Duration::from_millis(50);
        if !crate::ui::fixtures::work_within(&mut dom, quiet).await {
            break;
        }
        dom.render_immediate(&mut dioxus::core::NoOpMutations);
    }
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains("data-page=\"Viewing\"") && !page.contains("viewing-pane-back-detail"),
        "Viewing opened on a page pushed over Privacy: {page}"
    );
}

/// Privacy draws the rows of the way images are protected and no others: a relay's for a relay, a
/// proxy's for a proxy, none while they go straight.
#[test]
fn privacy_draws_only_the_rows_of_the_way_chosen() {
    use crate::settings::window::pages::{Line, drawn};
    use mail_ui_model::settings::Protect;
    let relay = [
        Line::Key("privacy.relay_kind"),
        Line::Address("privacy.relay"),
        Line::RelayKey,
    ];
    let proxy = [Line::Address("privacy.proxy")];
    for protect in [Protect::Off, Protect::Relay, Protect::Proxy] {
        for line in relay {
            assert_eq!(
                drawn(line, protect),
                protect == Protect::Relay,
                "{line:?} {protect:?}"
            );
        }
        for line in proxy {
            assert_eq!(
                drawn(line, protect),
                protect == Protect::Proxy,
                "{line:?} {protect:?}"
            );
        }
        assert!(drawn(Line::Key("privacy.protect"), protect), "{protect:?}");
    }
}

/// A relay or proxy that cannot be used is said under its own field, and a page for the way not
/// chosen does not show the other's rows.
#[tokio::test]
async fn an_address_that_cannot_be_used_is_said_under_its_field() {
    use mail_ui_model::settings::{Protect, RouteProblem};
    let built = work().await;
    let mut settings = MailSettings::default();
    settings.privacy.protect = Protect::Relay;
    settings.privacy.relay = "http://relay.example.test".to_owned();
    mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config)
        .save(&settings)
        .unwrap_or_else(|why| panic!("{why:?}"));
    let (dom, _) = opened_on(&built, PageId::PRIVACY).await;
    let page = dioxus_ssr::render(&dom);
    assert!(
        page.contains(mail_ui_model::copy::fields::route_problem(
            RouteProblem::Relay
        )),
        "{page}"
    );
    // The rows, not the words: the Protect popup names every way (Off, Relay, Proxy) whichever
    // is chosen.
    assert!(refused(&page, "Relay"), "{page}");
    assert!(!page.contains("aria-label=\"Proxy\""), "{page}");
    assert!(
        !page.contains(mail_ui_model::copy::fields::route_problem(
            RouteProblem::Proxy
        )),
        "{page}"
    );
}

/// Whether the field named `label` is drawn as refused.
fn refused(page: &str, label: &str) -> bool {
    let named = format!("aria-label=\"{label}\"");
    page.split('<')
        .any(|tag| tag.contains(&named) && tag.contains("aria-invalid=\"true\""))
}

/// A relay chosen before its address is typed is not refused: the field shows an example.
#[tokio::test]
async fn an_address_not_typed_yet_is_an_example_and_no_error() {
    use mail_ui_model::copy::fields;
    let built = work().await;
    let mut settings = MailSettings::default();
    settings.privacy.protect = mail_ui_model::settings::Protect::Relay;
    mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config)
        .save(&settings)
        .unwrap_or_else(|why| panic!("{why:?}"));
    let (dom, _) = opened_on(&built, PageId::PRIVACY).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(fields::RELAY_EXAMPLE), "{page}");
    assert!(!refused(&page, "Relay"), "{page}");
}

/// Which releases mailo updates itself to is asked only by a window that updates it.
#[tokio::test]
async fn the_update_channel_is_shown_only_where_mailo_updates_itself() {
    let built = work().await;
    let (without, _) = opened_on(&built, PageId::GENERAL).await;
    assert!(!dioxus_ssr::render(&without).contains(mail_ui_model::copy::headers::UPDATES));

    let mut with = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(mail_os::update::Running {
            build: 1,
            bundle: "/Applications/mailo.app".into(),
        });
    rebuild_into(&mut with);
    settled(&mut with).await;
    assert!(dioxus_ssr::render(&with).contains(mail_ui_model::copy::headers::UPDATES));
}

/// A proxy's address is kept on Return, and one typed as Settings closes is not lost.
#[tokio::test]
async fn an_address_is_kept_on_return_and_as_settings_closes() {
    use crate::ui::fixtures::type_into;
    use mail_ui_model::settings::Protect;
    let built = work().await;
    let mut settings = MailSettings::default();
    settings.privacy.protect = Protect::Proxy;
    mail_ui_model::settings::SettingsFile::in_dir(&built.dirs.config)
        .save(&settings)
        .unwrap_or_else(|why| panic!("{why:?}"));
    let (mut dom, seen) = opened_on(&built, PageId::PRIVACY).await;
    let field = *seen
        .all("aria-label", "Proxy")
        .last()
        .expect("the field, inside its named row");
    type_into(&mut dom, field, "socks5h://127.0.0.1:9");
    chord(&mut dom, "Enter", Modifiers::empty(), field);
    settled(&mut dom).await;
    assert_eq!(stored(&built).privacy.proxy, "socks5h://127.0.0.1:9");
    type_into(&mut dom, field, "socks5h://127.0.0.1:10");
    drop(dom);
    assert_eq!(stored(&built).privacy.proxy, "socks5h://127.0.0.1:10");
}

/// "Update my calendar" is offered only with a calendar that can say what it holds: one that is
/// handed a file for another program has nothing to update.
#[tokio::test]
async fn keeping_the_calendar_in_step_is_shown_only_where_it_can_be_done() {
    use crate::reader::calendar::{Calendars, handoff};
    use crate::ui::reader_tests::invite_calendar_tests::desk;
    let built = work().await;
    let title = |calendars: Calendars| {
        let built = &built;
        async move {
            let mut dom = VirtualDom::new(settings_root)
                .with_root_context(crate::ui::fixtures::client(&built.store))
                .with_root_context(built.dirs.clone())
                .with_root_context(calendars);
            rebuild_into(&mut dom);
            settled(&mut dom).await;
            dioxus_ssr::render(&dom)
        }
    };
    let row = mail_ui_model::settings::schema()
        .key
        .into_iter()
        .find(|key| key.path.0 == "calendar.keep_in_step")
        .expect("the key is in the schema")
        .label
        .0;
    let handed = Calendars(Arc::new(handoff::Handoff::new(
        handoff::default_application(),
    )));
    assert!(!title(handed).await.contains(&row));
    assert!(title(desk().1).await.contains(&row));
}

/// Down puts the keys on a list's row, and Return opens it as a click does.
#[tokio::test]
async fn a_settings_list_opens_its_row_from_the_keyboard() {
    use mail_ui_model::copy;
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::PRIVACY).await;
    let list = seen
        .all("aria-label", copy::titles::TRUSTED_SENDERS)
        .into_iter()
        .find(|id| seen.fixed("role", "listbox").contains(id))
        .expect("the trusted senders' list");
    assert!(!dioxus_ssr::render(&dom).contains(copy::empty::NO_TRUSTED_SENDERS));
    chord(&mut dom, "ArrowDown", Modifiers::empty(), list);
    settled(&mut dom).await;
    chord(&mut dom, "Enter", Modifiers::empty(), list);
    settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(copy::empty::NO_TRUSTED_SENDERS), "{page}");
}

/// Make a Rule… on a message turns Settings, open on another account, to a new rule of that
/// message's account's, with the sender in its From row.
#[tokio::test]
async fn a_rule_made_from_a_message_opens_with_its_sender() {
    let built = work().await;
    let rows = mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(&built.store)).await;
    let (first, last) = (rows[0].id.clone(), rows[rows.len() - 1].id.clone());
    assert_ne!(first, last, "the fixture has two accounts");
    dispatching();
    let asked = mail_ui_kit::settings_at::SettingsAsked::default();
    asked.ask(SettingsAt::Account(first, PageId::RULES));
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked.clone());
    rebuild_into(&mut dom);
    settled(&mut dom).await;
    asked.ask(SettingsAt::NewRule(last, "ada@example.test".to_owned()));
    settled(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains("data-page=\"Rules\""), "{page}");
    assert!(page.contains("value=\"ada@example.test\""), "{page}");
}

/// The message text's size goes up and down a step from its row, and stops at its ends.
#[tokio::test]
async fn the_message_text_size_steps_from_its_row() {
    use mail_ui_model::settings::TextZoom;
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::VIEWING).await;
    let up = seen.one("aria-label", mail_ui_model::copy::controls::BIGGER);
    click(&mut dom, up);
    settled(&mut dom).await;
    assert_eq!(stored(&built).reading.text_zoom, TextZoom(110));
    assert!(dioxus_ssr::render(&dom).contains("110%"));
    let down = seen.one("aria-label", mail_ui_model::copy::controls::SMALLER);
    for _ in 0..9 {
        click(&mut dom, down);
        settled(&mut dom).await;
    }
    assert_eq!(stored(&built).reading.text_zoom, TextZoom(TextZoom::LEAST));
    assert!(greyed(&dom, mail_ui_model::copy::controls::SMALLER));
    assert!(!greyed(&dom, mail_ui_model::copy::controls::BIGGER));
    for _ in 0..12 {
        click(&mut dom, up);
        settled(&mut dom).await;
    }
    assert_eq!(stored(&built).reading.text_zoom, TextZoom(TextZoom::MOST));
    assert!(greyed(&dom, mail_ui_model::copy::controls::BIGGER));
}

/// Whether the button named `label` takes no press.
fn greyed(dom: &VirtualDom, label: &str) -> bool {
    let named = format!("aria-label=\"{label}\"");
    dioxus_ssr::render(dom)
        .split('<')
        .filter(|tag| tag.starts_with("button") && tag.contains(&named))
        .any(|tag| tag.contains("aria-disabled=\"true\""))
}

/// The accent's dots are one stop for the keyboard, and the arrows choose the next.
#[tokio::test]
async fn the_accent_is_chosen_with_the_arrow_keys() {
    use mail_ui_model::settings::Accent;
    use ui_components::words::Word;
    let built = work().await;
    let (mut dom, seen) = opened_on(&built, PageId::GENERAL).await;
    let before = stored(&built).appearance.accent;
    let at = Accent::ALL.iter().position(|one| *one == before).unwrap();
    assert!(at + 1 < Accent::ALL.len(), "the default is not the last");
    let dots = seen.one("data-arrangement", "swatches");
    chord(&mut dom, "ArrowRight", Modifiers::empty(), dots);
    settled(&mut dom).await;
    assert_eq!(stored(&built).appearance.accent, Accent::ALL[at + 1]);
}
