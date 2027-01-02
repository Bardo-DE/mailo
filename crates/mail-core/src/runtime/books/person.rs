//! People's cards of a synced book: each kept whole as a [`Card`], and one edited here as the
//! server should have it.

use crate::runtime::RuntimeError;
use mail_domain::pim::vcard;
use mail_logic::contacts::merge::{self, MERGED};
use mail_store::Write;
use mail_store::contact::{self, Card, CardId, Edit, Home};

/// The person's card at `href` of the book at `url`, as the server now has it, or gone. The
/// addresses the card listed before, which the caller lets go of when it lists them no more.
///
/// A card edited here keeps its edit: the next [`super::write_back`] sends it over this newer one, the
/// edit winning, as the person made it last.
pub(super) async fn put_person(
    write: &mut Write,
    url: &str,
    href: &str,
    etag: Option<String>,
    card: Option<&mail_domain::pim::Card>,
    text: &str,
) -> Result<Vec<String>, RuntimeError> {
    let id = CardId(href.to_owned());
    let held = contact::card(write, &id).await?;
    let before = held
        .as_ref()
        .map(|held| held.addresses.clone())
        // A card not held listed nobody.
        .unwrap_or_default();
    let Some(card) = card.filter(|c| !c.is_group()) else {
        contact::drop_into(write, &id).await?;
        contact::remove_card(write, &id).await?;
        return Ok(before);
    };
    if held.is_some_and(|held| held.home.is_edited()) {
        return Ok(before);
    }
    // The server's card takes the place of one it never took the merge of.
    contact::drop_into(write, &id).await?;
    contact::put_card(
        write,
        &Card {
            id,
            name: card.list_name(),
            addresses: card.addresses(),
            vcard: text.to_owned(),
            uid: card.uid.clone(),
            etag,
            home: Home::Book {
                url: url.to_owned(),
                href: href.to_owned(),
                edit: Edit::Synced,
            },
        },
    )
    .await?;
    Ok(before)
}

/// What to send for a card edited here: the card as the server has it now (`server`), with the
/// fields the editor shows replaced by the edit's (`edited`). An edit sent whole would put back,
/// over the server's etag, whatever the server changed in what the editor does not show since
/// the edit began. A server's card that cannot be read leaves the edit as it is.
///
/// A card other cards were merged into ([`MERGED`]) also brings every property it holds that
/// the server's does not, which the editor does not show. One a merge was undone on takes off
/// the server's what it marks ([`merge::TAKE_OFF`]), and is otherwise an edit like any other.
pub(super) fn merged(edited: &str, server: &str) -> String {
    let (Some(mine), Some(theirs)) = (
        vcard::parse(edited).into_iter().next(),
        vcard::parse(server).into_iter().next(),
    ) else {
        return edited.to_owned();
    };
    let out = vcard::apply(merge::taken_off(theirs, &mine), &vcard::details_of(&mine));
    match mine.other.iter().any(|line| line.name == MERGED) {
        true => vcard::write(&merge::merged(&out, std::slice::from_ref(&mine))),
        false => vcard::write(&out),
    }
}
