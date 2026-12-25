//! Replying and sending from the command line.
//!
//! The path a reply needs is a draft that persists, an identity to send as, and an envelope that
//! survives into the outbox; these tests cover each of the three.

use crate::store::acct_account;
use jiff::{
    Timestamp,
    tz::{Offset, TimeZone},
};
use mail_app::cli::compose as words;
use mail_core::Store;
use mail_core::compose;
use mail_core::compose::DraftError;
use mail_core::fixtures::in_read;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_ui_kit::view;
use std::sync::Arc;

/// `$call` in a write of its own: committed when it comes back `Ok`, dropped, and so rolled
/// back, when it does not.
macro_rules! writing {
    ($store:expr, |$write:ident| $call:expr) => {{
        let mut $write = $store.write().await.unwrap();
        let done = $call;
        if done.is_ok() {
            $write.commit().await.unwrap();
        }
        done
    }};
}

const IDENTITY: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));
const ORIGINAL: MessageId =
    MessageId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c1"));

fn at(n: i64) -> Timestamp {
    jiff::Timestamp::from_second(1_700_000_000 + n).unwrap()
}

fn identity() -> Identity {
    Identity {
        id: IDENTITY,
        account: acct_account(),
        ..mail_domain::testing::identity()
    }
}

/// A client over `store`, for the calls that keep and read blobs.
fn client(store: &Arc<Store>) -> mail_core::client::Client {
    mail_core::client::Client::open(
        store.clone(),
        mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
    )
}

/// Keep `bytes` as a blob of the store.
async fn put_blob(store: &Arc<Store>, bytes: &[u8]) -> BlobHash {
    client(store)
        .stored()
        .put_blob(bytes)
        .await
        .expect("the blob is kept")
}

/// The bytes of the blob `hash`.
async fn blob_bytes(store: &Arc<Store>, hash: BlobHash) -> Vec<u8> {
    client(store)
        .stored()
        .blob(hash)
        .await
        .expect("the blob is read")
        .expect("the blob is there")
}

/// The drafts of the account.
async fn drafts_of(store: &Store) -> Vec<Draft> {
    in_read!(store, |read| mail_core::read::drafts(
        &mut read,
        &acct_account()
    )
    .await
    .unwrap())
}

/// The draft `id`, if the store holds it.
async fn maybe_draft(store: &Store, id: DraftId) -> Option<Draft> {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap())
}

/// The draft `id`, which the store holds.
async fn draft_of(store: &Store, id: DraftId) -> Draft {
    maybe_draft(store, id).await.expect("the draft is stored")
}

/// What is queued in the outbox of the account, in the order it was queued.
async fn outbox(store: &Store) -> Vec<ProtoOp> {
    mail_core::fixtures::seed::outbox_ops(store, &acct_account()).await
}

/// A store with one account that can actually send, and one message to reply to.
async fn seeded() -> (Arc<Store>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(
        Store::open(&dir.path().join("mail.db"))
            .await
            .expect("the store opens"),
    );

    let mut plan = mail_domain::presets::manual_pop3(
        "me@example.edu",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.example.edu".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.edu".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
    )
    .plan;
    plan.address = "me@example.test".to_owned();
    plan.identities = vec![identity()];

    mail_core::fixtures::seed::add_planned(&store, &acct_account(), &plan, None).await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;

    let raw = put_blob(&store, b"raw original").await;
    let thread = ThreadId::generate();
    let message = Message {
        id: ORIGINAL,
        thread,
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("original@example.test").unwrap()),
        date: at(0),
        from: Some(Address {
            name: Some("Ada Lovelace".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![
            Address {
                name: None,
                email: "me@example.test".parse().unwrap(),
            },
            Address {
                name: None,
                email: "bea@example.test".parse().unwrap(),
            },
        ],
        cc: vec![Address {
            name: None,
            email: "cara@example.test".parse().unwrap(),
        }],
        bcc: vec![],
        subject: "lunch on friday".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("original@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("Shall we say one o'clock?".to_owned()),
            raw,
        },
        attachments: vec![],
    };
    mail_core::write::ingest(
        &store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "u1".to_owned(),
                },
                key: message.key.clone(),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    (store, dir)
}

/// The draft a reply produced, read back from the store.
async fn only_draft(store: &Arc<Store>) -> Draft {
    let drafts = drafts_of(store).await;
    assert_eq!(drafts.len(), 1, "expected exactly one draft");
    drafts.into_iter().next().unwrap()
}

#[test]
fn replying_creates_a_draft_addressed_to_the_sender() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        let out = words::replied(
            &writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "one o'clock suits",
                at(10),
            )
            .await)
            .expect("reply succeeds"),
        );

        let draft = only_draft(&store).await;
        assert_eq!(draft.subject, "Re: lunch on friday");
        assert_eq!(draft.to.len(), 1);
        assert_eq!(draft.to[0].email, "ada@example.test");
        assert!(draft.cc.is_empty(), "a plain reply does not copy anyone");
        assert_eq!(draft.in_reply_to, Some(ORIGINAL));
        assert_eq!(draft.identity, IDENTITY);
        // The id is printed because the next command needs it.
        assert!(out.contains(&draft.id.to_string()), "{out}");
        assert!(out.contains("mailo send"), "{out}");
    });
}

#[test]
fn replying_to_all_keeps_everyone_but_us() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::All,
            "sounds good",
            at(10)
        )
        .await)
        .unwrap();

        let draft = only_draft(&store).await;
        let to: Vec<&str> = draft.to.iter().map(|a| a.email.as_str()).collect();
        assert!(to.contains(&"ada@example.test"), "{to:?}");
        assert!(to.contains(&"bea@example.test"), "{to:?}");
        assert!(
            !to.contains(&"me@example.test")
                && !draft.cc.iter().any(|a| a.email == "me@example.test"),
            "a reply-all that mails ourselves: {draft:?}"
        );
        assert_eq!(
            draft
                .cc
                .iter()
                .map(|a| a.email.as_str())
                .collect::<Vec<_>>(),
            vec!["cara@example.test"],
            "the original Cc stays Cc"
        );
    });
}

#[test]
fn the_reply_body_quotes_the_original_beneath_what_was_written() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "one o'clock suits",
            at(10),
        )
        .await)
        .unwrap();

        let text = only_draft(&store).await.text;
        let written = text
            .find("one o'clock suits")
            .expect("the new text is there");
        let quoted = text
            .find("> Shall we say one o'clock?")
            .expect("the original is quoted");
        assert!(
            written < quoted,
            "the quote must come after the reply:\n{text}"
        );
        assert!(
            text.contains("Ada Lovelace wrote:"),
            "no attribution line:\n{text}"
        );
    });
}

#[test]
fn a_reply_with_nobody_to_send_it_to_says_so_rather_than_offering_to_send_it() {
    crate::lane(async move {
        // Replying to something you sent yourself. `Draft::reply_to` drops your own address, which
        // is right, and the command then printed "send it with: mailo send <id>" for a draft whose
        // send fails with "cannot build a message with no recipients" — and the CLI has no command
        // that adds one, so the advice could not be followed at all.
        let (store, _dir) = seeded().await;
        let own = own_message(&store).await;

        let out = words::replied(
            &writing!(store, |write| compose::draft_reply(
                &mut write,
                own,
                ReplyScope::Sender,
                "to myself",
                at(10)
            )
            .await)
            .unwrap(),
        );

        assert!(out.contains("nobody to send this to"), "{out}");
        assert!(
            !out.contains("mailo send"),
            "it still offers a send that cannot work: {out}"
        );
    });
}

#[test]
fn the_attribution_line_is_in_the_senders_zone_not_utc() {
    crate::lane(async move {
        // This line leaves the machine. It is written into the body of a reply, so a wrong time is
        // wrong in the recipient's mailbox permanently and no later fix reaches it — and it was
        // wrong, because every date in this application was rendered straight off its `Timestamp`.
        // The original here is 22:13 UTC on Tuesday the 14th, which in Taipei is 06:13 on
        // Wednesday the 15th: a different hour, a different day and a different weekday, so an
        // assertion on it cannot pass by accident.
        let (store, _dir) = seeded().await;
        let taipei = TimeZone::fixed(Offset::constant(8));
        writing!(store, |write| compose::draft_reply_in(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "one o'clock suits",
            at(10),
            &taipei,
        )
        .await)
        .unwrap();

        let text = only_draft(&store).await.text;
        assert!(
            text.contains("On Wed, 15 Nov 2023 at 06:13, Ada Lovelace wrote:"),
            "the attribution line is not in the sender's zone:\n{text}"
        );

        // And the same reply written by someone on UTC says what UTC says, so this is a conversion
        // and not eight hours added somewhere.
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply_in(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "one o'clock suits",
            at(10),
            &jiff::tz::TimeZone::UTC,
        )
        .await)
        .unwrap();
        assert!(
            only_draft(&store)
                .await
                .text
                .contains("On Tue, 14 Nov 2023 at 22:13, Ada Lovelace wrote:"),
            "{}",
            only_draft(&store).await.text
        );
    });
}

/// A message this account sent, so a reply to it has nowhere to go.
///
/// `From` is the identity's own address and there is no other recipient, which is the shape
/// `Draft::reply_to` deliberately empties: replying to yourself addresses nobody.
async fn own_message(store: &Arc<Store>) -> MessageId {
    let id = MessageId::generate();
    let raw = put_blob(store, b"raw to self").await;
    let message = Message {
        id,
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("mine@example.test").unwrap()),
        date: at(7),
        from: Some(Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "a note to myself".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("mine@example.test"),
        read: ReadState::Read,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("remember the milk".to_owned()),
            raw,
        },
        attachments: vec![],
    };
    mail_core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "u-self".to_owned(),
                },
                key: message.key.clone(),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    id
}

/// A second message, headers only — the normal mid-sync state.
async fn headers_only(store: &Arc<Store>) -> MessageId {
    let id = MessageId::generate();
    let raw = put_blob(store, b"raw two").await;
    let message = Message {
        id,
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("second@example.test").unwrap()),
        date: at(5),
        from: Some(Address {
            name: Some("Bob".to_owned()),
            email: "bob@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "no body yet".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("second@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    mail_core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "u2".to_owned(),
                },
                key: message.key.clone(),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    id
}

#[test]
fn a_reply_to_a_message_with_no_body_quotes_nothing_rather_than_the_word_none() {
    crate::lane(async move {
        // Mid-sync, headers arrive before bodies, and replying then is normal. A client that
        // renders the absent body into the quote sends that text to the recipient.
        let (store, _dir) = seeded().await;
        let id = headers_only(&store).await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            id,
            ReplyScope::Sender,
            "later",
            at(10)
        )
        .await)
        .unwrap();

        let text = only_draft(&store).await.text;
        assert!(text.contains("later"), "{text}");
        assert!(
            text.contains("Bob wrote:"),
            "the attribution still stands:\n{text}"
        );
        assert!(!text.to_lowercase().contains("none"), "{text}");
        assert!(!text.contains('>'), "nothing should be quoted:\n{text}");
    });
}

#[test]
fn sending_queues_the_draft_without_touching_the_network() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "one o'clock suits",
            at(10),
        )
        .await)
        .unwrap();
        let draft = only_draft(&store).await;

        let (queued, post) = compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            at(20),
        )
        .await
        .expect("send queues");
        let out = words::queued(&queued, &post);
        assert!(out.contains("mailo sync"), "{out}");

        // The submission is in the outbox, with its envelope frozen beside the bytes.
        let due = outbox(&store).await;
        assert_eq!(due.len(), 1, "nothing was queued");
        match &due[0] {
            ProtoOp::Submit {
                draft: queued,
                mail_from,
                rcpt_to,
                ..
            } => {
                assert_eq!(*queued, draft.id);
                assert_eq!(mail_from, "me@example.test");
                assert_eq!(rcpt_to, &vec!["ada@example.test".to_owned()]);
            }
            other => panic!("expected a submission, got {other:?}"),
        }
        assert_eq!(draft_of(&store, draft.id).await.state, SendState::Queued);
    });
}

#[test]
fn the_queued_bytes_are_frozen_against_a_later_edit() {
    crate::lane(async move {
        // The user pressed send on a particular version. A draft edited afterwards — by an autosave
        // that had not yet fired, or by a second window — must not change what goes out.
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "one o'clock suits",
            at(10),
        )
        .await)
        .unwrap();
        let mut draft = only_draft(&store).await;
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            at(20),
        )
        .await
        .unwrap();

        draft.subject = "something else entirely".to_owned();
        draft.updated = at(25);
        writing!(store, |write| compose::save(&mut write, &draft).await)
            .expect_err("a queued draft is not written over");

        let due = outbox(&store).await;
        let ProtoOp::Submit { raw, .. } = &due[0] else {
            panic!("expected a submission");
        };
        let bytes = blob_bytes(&store, *raw).await;
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            text.contains("Re: lunch on friday"),
            "the frozen bytes changed under the edit:\n{text}"
        );
        assert!(!text.contains("something else entirely"), "{text}");
    });
}

#[test]
fn sending_the_same_draft_twice_is_refused() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "yes",
            at(10)
        )
        .await)
        .unwrap();
        let draft = only_draft(&store).await;
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            at(20),
        )
        .await
        .unwrap();
        let sent = SendState::Sent {
            at: at(21),
            message: None,
        };
        mail_core::fixtures::seed::set_draft_state(&store, draft.id, &sent, at(21)).await;

        let err = compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            at(22),
        )
        .await
        .expect_err("already sent")
        .to_string();
        assert!(err.contains("already sent"), "{err}");
    });
}

#[test]
fn an_account_with_no_identity_says_so_instead_of_inventing_a_sender() {
    crate::lane(async move {
        // An account added before identities were created at setup has no row. Guessing a From
        // address is how mail goes out under an address the user does not own, so replying must
        // stop and say what is wrong. The message is there, so it is the identity check that fires.
        let (store, _dir) = seeded().await;
        mail_core::fixtures::seed::delete_identities(&store, &acct_account()).await;

        let err = writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "hi",
            at(10)
        )
        .await)
        .expect_err("no identity to send as")
        .to_string();
        assert!(
            err.starts_with("this account has no identity to send as"),
            "{err}"
        );
        assert!(drafts_of(&store).await.is_empty());
    });
}

#[test]
fn drafts_reports_what_is_waiting() {
    crate::lane(async move {
        let (store, _dir) = seeded().await;
        assert!(
            words::drafts(
                &in_read!(store, |read| compose::drafts(&mut read).await).unwrap(),
                at(30),
                mail_logic::when::HourCycle::H23
            )
            .contains("no drafts")
        );

        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "yes",
            at(10)
        )
        .await)
        .unwrap();
        let listed = words::drafts(
            &in_read!(store, |read| compose::drafts(&mut read).await).unwrap(),
            at(30),
            mail_logic::when::HourCycle::H23,
        );
        assert!(listed.contains("draft"), "{listed}");
        assert!(listed.contains("Re: lunch on friday"), "{listed}");

        let draft = only_draft(&store).await;
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            at(20),
        )
        .await
        .unwrap();
        assert!(
            words::drafts(
                &in_read!(store, |read| compose::drafts(&mut read).await).unwrap(),
                at(30),
                mail_logic::when::HourCycle::H23
            )
            .contains("queued")
        );
    });
}

/// The composer's round trip, without a window.
///
/// The shell's `Composer` component is thin by construction — every decision it makes lives in
/// `view.rs` and every write goes through `compose.rs`. These drive that pair the way the
/// component does, so the part of the shell that can be wrong is covered even though the
/// widgets are not.
mod composer {
    use super::*;
    use view::Composing;

    #[test]
    fn opening_a_reply_then_editing_and_saving_keeps_everything_unshown() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::All,
                "",
                at(10)
            )
            .await)
            .unwrap();

            // What the composer shows, edited the way a user would.
            let mut editing = Composing::of(&draft);
            assert!(editing.to.contains("ada@example.test"), "{}", editing.to);
            editing.body = format!("one o'clock suits\r\n{}", editing.body);
            editing.subject = "Re: lunch on friday (moved)".to_owned();

            let base = draft_of(&store, editing.draft).await;
            let edited = editing.apply_to(&base, at(11)).unwrap();
            writing!(store, |write| compose::save(&mut write, &edited).await).unwrap();

            let reloaded = draft_of(&store, draft.id).await;
            assert_eq!(reloaded.subject, "Re: lunch on friday (moved)");
            assert!(reloaded.text.starts_with("one o'clock suits"));
            // Not shown by the composer, and therefore the things an edit most easily destroys.
            assert_eq!(reloaded.identity, draft.identity);
            assert_eq!(reloaded.in_reply_to, Some(ORIGINAL));
            assert_eq!(drafts_of(&store).await.len(), 1, "a second draft was made");
        });
    }

    #[test]
    fn a_composed_reply_can_be_sent_and_arrives_in_the_outbox() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let mut editing = Composing::of(&draft);
            editing.body = "yes".to_owned();
            // A recipient added by hand, the way the To box is actually used.
            editing.cc = "Bea <bea@example.test>".to_owned();

            let base = draft_of(&store, editing.draft).await;
            let edited = editing.apply_to(&base, at(11)).unwrap();
            writing!(store, |write| compose::save(&mut write, &edited).await).unwrap();
            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                edited.id,
                at(12),
            )
            .await
            .unwrap();

            let due = outbox(&store).await;
            assert_eq!(due.len(), 1);
            let ProtoOp::Submit { rcpt_to, .. } = &due[0] else {
                panic!("expected a submission");
            };
            let mut rcpt = rcpt_to.clone();
            rcpt.sort();
            assert_eq!(
                rcpt,
                vec!["ada@example.test".to_owned(), "bea@example.test".to_owned()],
                "the hand-typed Cc did not reach the envelope"
            );
        });
    }

    #[test]
    fn a_mistyped_recipient_stops_the_save_instead_of_dropping_them() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let mut editing = Composing::of(&draft);
            editing.to = "ada@example.test, bea".to_owned();

            let base = draft_of(&store, editing.draft).await;
            let err = editing
                .apply_to(&base, at(11))
                .expect_err("\"bea\" is not an address");
            assert!(err.starts_with("To:"), "{err}");

            // And the stored draft is untouched, so nothing was half-written.
            assert_eq!(draft_of(&store, draft.id).await.to, draft.to);
        });
    }
}

/// Closing the composer must not cost the user what they typed.
mod closing {
    use super::*;
    use view::Composing;

    /// What the Close button does: save, and only then drop the widgets.
    async fn close(store: &Arc<Store>, editing: &Composing, now: Timestamp) -> Result<(), String> {
        let base = maybe_draft(store, editing.draft)
            .await
            .ok_or_else(|| "no such draft".to_owned())?;
        let edited = editing.apply_to(&base, now)?;
        writing!(store, |write| compose::save(&mut write, &edited).await).map_err(|e| e.to_string())
    }

    #[test]
    fn closing_saves_what_was_typed() {
        crate::lane(async move {
            // The bug: Close called close_composer directly and threw away everything since the
            // last Save, behind a comment saying that could not happen.
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let mut editing = Composing::of(&draft);
            editing.body = "a paragraph nobody clicked Save on".to_owned();

            close(&store, &editing, at(11))
                .await
                .expect("closing saves");
            assert!(
                mail_core::fixtures::in_read!(store, |read| mail_core::read::draft(
                    &mut read, draft.id
                )
                .await
                .unwrap()
                .expect("the draft is kept"))
                .text
                .contains("a paragraph nobody clicked Save on"),
                "closing the composer lost the text"
            );
        });
    }

    #[test]
    fn a_recipient_that_does_not_parse_refuses_the_close_rather_than_the_text() {
        crate::lane(async move {
            // Staying open is the point: a typo in the To box must not cost the paragraph.
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let mut editing = Composing::of(&draft);
            editing.body = "worth keeping".to_owned();
            editing.to = "nonsense".to_owned();

            assert!(close(&store, &editing, at(11)).await.is_err());
            // Nothing was written, and the composer stays open holding the text.
            assert_eq!(draft_of(&store, draft.id).await.text, draft.text);
            assert_eq!(editing.body, "worth keeping");
        });
    }
}

/// Discarding a draft, which nothing in the application could do.
///
/// The composer's "Discard" closed the pane without saving. For a draft that had never been
/// saved that is the same thing; for every other draft it is not, and `Composing`'s own doc
/// comment says which case is real: "the draft this edits — it already exists in the store
/// before the composer opens". A reply is written to the store the moment it is created and a
/// draft opened from the drafts list came off disk, so the discarded draft was still in Drafts
/// afterwards, for ever. Drafts could be made and never unmade.
mod discarding {
    use super::*;

    async fn a_draft(store: &Arc<Store>) -> DraftId {
        writing!(store, |write| compose::draft_reply(
            &mut write,
            ORIGINAL,
            ReplyScope::Sender,
            "never mind",
            at(10)
        )
        .await)
        .unwrap()
        .id
    }

    #[test]
    fn a_discarded_draft_is_gone_from_the_store() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let id = a_draft(&store).await;
            assert_eq!(drafts_of(&store).await.len(), 1, "it was saved");

            let subject = writing!(store, |write| compose::discard(&mut write, id).await).unwrap();

            assert_eq!(subject, "Re: lunch on friday", "it names what went");
            assert!(
                drafts_of(&store).await.is_empty(),
                "the draft outlived being discarded"
            );
            assert!(
                maybe_draft(&store, id).await.is_none(),
                "and cannot be fetched by id"
            );
        });
    }

    #[test]
    fn a_draft_that_is_already_on_its_way_is_not_deleted_underneath_the_outbox() {
        crate::lane(async move {
            // `Queued` means the next sync will pick it up, and `Sending` may already be on the
            // wire. Deleting either leaves the outbox draining something that is not there.
            for state in [SendState::Queued, SendState::Sending] {
                let (store, _dir) = seeded().await;
                let id = a_draft(&store).await;
                let mut draft = draft_of(&store, id).await;
                draft.state = state.clone();
                writing!(store, |write| compose::save(&mut write, &draft).await).unwrap();

                let why = writing!(store, |write| compose::discard(&mut write, id).await)
                    .unwrap_err()
                    .to_string();
                assert!(why.contains("queued for delivery"), "{why}");
                assert_eq!(
                    drafts_of(&store).await.len(),
                    1,
                    "it was deleted anyway from {state:?}"
                );
            }
        });
    }

    #[test]
    fn a_failed_send_waiting_to_retry_is_withdrawn_with_its_draft() {
        crate::lane(async move {
            // A send refused by the server backs off for a day, still queued, while the draft reads
            // `Failed`. Discarding the draft has to withdraw the send too, or the outbox sends the
            // message anyway the next day.
            let (store, _dir) = seeded().await;
            let id = a_draft(&store).await;
            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                id,
                at(20),
            )
            .await
            .unwrap();
            let failed = SendState::Failed {
                reason: "535 5.7.139".to_owned(),
                retry: Retry::NeedsReauth,
            };
            mail_core::fixtures::seed::set_draft_state(&store, id, &failed, at(21)).await;
            assert_eq!(outbox(&store).await.len(), 1, "precondition");

            writing!(store, |write| compose::discard(&mut write, id).await).unwrap();

            assert!(
                outbox(&store).await.is_empty(),
                "the discarded message would still have been sent"
            );
        });
    }

    #[test]
    fn a_draft_that_was_already_sent_can_still_be_cleared_away() {
        crate::lane(async move {
            // A `Sent` draft is a record of something that happened, not work in progress, and the
            // drafts list is the only place it shows up. Refusing to remove it would make the list
            // unclearable.
            let (store, _dir) = seeded().await;
            let id = a_draft(&store).await;
            let mut draft = draft_of(&store, id).await;
            draft.state = SendState::Sent {
                at: at(20),
                message: None,
            };
            writing!(store, |write| compose::save(&mut write, &draft).await).unwrap();

            writing!(store, |write| compose::discard(&mut write, id).await).unwrap();
            assert!(drafts_of(&store).await.is_empty());
        });
    }

    #[test]
    fn discarding_something_that_is_not_there_is_an_error_not_a_panic() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let err = writing!(store, |write| compose::discard(
                &mut write,
                DraftId::generate()
            )
            .await)
            .expect_err("no such draft")
            .to_string();
            assert!(err.starts_with("no such draft"), "{err}");
        });
    }
}

/// Forwarding: `Draft::forward_of`, reached from the command line.
mod forwarding {
    use super::*;

    fn taipei() -> TimeZone {
        TimeZone::fixed(Offset::constant(8))
    }

    fn to() -> Vec<Address> {
        vec![Address {
            name: Some("Bea".to_owned()),
            email: "bea@example.test".parse().unwrap(),
        }]
    }

    #[test]
    fn a_forward_carries_the_original_beneath_a_header_block() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            writing!(store, |write| compose::draft_forward_in(
                &mut write,
                ORIGINAL,
                &to(),
                "thought you should see this",
                at(10),
                &taipei(),
            )
            .await)
            .unwrap();

            let draft = only_draft(&store).await;
            assert_eq!(draft.subject, "Fwd: lunch on friday");
            assert_eq!(draft.to, to(), "a forward goes where it is told");
            assert_eq!(draft.forward_of, Some(ORIGINAL));
            assert_eq!(draft.in_reply_to, None, "a forward answers nothing");

            let text = &draft.text;
            // What was written, then the block, then the message — in that order.
            let note = text.find("thought you should see this").expect("the note");
            let block = text
                .find("---------- Forwarded message ----------")
                .expect("block");
            let body = text
                .find("Shall we say one o'clock?")
                .expect("the original text");
            assert!(note < block && block < body, "out of order:\n{text}");
            // A forward passes the message on; it does not answer it. Every client writes it
            // unmarked beneath a header block, and a recipient who sees "> " reads it as a reply.
            assert!(
                !text.contains("> Shall we say one o'clock?"),
                "the original was quoted like a reply:\n{text}"
            );

            // The headers a recipient needs to judge it, in the sender's zone: the original is
            // 22:13 on Tuesday the 14th in UTC and 06:13 on Wednesday the 15th in Taipei.
            assert!(
                text.contains("From: Ada Lovelace <ada@example.test>"),
                "{text}"
            );
            assert!(text.contains("Date: Wed, 15 Nov 2023 at 06:13"), "{text}");
            assert!(text.contains("Subject: lunch on friday"), "{text}");
            assert!(
                text.contains("To: me@example.test, bea@example.test"),
                "{text}"
            );
            assert!(text.contains("Cc: cara@example.test"), "{text}");
        });
    }

    #[test]
    fn what_the_command_prints_names_the_draft_and_how_to_send_it() {
        crate::lane(async move {
            // The CLI-facing half, which is also the one that decides the zone: `forward` defaults
            // to `Local` where `draft_forward_in` is told. Asserted on the text a person reads.
            let (store, _dir) = seeded().await;
            let out = words::forwarded(
                &writing!(store, |write| compose::forward(
                    &mut write,
                    ORIGINAL,
                    &to(),
                    "fyi",
                    compose::Carry::Inline,
                    at(10),
                )
                .await)
                .unwrap(),
            );

            assert!(out.contains("Fwd: lunch on friday"), "{out}");
            assert!(out.contains("Bea <bea@example.test>"), "{out}");
            let draft = only_draft(&store).await;
            assert!(
                out.contains(&format!("mailo send {}", draft.id)),
                "it does not say how to send it: {out}"
            );
            // No double-space check here, unlike the prose messages: this output is an
            // aligned table — `  to      …` — and the runs of spaces are the alignment.
            assert!(
                out.contains("  to      "),
                "the columns are not aligned: {out:?}"
            );
        });
    }

    #[test]
    fn a_forward_with_no_body_yet_still_carries_the_message() {
        crate::lane(async move {
            // What the shell's Forward button produces: a draft with no note and no recipients, for
            // the user to fill in. The message must already be in it, or there is nothing to send.
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_forward_in(
                &mut write,
                ORIGINAL,
                &[],
                "",
                at(10),
                &taipei()
            )
            .await)
            .unwrap();
            assert!(draft.to.is_empty());
            assert!(
                draft
                    .text
                    .contains("---------- Forwarded message ----------")
            );
            assert!(draft.text.contains("Shall we say one o'clock?"));
        });
    }

    #[test]
    fn a_message_whose_body_never_arrived_forwards_its_headers_and_nothing_else() {
        crate::lane(async move {
            // Mid-sync. Quoting the word "None" is what this avoids — the same case `quoted` has.
            let (store, _dir) = seeded().await;
            let id = headers_only(&store).await;
            let draft = writing!(store, |write| compose::draft_forward_in(
                &mut write,
                id,
                &to(),
                "",
                at(10),
                &taipei()
            )
            .await)
            .unwrap();
            assert!(
                draft
                    .text
                    .contains("---------- Forwarded message ----------")
            );
            assert!(!draft.text.contains("None"), "{}", draft.text);
        });
    }
}

/// Forwarding a message as an attachment: the message itself, carried as `message/rfc822`.
mod forwarding_as_an_attachment {
    use super::*;

    /// A message as a server sends it, with an 8-bit body and an attachment of its own.
    const SENT: &str = "From: Ada Lovelace <ada@example.test>\r\n\
        To: me@example.test\r\n\
        Subject: The engine notes\r\n\
        Date: Tue, 14 Nov 2023 22:13:20 +0000\r\n\
        Message-ID: <notes@example.test>\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
        \r\n\
        --b1\r\n\
        Content-Type: text/plain; charset=utf-8\r\n\
        Content-Transfer-Encoding: 8bit\r\n\
        \r\n\
        Les notes, enfin — voilà.\r\n\
        --b1\r\n\
        Content-Type: application/octet-stream; name=\"table.bin\"\r\n\
        Content-Disposition: attachment; filename=\"table.bin\"\r\n\
        Content-Transfer-Encoding: base64\r\n\
        \r\n\
        //4AAQ==\r\n\
        --b1--\r\n";

    fn bea() -> Vec<Address> {
        vec![Address {
            name: Some("Bea".to_owned()),
            email: "bea@example.test".parse().unwrap(),
        }]
    }

    /// Store `raw` as a message with `attachments`, and return its id.
    async fn stored(store: &Arc<Store>, raw: &[u8], attachments: Vec<Attachment>) -> MessageId {
        let id = MessageId::generate();
        let blob = put_blob(store, raw).await;
        let key = MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("{id}@example.test")).unwrap(),
        );
        let message = Message {
            id,
            thread: ThreadId::generate(),
            account: acct_account(),
            key: key.clone(),
            date: at(5),
            from: Some(Address {
                name: Some("Ada Lovelace".to_owned()),
                email: "ada@example.test".parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: "The engine notes".to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: None,
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Present {
                text: None,
                raw: blob,
            },
            attachments,
        };
        mail_core::write::ingest(
            store,
            &acct_account(),
            Ingest {
                mailbox: MailboxRef {
                    account: acct_account(),
                    path: "INBOX".to_owned(),
                },
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Pop),
                messages: vec![Fetched {
                    remote: RemoteRef::Pop {
                        uidl: id.to_string(),
                    },
                    key,
                    raw: blob,
                    message,
                }],
                flags: vec![],
                flag_colors: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            &[],
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
        id
    }

    async fn queued(store: &Arc<Store>) -> Vec<u8> {
        let due = outbox(store).await;
        let ProtoOp::Submit { raw, .. } = &due[0] else {
            panic!("expected a submission");
        };
        blob_bytes(store, *raw).await
    }

    /// The round trip: what goes out carries the stored message, and that part parses back to
    /// exactly the bytes that were stored.
    #[test]
    fn the_attachment_that_goes_out_is_the_message_byte_for_byte() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let id = stored(&store, SENT.as_bytes(), vec![]).await;
            let draft = writing!(store, |write| compose::draft_forward_attached(
                &mut write,
                id,
                &bea(),
                "see below",
                at(10)
            )
            .await)
            .unwrap();
            assert_eq!(draft.subject, "Fwd: The engine notes");
            assert_eq!(draft.forward_of, Some(id));
            assert!(draft.text.contains("see below"), "{}", draft.text);
            assert!(
                !draft.text.contains("Forwarded message"),
                "the message went inline as well:\n{}",
                draft.text
            );

            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft.id,
                at(30),
            )
            .await
            .expect("send queues");
            let out = queued(&store).await;
            let parsed = mail_domain::mime::parse(&out).unwrap();
            assert_eq!(
                parsed.attachments.len(),
                1,
                "{}",
                String::from_utf8_lossy(&out)
            );
            let carried = &parsed.attachments[0];
            assert_eq!(carried.mime, "message/rfc822");
            assert_eq!(carried.name, "The engine notes.eml");
            assert_eq!(
                String::from_utf8_lossy(&carried.bytes),
                SENT,
                "the carried message is not the stored one"
            );
            let inner = mail_domain::mime::parse(&carried.bytes).unwrap();
            assert_eq!(inner.text.as_deref(), Some("Les notes, enfin — voilà."));
            assert_eq!(inner.attachments[0].bytes, [0xff, 0xfe, 0x00, 0x01]);

            let text = String::from_utf8_lossy(&out).to_ascii_lowercase();
            let part = &text[text.find("message/rfc822").unwrap()..];
            let header = &part[..part.find("\r\n\r\n").unwrap()];
            assert!(
                header.contains("content-transfer-encoding: 8bit"),
                "RFC 2046 §5.2.1 allows only 7bit, 8bit or binary:\n{header}"
            );
        });
    }

    #[test]
    fn the_command_line_says_what_is_attached() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let id = stored(&store, SENT.as_bytes(), vec![]).await;
            let out = words::forwarded(
                &writing!(store, |write| compose::forward(
                    &mut write,
                    id,
                    &bea(),
                    "",
                    compose::Carry::Attached,
                    at(10)
                )
                .await)
                .unwrap(),
            );
            assert!(out.contains("  attached The engine notes.eml"), "{out}");
        });
    }

    #[test]
    fn a_message_whose_body_never_arrived_is_refused() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let id = headers_only(&store).await;
            let why = writing!(store, |write| compose::draft_forward_attached(
                &mut write,
                id,
                &bea(),
                "",
                at(10)
            )
            .await)
            .unwrap_err()
            .to_string();
            assert!(why.contains("not been downloaded"), "{why}");
            assert!(
                drafts_of(&store).await.is_empty(),
                "a refused forward left a draft"
            );
        });
    }

    /// A large IMAP message is stored rebuilt from its parts, its attachments left on the server.
    /// Those bytes are not the message as sent, and must not go out as if they were.
    #[test]
    fn a_message_rebuilt_from_its_parts_is_refused_even_once_its_parts_are_fetched() {
        crate::lane(async move {
            let rebuilt = SENT.replace(
                "Content-Transfer-Encoding: base64\r\n\r\n//4AAQ==\r\n",
                "Content-Transfer-Encoding: base64\r\nX-Mailo-Remote-Section: 2\r\n\
             X-Mailo-Remote-Octets: 8\r\n\r\n\r\n",
            );
            let part = |content| Attachment {
                name: "table.bin".to_owned(),
                mime: mail_domain::media_type::parse("application/octet-stream"),
                size: 4,
                content,
                inline: Inline::Attached,
            };
            let cases = [
                (
                    "its attachment still on the server",
                    part(PartContent::Remote {
                        section: "2".parse().unwrap(),
                    }),
                ),
                (
                    "its attachment fetched since",
                    part(PartContent::Held(BlobHash::of(b"part"))),
                ),
            ];
            for (name, attachment) in cases {
                let (store, _dir) = seeded().await;
                // A held part is a row of the blob table.
                put_blob(&store, b"part").await;
                let id = stored(&store, rebuilt.as_bytes(), vec![attachment]).await;
                let why = writing!(store, |write| compose::draft_forward_attached(
                    &mut write,
                    id,
                    &bea(),
                    "",
                    at(10)
                )
                .await)
                .expect_err(name)
                .to_string();
                assert!(why.contains("rebuilt"), "{name}: {why}");
                assert!(why.contains("inline"), "{name}: says what to do: {why}");
                assert!(drafts_of(&store).await.is_empty(), "{name}");
            }
        });
    }
}

/// Signatures: `Identity.signature`, set by a command, shown in the composer and appended when
/// a message is sent.
mod signatures {
    use super::*;

    async fn set(store: &Arc<Store>, text: Option<&str>) {
        writing!(store, |write| compose::set_signature(
            &mut write,
            acct_account(),
            text
        )
        .await)
        .unwrap();
    }

    /// The delimiter is `-- ` with its trailing space: RFC 3676 §4.3 names that string, and
    /// every client that trims a signature when quoting looks for it. `--` without the space is
    /// a different line and gets quoted back at people for the rest of the thread.
    ///
    /// The signature is the identity's default for replies, at the end under the quoted
    /// original, as Apple Mail puts it unless asked to put it above.
    #[test]
    fn a_reply_carries_the_signature_beneath_what_was_written() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            set(&store, Some("Ada Lovelace\nAnalytical Engines Ltd")).await;

            writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "one o'clock suits",
                at(10),
            )
            .await)
            .unwrap();
            let text = only_draft(&store).await.text;

            let written = text.find("one o'clock suits").expect("what was written");
            let delimiter = text.find("\r\n-- \r\n").expect("the signature delimiter");
            let sig = text.find("Analytical Engines").expect("the signature");
            let quote = text.find("Ada Lovelace wrote:").expect("the attribution");
            assert!(written < quote, "the quote came first:\n{text}");
            assert!(
                quote < delimiter && delimiter < sig,
                "out of order:\n{text}"
            );
        });
    }

    #[test]
    fn a_forward_is_signed_too() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            set(&store, Some("Ada")).await;
            writing!(store, |write| compose::draft_forward(
                &mut write,
                ORIGINAL,
                &[Address {
                    name: None,
                    email: "bea@example.test".parse().unwrap(),
                }],
                "passing this on",
                at(10),
            )
            .await)
            .unwrap();

            let text = only_draft(&store).await.text;
            let note = text.find("passing this on").unwrap();
            let delimiter = text.find("\r\n-- \r\n").unwrap();
            let block = text.find("---------- Forwarded message").unwrap();
            assert!(
                note < delimiter && delimiter < block,
                "out of order:\n{text}"
            );
        });
    }

    /// An account with no signature must not gain a bare `-- ` line, which other clients read as
    /// "everything below is a signature" and hide. `mailo signature you@x < /dev/null` and a file
    /// of blank lines are both "take it off".
    #[test]
    fn an_absent_blank_or_cleared_signature_leaves_no_delimiter() {
        crate::lane(async move {
            // Each row is the signatures set in turn, and what the last one says.
            type Row = (
                &'static str,
                &'static [Option<&'static str>],
                Option<&'static str>,
            );
            const CASES: &[Row] = &[
                ("never set", &[], None),
                ("only whitespace", &[Some("   \n\n  ")], None),
                ("set, then cleared", &[Some("Ada"), None], Some("cleared")),
            ];
            for (name, steps, says) in CASES {
                let (store, _dir) = seeded().await;
                let mut out = String::new();
                for text in *steps {
                    out = words::signature(
                        &writing!(store, |write| compose::set_signature(
                            &mut write,
                            acct_account(),
                            *text
                        )
                        .await)
                        .unwrap(),
                    );
                }
                if let Some(said) = says {
                    assert!(out.contains(said), "{name}: {out}");
                }
                writing!(store, |write| compose::draft_reply(
                    &mut write,
                    ORIGINAL,
                    ReplyScope::Sender,
                    "hi",
                    at(10)
                )
                .await)
                .unwrap();
                let text = only_draft(&store).await.text;
                assert!(!text.contains("-- "), "{name}: {text:?}");
            }
        });
    }
}

/// Writing to someone who has not written first.
///
/// A draft that is not a reply or a forward, so mail can be begun and not only answered. The
/// first test sends to an address that appears nowhere in the seeded store.
mod writing_to_someone_new {
    use super::*;

    fn stranger() -> Vec<Address> {
        vec![Address {
            name: None,
            // Deliberately not `ada@example.test`: nobody at this address has ever written to
            // us, so no reply or forward could reach it and only a new message can.
            email: "kim@elsewhere.test".parse().unwrap(),
        }]
    }

    #[test]
    fn a_message_can_be_written_to_someone_who_never_wrote_first() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &stranger(),
                "dinner on saturday",
                "are you free?",
                at(10),
            )
            .await)
            .expect("a new message needs no original");

            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft.id,
                at(20),
            )
            .await
            .expect("send queues");
            let due = outbox(&store).await;
            assert_eq!(due.len(), 1, "nothing was queued");
            match &due[0] {
                ProtoOp::Submit {
                    mail_from, rcpt_to, ..
                } => {
                    assert_eq!(mail_from, "me@example.test");
                    assert_eq!(rcpt_to, &vec!["kim@elsewhere.test".to_owned()]);
                }
                other => panic!("expected a submission, got {other:?}"),
            }
        });
    }

    #[test]
    fn it_starts_a_thread_rather_than_joining_one() {
        crate::lane(async move {
            // The difference between this and a reply, on the wire. A new message that carried
            // `In-Reply-To` would be filed by the recipient's client under a conversation they have
            // never seen, which is the one way this can go wrong invisibly to the sender.
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &stranger(),
                "hello",
                "",
                at(10)
            )
            .await)
            .unwrap();
            assert_eq!(draft.in_reply_to, None);
            assert_eq!(draft.forward_of, None);

            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft.id,
                at(20),
            )
            .await
            .unwrap();
            let due = outbox(&store).await;
            let ProtoOp::Submit { raw, .. } = &due[0] else {
                panic!("expected a submission");
            };
            let bytes = blob_bytes(&store, *raw).await;
            let text = String::from_utf8_lossy(&bytes);
            assert!(
                !text.contains("In-Reply-To:"),
                "a message that answers nothing claimed to answer something:\n{text}"
            );
            assert!(!text.contains("References:"), "{text}");
            // And it is a real message regardless. Read as header lines rather than as substrings
            // of the whole blob: `To: <kim@elsewhere.test>` is how the builder writes an address,
            // and a `contains` that happened to be right about the angle brackets would still be
            // matching a body that quoted the word.
            let header = |name: &str| -> Option<String> {
                text.lines()
                    .take_while(|line| !line.is_empty())
                    .find_map(|line| line.strip_prefix(name)?.trim().to_owned().into())
            };
            assert_eq!(
                header("To:").as_deref(),
                Some("<kim@elsewhere.test>"),
                "{text}"
            );
            assert_eq!(header("Subject:").as_deref(), Some("hello"), "{text}");
        });
    }

    #[test]
    fn what_the_command_prints_names_the_draft_and_how_to_send_it() {
        crate::lane(async move {
            // A command that leaves a draft behind has to say what will finish it.
            let (store, _dir) = seeded().await;
            let out = words::composed(
                &writing!(store, |write| compose::new_sealed_message(
                    &mut write,
                    None,
                    [&stranger(), &[], &[]],
                    "dinner on saturday",
                    "are you free?",
                    (ReceiptRequest::Unrequested, None, None),
                    at(10),
                )
                .await)
                .expect("one account needs no --from"),
            );
            let draft = only_draft(&store).await;
            assert!(out.contains(&draft.id.to_string()), "{out}");
            assert!(out.contains("kim@elsewhere.test"), "{out}");
            assert!(out.contains("dinner on saturday"), "{out}");
            assert!(out.contains(&format!("mailo send {}", draft.id)), "{out}");
        });
    }

    #[test]
    fn copies_are_kept_and_listed() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let blind = vec![Address {
                name: None,
                email: "lee@elsewhere.test".parse().unwrap(),
            }];
            let out = words::composed(
                &writing!(store, |write| compose::new_sealed_message(
                    &mut write,
                    None,
                    [&stranger(), &[], &blind],
                    "s",
                    "",
                    (ReceiptRequest::Unrequested, None, None),
                    at(10),
                )
                .await)
                .unwrap(),
            );
            assert!(out.contains("bcc     lee@elsewhere.test"), "{out}");
            assert_eq!(only_draft(&store).await.bcc, blind);
        });
    }

    #[test]
    fn a_message_can_ask_for_a_read_receipt() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let out = words::composed(
                &writing!(store, |write| compose::new_sealed_message(
                    &mut write,
                    None,
                    [&stranger(), &[], &[]],
                    "figures",
                    "",
                    (ReceiptRequest::Requested, None, None),
                    at(10),
                )
                .await)
                .unwrap(),
            );
            assert!(out.contains("asks for a read receipt"), "{out}");
            // Kept on the stored draft, so a send tomorrow still asks.
            assert_eq!(only_draft(&store).await.receipt, ReceiptRequest::Requested);
        });
    }

    #[test]
    fn the_subject_is_left_exactly_as_written() {
        crate::lane(async move {
            // No `Re:`, no `Fwd:`. Both constructors prefix, and reusing either one here would have
            // been the obvious shortcut and the wrong message.
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &stranger(),
                "Re: lunch",
                "",
                at(10)
            )
            .await)
            .unwrap();
            assert_eq!(draft.subject, "Re: lunch", "the subject was rewritten");
        });
    }

    #[test]
    fn the_signature_is_carried_but_nothing_is_quoted() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            writing!(store, |write| compose::set_signature(
                &mut write,
                acct_account(),
                Some("Ada")
            )
            .await)
            .unwrap();
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &stranger(),
                "hello",
                "hi there",
                at(10),
            )
            .await)
            .unwrap();
            assert!(draft.text.contains("hi there"), "{:?}", draft.text);
            assert!(draft.text.contains("\r\n-- \r\nAda"), "{:?}", draft.text);
            // There is no original, so there is nothing to quote and no attribution line to write.
            assert!(!draft.text.contains('>'), "{:?}", draft.text);
            assert!(!draft.text.contains("wrote:"), "{:?}", draft.text);
        });
    }
}

/// Which account a new message leaves from — the one free choice in the application.
mod choosing_the_sender {
    use super::*;

    fn acct_second() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a2"))
    }
    const SECOND_IDENTITY: IdentityId =
        IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"));

    /// Add a second sending account, as someone with a work address and a personal one has.
    async fn also(store: &Arc<Store>) {
        let mut plan = mail_domain::presets::manual_pop3(
            "me@example.edu",
            &mail_domain::presets::ManualPop3 {
                pop3: mail_domain::Endpoint {
                    host: "pop.example.edu".to_owned(),
                    port: 995,
                    tls: mail_domain::Tls::Implicit,
                },
                smtp: mail_domain::Endpoint {
                    host: "smtp.example.edu".to_owned(),
                    port: 465,
                    tls: mail_domain::Tls::Implicit,
                },
                login: None,
            },
        )
        .plan;
        plan.address = "work@example.test".to_owned();
        plan.identities = vec![Identity {
            id: SECOND_IDENTITY,
            account: acct_second(),
            from: Address::new("work@example.test".parse().unwrap()),
            ..identity()
        }];
        mail_core::fixtures::seed::add_planned(store, &acct_second(), &plan, None).await;
    }

    #[test]
    fn one_account_needs_no_question() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            assert_eq!(
                in_read!(store, |read| compose::account_for(&mut read, None).await).unwrap(),
                acct_account()
            );
        });
    }

    #[test]
    fn two_accounts_and_no_answer_is_refused_rather_than_guessed() {
        crate::lane(async move {
            // The failure this prevents is silent: a message that goes out from the wrong address
            // looks fine to the sender and wrong to everyone who receives it.
            let (store, _dir) = seeded().await;
            also(&store).await;
            let refused = in_read!(store, |read| compose::account_for(&mut read, None).await)
                .expect_err("a guess is not an answer")
                .to_string();
            assert!(refused.contains("me@example.test"), "{refused}");
            assert!(refused.contains("work@example.test"), "{refused}");
        });
    }

    #[test]
    fn an_address_that_was_named_is_used() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            also(&store).await;
            assert_eq!(
                in_read!(store, |read| compose::account_for(
                    &mut read,
                    Some("work@example.test")
                )
                .await)
                .unwrap(),
                acct_second()
            );
            // Addresses are not case sensitive, and nobody types their own the same way twice.
            assert_eq!(
                in_read!(store, |read| compose::account_for(
                    &mut read,
                    Some("WORK@example.test")
                )
                .await)
                .unwrap(),
                acct_second()
            );
        });
    }

    #[test]
    fn an_address_that_is_not_here_says_which_ones_are() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            also(&store).await;
            let refused = in_read!(store, |read| compose::account_for(
                &mut read,
                Some("nobody@example.test")
            )
            .await)
            .expect_err("that is not an account")
            .to_string();
            assert!(refused.contains("work@example.test"), "{refused}");
        });
    }

    #[test]
    fn changing_the_account_moves_the_identity_with_it() {
        crate::lane(async move {
            // Both columns or neither. `identity` is a foreign key into the *new* account's
            // identities, so moving one without the other leaves a draft that cannot be sent — and
            // the failure would arrive at Send, long after the choice was made.
            let (store, _dir) = seeded().await;
            also(&store).await;
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &[],
                "",
                "",
                at(10)
            )
            .await)
            .unwrap();
            assert_eq!(draft.identity, IDENTITY);

            let moved = writing!(store, |write| compose::move_draft_to(
                &mut write,
                draft.id,
                acct_second(),
                at(11)
            )
            .await)
            .expect("it moves");
            assert_eq!(moved.account, acct_second());
            assert_eq!(
                moved.identity, SECOND_IDENTITY,
                "the draft kept an identity belonging to the account it left"
            );

            // And it is the stored row that moved, not just the value returned.
            let reread = draft_of(&store, draft.id).await;
            assert_eq!(reread.account, acct_second());
            assert_eq!(reread.identity, SECOND_IDENTITY);
        });
    }

    #[test]
    fn moving_to_an_account_with_no_identity_leaves_the_draft_alone() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            also(&store).await;
            mail_core::fixtures::seed::delete_identities(&store, &acct_second()).await;
            let draft = writing!(store, |write| compose::draft_new(
                &mut write,
                acct_account(),
                &[],
                "",
                "",
                at(10)
            )
            .await)
            .unwrap();

            writing!(store, |write| compose::move_draft_to(
                &mut write,
                draft.id,
                acct_second(),
                at(11)
            )
            .await)
            .expect_err("an account with no identity cannot send");
            let reread = draft_of(&store, draft.id).await;
            assert_eq!(reread.account, acct_account(), "the draft was moved anyway");
            assert_eq!(reread.identity, IDENTITY);
        });
    }
}

/// Attaching a file.
///
/// The first test below asserts against the bytes that leave rather than against the draft row:
/// a row can hold a `PendingAttachment` that the sent message never carries.
mod carrying_a_file {
    use super::*;

    async fn a_draft(store: &Arc<Store>) -> DraftId {
        writing!(store, |write| compose::draft_new(
            &mut write,
            acct_account(),
            &[Address {
                name: None,
                email: "kim@elsewhere.test".parse().unwrap(),
            }],
            "the report",
            "here it is",
            at(10),
        )
        .await)
        .unwrap()
        .id
    }

    async fn queued_bytes(store: &Arc<Store>) -> String {
        let due = outbox(store).await;
        let ProtoOp::Submit { raw, .. } = &due[0] else {
            panic!("expected a submission");
        };
        let bytes = blob_bytes(store, *raw).await;
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn an_attached_file_reaches_the_bytes_that_go_out() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;

            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "report.txt",
                b"the whole report",
                at(20)
            )
            .await)
            .expect("a draft can carry a file");
            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft,
                at(30),
            )
            .await
            .expect("send queues");

            let text = queued_bytes(&store).await;
            assert!(
                text.contains("multipart/mixed"),
                "the message is not multipart, so nothing is attached to it:\n{text}"
            );
            assert!(text.contains("report.txt"), "{text}");
            assert!(text.contains("text/plain"), "{text}");
            assert!(
                text.contains("filename=\"report.txt\""),
                "named but not as an attachment:\n{text}"
            );
            // And the contents. The builder picks `7bit` for a file that is already clean ASCII, so
            // this one goes out as itself — asserted as what the message actually carries rather
            // than as what an encoder would have produced.
            assert!(
                text.contains("the whole report"),
                "the file was named but its bytes never went:\n{text}"
            );
        });
    }

    #[test]
    fn a_file_that_is_not_text_survives_the_encoding() {
        crate::lane(async move {
            // The other half: bytes that cannot go out as themselves are base64'd, and a file that
            // arrives corrupted is worse than one that never arrives. The expected value is written
            // out rather than computed, because a test that encodes with the same idea as the code
            // agrees with it whether or not either is right.
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "tiny.bin",
                &[0xff, 0xfe, 0x00, 0x01],
                at(20)
            )
            .await)
            .unwrap();
            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft,
                at(30),
            )
            .await
            .unwrap();

            let text = queued_bytes(&store).await;
            assert!(text.contains("filename=\"tiny.bin\""), "{text}");
            assert!(
                text.contains("//4AAQ=="),
                "four bytes of binary did not survive:\n{text}"
            );
        });
    }

    #[test]
    fn the_name_it_goes_out_under_cannot_forge_a_header() {
        crate::lane(async move {
            // The same rule that decides where an *incoming* attachment may be written, applied in
            // the other direction. A name is about to become part of a header, and a newline in one
            // is a header of the attacker's choosing — here, of the sender's own careless choosing.
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            let carried = writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "../../etc/passwd\r\nBcc: someone@elsewhere.test",
                b"x",
                at(20),
            )
            .await)
            .expect("a hostile name is cleaned, not refused");
            let name = &carried.attachments[0].name;
            assert!(!name.contains(".."), "{name}");
            assert!(!name.contains('\r') && !name.contains('\n'), "{name:?}");
            assert!(!name.contains('/'), "{name}");
        });
    }

    #[test]
    fn a_file_too_large_to_send_is_refused_while_it_is_being_attached() {
        crate::lane(async move {
            // Refused here rather than at Send. A message that is written, addressed and only then
            // rejected leaves the sender with nothing useful to do about it.
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            let huge = vec![0u8; (mail_logic::compose::ATTACHMENT_BUDGET + 1) as usize];
            let refused = writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "huge.bin",
                &huge,
                at(20)
            )
            .await)
            .expect_err("over the budget")
            .to_string();
            assert!(refused.contains("refuse"), "{refused}");
            assert_eq!(
                draft_of(&store, draft).await.attachments.len(),
                0,
                "the refusal still attached it"
            );
        });
    }

    #[test]
    fn the_budget_counts_what_is_already_there() {
        crate::lane(async move {
            // Three files that each fit and together do not. Measuring only the newest is how a
            // message grows past what the server will take, one acceptable file at a time.
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            let two_fifths = vec![7u8; (mail_logic::compose::ATTACHMENT_BUDGET / 5 * 2) as usize];
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "one.bin",
                &two_fifths,
                at(20)
            )
            .await)
            .unwrap();
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "two.bin",
                &two_fifths,
                at(21)
            )
            .await)
            .unwrap();
            let refused = writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "three.bin",
                &two_fifths,
                at(22)
            )
            .await)
            .expect_err("the third goes over")
            .to_string();
            assert!(refused.contains("refuse"), "{refused}");
            assert_eq!(draft_of(&store, draft).await.attachments.len(), 2);
        });
    }

    #[test]
    fn a_draft_already_on_its_way_does_not_gain_a_file() {
        crate::lane(async move {
            // The bytes were frozen at Send. Attaching afterwards would put a file on a draft that
            // is not what is going to be delivered, which is worse than refusing.
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft,
                at(30),
            )
            .await
            .unwrap();
            let refused = writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "late.txt",
                b"too late",
                at(31)
            )
            .await)
            .expect_err("it is already queued")
            .to_string();
            assert!(refused.contains("on its way"), "{refused}");
        });
    }

    #[test]
    fn taking_one_back_off_leaves_the_rest() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "one.txt",
                b"first",
                at(20)
            )
            .await)
            .unwrap();
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "two.txt",
                b"second",
                at(21)
            )
            .await)
            .unwrap();

            let left = writing!(store, |write| compose::detach(&mut write, draft, 0, at(22))
                .await)
            .expect("it comes off");
            assert_eq!(left.attachments.len(), 1);
            assert_eq!(left.attachments[0].name, "two.txt");
            // And the stored row moved, not just the value returned.
            assert_eq!(draft_of(&store, draft).await.attachments.len(), 1);
        });
    }

    #[test]
    fn detaching_something_that_is_not_there_is_an_error_not_a_panic() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            let refused = writing!(store, |write| compose::detach(&mut write, draft, 3, at(22))
                .await)
            .expect_err("there is no number 3")
            .to_string();
            assert!(refused.contains("no attachment number 3"), "{refused}");
        });
    }

    #[test]
    fn the_type_is_guessed_from_the_name_and_falls_back_to_bytes() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "notes.pdf",
                b"%PDF",
                at(20)
            )
            .await)
            .unwrap();
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "mystery.qqq",
                b"..",
                at(21)
            )
            .await)
            .unwrap();
            let carried = draft_of(&store, draft).await;
            assert_eq!(carried.attachments[0].mime, "application/pdf");
            assert_eq!(
                carried.attachments[1].mime, "application/octet-stream",
                "an unknown extension must say `bytes`, not guess"
            );
        });
    }

    #[test]
    fn a_file_on_disk_is_attached_under_its_own_name() {
        crate::lane(async move {
            let (store, dir) = seeded().await;
            let path = dir.path().join("minutes.md");
            std::fs::write(&path, b"# minutes").unwrap();

            let draft = a_draft(&store).await;
            let carried = writing!(store, |write| compose::attach_file(
                &mut write,
                draft,
                &path,
                at(20)
            )
            .await)
            .expect("it reads");
            assert_eq!(carried.attachments[0].name, "minutes.md");
            assert_eq!(carried.attachments[0].mime, "text/markdown");
        });
    }

    #[test]
    fn what_a_draft_carries_can_be_listed_with_its_sizes() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            assert!(
                words::attached(
                    &in_read!(store, |read| compose::attachments_of(&mut read, draft)
                        .await)
                    .unwrap()
                )
                .contains("nothing attached")
            );

            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "report.txt",
                b"0123456789",
                at(20)
            )
            .await)
            .unwrap();
            let listed = words::attached(
                &in_read!(store, |read| compose::attachments_of(&mut read, draft)
                    .await)
                .unwrap(),
            );
            assert!(listed.contains("report.txt"), "{listed}");
            assert!(listed.contains("10 B"), "{listed}");

            // The same list the composer shows, from the same place.
            let carried = draft_of(&store, draft).await;
            let shown = in_read!(store, |read| compose::attached_to(&mut read, &carried)
                .await);
            let shown: Vec<(&str, &str)> = shown
                .iter()
                .map(|file| (file.name.as_str(), file.size.as_str()))
                .collect();
            assert_eq!(shown, vec![("report.txt", "10 B")]);
        });
    }

    /// A photo of soft gradients, `width` × `height`, as a JPEG.
    fn photo(width: u32, height: u32) -> Vec<u8> {
        let picture = image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 255 / width) as u8, (y * 255 / height) as u8, 90])
        });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(picture)
            .write_to(
                &mut std::io::Cursor::new(&mut out),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        out
    }

    #[test]
    fn pictures_sent_smaller_go_smaller_and_the_draft_keeps_the_originals() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = a_draft(&store).await;
            let original = photo(1600, 1200);
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "beach.jpg",
                &original,
                at(20)
            )
            .await)
            .unwrap();
            writing!(store, |write| compose::attach_bytes(
                &mut write,
                draft,
                "notes.bin",
                &[0xff; 300],
                at(21)
            )
            .await)
            .unwrap();

            // Weighed before it goes: smaller at Small than as it is, and one picture to change.
            let carried = draft_of(&store, draft).await;
            let weight = in_read!(store, |read| compose::weigh(&mut read, &carried).await);
            let limit = mail_logic::compose::weight::SendLimit::USUAL;
            assert_eq!(weight.pictures(), 1);
            assert!(
                weight.against(mail_logic::picture::PictureSize::Small, limit)
                    < weight.against(mail_logic::picture::PictureSize::Actual, limit)
            );

            compose::queue_reminding(
                &store,
                &mail_core::Vault::in_memory(),
                &mail_logic::protection::no_passphrase,
                (draft, mail_logic::picture::PictureSize::Small),
                (mail_logic::compose::Leaves::Now, None),
                at(30),
            )
            .await
            .expect("send queues");

            let due = outbox(&store).await;
            let ProtoOp::Submit { raw, .. } = &due[0] else {
                panic!("expected a submission");
            };
            let sent = mail_domain::mime::parse(&blob_bytes(&store, *raw).await).unwrap();
            let names: Vec<&str> = sent.attachments.iter().map(|a| a.name.as_str()).collect();
            assert_eq!(names, ["beach.jpg", "notes.bin"]);
            let beach = image::load_from_memory(&sent.attachments[0].bytes).unwrap();
            assert_eq!((beach.width(), beach.height()), (640, 480), "sent at Small");
            assert_eq!(
                sent.attachments[1].bytes, [0xff; 300],
                "a file that is not a picture"
            );

            // The draft still holds the photo as it was attached.
            let kept = draft_of(&store, draft).await;
            assert_eq!(blob_bytes(&store, kept.attachments[0].blob).await, original);
        });
    }
}

/// An image put in the body: stored on the draft as one of its parts, kept out of the list of
/// files, read back when the draft reopens, and sent inside the HTML's `multipart/related`.
mod inline_images {
    use super::*;
    use mail_core::CoreError;

    /// A PNG's signature and a little more: stored and sent, never drawn.
    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nnot really a picture";

    #[test]
    fn only_a_picture_a_reader_draws_inline_goes_in_the_body() {
        crate::lane(async move {
            let cases: [(&str, Option<&str>); 6] = [
                ("photo.png", Some("image/png")),
                ("Cat.JPG", Some("image/jpeg")),
                ("loop.gif", Some("image/gif")),
                ("small.webp", Some("image/webp")),
                // An SVG is a document that can carry script.
                ("drawing.svg", None),
                ("notes.txt", None),
            ];
            for (name, expect) in cases {
                let (store, _dir) = seeded().await;
                let draft = writing!(store, |write| compose::draft_reply(
                    &mut write,
                    ORIGINAL,
                    ReplyScope::Sender,
                    "",
                    at(10)
                )
                .await)
                .unwrap();
                let put = writing!(store, |write| compose::attach_inline(
                    &mut write,
                    draft.id,
                    name,
                    PNG,
                    at(11)
                )
                .await);
                match (put, expect) {
                    (Ok((stored, cid)), Some(mime)) => {
                        let part = stored.attachments.last().expect("a part");
                        assert_eq!(part.mime, mime, "{name}");
                        assert_eq!(part.cid.as_ref(), Some(&cid), "{name}");
                        assert!(
                            in_read!(store, |read| compose::attached_to(&mut read, &stored).await)
                                .is_empty(),
                            "{name}"
                        );
                    }
                    (Err(CoreError::Draft(DraftError::NotAnInlineImage { .. })), None) => {}
                    (other, _) => panic!("{name}: {other:?}"),
                }
            }
        });
    }

    #[test]
    fn two_pictures_get_two_names() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let (_, first) = writing!(store, |write| compose::attach_inline(
                &mut write,
                draft.id,
                "a.png",
                PNG,
                at(11)
            )
            .await)
            .unwrap();
            let (_, second) = writing!(store, |write| compose::attach_inline(
                &mut write,
                draft.id,
                "a.png",
                PNG,
                at(12)
            )
            .await)
            .unwrap();
            assert_ne!(first, second);
        });
    }

    #[test]
    fn an_image_in_the_body_reopens_and_is_sent_inline() {
        crate::lane(async move {
            let (store, _dir) = seeded().await;
            let draft = writing!(store, |write| compose::draft_reply(
                &mut write,
                ORIGINAL,
                ReplyScope::Sender,
                "",
                at(10)
            )
            .await)
            .unwrap();
            let (mut stored, cid) = writing!(store, |write| compose::attach_inline(
                &mut write,
                draft.id,
                "photo.png",
                PNG,
                at(11)
            )
            .await)
            .unwrap();
            stored.text = "Look\r\n[image]\r\n".to_owned();
            stored.html = Some(format!("<p>Look</p><img alt=\"\" src=\"cid:{cid}\">"));
            writing!(store, |write| compose::save(&mut write, &stored).await).unwrap();

            // Reopened, the part is there for the body to draw.
            let reopened = draft_of(&store, draft.id).await;
            let parts = in_read!(store, |read| compose::inline_parts(&mut read, &reopened)
                .await);
            assert_eq!(parts.len(), 1);
            assert_eq!(parts[0].bytes, PNG);
            assert_eq!(parts[0].inline, Inline::Embedded { cid: cid.clone() });

            compose::send(
                &store,
                &mail_core::Vault::unavailable(),
                &mail_logic::protection::no_passphrase,
                draft.id,
                at(20),
            )
            .await
            .expect("send queues");
            let due = outbox(&store).await;
            let ProtoOp::Submit { raw, .. } = &due[0] else {
                panic!("expected a submission");
            };
            let bytes = blob_bytes(&store, *raw).await;
            let text = String::from_utf8_lossy(&bytes).to_ascii_lowercase();
            assert!(text.contains("multipart/related"), "{text}");
            assert!(
                text.contains(&format!(
                    "content-id: <{}>",
                    cid.as_str().to_ascii_lowercase()
                )),
                "{text}"
            );
            let sent = mail_domain::mime::parse(&bytes).unwrap();
            assert!(
                sent.attachments
                    .iter()
                    .any(|part| part.inline == Inline::Embedded { cid: cid.clone() }
                        && part.bytes == PNG),
                "the image went out as the message's own part"
            );
        });
    }
}
