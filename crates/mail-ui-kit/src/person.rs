//! What can be done with a person named in mail: write to them, copy their address, find their
//! mail, open their card, mark them a VIP. One list, so every place that offers a person — ⌘K's
//! person, the reader's names — offers the same things in the same order, in the same words, and
//! a pick does the same thing wherever it was made.

use crate::menu::MenuItem;
use crate::motion::{Follow, tell};
use crate::space::{Handle, Mail, Pinned};
use crate::view::Shell;
use dioxus::prelude::*;
use mail_core::client::contacts::people::Details;
use mail_domain::Address;
use mail_ui_model::copy;
use ui_components::prelude::Icon;

/// Someone named in mail: their address, and the name the mail or the book gave them (empty
/// for none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub address: String,
    pub name: String,
}

impl Person {
    /// What they are called: their name, else their address.
    pub fn shown(&self) -> &str {
        match self.name.trim() {
            "" => &self.address,
            name => name,
        }
    }

    /// Their address as a recipient, under the name they gave. `None` when what they are
    /// called by is no address, which nothing can be written to.
    fn recipient(&self) -> Option<Address> {
        Some(Address {
            name: Some(self.name.trim().to_owned()).filter(|name| !name.is_empty()),
            email: self.address.parse().ok()?,
        })
    }
}

/// One thing to do with a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    /// A new message to them.
    Write,
    /// Their address on the clipboard.
    Copy,
    /// The search panel, on what they sent.
    Search,
    /// The list shows every conversation they are in.
    MailWith,
    /// Their card in Settings › Contacts, made first when there is none.
    Card,
    /// Keep them in this Space's Favourites, or let them go.
    Favourite,
    /// Mark them a VIP, or take the mark off.
    Vip,
}

impl Act {
    /// Every act, in the order a person's list offers them.
    pub const ALL: [Act; 7] = [
        Act::Write,
        Act::Copy,
        Act::Search,
        Act::MailWith,
        Act::Card,
        Act::Favourite,
        Act::Vip,
    ];

    /// The key the act's row carries.
    pub fn key(self) -> &'static str {
        match self {
            Act::Write => "person-write",
            Act::Copy => "person-copy",
            Act::Search => "person-search",
            Act::MailWith => "person-with",
            Act::Card => "person-card",
            Act::Favourite => "person-favourite",
            Act::Vip => "person-vip",
        }
    }

    /// The act a row keyed `key` does.
    pub fn of_key(key: &str) -> Option<Act> {
        Act::ALL.into_iter().find(|act| act.key() == key)
    }
}

impl Person {
    /// Them as a Space's Favourites keep them.
    pub fn pin(&self) -> Pinned {
        Pinned::Person {
            name: self.shown().to_owned(),
            email: self.address.clone(),
        }
    }
}

/// The search for what `address` sent.
pub fn mail_from(address: &str) -> String {
    format!("from:{address}")
}

/// The search for every conversation `address` is in: what they sent, and what went to them.
pub fn mail_with(address: &str) -> String {
    [
        mail_from(address),
        mail_logic::query::OR.to_owned(),
        format!("to:{address}"),
    ]
    .join(" ")
}

/// The rows for what can be done with `person`, in [`Act::ALL`]'s order. The card's row says Show
/// Contact Card when `has_card` (a card lists them, [`crate::book::card_of`]), else Add to
/// Contacts; the VIP row is there only with a `shell` to mark in, and never for the person's own
/// address; the Favourites row only with the `space` on screen to keep them in.
pub fn rows(
    person: &Person,
    has_card: bool,
    shell: Option<&Shell>,
    space: Option<&Mail>,
) -> Vec<MenuItem> {
    let address = person.address.as_str();
    Act::ALL
        .into_iter()
        .filter_map(|act| {
            let (icon, words) = match act {
                Act::Write => (Icon::Pen, copy::menus::NEW_MESSAGE),
                Act::Copy => (Icon::Copy, copy::menus::COPY_ADDRESS),
                Act::Search => (Icon::Search, copy::menus::SEARCH_FOR),
                Act::MailWith => (Icon::Mail, copy::menus::MAIL_WITH),
                Act::Card if has_card => (Icon::Group, copy::menus::SHOW_CONTACT_CARD),
                Act::Card => (Icon::Plus, copy::menus::ADD_TO_CONTACTS),
                Act::Favourite => {
                    let words = if space?.holds(&person.pin()) {
                        copy::menus::REMOVE_FROM_FAVOURITES
                    } else {
                        copy::menus::ADD_TO_FAVOURITES
                    };
                    (Icon::Pin, words)
                }
                Act::Vip => {
                    let shell = shell.filter(|shell| crate::vip::markable(shell, address))?;
                    (
                        crate::vip::GLYPH,
                        crate::vip::menu_words(&shell.vips, address),
                    )
                }
            };
            Some(MenuItem::icon(act.key(), icon, words))
        })
        .collect()
}

/// Do `act` with `person`. A search is set in the list, `pages` back to the first; the composer
/// and the VIP mark are the window's, and with no `shell` (a lone reader in a test) only the
/// clipboard and the card are reached.
pub fn run(act: Act, person: &Person, shell: Option<Signal<Shell>>, pages: Option<Signal<u32>>) {
    let search = |query: String| {
        if let Some(mut shell) = shell {
            shell.write().search_for(query);
        }
        if let Some(mut pages) = pages {
            pages.set(1);
        }
    };
    match act {
        Act::Write => {
            if let Some(shell) = shell {
                let client = crate::live::client();
                // A refusal is the composer's to say (`write_to` logs it).
                if let Some(recipient) = person.recipient() {
                    spawn(async move {
                        crate::ops::write_to(&client, shell, &[recipient]).await;
                    });
                }
            }
        }
        Act::Copy => {
            crate::host::Host::copy_saying(&person.address, copy::toasts::ADDRESS_COPIED);
        }
        Act::Search => {
            if let Some(shell) = shell {
                crate::summon::summon_for(shell, &mail_from(&person.address));
            }
        }
        Act::MailWith => search(mail_with(&person.address)),
        Act::Favourite => {
            // A Space changes itself alone: the one on screen is the one pinned in.
            if let Some(handle) = try_consume_context::<Handle>() {
                let pin = person.pin();
                handle.apply(handle.current(), |space| space.payload.toggle(pin));
            }
        }
        Act::Card => {
            let (address, name) = (person.address.clone(), person.name.clone());
            spawn(async move { show_card(&address, &name).await });
        }
        Act::Vip => {
            if let Some(shell) = shell {
                let vips = shell.peek().vips.clone();
                let name = Some(person.name.as_str()).filter(|name| !name.trim().is_empty());
                let mark = mail_core::client::vip::toggled(&vips, &person.address);
                crate::vip::set(crate::vip::Marking { shell }, &person.address, name, mark);
            }
        }
    }
}

/// Edit Contact…: the card listing `address` opened in Settings › Contacts, or, when no card
/// does, a new card's page filled in with the address and the name the book has for it, else
/// `in_mail`, the name the mail gave. Nothing is made until that page is saved.
pub async fn edit_card(address: &str, in_mail: &str) {
    let client = crate::live::client();
    let stored = client.stored();
    match stored.card_of(address).await {
        Ok(Some(card)) => crate::settings_at::open_card(card.id),
        Ok(None) => {
            let known = stored
                .contact(address)
                .await
                // A book that cannot be read has no name for them: the mail's is used.
                .ok()
                .flatten()
                .and_then(|contact| contact.name);
            let name = known.as_deref().unwrap_or(in_mail);
            crate::settings_at::open_new_card(Details::of(name, address));
        }
        Err(why) => tell(why.to_string(), Follow::Nothing),
    }
}

/// Add to Contacts, or Show Contact Card: `address`'s card, made if there was none (named
/// `in_mail`, the name the mail gave), opened in Settings › Contacts. A new card is said in a
/// toast.
pub async fn show_card(address: &str, in_mail: &str) {
    let client = crate::live::client();
    match crate::book::add_sender(&client, address, in_mail).await {
        Ok((card, said)) => {
            if let Some(said) = said {
                tell(said, Follow::Nothing);
            }
            crate::settings_at::open_card(card);
        }
        Err(why) => tell(why, Follow::Nothing),
    }
}

#[cfg(test)]
mod tests {
    use super::{Act, Person, rows};

    fn ada() -> Person {
        Person {
            address: "ada@example.test".to_owned(),
            name: "Ada".to_owned(),
        }
    }

    #[test]
    fn a_person_is_shown_by_name_else_address() {
        assert_eq!(ada().shown(), "Ada");
        let bare = Person {
            name: "  ".to_owned(),
            ..ada()
        };
        assert_eq!(bare.shown(), "ada@example.test");
        assert_eq!(bare.recipient().unwrap().name, None);
    }

    #[test]
    fn without_a_shell_there_is_no_vip_row_and_without_a_client_no_card() {
        let keys: Vec<String> = rows(&ada(), false, None, None)
            .into_iter()
            .map(|row| row.key)
            .collect();
        assert_eq!(
            keys,
            [Act::Write, Act::Copy, Act::Search, Act::MailWith, Act::Card]
                .map(|act| act.key().to_owned())
        );
    }

    #[test]
    fn the_favourites_row_says_which_way_it_goes() {
        let mut space = crate::space::Mail::default();
        let said = |space: &crate::space::Mail| {
            rows(&ada(), false, None, Some(space))
                .into_iter()
                .find(|row| row.key == Act::Favourite.key())
                .map(|row| row.name)
        };
        assert_eq!(
            said(&space).as_deref(),
            Some(mail_ui_model::copy::menus::ADD_TO_FAVOURITES)
        );
        space.toggle(ada().pin());
        assert_eq!(
            said(&space).as_deref(),
            Some(mail_ui_model::copy::menus::REMOVE_FROM_FAVOURITES)
        );
    }

    #[test]
    fn the_persons_own_address_is_no_vip() {
        let shell = crate::view::Shell {
            accounts: vec![(
                "Ada@Example.test".to_owned(),
                mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(1)),
            )],
            ..Default::default()
        };
        let rows = rows(&ada(), false, Some(&shell), None);
        assert!(rows.iter().all(|row| row.key != Act::Vip.key()));
        let other = Person {
            address: "bob@example.test".to_owned(),
            name: String::new(),
        };
        let rows = super::rows(&other, false, Some(&shell), None);
        assert_eq!(
            rows.last().map(|row| row.key.as_str()),
            Some(Act::Vip.key())
        );
    }
}
