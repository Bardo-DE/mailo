//! Spaces: a tint, and whose mail they show.
//!
//! The list, its ids, switching, the look and Today are the UI kit's (`style::space::list`); what
//! draws them and drives a window's is [`crate::spaces`]. What a Space holds that is mail's is
//! its [`Mail`] payload: whose mail it shows and what stays pinned. Where
//! a Space was left is mailo's [`Recall`].
//!
//! The accounts are the store's, a level above the Spaces, and apart from them: a Space names the
//! ones it shows, and only those, so an account added later shows where it is put and nowhere
//! else. A Space may show no account, and an account may be in no Space; it still syncs, and is
//! in Settings, whose tiles are every account.
//!
//! Each Profile has Spaces of its own, over the accounts of its store.
//!
//! Stored in `spaces.json` under the Profile's config directory, beside appearance and not in the
//! mail database: a cosmetic choice must not be a write against someone's mail. The file is read
//! leniently, field by field; [`Mail`] reads its own fields the same way.

use crate::appearance::{Legacy, WindowDirs};
use mail_domain::AccountId;
use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use ui_components::prelude::SpaceLook;
use ui_components::style::space::list;

mod forget;
mod member;
mod recall;
mod upgrade;

pub use forget::{Forgot, forget_account, forget_unknown};
pub use mail_logic::scope::Scope;
pub use member::{Member, with_member};
pub use recall::Recall;
pub use ui_components::style::space::list::SpaceId;

/// One context: the UI kit's Space over mail's payload.
pub type Space = list::Space<Mail>;

/// Every Space, which one is on screen, and where each was left.
pub type Spaces = list::Spaces<Mail, Recall>;

/// The window's Spaces as their controller drives them: switching, the menu, and writing.
pub type Handle = crate::spaces::SpacesHandle;

/// A shortcut that stays in the sidebar.
///
/// A person, or a saved search. Neither expires; Today is the list that does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Pinned {
    /// A person, pinned by the address they write from.
    Person { name: String, email: String },
    /// A saved search, pinned by the query that runs it.
    Search { name: String, query: String },
}

impl Pinned {
    /// Whether the two keep the same person or the same search, whatever each is called.
    pub fn same(&self, other: &Pinned) -> bool {
        match (self, other) {
            (Pinned::Person { email, .. }, Pinned::Person { email: other, .. }) => {
                email.eq_ignore_ascii_case(other)
            }
            (Pinned::Search { query, .. }, Pinned::Search { query: other, .. }) => query == other,
            (Pinned::Person { .. } | Pinned::Search { .. }, _) => false,
        }
    }
}

/// What a Space holds that is mail's. Written flat beside the Space's own fields in
/// `spaces.json`, as mailo always wrote them; a field that is missing or unreadable is its
/// default, never a failure of the whole file, and a field no longer read (each account's
/// colour, from when accounts had tiles) is passed over. A file from before a Space named its
/// accounts (a `scope`, which could be every account) is brought up to date as it is read
/// ([`upgrade`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Mail {
    /// The accounts whose mail this Space shows, in the order they were put in it. None is a
    /// Space that shows nothing until one is put in it.
    #[serde(deserialize_with = "de_accounts")]
    pub accounts: Vec<AccountId>,
    /// People and saved searches that stay put.
    pub pins: Vec<Pinned>,
}

impl Mail {
    /// A Space's mail over `accounts`, nothing pinned.
    pub fn of(accounts: Vec<AccountId>) -> Mail {
        Mail {
            accounts,
            ..Mail::default()
        }
    }

    /// Whether `pin` is kept here.
    pub fn holds(&self, pin: &Pinned) -> bool {
        self.pins.iter().any(|kept| kept.same(pin))
    }

    /// Keep `pin`, or let it go if it is kept already.
    pub fn toggle(&mut self, pin: Pinned) {
        if self.holds(&pin) {
            self.pins.retain(|kept| !kept.same(&pin));
        } else {
            self.pins.push(pin);
        }
    }

    /// The accounts this Space shows, as a view asks over them.
    pub fn scope(&self) -> Scope {
        Scope::Accounts(self.accounts.clone())
    }

    /// Whether this Space shows `account`'s mail.
    pub fn shows(&self, account: &AccountId) -> bool {
        self.accounts.contains(account)
    }

    /// Put `account` in this Space when it does not show it yet. Returns whether it changed.
    pub fn widen(&mut self, account: AccountId) -> bool {
        if self.shows(&account) {
            return false;
        }
        self.accounts.push(account);
        true
    }
}

/// The stored accounts, each read on its own: one that is not an account id is passed over, and
/// a list that is not a list is none.
fn de_accounts<'de, D>(deserializer: D) -> Result<Vec<AccountId>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(match value {
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

/// The Space to show `account`'s mail in, as a notification's click asks: the one on screen when
/// it shows the account, so a click never moves someone who is already where the mail is; else
/// the first, in the Spaces' own order (the sidebar's dots, ⌘1 onward), that shows it. `None`
/// when no Space shows it: an account may be in none, and the window then stays where it is.
pub fn holding(spaces: &Spaces, account: &AccountId) -> Option<SpaceId> {
    let current = spaces.current();
    if current.payload.shows(account) {
        return Some(current.id);
    }
    spaces
        .list()
        .iter()
        .find(|space| space.payload.shows(account))
        .map(|space| space.id)
}

/// One Space per account, named "Space 1" onward and tinted from the UI kit's presets in order; no
/// accounts is one Space of none, so the window has somewhere to put the first one added.
/// Nothing is pinned.
pub fn first_run(accounts: &[AccountId]) -> Spaces {
    Spaces::first_run(
        accounts.iter().map(|id| Mail::of(vec![id.clone()])),
        Mail::default,
    )
}

/// Spaces made from `spaces`, each a name, a look and its mail, in order, with the one at
/// `current` on screen. For a window handed its Spaces (a test's) rather than reading them.
pub fn built(spaces: Vec<(String, SpaceLook, Mail)>, current: usize) -> Spaces {
    let (names, mails): (Vec<(String, SpaceLook)>, Vec<Mail>) = spaces
        .into_iter()
        .map(|(name, look, mail)| ((name, look), mail))
        .unzip();
    let mut made = Spaces::first_run(mails, Mail::default);
    let ids: Vec<SpaceId> = made.list().iter().map(|space| space.id).collect();
    for (id, (name, look)) in ids.iter().zip(names) {
        made.edit(*id, |space| {
            space.name = name;
            space.look = look;
        });
    }
    if let Some(id) = ids.get(current) {
        made.select(*id);
    }
    made
}

/// The window's first Spaces: the stored ones, else a first run over `accounts`, its store's. Written when that was a first run, or when reading them changed them.
///
/// The theme moved from `appearance.json` into each Space. A Space written before that has
/// none, and takes the window-wide one `legacy` read, so the first read after the upgrade looks
/// the way the window did; a first run starts from it too. A Space written before Spaces named
/// their accounts names them now ([`upgrade`]).
pub fn boot(dirs: Option<&WindowDirs>, accounts: &[AccountId], legacy: &Legacy) -> Spaces {
    let theme = serde_json::to_value(legacy.theme).unwrap_or(serde_json::Value::Null);
    let mut upgraded = upgrade::Named::Already;
    let stored = dirs.map_or(Stored::Missing, |dirs| {
        read(dirs, |value| {
            inherit_theme(value, &theme);
            upgraded = upgrade::name_accounts(value, accounts);
        })
    });
    let (spaces, write) = match stored {
        Stored::Spaces(spaces) => (spaces, upgraded == upgrade::Named::Now),
        Stored::Missing => (first_look(accounts, legacy), true),
        // The person's file stays as it is until they choose what becomes of it.
        Stored::Damaged(_) => (first_look(accounts, legacy), false),
    };
    if write
        && dirs.is_some()
        && let Err(why) = save(dirs, &spaces)
    {
        log::warn!("the Spaces were not saved: {why}");
    }
    spaces
}

/// A first run over `accounts`, wearing the theme the window had.
fn first_look(accounts: &[AccountId], legacy: &Legacy) -> Spaces {
    let mut spaces = first_run(accounts);
    let ids: Vec<SpaceId> = spaces.list().iter().map(|space| space.id).collect();
    for id in ids {
        spaces.edit(id, |space| space.look.theme = legacy.theme);
    }
    spaces
}

/// Give each stored Space that has no `theme` of its own `theme`.
///
/// Only a missing key inherits. A Space that stored a word, even one this build does not know,
/// made a choice of its own, and that word falls to the field's default as it always has.
fn inherit_theme(value: &mut serde_json::Value, theme: &serde_json::Value) {
    if let Some(list) = value
        .get_mut("spaces")
        .and_then(serde_json::Value::as_array_mut)
    {
        for space in list.iter_mut().filter_map(serde_json::Value::as_object_mut) {
            space.entry("theme").or_insert_with(|| theme.clone());
        }
    }
}

/// The Spaces as stored in `dirs`, for a window that only wears them (Settings, a message
/// window): nothing is written, and with no file, or one that cannot be used, the one default
/// Space stands in. The main window boots first and writes a file it brought up to date, so a
/// Space here that still says every account is one no window has booted over, and shows none.
pub fn load(dirs: &WindowDirs) -> Spaces {
    stored(dirs).unwrap_or_else(|| first_run(&[]))
}

/// The Spaces stored in `dirs`, if there are any that can be used. Nothing is written.
pub fn stored(dirs: &WindowDirs) -> Option<Spaces> {
    match read(dirs, name_none) {
        Stored::Spaces(spaces) => Some(spaces),
        Stored::Missing | Stored::Damaged(_) => None,
    }
}

/// Bring a file from before Spaces named their accounts up to date, for a window that has no
/// store to ask which there are.
fn name_none(value: &mut serde_json::Value) {
    upgrade::name_accounts(value, &[]);
}

/// What the Spaces file holds.
enum Stored {
    Spaces(Spaces),
    Missing,
    /// There, and why it cannot be used. It is not a first run, and is not written over.
    Damaged(String),
}

/// The Spaces file in `dirs` as it reads, `fix` seeing what it holds first. Nothing is written.
fn read(dirs: &WindowDirs, fix: impl FnOnce(&mut serde_json::Value)) -> Stored {
    let text = match std::fs::read_to_string(dirs.config.join(FILE_NAME)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Stored::Missing,
        Err(e) => return Stored::Damaged(e.to_string()),
    };
    let read = serde_json::from_str(&text).and_then(|mut value| {
        fix(&mut value);
        serde_json::from_value(value)
    });
    match read {
        Ok(spaces) => Stored::Spaces(spaces),
        Err(e) => Stored::Damaged(e.to_string()),
    }
}

/// The file the Spaces are kept in, in the config directory.
pub const FILE_NAME: &str = "spaces.json";

/// Why `spaces.json` in `dirs` cannot be used: `None` when it is missing or reads.
pub fn damage(dirs: &WindowDirs) -> Option<String> {
    match read(dirs, name_none) {
        Stored::Damaged(why) => Some(why),
        Stored::Spaces(_) | Stored::Missing => None,
    }
}

/// Write `spaces` where the window keeps them: nowhere without directories, which leaves them for
/// the session, as does a write that cannot happen. A file there that cannot be read is moved
/// aside first.
pub fn save(dirs: Option<&WindowDirs>, spaces: &Spaces) -> Result<(), String> {
    dirs.map_or(Ok(()), |dirs| {
        mail_ui_model::damage::write_over(&dirs.config, FILE_NAME, spaces)
    })
}

#[cfg(test)]
mod tests;

/// `accounts` with `account` switched: out when the Space shows it, in when it does not.
pub fn toggled(accounts: &[AccountId], account: AccountId) -> Vec<AccountId> {
    let member = if accounts.contains(&account) {
        Member::Out
    } else {
        Member::In
    };
    with_member(accounts, account, member)
}

#[cfg(test)]
mod pin_tests {
    use super::{Mail, Pinned};

    #[test]
    fn a_favourite_is_kept_once_and_let_go_by_who_or_what_it_is() {
        let ada = |name: &str, email: &str| Pinned::Person {
            name: name.to_owned(),
            email: email.to_owned(),
        };
        let search = Pinned::Search {
            name: "Bills".to_owned(),
            query: "from:bank".to_owned(),
        };
        let mut mail = Mail::default();
        mail.toggle(ada("Ada", "ada@example.test"));
        mail.toggle(search.clone());
        assert!(mail.holds(&ada("Countess", "Ada@Example.test")));
        mail.toggle(ada("Countess", "Ada@Example.test"));
        assert_eq!(mail.pins, [search]);
    }
}
