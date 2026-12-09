//! Raw mail in, stored and listable mail out.
//!
//! The seam `mail-proto` cannot cross, tested with real RFC 5322 bytes rather than constructed
//! `Message` values — because what is most likely to be wrong here is what happens to a message
//! with a missing header, a broken date, or no `Message-ID` at all, and those only exist in
//! bytes.

use crate::fixture::{acct_account, inbox, now, store};
use mail_core::runtime::{Arrival, RuntimeError, absorb};
use mail_domain::*;
use mail_store::{SqliteStore, Store};

fn pop(uidl: &str, raw: &str) -> Arrival {
    Arrival {
        remote: RemoteRef::Pop {
            uidl: uidl.to_owned(),
        },
        raw: raw.replace('\n', "\r\n").into_bytes(),
    }
}

/// Absorb `arrivals` into the inbox, as a POP3 pass does.
fn arrive(
    store: &SqliteStore,
    arrivals: Vec<Arrival>,
    headers_only: bool,
) -> Result<Patch, RuntimeError> {
    absorb(
        store,
        acct_account(),
        inbox(),
        Some(SyncCursor::Pop),
        arrivals,
        headers_only,
        now(),
    )
}

fn query(filter: Filter) -> Query {
    Query {
        filter,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    }
}

#[test]
fn a_whole_message_becomes_something_listable_and_searchable() {
    let (store, _dir) = store();
    let raw = "From: Ada Lovelace <ada@example.test>\n\
               To: me@example.test\n\
               Subject: lunch on friday\n\
               Date: Tue, 14 Nov 2023 22:13:20 +0000\n\
               Message-ID: <first@example.test>\n\
               \n\
               Shall we say one o'clock?\n";
    arrive(&store, vec![pop("0000000166aaf64b", raw)], false).unwrap();

    let listed = store
        .threads(&query(Filter::InMailbox(MailboxRole::Inbox)), now())
        .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].subject, "lunch on friday");
    assert_eq!(
        listed.items[0].from.as_ref().unwrap().email,
        "ada@example.test"
    );

    // Searchable through the full-text path, which means the body reached FTS5.
    let found = store
        .threads(
            &query(Filter::Text(TextMatch::Contains("clock".into()))),
            now(),
        )
        .unwrap();
    assert_eq!(found.items.len(), 1, "the body should be searchable");
}

/// The same message arriving twice must not become two.
#[test]
fn a_message_fetched_twice_is_stored_once() {
    let (store, _dir) = store();
    let raw = "From: a@example.test\nSubject: once\nMessage-ID: <dup@example.test>\n\nbody\n";
    for _ in 0..2 {
        arrive(&store, vec![pop("uidl-1", raw)], false).unwrap();
    }
    let count: i64 = mail_store::testing::count(&store, "messages");
    assert_eq!(count, 1, "identity is MessageKey, so a refetch re-maps");
}

/// A reply must join its parent's conversation rather than starting a new one.
#[test]
fn a_reply_joins_the_thread_it_answers_even_across_syncs() {
    let (store, _dir) = store();
    let first = "From: a@example.test\nSubject: plan\nMessage-ID: <p1@example.test>\n\nfirst\n";
    let reply = "From: b@example.test\nSubject: Re: plan\n\
                 Message-ID: <p2@example.test>\nIn-Reply-To: <p1@example.test>\n\
                 References: <p1@example.test>\n\nsecond\n";

    // Two separate passes, because that is what an incremental sync does — and joining across
    // them is what `existing` in the threading call is for.
    arrive(&store, vec![pop("u1", first)], false).unwrap();
    arrive(&store, vec![pop("u2", reply)], false).unwrap();

    let threads = store.threads(&query(Filter::All), now()).unwrap();
    assert_eq!(
        threads.items.len(),
        1,
        "a reply must join, not renumber: {:?}",
        threads.items.iter().map(|t| &t.subject).collect::<Vec<_>>()
    );
    assert_eq!(threads.items[0].message_count, 2);
}

/// Mail in the wild is broken in exactly these ways, and none of them is an error.
#[test]
fn malformed_headers_are_recorded_rather_than_rejected() {
    let (store, _dir) = store();
    let no_message_id = "From: a@example.test\nSubject: anonymous\n\nbody\n";
    let bad_date = "From: b@example.test\nSubject: whenever\n\
                    Date: not a date at all\nMessage-ID: <bd@example.test>\n\nbody\n";
    let no_subject = "From: c@example.test\nMessage-ID: <ns@example.test>\n\nbody\n";

    arrive(
        &store,
        vec![
            pop("u1", no_message_id),
            pop("u2", bad_date),
            pop("u3", no_subject),
        ],
        false,
    )
    .unwrap();

    let threads = store.threads(&query(Filter::All), now()).unwrap();
    assert_eq!(threads.items.len(), 3, "all three are real messages");

    // The unparseable date falls back to the server's. Named exactly, against the one message
    // that has a bad date: this read `all(|t| t.last_date == now() || t.last_date.timestamp() >
    // 0)`, whose second half is true of every date after 1970 — so it passed whatever the
    // fallback did, including not falling back at all.
    let whenever = threads
        .items
        .iter()
        .find(|t| t.subject == "whenever")
        .expect("the message with the unparseable date");
    assert_eq!(
        whenever.last_date,
        now(),
        "an unparseable Date did not fall back to the server's"
    );
}

/// Two messages with no Message-ID and identical headers must not collapse into one.
#[test]
fn messages_with_no_message_id_stay_distinct() {
    let (store, _dir) = store();
    // Same subject, same sender, no Message-ID, no date. Only the remote address differs —
    // which is why it is part of the synthetic key. Without it the user silently loses one.
    let raw = "From: a@example.test\nSubject: identical\n\nbody\n";
    arrive(&store, vec![pop("uidl-a", raw), pop("uidl-b", raw)], false).unwrap();

    let count: i64 = mail_store::testing::count(&store, "messages");
    assert_eq!(count, 2, "two arrivals are two messages");
}

/// A headers-only pass produces listable mail with no body — the whole point of Body::Absent.
#[test]
fn a_headers_only_pass_is_listable_without_a_body() {
    let (store, _dir) = store();
    let raw =
        "From: a@example.test\nSubject: headers first\nMessage-ID: <h@example.test>\n\nbody\n";
    arrive(&store, vec![pop("u1", raw)], true).unwrap();

    let threads = store.threads(&query(Filter::All), now()).unwrap();
    assert_eq!(threads.items.len(), 1);
    assert_eq!(threads.items[0].subject, "headers first");

    let message_id = store.thread(threads.items[0].id).unwrap().messages[0];
    assert_eq!(
        store.message(message_id).unwrap().body,
        Body::Absent,
        "the body must be absent, not empty"
    );

    // And it is exactly the work `Store::unfetched` will find on the next pass.
    assert_eq!(store.unfetched(acct_account(), 10).unwrap().len(), 1);
}

/// One unparseable message must not stop the rest of a maildrop arriving.
#[test]
fn bytes_that_are_not_a_message_are_skipped_not_fatal() {
    let (store, _dir) = store();
    let good = "From: a@example.test\nSubject: fine\nMessage-ID: <g@example.test>\n\nbody\n";
    arrive(
        &store,
        vec![
            Arrival {
                remote: RemoteRef::Pop {
                    uidl: "junk".into(),
                },
                raw: vec![0u8; 64],
            },
            pop("u2", good),
        ],
        false,
    )
    .expect("one bad message must not fail the pass");

    let threads = store.threads(&query(Filter::All), now()).unwrap();
    assert_eq!(threads.items.len(), 1, "the good one still arrived");
}

/// Bytes that are not a message are skipped without stopping the batch, and counted: the pass's
/// cursor moves past them, so the count is the only way anyone learns they were there.
#[test]
fn an_unreadable_arrival_is_skipped_and_counted() {
    let good = "From: Ada Lovelace <ada@example.test>\n\
                Subject: still here\n\
                Message-ID: <kept@example.test>\n\
                \n\
                The rest of the batch arrives.\n";
    for headers_only in [false, true] {
        let (store, _dir) = store();
        let absorbed = mail_core::runtime::absorb_counted(
            &store,
            acct_account(),
            mail_core::runtime::Destination {
                mailbox: inbox(),
                role: MailboxRole::Inbox,
            },
            None,
            vec![pop("good", good), pop("bad", "no header in sight")],
            headers_only,
            now(),
        )
        .unwrap();
        assert_eq!(absorbed.unreadable, 1, "headers only: {headers_only}");
        let stored = absorbed
            .patch
            .changes
            .iter()
            .filter(|change| matches!(change, Change::MessageUpsert(_)))
            .count();
        assert_eq!(stored, 1, "headers only: {headers_only}");
    }
}
