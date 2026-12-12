//! History: every conversation the person opened, newest first.
//!
//! Where Today is a Space's few recent tabs that expire, History is the whole record, kept in the
//! store for [`KEPT`] and shared by every Space; a Space only narrows what is listed, to its
//! accounts, as it narrows any place. An open is recorded by [`record`], which the window calls
//! when a conversation is shown, and the store forgets the old ones in the same write.

use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::{Filter, ThreadId, ThreadSummary};
use mail_logic::follow_up::in_scope;
use mail_store::{Reads, Store, StoreError};

/// How long a conversation stays in History after it was last opened.
pub const KEPT: jiff::SignedDuration = mail_logic::history::KEPT;

/// Note that `thread` was opened at `now`. A store that cannot write it is logged and the open
/// goes ahead: History is a convenience, and failing to keep it must not stop anyone reading.
pub async fn record(store: &Store, thread: ThreadId, now: Timestamp) {
    let recorded = async {
        let mut write = store.write().await?;
        mail_store::history::record(&mut write, thread, now).await?;
        write.commit().await
    };
    recorded
        .await
        .or_log("the open could not be added to History");
}

/// Every conversation opened, newest first, each once, narrowed to `scope`: the History place.
/// What cannot be read is logged and lists nothing.
pub async fn listed(
    reads: &mut impl Reads,
    scope: Option<&Filter>,
    now: Timestamp,
) -> Vec<ThreadSummary> {
    let opened = async {
        let ids: Vec<ThreadId> = mail_store::history::recent(reads)
            .await?
            .into_iter()
            .map(|opened| opened.thread)
            .collect();
        crate::read::summaries_of(reads, &ids).await
    };
    let opened: Result<Vec<ThreadSummary>, StoreError> = opened.await;
    opened
        .or_log_default("History could not be read")
        .into_iter()
        .filter(|summary| in_scope(summary, scope, now))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::AccountId;
    use mail_domain::id::account_id_from_uuid;
    use mail_domain::{
        Address, Body, Change, ChangeId, MailboxRole, Message, MessageId, MessageKey, Patch,
        ReadState, Star,
    };

    fn account(n: u128) -> AccountId {
        account_id_from_uuid(uuid::Uuid::from_u128(0xa0 + n))
    }

    fn thread(n: u128) -> ThreadId {
        ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
    }

    fn day(n: i64) -> Timestamp {
        jiff::civil::date(2026, 9, 28)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            + jiff::SignedDuration::from_hours(24 * n)
    }

    /// One conversation of one message in `owner`'s account.
    async fn put(store: &Store, n: u128, owner: AccountId) {
        let message = Message {
            id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
            thread: thread(n),
            account: owner.clone(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
            ),
            date: day(0),
            from: Some(Address {
                name: None,
                email: "ada@example.test".parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: format!("subject {n}"),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")),
            read: ReadState::Read,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Absent,
            attachments: vec![],
        };
        let mut write = store.write().await.unwrap();
        crate::write::apply(
            &mut write,
            &owner,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message))],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
    }

    fn numbers(list: &[ThreadSummary]) -> Vec<u128> {
        list.iter()
            .map(|summary| summary.id.as_uuid().as_u128() - 0x7000)
            .collect()
    }

    #[tokio::test]
    async fn history_lists_the_newest_open_first_and_narrows_to_a_spaces_accounts() {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(1), "one@example.test").await;
        mail_store::testing::add(&store, &account(2), "two@example.test").await;
        put(&store, 1, account(1)).await;
        put(&store, 2, account(2)).await;
        put(&store, 3, account(1)).await;
        record(&store, thread(1), day(1)).await;
        record(&store, thread(2), day(2)).await;
        record(&store, thread(3), day(3)).await;
        record(&store, thread(1), day(4)).await;

        let mut read = store.read().await.unwrap();
        assert_eq!(numbers(&listed(&mut read, None, day(5)).await), [1, 3, 2]);
        let first = Filter::Account(account(1));
        assert_eq!(
            numbers(&listed(&mut read, Some(&first), day(5)).await),
            [1, 3]
        );
    }

    #[test]
    fn history_is_kept_ninety_days() {
        assert_eq!(KEPT, jiff::SignedDuration::from_hours(24 * 90));
    }
}
