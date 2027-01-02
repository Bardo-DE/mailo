//! A list of messages rather than conversations: Organise by Conversation turned off for a
//! place or a saved view ([`mail_domain::Threading::Single`]).
//!
//! Each message is a row of its own, with its own sender, subject and date. Which messages a
//! place lists this way is one rule, decided here and not in the window: the messages of the
//! conversations the place lists ([`mail_store::message::page`]) that the place's
//! filter also fits on their own ([`alone`], [`fits`]). So the inbox lists the messages in the
//! inbox and not the replies sent from it, and an unread view the unread messages and not the
//! read ones beside them, by the same filter, compiled the same way, as the conversations it
//! lists otherwise.
//!
//! A row's summary carries the conversation's id, so opening and picking reach the conversation.
//! Which message the row stands for travels beside it ([`Single::message`]): the reader shows
//! that one alone, and an action on the row is on that message ([`mail_domain::On::Message`]).

use crate::error::CoreError;
use jiff::Timestamp;
use mail_domain::Property;
use mail_domain::{
    Filter, MatchCtx, Message, MessageId, Page, PageReq, Placed, Query, Snooze, Sort, SortDir,
    ThreadSummary, Via,
};
use mail_store::message::{self, MessageOrder};
use mail_store::thread::{Place, Scope};
use mail_store::{Reads, contact};

/// One message, as a list of single messages shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Single {
    pub message: MessageId,
    /// The message as a conversation of one ([`alone`]), under its conversation's id.
    pub summary: ThreadSummary,
}

/// `message` summed up as though it were its conversation's only message: its own sender,
/// subject, date, snippet, flags, place and files, under `conversation`'s id. The snooze, pin,
/// mute and reminder are the conversation's, because those are set on a conversation and never
/// on one of its messages.
pub fn alone(message: &Message, conversation: &ThreadSummary) -> ThreadSummary {
    ThreadSummary::derive(
        conversation.id,
        std::slice::from_ref(message),
        conversation.snooze,
        conversation.pin,
        conversation.mute,
        conversation.follow_up,
    )
}

/// Whether `filter` lists `message` on its own: [`Filter::fit`] asked of the message as a
/// conversation of one (`summary`, from [`alone`]), with its own body for words and its own
/// server addresses (`folders`) for a folder, whether it came through a list (`via`) for
/// `is:list`, and the VIPs' addresses (`vips`) for `is:vip`.
pub fn fits(
    filter: &Filter,
    summary: &ThreadSummary,
    message: &Message,
    folders: &[Placed],
    via: Via,
    vips: &[mail_domain::EmailAddress],
    now: Timestamp,
) -> bool {
    filter.fit(&MatchCtx {
        summary,
        corpus: message.body.text(),
        folders,
        sizes: &[mail_domain::filter::message_size(message)],
        via: &[via],
        cc: &message.cc,
        vips,
        attachments: &message.attachments,
        now,
    })
}

/// Whether `filter` names a folder anywhere, so that a message's server addresses are needed
/// to answer it. Read only then: they are a query each.
fn names_folder(filter: &Filter) -> bool {
    match filter {
        Filter::InFolder(_) => true,
        Filter::And(parts) | Filter::Or(parts) => parts.iter().any(names_folder),
        Filter::Not(inner) => names_folder(inner),
        _ => false,
    }
}

/// A page of the messages `query` lists one to a row, ordered by `query.sort` read off each
/// message. The store reads the messages of the listed conversations; those the filter does not
/// fit on their own are passed over, and the store asked again past them, until the page is
/// full or nothing is left. One snapshot serves every ask.
pub async fn listed(
    reads: &mut impl Reads,
    query: &Query,
    now: Timestamp,
) -> Result<Page<Single>, CoreError> {
    let limit = query.page.limit;
    let folders = names_folder(&query.filter);
    let vips: Vec<mail_domain::EmailAddress> = contact::vips(reads)
        .await?
        .iter()
        // Text that is no address names no mailbox: it can match or reach nobody, so it is left out.
        .filter_map(|vip| vip.address.parse().ok())
        .collect();
    let scope = scope_of(&query.filter);
    let order = order_of(query.sort.property);
    let mut after = query.page.after.clone();
    let mut items: Vec<Single> = Vec::new();
    loop {
        let asked = PageReq {
            after: after.clone(),
            limit: limit.saturating_add(1),
        };
        let page = message::page(
            reads,
            &query.filter,
            &scope,
            now,
            order,
            query.sort.dir,
            &asked,
        )
        .await?;
        let conversations = crate::read::summaries(
            reads,
            page.items.iter().map(|row| row.thread.clone()).collect(),
        )
        .await?;
        for (row, conversation) in page.items.into_iter().zip(conversations) {
            let message = Message::from(row.message);
            let summary = alone(&message, &conversation);
            let placed = if folders {
                crate::read::placed(reads, message.id).await?
            } else {
                Vec::new()
            };
            let via = message::via_of(reads, message.id).await?;
            if !fits(&query.filter, &summary, &message, &placed, via, &vips, now) {
                after = Some(row.at);
                continue;
            }
            if items.len() == limit as usize {
                // One more fits: the page ends on the row before it.
                return Ok(Page { items, next: after });
            }
            items.push(Single {
                message: message.id,
                summary,
            });
            after = Some(row.at);
        }
        if page.next.is_none() {
            return Ok(Page { items, next: None });
        }
    }
}

/// For each conversation whose snooze has ended and has not been seen, the newest of the
/// messages `query` lists of it, the conversation back last first.
pub async fn back(
    reads: &mut impl Reads,
    query: &Query,
    now: Timestamp,
) -> Result<Vec<Single>, CoreError> {
    // Found by their own index first: with none, the list's filter is not read through.
    if mail_store::thread::snoozed_due(reads, now)
        .await?
        .is_empty()
    {
        return Ok(Vec::new());
    }
    let mut asked = Query {
        filter: Filter::And(vec![query.filter.clone(), Filter::SnoozeDue]),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 500,
        },
    };
    let mut newest: Vec<Single> = Vec::new();
    loop {
        let page = listed(reads, &asked, now).await?;
        for single in page.items {
            if !newest
                .iter()
                .any(|kept| kept.summary.id == single.summary.id)
            {
                newest.push(single);
            }
        }
        match page.next {
            Some(cursor) => asked.page.after = Some(cursor),
            None => break,
        }
    }
    newest.sort_by_key(|single| {
        std::cmp::Reverse(match single.summary.snooze {
            Snooze::Until(at) => Some(at),
            Snooze::Inactive => None,
        })
    });
    Ok(newest)
}

/// The place `filter` starts in: the conversations a list of messages is drawn from.
fn scope_of(filter: &Filter) -> Scope {
    let start = mail_logic::query::start_of(filter);
    Scope {
        account: start.account.cloned(),
        place: match start.place {
            mail_logic::query::Place::Everywhere => Place::Everywhere,
            mail_logic::query::Place::Role(role) => Place::Role(role),
            mail_logic::query::Place::Label(label) => Place::Label(label),
        },
    }
}

/// The order that sorts by `property`, for those a list of messages offers; the others list by
/// date.
fn order_of(property: Property) -> MessageOrder {
    match property {
        Property::Subject => MessageOrder::Subject,
        Property::From | Property::Sender => MessageOrder::Sender,
        Property::Size => MessageOrder::Size,
        _ => MessageOrder::Date,
    }
}

#[cfg(test)]
#[path = "single_tests.rs"]
mod tests;
