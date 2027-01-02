//! History: every conversation the person opened, newest first.
//!
//! Where Today is a Space's few recent tabs that expire, History is the whole record, kept in the
//! store for [`KEPT`] and shared by every Space; a Space only narrows what is listed, to its
//! accounts, as it narrows any place. An open is recorded by [`record`], which the window calls
//! when a conversation is shown, and the store forgets the old ones in the same write.

use crate::error::{CoreError, Logged};
use jiff::Timestamp;
use mail_domain::{Filter, Op, Snooze, ThreadId, ThreadSummary};
use mail_logic::follow_up::in_scope;
use mail_logic::history::Opened;
use mail_store::{Reads, Store, StoreError};
use std::collections::HashSet;
use std::sync::Arc;

/// How long a conversation stays in History after it was last opened.
pub const KEPT: jiff::SignedDuration = mail_logic::history::KEPT;

/// Note that `thread` was opened at `now`. A store that cannot write it is logged and the open
/// goes ahead: History is a convenience, and failing to keep it must not stop anyone reading.
///
/// A conversation that came back from a snooze has been seen once it is opened, so its snooze
/// ends here; one still put off keeps its time.
pub async fn record(store: &Store, thread: ThreadId, now: Timestamp) {
    let recorded = async {
        let mut write = store.write().await?;
        mail_store::history::record(&mut write, thread, now).await?;
        let back = crate::read::summary(&mut write, thread)
            .await?
            .is_some_and(|summary| mail_logic::snooze::back_since(&summary, now).is_some());
        if back {
            let over = Op::SetSnooze(Snooze::Inactive);
            crate::snooze::set(&mut write, thread, over, now).await?;
        }
        write.commit().await?;
        Ok::<(), CoreError>(())
    };
    recorded
        .await
        .or_log("the open could not be added to History");
}

/// Take `thread` out of History. The open it was there for, if it was in it: what [`put_back`]
/// takes. The conversation itself is not touched.
pub async fn forget(store: &Store, thread: ThreadId) -> Result<Option<Opened>, CoreError> {
    let mut write = store.write().await?;
    let had = mail_store::history::forget(&mut write, thread).await?;
    write.commit().await?;
    Ok(had)
}

/// Put back what [`forget`] took out, where it was among the others.
pub async fn put_back(store: &Store, opened: Opened) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    mail_store::history::record(&mut write, opened.thread, opened.at).await?;
    write.commit().await?;
    Ok(())
}

/// Forget what History lists `within` what is on screen: a Space clears its own and leaves the
/// others theirs. No mail is touched.
pub async fn clear(store: &Store, within: &Filter, now: Timestamp) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    for summary in listed(&mut write, None, within, now).await?.threads {
        mail_store::history::forget(&mut write, summary.id).await?;
    }
    write.commit().await?;
    Ok(())
}

/// The History place's rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// The listing the rows were read from, newest open first, whole: what a caller holds to
    /// have the same order again.
    pub taken: Arc<[Opened]>,
    /// The conversations of [`Self::taken`] that are still there and within what was asked,
    /// in its order, each as it is now.
    pub threads: Vec<ThreadSummary>,
}

/// The History place, narrowed to `within`. With nothing `held` it lists every conversation
/// opened, newest first, each once, as the store has it now. With a listing `held` it keeps that
/// order: nothing opened since moves or appears, each conversation is read again, and one taken
/// out of History is left out.
pub async fn listed(
    reads: &mut impl Reads,
    held: Option<&Arc<[Opened]>>,
    within: &Filter,
    now: Timestamp,
) -> Result<Listing, StoreError> {
    let now_in = mail_store::history::recent(reads).await?;
    let (taken, ids): (Arc<[Opened]>, Vec<ThreadId>) = match held {
        Some(held) => {
            let there: HashSet<ThreadId> = now_in.iter().map(|opened| opened.thread).collect();
            let ids = held
                .iter()
                .map(|opened| opened.thread)
                .filter(|thread| there.contains(thread))
                .collect();
            (Arc::clone(held), ids)
        }
        None => {
            let ids = now_in.iter().map(|opened| opened.thread).collect();
            (now_in.into(), ids)
        }
    };
    let threads = crate::read::summaries_of(reads, &ids)
        .await?
        .into_iter()
        .filter(|summary| in_scope(summary, within, now))
        .collect();
    Ok(Listing { taken, threads })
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

    fn message(n: u128) -> MessageId {
        MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n))
    }

    async fn apply(store: &Store, owner: AccountId, changes: Vec<Change>) {
        let mut write = store.write().await.unwrap();
        crate::write::apply(
            &mut write,
            &owner,
            &Patch {
                id: ChangeId::generate(),
                changes,
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
    }

    /// One conversation of one message in `owner`'s account.
    async fn put(store: &Store, n: u128, owner: AccountId) {
        let message = Message {
            id: self::message(n),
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
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Absent,
            attachments: vec![],
        };
        apply(store, owner, vec![Change::MessageUpsert(Box::new(message))]).await;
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
        let every = listed(&mut read, None, &Filter::All, day(5)).await.unwrap();
        assert_eq!(numbers(&every.threads), [1, 3, 2]);
        let first = Filter::Account(account(1));
        let narrowed = listed(&mut read, None, &first, day(5)).await.unwrap();
        assert_eq!(numbers(&narrowed.threads), [1, 3]);
    }

    /// A listing held keeps its order whatever is opened after it, shows each conversation as it
    /// is now, and drops the ones gone; a listing taken afresh has the newest open first.
    #[tokio::test]
    async fn a_held_listing_is_refreshed_in_place_and_never_reordered_or_added_to() {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(1), "one@example.test").await;
        for n in 1..=4 {
            put(&store, n, account(1)).await;
        }
        record(&store, thread(1), day(1)).await;
        record(&store, thread(2), day(2)).await;
        record(&store, thread(3), day(3)).await;
        let held = {
            let mut read = store.read().await.unwrap();
            listed(&mut read, None, &Filter::All, day(3))
                .await
                .unwrap()
                .taken
        };

        record(&store, thread(1), day(4)).await;
        record(&store, thread(4), day(4)).await;
        apply(
            &store,
            account(1),
            vec![
                Change::MessageRead(message(2), ReadState::Unread),
                Change::MessageDelete(message(3)),
            ],
        )
        .await;

        let mut read = store.read().await.unwrap();
        let again = listed(&mut read, Some(&held), &Filter::All, day(4))
            .await
            .unwrap();
        assert_eq!(numbers(&again.threads), [2, 1]);
        assert_eq!(again.threads[0].read, ReadState::Unread);
        assert_eq!(again.taken, held);
        let elsewhere = Filter::Account(account(2));
        let none = listed(&mut read, Some(&held), &elsewhere, day(4))
            .await
            .unwrap();
        assert!(none.threads.is_empty());

        let fresh = listed(&mut read, None, &Filter::All, day(4)).await.unwrap();
        assert_eq!(numbers(&fresh.threads)[2..], [2]);
        let mut newest = numbers(&fresh.threads)[..2].to_vec();
        newest.sort_unstable();
        assert_eq!(newest, [1, 4]);
    }

    #[tokio::test]
    async fn one_taken_out_leaves_a_held_listing_and_comes_back_where_it_was() {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(1), "one@example.test").await;
        for n in 1..=3 {
            put(&store, n, account(1)).await;
            record(&store, thread(n), day(i64::try_from(n).unwrap())).await;
        }
        let shown = async |held: Option<&Arc<[Opened]>>| {
            let mut read = store.read().await.unwrap();
            listed(&mut read, held, &Filter::All, day(4)).await.unwrap()
        };
        let held = shown(None).await.taken;

        let had = forget(&store, thread(2)).await.unwrap().unwrap();
        assert_eq!(numbers(&shown(Some(&held)).await.threads), [3, 1]);
        assert_eq!(forget(&store, thread(2)).await.unwrap(), None);

        put_back(&store, had).await.unwrap();
        assert_eq!(numbers(&shown(None).await.threads), [3, 2, 1]);

        clear(&store, &Filter::Account(account(9)), day(9))
            .await
            .unwrap();
        assert_eq!(
            numbers(&shown(None).await.threads),
            [3, 2, 1],
            "another Space's History was cleared"
        );
        clear(&store, &Filter::All, day(9)).await.unwrap();
        assert!(shown(Some(&held)).await.threads.is_empty());
        let mut read = store.read().await.unwrap();
        let still = crate::read::summary(&mut read, thread(1)).await.unwrap();
        assert!(still.is_some(), "no mail is deleted");
    }

    /// Opening a conversation that came back from its snooze ends the snooze; one still put off
    /// keeps the time it was put off to.
    #[tokio::test]
    async fn opening_a_conversation_back_from_its_snooze_ends_the_snooze() {
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(1), "one@example.test").await;
        // (when it comes back, its snooze once opened on day 3)
        let cases = [
            (1, day(2), Snooze::Inactive),
            (2, day(4), Snooze::Until(day(4))),
        ];
        for (n, at, want) in cases {
            put(&store, n, account(1)).await;
            let put_off = Change::ThreadSnooze(thread(n), Snooze::Until(at));
            apply(&store, account(1), vec![put_off]).await;
            record(&store, thread(n), day(3)).await;
            let mut read = store.read().await.unwrap();
            let summary = crate::read::summary(&mut read, thread(n)).await.unwrap();
            assert_eq!(summary.unwrap().snooze, want, "{n}");
        }
    }
}
