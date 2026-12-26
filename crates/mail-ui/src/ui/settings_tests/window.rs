//! The Settings window, over the reference fixture and a temporary config directory: ⌘, and the
//! foot menu ask for it, ⌘K's entries ask for it on their page, each schema key is a row whose control
//! writes `settings.toml`, and every page draws in the window. An account's page in the Accounts
//! pane is `account`'s (`account/tests.rs`).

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
use ui_components::prelude::*;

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
            | crate::settings::window::pages::Line::Address(path) => Some(*path),
            crate::settings::window::pages::Line::TrustedSenders
            | crate::settings::window::pages::Line::DefaultMail
            | crate::settings::window::pages::Line::Vips
            | crate::settings::window::pages::Line::RelayKey
            | crate::settings::window::pages::Line::MutedAccounts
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

/// The pages' controls each write `settings.toml`: two switches, on the pages that hold them.
#[tokio::test]
async fn page_controls_write_settings_toml() {
    let built = work().await;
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

/// Each account has a switch in Notifications: off puts its address, in lowercase, on the muted
/// list, and on takes it off again.
#[tokio::test]
async fn an_account_s_switch_in_notifications_mutes_and_unmutes_it() {
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let address = mail_ui_kit::data::account_rows(&client)
        .await
        .first()
        .map(|row| row.address.clone())
        .expect("the fixture has an account");
    let (mut dom, seen) = opened_on(&built, PageId::NOTIFICATIONS).await;
    assert!(stored(&built).notifications.muted_accounts.is_empty());
    // A row and its switch both carry the address: the switch is the checkable one in it.
    let switch = seen.after("aria-label", &address, "aria-checked")[0];
    // The switch sits in a settings row titled with the address, as every other switch does,
    // so it lines up at the row's end rather than alone at the page's start.
    let page = dioxus_ssr::render(&dom);
    let title = page
        .find(&format!("ds-field-row-title\">{address}<"))
        .expect("a row titled with the address");
    let rest = &page[title + 1..];
    let next_row = rest.find("ds-field-row-title").unwrap_or(rest.len());
    assert!(
        rest.find("role=\"switch\"").is_some_and(|at| at < next_row),
        "the row holds the switch"
    );
    click(&mut dom, switch);
    assert_eq!(
        stored(&built).notifications.muted_accounts,
        [address.to_lowercase()],
        "switched off, muted"
    );
    click(&mut dom, switch);
    assert!(
        stored(&built).notifications.muted_accounts.is_empty(),
        "switched on again, heard"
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
    assert!(page.contains("Search server"), "General is drawn: {page}");
    assert!(!page.contains("Check for mail when quit"), "{page}");
}

/// Each page, by the sidebar's row, and a line only that page draws.
const PAGES: &[(PageId, &str)] = &[
    (PageId::GENERAL, "Search server"),
    (PageId::ACCOUNTS, mail_ui_model::copy::controls::ADD_ACCOUNT),
    (PageId::CONTACTS, mail_ui_model::copy::controls::NEW_CONTACT),
    (PageId::SIGNATURES, "id=\"signatures-pane\""),
    (PageId::SPACES, mail_ui_model::copy::controls::NEW_SPACE_ROW),
    (PageId::PROFILES, "id=\"profiles-pane\""),
    (PageId::COMPOSING, "Check spelling"),
    (PageId::VIEWING, "Brand logos"),
    (PageId::NOTIFICATIONS, "aria-label=\"Notifications\""),
    (PageId::PRIVACY, "Load remote images"),
    (PageId::JUNK_MAIL, "Filter junk mail"),
    (PageId::RULES, "id=\"rules-pane-open-"),
    (PageId::VACATION, "id=\"vacation-pane\""),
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

/// The four pages of an account each, and the id their panes name their elements by.
const PER_ACCOUNT: &[(PageId, &str)] = &[
    (PageId::ACCOUNTS, "accounts-pane"),
    (PageId::SIGNATURES, "signatures-pane"),
    (PageId::RULES, "rules-pane"),
    (PageId::VACATION, "vacation-pane"),
];

/// Accounts, Signatures, Rules and Vacation Reply are all nested: each opens on the list of
/// accounts with a row for every one and nothing of any account's own, a row pushes that
/// account's page under a back button, and the back button comes back to the list.
#[tokio::test]
async fn each_per_account_page_opens_on_its_accounts_and_a_row_pushes_the_account() {
    let built = work().await;
    let first = served(&built).await.remove(0);
    for (page, pane) in PER_ACCOUNT {
        let (mut dom, seen) = opened_on(&built, *page).await;
        let row = format!("{pane}-open-{}", first.id);
        let back = format!("{pane}-back-detail");
        let list = dioxus_ssr::render(&dom);
        assert!(
            list.contains(&format!("id=\"{row}\"")),
            "{page:?}: no row: {list}"
        );
        assert!(
            !list.contains(&format!("id=\"{back}\"")),
            "{page:?}: pushed before a click: {list}"
        );
        assert!(
            !list.contains("role=\"switch\""),
            "{page:?}: the list draws a setting: {list}"
        );

        let pushed = click(&mut dom, seen.one("id", &row)).merge(settled(&mut dom).await);
        let drawn = dioxus_ssr::render(&dom);
        assert!(
            drawn.contains(&format!("id=\"{back}\"")),
            "{page:?}: no back button: {drawn}"
        );
        assert!(
            drawn.contains(&first.shown()),
            "{page:?}: not titled by the account: {drawn}"
        );

        let _ = click(&mut dom, pushed.one("id", &back));
        // The page slides away before it is gone: waited out until it is, however slow the
        // machine, and not for a fixed second a loaded runner may not finish the slide in.
        let gone = format!("id=\"{back}\"");
        crate::ui::fixtures::settle_until(
            &mut dom,
            &mut Seen::default(),
            std::time::Duration::from_millis(50),
            std::time::Duration::from_secs(10),
            |dom| !dioxus_ssr::render(dom).contains(&gone),
        )
        .await;
        let list = dioxus_ssr::render(&dom);
        assert!(
            !list.contains(&format!("id=\"{back}\"")),
            "{page:?}: back did not go back: {list}"
        );
        assert!(list.contains(&format!("id=\"{row}\"")), "{page:?}: {list}");
    }
}

/// The list of accounts is a component of its own, and shows with one account as with several;
/// with none it says so beside an Add Account…, as every page that needs an account does.
#[component]
fn Listed(rows: Vec<mail_ui_kit::data::AccountRow>) -> Element {
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            crate::settings::window::account_list::AccountList {
                pane: "solo-pane",
                label: "Accounts",
                rows,
                onopen: move |_| {},
            }
        }
    }
}

#[tokio::test]
async fn the_list_shows_with_one_account_and_says_so_with_none() {
    let built = work().await;
    let first = served(&built).await.remove(0);
    dispatching();
    let one = VirtualDom::new_with_props(
        Listed,
        ListedProps {
            rows: vec![first.clone()],
        },
    )
    .with_root_context(crate::ui::fixtures::client(&built.store));
    let mut one = one;
    let _ = rebuild_into(&mut one).merge(settled(&mut one).await);
    let page = dioxus_ssr::render(&one);
    assert!(
        page.contains(&format!("id=\"solo-pane-open-{}\"", first.id)),
        "{page}"
    );
    assert!(
        !page.contains(mail_ui_model::copy::empty::ADD_AN_ACCOUNT_FIRST),
        "{page}"
    );

    let none = VirtualDom::new_with_props(Listed, ListedProps { rows: Vec::new() })
        .with_root_context(crate::ui::fixtures::client(&built.store));
    let mut none = none;
    let _ = rebuild_into(&mut none).merge(settled(&mut none).await);
    let page = dioxus_ssr::render(&none);
    assert!(
        page.contains(mail_ui_model::copy::empty::ADD_AN_ACCOUNT_FIRST),
        "{page}"
    );
    assert!(
        page.contains(mail_ui_model::copy::controls::ADD_ACCOUNT),
        "{page}"
    );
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
    assert!(
        page.contains("aria-label=\"Relay\" aria-invalid=\"true\""),
        "{page}"
    );
    assert!(!page.contains("aria-label=\"Proxy\""), "{page}");
    assert!(
        !page.contains(mail_ui_model::copy::fields::route_problem(
            RouteProblem::Proxy
        )),
        "{page}"
    );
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
