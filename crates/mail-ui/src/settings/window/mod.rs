//! Settings: a window of its own, as the desktop's Settings app is and as a Mac app's settings
//! are, opened with ⌘, the gear in the sidebar's foot or the command menu, and raised if it is
//! already open. Laid out as Settings lays out a program's page: a sidebar of pages, each a column
//! of titled groups of rows.
//!
//! At the head of the sidebar are the accounts, as the tiles they are in the main window
//! ([`tiles`]). Under them the pages of the account whose tile is pressed: Account ([`account`]: its
//! mail kept here, its notices and contacts, its keys, its removal, and its servers on a page over
//! it), Signatures, Rules and Vacation Reply. Then mailo's own: General, Contacts, Spaces, Profiles, Composing,
//! Viewing, Notifications, Privacy, Junk Mail and Keyboard. All are always listed; on a page of
//! mailo's the tiles stand back, so what a page changes is seen and not remembered.
//!
//! General, Composing, Viewing, Notifications, Privacy and Junk Mail draw mailo's settings schema
//! (`mail_ui_model::settings`) as groups of rows ([`pages`], each row a key's, drawn by [`keys`]), the
//! same keys Settings draws on mailo's page and writes to the same `mailo/settings.toml`. A page
//! that has pages of its own pushes them, as System Settings does, with the UI kit's `PaneStack`; a
//! sheet is only for making something or asking before something goes. Spaces lists each Space,
//! whose row pushes its page: its name, colour, theme and accounts, and its deletion ([`spaces`]);
//! the Space's menu, a right click on the Space's name, is the quick way to the same, and its Edit
//! Space… opens the Space's page here ([`open_space`]). Contacts is the address book: every
//! person's card and every group, each on a page of its own.
//!
//! Every way into one of those pages from the main window (⌘K, the composer's bar) opens the
//! window on that page, or turns the open window to it ([`open_at`]), and the composer's way to
//! an account's keys opens it on that account's page ([`open_account`]): where it is asked to be
//! is put in [`SettingsAsked`], which every window shares, and the Settings window follows it.
//!
//! The window is the UI kit's (`ui_blitz::open_window`), with the root contexts every window of the
//! app is given. It keeps its own `Shell` for its pages and the sheets it opens. What it changes
//! in the store every window hears from the one client; what it writes to the configuration files
//! it tells the other windows (`ui::configured`), which read the settings, the keymap and the
//! Spaces again, so a switch here is followed there without a watch on the file. The call goes
//! through [`SettingsWindows`] when the window was given one, which is how a test sees what would
//! open: the UI kit's harness has no event loop to open a window on.

pub mod account;
pub mod adding;
pub mod calendar;
pub mod keys;
pub mod offline;
pub mod page;
pub mod pages;
pub mod profiles;
pub mod push_relay;
pub mod root;
pub mod rows;
pub mod senders;
pub mod spaces;
pub mod syncing;
pub mod tiles;
pub mod vips;

pub use account::Seams as AccountSeams;
pub use page::PAGES;
pub use root::{settings_root_with, settings_window_with};

use crate::settings::css;
use crate::settings::unsaved::leave;
use dioxus::prelude::*;
use mail_ui_kit::settings_at::{OpenSettings, SettingsAsked, SettingsAt, SettingsWindows};
use mail_ui_kit::view::{
    AccountAt, AccountStep, ContactsPage, PageId, ProfileStep, ProfilesPane, RuleStart, RulesAt,
    Shell, SignaturesAt, SpacesPage,
};
use mail_ui_model::copy;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use ui_blitz::{WindowHandle, WindowSpec};
use ui_components::components::chrome::sidebar::Sidebar;
use ui_components::components::chrome::sidebar_model::SidebarSection;
use ui_components::prelude::*;

/// What the window and its command are called.
pub const TITLE: &str = copy::titles::SETTINGS;

/// The size the window opens at, in logical pixels.
const SIZE: (u32, u32) = (780, 620);

/// What the window hands Settings that it cannot draw itself: the Signatures page, which is written
/// in the composer's body, and the window's stylesheet.
#[derive(Clone, Copy, PartialEq)]
pub struct Slots {
    /// The Signatures page, drawn over the window's `Shell`.
    pub signatures: Callback<Signal<Shell>, Element>,
    /// The window's stylesheet, laid inside the Settings window's frame.
    pub style: &'static str,
}

impl std::fmt::Debug for Slots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Slots")
    }
}

/// The Settings window this window opened, kept so that opening it again raises it.
#[derive(Clone, Default, Debug)]
pub struct SettingsOpened(Rc<RefCell<Option<WindowHandle>>>);

/// Keep the Settings window this one opens. Called once, from `App`.
pub fn use_settings_opened(root: fn() -> Element) {
    use_context_provider(SettingsOpened::default);
    // Where "Settings" goes when the program gave nothing else: the UI kit's event loop.
    use_hook(|| {
        if try_consume_context::<SettingsWindows>().is_none() {
            provide_context(SettingsWindows(Arc::new(Launched(root))));
        }
    });
}

/// [`OpenSettings`] as the program has it: the window asked for, the UI kit's event loop, raised if
/// it is already open.
struct Launched(fn() -> Element);

impl OpenSettings for Launched {
    fn open(&self, at: Option<SettingsAt>) {
        if let (Some(at), Some(asked)) = (at, try_consume_context::<SettingsAsked>()) {
            asked.ask(at);
        }
        open_window(self.0);
    }
}

/// Show `page` in this Settings window, each pane at its list as System Settings shows a pane
/// chosen in its sidebar. A page holding unsaved changes asks first ([`crate::settings::unsaved`]).
pub fn go(shell: Signal<Shell>, page: PageId) {
    leave(move || turn(shell, page));
}

/// [`go`], once nothing is in the way.
fn turn(mut shell: Signal<Shell>, page: PageId) {
    let mut write = shell.write();
    write.settings = Some(page);
    // Only the question is taken back. A removal under way goes on, and one refused is said when
    // its account's page is next shown, until its dialog is closed.
    if matches!(write.account_step, AccountStep::Asking(_)) {
        write.account_step = AccountStep::Showing;
    }
    write.rules_pane = PanePath::new(RulesAt::List);
    write.signatures_pane = PanePath::new(SignaturesAt::List);
    write.account_pane = PanePath::new(AccountAt::Everyday);
    write.spaces_pane = PanePath::new(SpacesPage::List);
    write.contacts_pane = PanePath::new(ContactsPage::List);
    if write.profiles_pane.step != ProfileStep::Removing {
        write.profiles_pane = ProfilesPane::default();
    }
}

/// Turn this Settings window to `at`: a page, a page of one account's, or a Space's over
/// Spaces.
pub fn go_to(shell: Signal<Shell>, at: SettingsAt) {
    leave(move || match at.clone() {
        SettingsAt::Page(page) => turn(shell, page),
        SettingsAt::Account(account, page) => tiles::turn_to(shell, account, page),
        SettingsAt::NewRule(account, from) => {
            tiles::turn_to(shell, account, PageId::RULES);
            crate::settings::rules::open(shell, RulesAt::New(RuleStart::From(from)));
        }
        SettingsAt::Space(space) => {
            turn(shell, PageId::SPACES);
            spaces::push(shell, space);
        }
        SettingsAt::Card(card) => {
            turn(shell, PageId::CONTACTS);
            crate::settings::contacts::page::push(shell, ContactsPage::Person(card));
        }
        SettingsAt::NewCard(details) => {
            turn(shell, PageId::CONTACTS);
            crate::settings::contacts::page::push(shell, ContactsPage::NewPerson(details));
        }
    });
}

/// Ask the UI kit's event loop for the window, or raise the one already open.
fn open_window(root: fn() -> Element) {
    let opened = try_consume_context::<SettingsOpened>().unwrap_or_default();
    let existing = opened.0.borrow().clone();
    if let Some(handle) = existing.filter(|handle| mail_ui_kit::window::raise(Some(handle.life())))
    {
        handle.focus();
        return;
    }
    match ui_blitz::open_window(
        WindowSpec::new(
            TITLE,
            ui_blitz::WindowSize::new(SIZE.0, SIZE.1).with_least(640, 440),
        ),
        root,
    ) {
        Some(handle) => {
            *opened.0.borrow_mut() = Some(handle);
        }
        None => {
            log::warn!("the Settings window would not open: the app has no event loop to ask");
            mail_ui_kit::motion::tell(
                mail_ui_model::copy::toasts::would_not_open(TITLE),
                mail_ui_kit::motion::Follow::Nothing,
            );
        }
    }
}

/// The page `shell` shows: General until one is asked for, and for an id no page has.
fn shown(shell: Signal<Shell>) -> &'static dyn page::Page {
    let current = shell.read().settings.unwrap_or_default();
    PAGES
        .iter()
        .copied()
        .find(|each| each.id() == current)
        .unwrap_or(&page::General)
}

/// The window's content: the sidebar, the accounts' tiles over the pages, beside the page shown, which scrolls.
#[component]
pub fn SettingsView(shell: Signal<Shell>) -> Element {
    let page = shown(shell);
    let current = page.id();
    let row = |each: &'static dyn page::Page| {
        let id = each.id();
        let selection = id == current;
        ListItem::row(
            id,
            each.name(),
            rsx! {
                Row {
                    title: TextLine::from(each.name()),
                    leading: RowLeading::Icon(each.icon()),
                    state: ui_components::base::vocab::RowState { selection, ..Default::default() },
                    common: ui_components::root::common::Common {
                        aria_label: Some(each.name().to_owned()),
                        ..Default::default()
                    },
                    onclick: move |_| go(shell, id),
                }
            },
        )
    };
    let of = |covers: page::Covers| {
        let pages = PAGES.iter().copied();
        SidebarSection::List(
            pages
                .filter(|each| each.covers() == covers)
                .map(row)
                .collect(),
        )
    };
    rsx! {
        div { class: css::settings,
            Sidebar::<PageId> {
                label: TITLE,
                // The window's flat tint, painted by `.settings`, shows through.
                fill: ui_components::components::chrome::sidebar_model::SidebarFill::Clear,
                header: rsx! { tiles::AccountTiles { shell } },
                sections: vec![of(page::Covers::Account), of(page::Covers::Mailo)],
                cursor: Some(current),
                onselect: move |next: PageId| go(shell, next),
            }
            div {
                class: "{css::settings_scroll} {css::settings_page}",
                "data-page": page.name(),
                {page.body(shell)}
            }
        }
    }
}
