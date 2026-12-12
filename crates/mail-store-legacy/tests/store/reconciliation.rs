//! The rule that makes optimistic apply safe, and the sync edges around it.
//!
//! These are the store's most important tests. The failure they guard against is not a
//! crash — it is a star that flips back under the user's cursor one poll after they set it,
//! or a message that silently duplicates itself the first time Gmail is synced.

use crate::support::*;
use mail_domain::*;
use mail_store_legacy::testing::count;
use mail_store_legacy::{Settle, SqliteStore, Store};

struct Fixture {
    store: SqliteStore,
}

fn fixture() -> Fixture {
    Fixture { store: sqlite() }
}

fn blob(f: &Fixture, bytes: &[u8]) -> BlobId {
    f.store.blobs().put(bytes).unwrap()
}

fn message(f: &Fixture, thread: ThreadId, key: &str, n: i64) -> Message {
    Message {
        id: MessageId::generate(),
        thread,
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(key).unwrap()),
        date: at(n),
        from: Some(Address {
            name: None,
            email: "sender@example.test".parse().unwrap(),
        }),
        to: vec![Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }],
        subject: format!("Subject {n}"),
        rfc_message_id: mail_domain::RfcMessageId::parse(key),
        body: Body::Present {
            text: Some(format!("body {n}")),
            raw: blob(f, format!("raw {n}").as_bytes()),
        },
        ..crate::support::message(0)
    }
}

fn imap(mailbox: &str, uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: mailbox.into(),
        uidvalidity: 1,
        uid,
    }
}

fn ingest_of(mailbox: &str, messages: Vec<Fetched>) -> Ingest {
    Ingest {
        mailbox: MailboxRef {
            account: acct_account(),
            path: mailbox.into(),
        },
        validity: UidValidity::Same,
        cursor: Some(SyncCursor::Imap {
            uidvalidity: 1,
            uidnext: 100,
            modseq: None,
        }),
        messages,
        flags: vec![],
        flag_colors: Vec::new(),
        labels: vec![],
        label_names: Vec::new(),
        provider_threads: Vec::new(),
        gone: vec![],
    }
}

/// Queue a flag change on `m` at 10s, as the window does after applying it here.
fn queue_flags(
    f: &Fixture,
    m: &Message,
    read: Option<ReadState>,
    star: Option<Star>,
    undo: &Patch,
) -> Option<OutboxId> {
    let intent = RemoteIntent::SetFlags {
        messages: vec![m.id],
        read,
        star,
    };
    f.store
        .enqueue(acct_account(), intent, undo, at(10))
        .unwrap()
}

/// `m` arrives at `uid` in `mailbox`.
fn arrive(f: &Fixture, m: &Message, mailbox: &str, uid: u32) {
    let batch = ingest_of(mailbox, vec![fetched(m, imap(mailbox, uid))]);
    f.store
        .ingest(acct_account(), batch, jiff::Timestamp::now())
        .unwrap();
}

fn fetched(m: &Message, remote: RemoteRef) -> Fetched {
    Fetched {
        remote,
        key: m.key.clone(),
        raw: m.body.raw().expect("fixture has a body"),
        message: m.clone(),
    }
}

/// The Gmail case that a `RemoteRef`-as-identity design gets wrong: one message, two mailboxes,
/// two different uids. It must be ONE message with TWO mappings, not two messages, and the
/// deduplication of mappings must not collapse the two: a Gmail message marked read must be
/// marked read in INBOX *and* in All Mail.
#[test]
fn one_message_in_two_mailboxes_is_not_duplicated() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "shared@example.test", 1);

    arrive(&f, &m, "INBOX", 11);
    // Same message, different mailbox, different uid — as Gmail really reports it.
    arrive(&f, &m, "[Gmail]/All Mail", 907);

    let held = count(&f.store, "messages");
    assert_eq!(held, 1, "identity is MessageKey, not RemoteRef");

    let maps = count(&f.store, "remote_map");
    assert_eq!(maps, 2, "both addresses must resolve to that one message");
}

/// The flicker bug. A pending local change must survive an ingest that contradicts it.
#[test]
fn server_truth_does_not_overwrite_a_pending_local_change() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "a@example.test", 1);
    arrive(&f, &m, "INBOX", 5);

    // The user stars it. Applied locally, queued for the server.
    let starred = patch(vec![Change::MessageStar(m.id, Star::Starred)]);
    let undo = patch(vec![Change::MessageStar(m.id, Star::Unstarred)]);
    f.store
        .apply(acct_account(), &starred, jiff::Timestamp::now())
        .unwrap();
    let queued = queue_flags(&f, &m, None, Some(Star::Starred), &undo);
    assert!(
        queued.is_some(),
        "the message has a remote address, so this must queue"
    );

    // A poll lands before the server heard about it, still reporting unstarred.
    let mut stale = ingest_of("INBOX", vec![]);
    stale.flags = vec![(imap("INBOX", 5), ReadState::Unread, Star::Unstarred)];
    f.store
        .ingest(acct_account(), stale, jiff::Timestamp::now())
        .unwrap();

    assert_eq!(
        f.store.message(m.id).unwrap().star,
        Star::Starred,
        "the pending star must be re-layered on top of server truth"
    );
    assert_eq!(f.store.thread(thread).unwrap().summary.star, Star::Starred);
}

/// Once the server confirms, the change stops being pending — otherwise it would be re-layered
/// forever and a later un-star from another client could never land.
#[test]
fn a_confirmed_change_stops_being_re_layered() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "b@example.test", 1);
    arrive(&f, &m, "INBOX", 5);

    let undo = patch(vec![Change::MessageStar(m.id, Star::Unstarred)]);
    f.store
        .apply(
            acct_account(),
            &patch(vec![Change::MessageStar(m.id, Star::Starred)]),
            jiff::Timestamp::now(),
        )
        .unwrap();
    let id = queue_flags(&f, &m, None, Some(Star::Starred), &undo).unwrap();

    f.store.outbox_settle(id, Settle::Ok, at(20)).unwrap();

    // Someone un-stars it elsewhere. That must now win.
    let mut later = ingest_of("INBOX", vec![]);
    later.flags = vec![(imap("INBOX", 5), ReadState::Unread, Star::Unstarred)];
    f.store
        .ingest(acct_account(), later, jiff::Timestamp::now())
        .unwrap();

    assert_eq!(f.store.message(m.id).unwrap().star, Star::Unstarred);
}

/// A permanently refused operation must not leave the user looking at a state that will never
/// become true.
#[test]
fn a_fatal_failure_undoes_the_optimistic_change() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "c@example.test", 1);
    arrive(&f, &m, "INBOX", 5);

    f.store
        .apply(
            acct_account(),
            &patch(vec![Change::MessageMailbox(m.id, MailboxRole::Archive)]),
            jiff::Timestamp::now(),
        )
        .unwrap();
    let undo = patch(vec![Change::MessageMailbox(m.id, MailboxRole::Inbox)]);
    let id = f
        .store
        .enqueue(
            acct_account(),
            RemoteIntent::SetMailbox {
                messages: vec![m.id],
                role: MailboxRole::Archive,
            },
            &undo,
            at(10),
        )
        .unwrap()
        .unwrap();
    assert_eq!(f.store.message(m.id).unwrap().mailbox, MailboxRole::Archive);

    f.store
        .outbox_settle(
            id,
            Settle::Failed {
                reason: "message no longer exists".into(),
                retry: Retry::Fatal,
            },
            at(20),
        )
        .unwrap();

    assert_eq!(
        f.store.message(m.id).unwrap().mailbox,
        MailboxRole::Inbox,
        "undo must be applied"
    );
    assert_eq!(
        f.store.thread(thread).unwrap().summary.mailboxes,
        MailboxSet::only(MailboxRole::Inbox)
    );
    let left = count(&f.store, "outbox");
    assert_eq!(left, 0, "a fatal entry must not be retried forever");
}

/// Vanishing from INBOX is what archiving looks like on Gmail, so a message is only really
/// gone once no mailbox holds it.
#[test]
fn expunge_drops_the_mapping_and_only_then_the_message() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "d@example.test", 1);
    arrive(&f, &m, "INBOX", 5);
    arrive(&f, &m, "[Gmail]/All Mail", 99);

    let mut gone = ingest_of("INBOX", vec![]);
    gone.gone = vec![imap("INBOX", 5)];
    f.store
        .ingest(acct_account(), gone, jiff::Timestamp::now())
        .unwrap();
    assert!(
        f.store.message(m.id).is_ok(),
        "still in All Mail, so still a message"
    );

    let mut gone_too = ingest_of("[Gmail]/All Mail", vec![]);
    gone_too.gone = vec![imap("[Gmail]/All Mail", 99)];
    f.store
        .ingest(acct_account(), gone_too, jiff::Timestamp::now())
        .unwrap();
    assert!(f.store.message(m.id).is_err(), "no mailbox holds it now");
}

/// A UIDVALIDITY reset makes every uid for that mailbox meaningless at once.
#[test]
fn a_uidvalidity_reset_invalidates_the_mailbox_mapping() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "e@example.test", 1);
    arrive(&f, &m, "INBOX", 5);

    let mut reset = ingest_of("INBOX", vec![]);
    reset.validity = UidValidity::Reset;
    f.store
        .ingest(acct_account(), reset, jiff::Timestamp::now())
        .unwrap();

    let maps: i64 = f
        .store
        .raw_connection()
        .query_row(
            "SELECT count(*) FROM remote_map WHERE mailbox = 'INBOX'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(maps, 0, "old uids must not be reused");
    assert!(
        f.store.message(m.id).is_ok(),
        "the message itself is still real"
    );
}

/// A message with no server address cannot be told to the server, and saying so with `None`
/// beats queueing an operation whose recipient list is empty.
#[test]
fn enqueue_returns_none_when_nothing_is_addressable() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "local@example.test", 1);
    f.store
        .apply(
            acct_account(),
            &patch(vec![Change::MessageUpsert(Box::new(m.clone()))]),
            jiff::Timestamp::now(),
        )
        .unwrap();

    let undo = patch(vec![]);
    let queued = queue_flags(&f, &m, Some(ReadState::Read), None, &undo);
    assert!(queued.is_none());
}

/// One message in two mailboxes must be flagged in both, or the next sync reports it unread
/// again from whichever mailbox was missed.
#[test]
fn an_intent_resolves_to_every_address_of_its_messages() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "f@example.test", 1);
    arrive(&f, &m, "INBOX", 5);
    arrive(&f, &m, "[Gmail]/All Mail", 99);

    let undo = patch(vec![]);
    let id = queue_flags(&f, &m, Some(ReadState::Read), None, &undo).unwrap();

    let due = f.store.outbox_due(acct_account(), at(11)).unwrap();
    let entry = due.iter().find(|e| e.id == id).unwrap();
    match &entry.op {
        ProtoOp::SetFlags { remotes, .. } => {
            assert_eq!(remotes.len(), 2, "both mailboxes: {remotes:?}")
        }
        other => panic!("expected SetFlags, got {other:?}"),
    }
}

/// Two operations on one thread must reach the server in the order the user performed them.
#[test]
fn the_outbox_drains_in_insertion_order() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "g@example.test", 1);
    arrive(&f, &m, "INBOX", 5);
    let undo = patch(vec![]);

    let first = queue_flags(&f, &m, Some(ReadState::Read), None, &undo).unwrap();
    let second = f
        .store
        .enqueue(
            acct_account(),
            RemoteIntent::SetMailbox {
                messages: vec![m.id],
                role: MailboxRole::Archive,
            },
            &undo,
            at(9),
        )
        .unwrap()
        .unwrap();

    // Note `second` has an EARLIER next_attempt. Insertion order must still win.
    let due = f.store.outbox_due(acct_account(), at(20)).unwrap();
    assert_eq!(
        due.iter().map(|e| e.id).collect::<Vec<_>>(),
        vec![first, second]
    );
}

/// A retryable failure backs off rather than spinning, and keeps the change pending.
#[test]
fn a_retryable_failure_backs_off_and_stays_queued() {
    let f = fixture();
    let thread = ThreadId::generate();
    let m = message(&f, thread, "h@example.test", 1);
    arrive(&f, &m, "INBOX", 5);
    let undo = patch(vec![]);
    let id = queue_flags(&f, &m, Some(ReadState::Read), None, &undo).unwrap();

    f.store
        .outbox_settle(
            id,
            Settle::Failed {
                reason: "connection reset".into(),
                retry: Retry::Now,
            },
            at(20),
        )
        .unwrap();

    assert!(
        f.store
            .outbox_due(acct_account(), at(20))
            .unwrap()
            .is_empty(),
        "must not be due immediately"
    );
    let later = f.store.outbox_due(acct_account(), at(10_000)).unwrap();
    assert_eq!(later.len(), 1);
    assert_eq!(later[0].attempts, 1);
}

/// `remote_map` grew a row per message per sync, on every protocol.
///
/// SQLite treats NULLs as distinct in a PRIMARY KEY, and every remote_map row has one: the CHECK
/// constraint guarantees exactly one of uid/uidl is NULL. So the key never conflicted, `INSERT OR
/// REPLACE` had nothing to replace, and the table grew for ever. The POP3 row has *two* NULLs in
/// its key, so it had the same hole.
#[test]
fn syncing_the_same_mailbox_again_does_not_duplicate_its_rows() {
    let pop = RemoteRef::Pop {
        uidl: "UID-1".to_owned(),
    };
    for remote in [imap("INBOX", 7), pop] {
        let f = fixture();
        let message = message(&f, ThreadId::generate(), "m1@example.test", 1);
        for _ in 0..3 {
            let batch = ingest_of("INBOX", vec![fetched(&message, remote.clone())]);
            f.store
                .ingest(acct_account(), batch, jiff::Timestamp::now())
                .unwrap();
        }
        assert_eq!(count(&f.store, "remote_map"), 1, "{remote:?}");
    }
}

/// Labels the server reports, against a label change the user has just made.
///
/// The ingest path added for Gmail labels writes server truth directly, which is correct — and
/// only correct because it runs before the re-layer and marks the thread touched. A label the
/// user added a second ago, still queued, must not disappear the moment a survey lands; and the
/// user must be able to *remove* one the server still reports, which is the direction that is
/// easy to get wrong because the server's list is complete and looks authoritative.
mod labels {
    use super::*;

    const LABEL: LabelId = LabelId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000e1"));

    fn with_label(f: &Fixture) {
        f.store
            .apply(
                acct_account(),
                &patch(vec![Change::LabelUpsert(Label {
                    id: LABEL,
                    account: acct_account(),
                    name: "travel".to_owned(),
                    color: None,
                    origin: LabelOrigin::Provider,
                })]),
                jiff::Timestamp::now(),
            )
            .unwrap();
    }

    fn labelled(f: &Fixture, m: MessageId) -> bool {
        f.store.message(m).unwrap().labels.contains(&LABEL)
    }

    /// Apply a label change locally and queue it, as the app does.
    fn queue(f: &Fixture, m: MessageId, membership: Membership) {
        let flip = match membership {
            Membership::In => Membership::Out,
            Membership::Out => Membership::In,
        };
        f.store
            .apply(
                acct_account(),
                &patch(vec![Change::MessageLabel(m, LABEL, membership)]),
                jiff::Timestamp::now(),
            )
            .unwrap();
        let queued = f
            .store
            .enqueue(
                acct_account(),
                RemoteIntent::SetLabels {
                    messages: vec![m],
                    add: if membership == Membership::In {
                        vec![LABEL]
                    } else {
                        Vec::new()
                    },
                    remove: if membership == Membership::Out {
                        vec![LABEL]
                    } else {
                        Vec::new()
                    },
                },
                &patch(vec![Change::MessageLabel(m, LABEL, flip)]),
                at(10),
            )
            .unwrap();
        assert!(queued.is_some(), "the message has a remote address");
    }

    #[test]
    fn a_label_the_user_just_added_survives_a_survey_that_predates_it() {
        let f = fixture();
        let thread = ThreadId::generate();
        let m = message(&f, thread, "a@example.test", 1);
        arrive(&f, &m, "INBOX", 5);
        with_label(&f);
        queue(&f, m.id, Membership::In);
        assert!(labelled(&f, m.id), "applied optimistically");

        // A survey lands before the server heard about it, reporting no labels at all.
        let mut stale = ingest_of("INBOX", vec![]);
        stale.label_names = vec![(imap("INBOX", 5), vec![])];
        f.store
            .ingest(acct_account(), stale, jiff::Timestamp::now())
            .unwrap();

        assert!(
            labelled(&f, m.id),
            "the pending label was wiped by a survey that predates it"
        );
    }

    #[test]
    fn a_label_the_user_just_removed_does_not_come_back() {
        // The direction that is easy to get wrong: the server's list is complete and looks
        // authoritative, so a naive apply puts back exactly what the user took off.
        let f = fixture();
        let thread = ThreadId::generate();
        let m = message(&f, thread, "a@example.test", 1);
        arrive(&f, &m, "INBOX", 5);
        with_label(&f);

        // The server has it labelled, and the user takes the label off.
        let mut sweep = ingest_of("INBOX", vec![]);
        sweep.label_names = vec![(imap("INBOX", 5), vec!["travel".to_owned()])];
        f.store
            .ingest(acct_account(), sweep, jiff::Timestamp::now())
            .unwrap();
        assert!(labelled(&f, m.id));
        queue(&f, m.id, Membership::Out);
        assert!(!labelled(&f, m.id), "applied optimistically");

        // Another survey, still reporting the label the server has not yet been told about.
        let mut stale = ingest_of("INBOX", vec![]);
        stale.label_names = vec![(imap("INBOX", 5), vec!["travel".to_owned()])];
        f.store
            .ingest(acct_account(), stale, jiff::Timestamp::now())
            .unwrap();

        assert!(
            !labelled(&f, m.id),
            "the label the user removed came back on the next poll"
        );
    }

    #[test]
    fn once_the_server_agrees_its_list_is_what_counts() {
        // The other half: a pending change that is confirmed stops being re-layered, or a later
        // change from another client could never land. Same rule as flags.
        let f = fixture();
        let thread = ThreadId::generate();
        let m = message(&f, thread, "a@example.test", 1);
        arrive(&f, &m, "INBOX", 5);
        with_label(&f);
        queue(&f, m.id, Membership::In);

        // The send settles, so nothing is pending any more.
        for entry in f.store.outbox_due(acct_account(), at(20)).unwrap() {
            f.store.outbox_settle(entry.id, Settle::Ok, at(20)).unwrap();
        }

        // Now another client takes the label off, and this one must follow.
        let mut elsewhere = ingest_of("INBOX", vec![]);
        elsewhere.label_names = vec![(imap("INBOX", 5), vec![])];
        f.store
            .ingest(acct_account(), elsewhere, jiff::Timestamp::now())
            .unwrap();

        assert!(
            !labelled(&f, m.id),
            "a confirmed change was still being re-layered, so another client could never remove it"
        );
    }
}

/// An attachment left on the server, and the moment it arrives.
mod remote_parts {
    use super::*;

    fn with_remote_pdf(f: &Fixture) -> Message {
        let mut m = message(f, ThreadId::generate(), "big@example.test", 1);
        m.attachments = vec![Attachment {
            name: "report.pdf".into(),
            mime: mail_domain::media_type::parse("application/pdf"),
            size: 12_000_000,
            content: PartContent::Remote {
                section: "2".parse().unwrap(),
            },
            inline: Inline::Attached,
        }];
        arrive(f, &m, "INBOX", 7);
        m
    }

    #[test]
    fn a_remote_part_is_stored_as_remote_and_found_by_its_address() {
        let f = fixture();
        let m = with_remote_pdf(&f);
        let stored = f.store.message(m.id).unwrap();
        assert_eq!(stored.attachments[0].blob(), None);
        assert_eq!(f.store.remotes_of(m.id).unwrap(), [imap("INBOX", 7)]);
    }

    #[test]
    fn holding_a_part_records_its_blob_and_its_real_size() {
        let f = fixture();
        let m = with_remote_pdf(&f);
        let pdf = blob(&f, b"%PDF-1.4");
        f.store
            .hold_part(m.id, &"2".parse().unwrap(), pdf, 8)
            .unwrap();

        let stored = f.store.message(m.id).unwrap();
        assert_eq!(stored.attachments[0].content, PartContent::Held(pdf));
        assert_eq!(
            stored.attachments[0].size, 8,
            "the server's estimate is replaced"
        );
    }

    #[test]
    fn holding_a_section_the_message_does_not_have_is_an_error() {
        let f = fixture();
        let m = with_remote_pdf(&f);
        let pdf = blob(&f, b"%PDF-1.4");
        let err = f
            .store
            .hold_part(m.id, &"3".parse().unwrap(), pdf, 8)
            .unwrap_err();
        assert!(
            matches!(err, mail_store_legacy::StoreError::NoPart { .. }),
            "{err}"
        );
        // And a part already held is not held twice.
        f.store
            .hold_part(m.id, &"2".parse().unwrap(), pdf, 8)
            .unwrap();
        assert!(
            f.store
                .hold_part(m.id, &"2".parse().unwrap(), pdf, 8)
                .is_err()
        );
    }
}
