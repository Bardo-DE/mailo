//! Several people's cards made one, and that undone. Which card stays, and what happens to the
//! groups and servers that knew the others; what the one card says is
//! [`mail_logic::contacts::merge`]'s.
//!
//! A card of a synced book stays over one made here, so what is merged reaches the server as an
//! edit of that card and the deletion of the others, through the book's sync.

use super::people::{follow, parsed, person_card};
use crate::error::CoreError;
use crate::runtime::books;
use mail_domain::pim::line::ContentLine;
use mail_domain::pim::vcard::{self, Member};
use mail_logic::contacts::merge::{self, MERGED};
use mail_store::contact::{self, Card, CardId, Edit, Gone, Group, Home};
use mail_store::{Reads, StoreError, Write};

/// A merge done, and what undoing it puts back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    /// The card that stayed, as it is now.
    pub card: Card,
    /// The cards as they were, the one that stayed first.
    pub cards: Vec<Card>,
    /// The groups that named one of the others, as they were.
    pub groups: Vec<Group>,
    /// Deletions that were waiting on one of the others, from an earlier merge into it, as they
    /// were: they wait on the card that stayed.
    pub waiting: Vec<Gone>,
}

/// Why cards were not merged.
#[derive(Debug)]
pub enum MergeError {
    /// A merge takes two cards or more.
    Fewer,
    /// One of them is not there any more.
    Gone,
    /// One of them is in an address book that is only read.
    ReadOnly {
        name: String,
    },
    Core(CoreError),
}

impl From<CoreError> for MergeError {
    fn from(error: CoreError) -> Self {
        MergeError::Core(error)
    }
}

impl From<StoreError> for MergeError {
    fn from(error: StoreError) -> Self {
        MergeError::Core(error.into())
    }
}

/// The sets of cards that share an address, each of two or more, of those that can be merged.
pub async fn duplicates(reads: &mut impl Reads) -> Result<Vec<Vec<Card>>, CoreError> {
    let mut cards = Vec::new();
    for card in contact::cards(reads).await? {
        if !super::read_only(reads, &card.home).await? {
            cards.push(card);
        }
    }
    let addresses: Vec<&[String]> = cards.iter().map(|c| c.addresses.as_slice()).collect();
    Ok(merge::sharing(&addresses)
        .into_iter()
        .map(|set| set.into_iter().map(|at| cards[at].clone()).collect())
        .collect())
}

/// Which card stays: one its server has, else one on the way to a server, else one made here.
fn rank(home: &Home) -> u8 {
    match home {
        Home::Book {
            edit: Edit::Synced | Edit::Edited | Edit::Refused,
            ..
        } => 0,
        Home::Book {
            edit: Edit::New, ..
        } => 1,
        Home::Local => 2,
    }
}

/// Make the cards `ids` one, keeping every address, number, note and property of each.
pub async fn merge(write: &mut Write, ids: &[CardId]) -> Result<Merged, MergeError> {
    let mut cards: Vec<Card> = Vec::new();
    for id in ids {
        if cards.iter().any(|card| card.id == *id) {
            continue;
        }
        let card = contact::card(write, id).await?.ok_or(MergeError::Gone)?;
        if super::read_only(write, &card.home).await? {
            return Err(MergeError::ReadOnly { name: card.name });
        }
        cards.push(card);
    }
    if cards.len() < 2 {
        return Err(MergeError::Fewer);
    }
    // Stable: of equals, the one named first stays.
    cards.sort_by_key(|card| rank(&card.home));
    let (first, rest) = cards.split_at(1);
    let first = &first[0];
    let others: Vec<vcard::Card> = rest.iter().map(parsed).collect();
    let mut one = merge::merged(&parsed(first), &others);
    one.other.retain(|line| line.name != MERGED);
    if rank(&first.home) == 0 {
        one.other.push(ContentLine::new(MERGED, "1"));
    }
    let stays = Card {
        etag: first.etag.clone(),
        ..person_card(
            &one,
            vcard::write(&one),
            first.id.clone(),
            first.home.clone().changed(),
        )
    };
    contact::put_card(write, &stays).await?;
    let mut waiting = Vec::new();
    for card in rest {
        // What was merged into this one is now in the card that stays, whose server has to take
        // it before those are deleted.
        for gone in contact::gone_into(write, &card.id).await? {
            let into = Some(stays.id.clone());
            contact::put_gone(
                write,
                &Gone {
                    into,
                    ..gone.clone()
                },
            )
            .await?;
            waiting.push(gone);
        }
        if let Home::Book { url, href, .. } = &card.home
            && !card.home.is_unsent()
        {
            let gone = Gone {
                href: href.clone(),
                book: url.clone(),
                name: card.name.clone(),
                etag: card.etag.clone(),
                into: Some(stays.id.clone()),
            };
            contact::put_gone(write, &gone).await?;
        }
        contact::remove_card(write, &card.id).await?;
    }
    follow(write, &stays, &first.addresses).await?;
    let groups = rename_members(write, &stays, rest).await?;
    Ok(Merged {
        card: stays,
        cards,
        groups,
        waiting,
    })
}

/// In every group that can be changed, name `stays` where one of `gone` was named. The groups
/// changed, as they were.
async fn rename_members(
    write: &mut Write,
    stays: &Card,
    gone: &[Card],
) -> Result<Vec<Group>, MergeError> {
    let Some(uid) = stays.uid.as_deref() else {
        return Ok(Vec::new());
    };
    let uri = format!("urn:uuid:{}", vcard::uid_key(uid));
    let old: Vec<String> = gone
        .iter()
        .filter_map(|card| card.uid.as_deref().map(vcard::uid_key))
        .collect();
    let mut changed = Vec::new();
    for group in contact::groups(write).await? {
        let named =
            |uri: &String| matches!(Member::of(uri), Member::Card(key) if old.contains(&key));
        if !group.members.iter().any(named) || super::read_only(write, &group.home).await? {
            continue;
        }
        let mut members: Vec<String> = Vec::new();
        for member in &group.members {
            let member = if named(member) { &uri } else { member };
            if !members.iter().any(|m| Member::of(m) == Member::of(member)) {
                members.push(member.clone());
            }
        }
        let mut now = Group {
            members,
            home: group.home.clone().changed(),
            ..group.clone()
        };
        now.vcard = books::group_card(&now);
        contact::put_group(write, &now).await?;
        changed.push(group);
    }
    Ok(changed)
}

/// Put back the cards and groups of a merge as they were. What a server already has of the merge
/// is undone there by the next sync: the card that stayed is edited back, and the others are made
/// again. Undoing is an edit like any other: what its server changed since the merge stays, in
/// the fields the editor shows when a sync has brought it in, and in everything else always.
pub async fn unmerge(write: &mut Write, done: &Merged) -> Result<(), CoreError> {
    // Those still owed wait on the card they waited on before; one deleted since is not owed
    // again.
    for gone in &done.waiting {
        let owed = contact::gone(write, &gone.book).await?;
        if owed.iter().any(|held| held.href == gone.href) {
            contact::put_gone(write, gone).await?;
        }
    }
    // The card that stayed goes last, so an address the cards share is named as it names it.
    for (at, card) in done.cards.iter().enumerate().rev() {
        let owed = contact::remove_gone(write, &card.id.0).await?;
        let now = contact::card(write, &card.id).await?;
        let back = match now {
            // Its server has the merge: the card as it was is sent over it.
            Some(now) if at == 0 && is_synced(&now.home) => {
                let (before, merged) = (parsed(card), parsed(&done.card));
                let shown = merge::undone(
                    vcard::details_of(&before),
                    &vcard::details_of(&merged),
                    &vcard::details_of(&parsed(&now)),
                );
                let marks = merge::brought(&before, &merged);
                let mut back = vcard::apply(before, &shown);
                back.other.extend(marks);
                Card {
                    etag: now.etag,
                    ..person_card(
                        &back,
                        vcard::write(&back),
                        card.id.clone(),
                        now.home.changed(),
                    )
                }
            }
            Some(_) => card.clone(),
            // Deleted on its server already: it is made there again.
            None if !owed && rank(&card.home) == 0 => Card {
                etag: None,
                home: card.home.clone().marked(Edit::New),
                ..card.clone()
            },
            None => card.clone(),
        };
        contact::put_card(write, &back).await?;
        follow(write, &back, &back.addresses).await?;
    }
    for group in &done.groups {
        let Some(now) = contact::groups(write)
            .await?
            .into_iter()
            .find(|g| g.id == group.id)
        else {
            continue;
        };
        let back = match is_synced(&now.home) {
            true => Group {
                etag: now.etag,
                home: now.home.changed(),
                ..group.clone()
            },
            false => group.clone(),
        };
        contact::put_group(write, &back).await?;
    }
    Ok(())
}

fn is_synced(home: &Home) -> bool {
    matches!(
        home,
        Home::Book {
            edit: Edit::Synced,
            ..
        }
    )
}
