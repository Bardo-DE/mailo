//! Where the Settings window is asked to be, as the parts that open it see it: a page, an account's
//! page, a Space's, a person's card ([`SettingsAt`]); where it is asked to be next
//! ([`SettingsAsked`]); and what opens it ([`SettingsWindows`], a root context the program
//! gives, the UI kit's event loop or a test's recorder). The window itself is `mail-ui`'s.

use crate::space::SpaceId;
use crate::view::{ContactsPage, PageId, RuleStart, RulesAt, SpacesPage};
use dioxus::prelude::*;
use mail_domain::AccountId;
use std::sync::Arc;
use tokio::sync::watch;
use ui_components::prelude::*;

/// Where the Settings window is asked to be: a page, a page of one account's, one Space's pushed over Spaces, one person's card or a new one pushed over Contacts, or a new rule's page over Rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsAt {
    Page(PageId),
    /// A page of one account's, on that account.
    Account(AccountId, PageId),
    Space(SpaceId),
    Card(mail_core::client::contacts::CardId),
    /// A new card's page, filled in with these.
    NewCard(mail_core::client::contacts::people::Details),
    /// A new rule of the account's, about mail from the address.
    NewRule(AccountId, String),
}

impl SettingsAt {
    /// The page of the sidebar it is on.
    pub fn page(&self) -> PageId {
        match self {
            SettingsAt::Page(page) => *page,
            SettingsAt::Account(_, page) => *page,
            SettingsAt::Space(_) => PageId::SPACES,
            SettingsAt::Card(_) | SettingsAt::NewCard(_) => PageId::CONTACTS,
            SettingsAt::NewRule(..) => PageId::RULES,
        }
    }

    /// The account it is of, for a page of one account's.
    pub fn account(&self) -> Option<AccountId> {
        match self {
            SettingsAt::Account(account, _) | SettingsAt::NewRule(account, _) => {
                Some(account.clone())
            }
            SettingsAt::Page(_)
            | SettingsAt::Space(_)
            | SettingsAt::Card(_)
            | SettingsAt::NewCard(_) => None,
        }
    }
}

impl SettingsAt {
    /// The Spaces pane as it stands there: the list, or the Space's page over it.
    pub fn spaces_pane(&self) -> PanePath<SpacesPage> {
        let list = PanePath::new(SpacesPage::List);
        match self {
            SettingsAt::Space(space) => list.pushed(SpacesPage::Space(*space)),
            SettingsAt::Page(_)
            | SettingsAt::Account(..)
            | SettingsAt::Card(_)
            | SettingsAt::NewCard(_)
            | SettingsAt::NewRule(..) => list,
        }
    }

    /// The Rules pane as it stands there: the rules, or a new one's page over them.
    pub fn rules_pane(&self) -> PanePath<RulesAt> {
        let list = PanePath::new(RulesAt::List);
        match self {
            SettingsAt::NewRule(_, from) => {
                list.pushed(RulesAt::New(RuleStart::From(from.clone())))
            }
            SettingsAt::Page(_)
            | SettingsAt::Account(..)
            | SettingsAt::Space(_)
            | SettingsAt::Card(_)
            | SettingsAt::NewCard(_) => list,
        }
    }

    /// The Contacts pane as it stands there: the people and groups, or a card over them.
    pub fn contacts_pane(&self) -> PanePath<ContactsPage> {
        let list = PanePath::new(ContactsPage::List);
        match self {
            SettingsAt::Card(card) => list.pushed(ContactsPage::Person(card.clone())),
            SettingsAt::NewCard(details) => list.pushed(ContactsPage::NewPerson(details.clone())),
            SettingsAt::Page(_)
            | SettingsAt::Account(..)
            | SettingsAt::Space(_)
            | SettingsAt::NewRule(..) => list,
        }
    }
}

impl Default for SettingsAt {
    fn default() -> Self {
        SettingsAt::Page(PageId::default())
    }
}

/// Whatever opens the Settings window: the UI kit's event loop in the launched window, a recorder in
/// a test.
pub trait OpenSettings: Send + Sync + 'static {
    /// Open the Settings window, or raise it when it is open, turned to `at` when it is asked
    /// for and where it is otherwise.
    fn open(&self, at: Option<SettingsAt>);
}

/// Where the Settings window is next, as a root context every window shares: the main window puts
/// where it asks for here, a Settings window opening starts there, and an open one turns to it.
/// Without one (a test's single window) the window opens on General.
#[derive(Clone)]
pub struct SettingsAsked(Arc<watch::Sender<SettingsAt>>);

impl Default for SettingsAsked {
    fn default() -> Self {
        SettingsAsked(Arc::new(watch::channel(SettingsAt::default()).0))
    }
}

impl std::fmt::Debug for SettingsAsked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SettingsAsked")
            .field(&*self.0.borrow())
            .finish()
    }
}

impl SettingsAsked {
    /// Where it was asked to be last.
    pub fn at(&self) -> SettingsAt {
        self.0.borrow().clone()
    }

    /// Ask for `at`. Sent even when it is where it was asked to be last: the window may have been
    /// turned elsewhere since.
    pub fn ask(&self, at: SettingsAt) {
        self.0.send_replace(at);
    }

    /// Make `at` where a window opening starts, turning none that is open: where the person got
    /// to from what was asked.
    pub fn remember(&self, at: SettingsAt) {
        self.0.send_if_modified(|held| {
            *held = at;
            false
        });
    }

    /// What a Settings window hears each ask through.
    pub fn heard(&self) -> watch::Receiver<SettingsAt> {
        self.0.subscribe()
    }
}

/// Where ⌘, goes, as a root context: the program's (the UI kit's `open_window`), or a test's recorder.
#[derive(Clone)]
pub struct SettingsWindows(pub Arc<dyn OpenSettings>);

impl std::fmt::Debug for SettingsWindows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SettingsWindows")
    }
}

/// Open Settings, or raise it on the page it shows.
pub fn open() {
    ask(None);
}

/// Open Settings on `page`, or raise it and turn it to `page`.
pub fn open_at(page: PageId) {
    ask(Some(SettingsAt::Page(page)));
}

/// Open Settings on `account`'s own page, or raise it and turn it there.
pub fn open_account(account: AccountId) {
    open_account_at(account, PageId::ACCOUNT);
}

/// Open Settings on `page` of `account`, or raise it and turn it there.
pub fn open_account_at(account: AccountId, page: PageId) {
    ask(Some(SettingsAt::Account(account, page)));
}

/// Open Settings on `space`'s page, pushed over Spaces, or raise it and turn it there: the
/// Space's menu's Edit Space….
pub fn open_space(space: SpaceId) {
    ask(Some(SettingsAt::Space(space)));
}

/// Open Settings on `card`'s page, pushed over Contacts, or raise it and turn it there: a
/// sender's Show Contact Card or Edit Contact….
pub fn open_card(card: mail_core::client::contacts::CardId) {
    ask(Some(SettingsAt::Card(card)));
}

/// Open Settings on a new card's page filled in with `details`, pushed over Contacts, or raise
/// it and turn it there: Edit Contact… on a sender nobody's card lists. No card is made until the
/// page is saved.
pub fn open_new_card(details: mail_core::client::contacts::people::Details) {
    ask(Some(SettingsAt::NewCard(details)));
}

/// Open Settings on a new rule of `account`'s about mail from `email`, or raise it and turn it
/// there: a conversation's Make a Rule….
pub fn open_new_rule(account: AccountId, email: String) {
    ask(Some(SettingsAt::NewRule(account, email)));
}

fn ask(at: Option<SettingsAt>) {
    if let Some(windows) = try_consume_context::<SettingsWindows>() {
        windows.0.open(at);
    }
}
