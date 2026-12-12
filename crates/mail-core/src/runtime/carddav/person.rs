//! People's cards over CardDAV: a synced card kept whole as a [`Card`], and one edited here
//! written back.
use super::group::{Unwritten, refusal, refused_for_good};
use super::{CardDavFailure, Dav, Put};
use crate::runtime::RuntimeError;
use mail_domain::pim::vcard;
use mail_store::contact::{self, Card, CardId, Edit, Home};
use mail_store::{Store, Write};
use url::Url;

/// The person's card at `href` of the book at `url`, as the server now has it, or gone. The
/// addresses the card listed before, which the caller lets go of when it lists them no more.
///
/// A card edited here keeps its edit: the next [`write_back`] sends it over this newer one, the
/// edit winning, as the person made it last.
pub(super) async fn put_person(
    write: &mut Write,
    url: &str,
    href: &str,
    etag: &str,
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
        contact::remove_card(write, &id).await?;
        return Ok(before);
    };
    if held.is_some_and(|held| held.home.is_edited()) {
        return Ok(before);
    }
    contact::put_card(
        write,
        &Card {
            id,
            name: card.list_name(),
            addresses: card.addresses(),
            vcard: text.to_owned(),
            uid: card.uid.clone(),
            // no etag is an absent one, which the next sync fetches again
            etag: Some(etag.to_owned()).filter(|etag| !etag.is_empty()),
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
fn merged(edited: &str, server: &str) -> String {
    let (Some(mine), Some(theirs)) = (
        vcard::parse(edited).into_iter().next(),
        vcard::parse(server).into_iter().next(),
    ) else {
        return edited.to_owned();
    };
    vcard::write(&vcard::apply(theirs, &vcard::details_of(&mine)))
}

/// Send every card of the book `book`, at `collection`, edited here to the server, each only if
/// the server's is still the one just read (`If-Match`), and mark each one sent as synced. What
/// is not sent stays edited, and is said, as [`super::group::write_back`] says a group's.
pub(super) async fn write_back(
    dav: &Dav,
    store: &Store,
    collection: &Url,
    book: &str,
) -> Result<(usize, Vec<Unwritten>), RuntimeError> {
    let edited: Vec<Card> = contact::cards_in_book(&mut store.read().await?, book)
        .await?
        .into_iter()
        .filter(|person| person.home.is_edited())
        .collect();
    let mut written = 0;
    let mut unwritten = Vec::new();
    for person in edited {
        let Home::Book { href, .. } = &person.home else {
            continue;
        };
        let at = Url::parse(href).map_err(|e| CardDavFailure::Malformed(format!("{href}: {e}")))?;
        let Some(server) = super::sync::server_copy(dav, collection, &at).await? else {
            continue;
        };
        let body = merged(&person.vcard, &server.text);
        match dav.put_card(&at, &server.etag, body.clone()).await {
            Ok(Put::Stored(etag)) => {
                let mut write = store.write().await?;
                contact::put_card(
                    &mut write,
                    &Card {
                        vcard: body,
                        // No etag back means the server may have changed what it stored: an
                        // absent one differs from whatever the next listing says, so that sync
                        // fetches it again.
                        etag,
                        home: person.home.clone().marked(Edit::Synced),
                        ..person.clone()
                    },
                )
                .await?;
                write.commit().await?;
                written += 1;
            }
            Ok(Put::Changed) => unwritten.push(Unwritten {
                name: person.name.clone(),
                why: "it changed on the server; the next sync brings that in and sends this again"
                    .to_owned(),
            }),
            Err(CardDavFailure::Refused { status, .. }) => {
                unwritten.push(Unwritten {
                    name: person.name.clone(),
                    why: refusal(status),
                });
                if refused_for_good(status) {
                    let mut write = store.write().await?;
                    contact::put_card(
                        &mut write,
                        &Card {
                            home: person.home.clone().marked(Edit::Refused),
                            ..person.clone()
                        },
                    )
                    .await?;
                    write.commit().await?;
                }
            }
            Err(other) => return Err(other.into()),
        }
    }
    Ok((written, unwritten))
}
