//! Contact groups over CardDAV: a synced `KIND:group` card kept as a [`Group`], and a group
//! edited here written back as one.

use super::{CardDavFailure, Dav, Put};
use crate::runtime::RuntimeError;
use mail_domain::pim::vcard::{self, CardKind};
use mail_store::contact::{self, Edit, Group, GroupId, Home};
use mail_store::{Store, Write};
use url::Url;

/// A group or a person's card edited here that one sync did not write back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwritten {
    pub name: String,
    pub why: String,
}

/// Whether a refused `PUT` will be refused again: any client error but a timeout or a rate
/// limit, such as a read-only book's `403`. The edit it refused is then marked
/// [`mail_store::contact::Edit::Refused`], for a group and a person's card alike, so that it is said once
/// rather than at every sync for ever.
pub(super) fn refused_for_good(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 408 | 429)
}

/// What is said of an edit the server refused with `status`.
pub(super) fn refusal(status: u16) -> String {
    if refused_for_good(status) {
        format!(
            "the server does not take it ({status}); it is kept here until the server's card changes"
        )
    } else {
        format!("the server refused it ({status})")
    }
}

/// `group` as a vCard 4.0 `KIND:group` card (RFC 6350 §6.1.4, §6.6.5).
///
/// The card is the group's own text: everything of it the group does not decide (its `UID`, a
/// photo, a note, properties nothing here reads) is written back as it came. The name and the
/// members are the group's, every member URI as it is stored, whether or not anything here knows
/// who it names. `REV` is dropped rather than left saying the card is older than it is.
pub fn group_card(group: &Group) -> String {
    let mut card = vcard::parse(&group.vcard)
        .into_iter()
        .next()
        // a group with no card text, or text that holds no card, starts from an empty one
        .unwrap_or_default();
    card.kind = Some(CardKind::Group);
    card.formatted_name = Some(group.name.clone());
    card.members = group.members.clone();
    card.revision = None;
    if card.uid.is_none() {
        card.uid = group.uid.clone();
    }
    // A `MEMBER` kept among the unread properties, from a card that was not a group when it was
    // read, would now be written twice.
    card.other.retain(|line| line.name != "MEMBER");
    vcard::write(&card)
}

/// Send every group of the book `book`, at `collection`, edited here to the server, each only if its card
/// is still the one just read from it (`If-Match`), and mark each one sent as synced.
///
/// The card is read from the server as it stands, so what the group does not decide (a photo, a
/// note, properties nothing here reads) is written back as the server has it. A card changed
/// between that read and the write (`412`) is not overwritten blind: the group stays edited, and
/// the next sync sends it again. A group whose card is not on the server any more went with it,
/// so it is not here to send. A server that refuses a write (a read-only book) is reported and
/// asked again next time; the edit is never dropped here.
pub(super) async fn write_back(
    dav: &Dav,
    store: &Store,
    collection: &Url,
    book: &str,
) -> Result<(usize, Vec<Unwritten>), RuntimeError> {
    let edited: Vec<Group> = contact::groups(&mut store.read().await?)
        .await?
        .into_iter()
        .filter(|group| group.home.is_edited() && group.home.book() == Some(book))
        .collect();
    let mut written = 0;
    let mut unwritten = Vec::new();
    for group in edited {
        let Home::Book { href, .. } = &group.home else {
            continue;
        };
        let at = Url::parse(href).map_err(|e| CardDavFailure::Malformed(format!("{href}: {e}")))?;
        let Some(server) = super::sync::server_copy(dav, collection, &at).await? else {
            continue;
        };
        let text = group_card(&Group {
            vcard: server.text,
            ..group.clone()
        });
        match dav.put_card(&at, &server.etag, text.clone()).await {
            Ok(Put::Stored(etag)) => {
                let mut write = store.write().await?;
                contact::put_group(
                    &mut write,
                    &Group {
                        vcard: text,
                        // No etag back means the server may have changed what it stored: an
                        // absent one differs from whatever the next listing says, so that sync
                        // fetches it again.
                        etag,
                        home: group.home.clone().marked(Edit::Synced),
                        ..group.clone()
                    },
                )
                .await?;
                write.commit().await?;
                written += 1;
            }
            Ok(Put::Changed) => unwritten.push(Unwritten {
                name: group.name.clone(),
                why: "it changed on the server; the next sync brings that in and sends this again"
                    .to_owned(),
            }),
            Err(CardDavFailure::Refused { status, .. }) => {
                unwritten.push(Unwritten {
                    name: group.name.clone(),
                    why: refusal(status),
                });
                if refused_for_good(status) {
                    let mut write = store.write().await?;
                    contact::put_group(
                        &mut write,
                        &Group {
                            home: group.home.clone().marked(Edit::Refused),
                            ..group.clone()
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

/// The group a card at `href` of the book at `url` is, or is no longer.
///
/// A group edited here keeps its edit — the next [`write_back`] sends it onto this newer card —
/// and takes only the card's `UID`; its etag and text stay as they were, as a person's card's do.
pub(super) async fn put_group(
    write: &mut Write,
    url: &str,
    href: &str,
    etag: &str,
    card: Option<&mail_domain::pim::Card>,
    name: Option<&str>,
    text: &str,
) -> Result<(), RuntimeError> {
    let id = GroupId(href.to_owned());
    let Some(card) = card.filter(|c| c.is_group()) else {
        contact::remove_group(write, &id).await?;
        return Ok(());
    };
    let held = contact::group(write, &id).await?;
    let edited = held.filter(|g| g.home.is_edited());
    let group = match edited {
        Some(edited) => Group {
            uid: card.uid.clone(),
            ..edited
        },
        None => Group {
            id,
            uid: card.uid.clone(),
            // a card with no name makes a group with an empty name
            name: name.unwrap_or_default().to_owned(),
            members: card.members.clone(),
            vcard: text.to_owned(),
            // no etag is an absent one, which the next sync fetches again
            etag: Some(etag.to_owned()).filter(|etag| !etag.is_empty()),
            home: Home::Book {
                url: url.to_owned(),
                href: href.to_owned(),
                edit: Edit::Synced,
            },
        },
    };
    contact::put_group(write, &group).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(members: &[&str]) -> Group {
        Group {
            id: GroupId("https://dav.example.test/book/g.vcf".to_owned()),
            uid: Some("urn:uuid:03a0e51f-d1aa-4385-8a53-e29025acd8af".to_owned()),
            name: "Renamed".to_owned(),
            members: members.iter().map(|m| (*m).to_owned()).collect(),
            vcard: String::new(),
            etag: None,
            home: Home::Book {
                url: "https://dav.example.test/book/".to_owned(),
                href: "https://dav.example.test/book/g.vcf".to_owned(),
                edit: Edit::Edited,
            },
        }
    }

    #[test]
    fn an_edited_group_keeps_what_it_does_not_decide() {
        let held = "BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nUID:held-uid\r\nFN:Old\r\n\
                    MEMBER:mailto:old@example.test\r\nREV:20200101T000000Z\r\n\
                    NOTE:kept\r\nX-COLOUR:green\r\nEND:VCARD\r\n";
        let text = group_card(&Group {
            vcard: held.to_owned(),
            ..group(&["mailto:new@example.test", "urn:uuid:unknown"])
        });
        let card = vcard::parse(&text).remove(0);
        assert!(card.is_group());
        assert_eq!(card.formatted_name.as_deref(), Some("Renamed"));
        assert_eq!(
            card.uid.as_deref(),
            Some("held-uid"),
            "the server's UID stays"
        );
        assert_eq!(
            card.members,
            ["mailto:new@example.test", "urn:uuid:unknown"]
        );
        assert_eq!(card.note.as_deref(), Some("kept"));
        assert_eq!(card.revision, None);
        assert_eq!(card.other.len(), 1);
        assert_eq!(card.other[0].name, "X-COLOUR");
    }

    #[test]
    fn a_group_with_no_card_behind_it_is_written_whole() {
        let text = group_card(&group(&[]));
        assert!(text.contains("\r\nKIND:group\r\n"), "{text}");
        assert!(text.contains("\r\nUID:urn:uuid:03a0e51f-d1aa-4385-8a53-e29025acd8af\r\n"));
        assert!(!text.contains("MEMBER"));
    }
}
