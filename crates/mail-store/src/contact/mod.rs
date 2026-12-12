//! The address book: who the user corresponds with, learned from their mail, plus whoever they
//! typed in or synced from an address book.
//!
//! One book across every account, because the person is the same whichever account wrote to
//! them; each entry remembers which account last corresponded with them. Keyed by address,
//! lower-cased: a card with three addresses is three entries with one name.
//!
//! What feeds it:
//!
//! - every message ingested once — a message in Sent counts as written to each recipient, and
//!   any other as received from its sender (spam and other clients' drafts count as nothing);
//! - every submission the outbox confirms, as written to its recipients, with the names as the
//!   user typed them — the Sent copy of the same message, when it later arrives, is recognised
//!   and not counted a second time;
//! - [`crate::Store::put_contact`], for an entry the user typed, imported or synced.
//!
//! Autocomplete ranks by frecency: every event adds `weight × 2^(t / half-life)` to a sum, kept
//! as its base-2 logarithm, which orders exactly as a decaying score would at any later moment
//! without the query needing a clock. Writing to someone weighs
//! `mail_logic::contact::learn::WRITTEN_WEIGHT` times receiving from them.

pub mod card;
pub mod group;
pub(crate) mod ledger;
pub mod vip;

pub use card::{CardId, PersonCard};
pub use group::{Edit, Group, GroupHome, GroupId};
pub use mail_logic::contact::learn::normalise;
pub use mail_logic::contact::{Contact, Kind, Origin, Tally};
pub use vip::Vip;

use mail_domain::AccountId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// What the last CardDAV sync of one address book left behind: where to resume, and which
/// addresses each card put in the book, so a card that changes or goes can take its own out.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AddressBook {
    /// The collection's URL. The key.
    pub url: String,
    /// The RFC 6578 sync token the last sync ended with. `None` before the first, and for a
    /// server that does not offer `sync-collection`, which is synced by etags instead.
    pub token: Option<String>,
    /// Every card, by its URL resolved against the collection's.
    pub cards: BTreeMap<String, BookCard>,
    /// The account the book was added under: whose sign-in it presents, or under whose name
    /// its password is kept in the keyring.
    #[serde(default)]
    pub account: Option<AccountId>,
    /// The login for a password-protected book. `None` presents the account's own sign-in.
    #[serde(default)]
    pub login: Option<String>,
}

/// One card as last synced.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BookCard {
    /// The card's `UID`, which a group's `MEMBER` may name it by. `None` for a card that has
    /// none, and for one stored before this was kept, whose `vcard` still says.
    #[serde(default)]
    pub uid: Option<String>,
    /// Compared with the server's to tell whether the card changed; sent as `If-Match` to write.
    pub etag: String,
    /// The addresses this card put in the book, normalised.
    pub addresses: Vec<String>,
    /// The card as the server sent it.
    pub vcard: String,
}
