//! The other ways to answer or pass on a message: a reply quoting only the selection, a reply to
//! the list, a redirect, and a new message made from an old one (`compose::modes`).
//!
//! Each is driven against a store with one account that can send, and messages whose stored bytes
//! are real messages, since a list's address and a redirect both come out of those bytes.

use crate::support::{account, now};
use jiff::Timestamp;
use mail_core::CoreError;
use mail_core::Store;
use mail_core::compose::DraftError;
use mail_core::compose::{self, Saying};
use mail_core::fixtures::{in_read, in_write, seed};
use mail_domain::*;
use mail_logic::compose::{Answer, Quote};
use mail_store::account::{self, NewAccount};
use mail_store::message as stored_message;
use tempfile::TempDir;

const ME: IdentityId = IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));
const ALIAS: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"));

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// A store whose one account sends through `outgoing`, as `me@example.test` and, second, an
/// alias. Keep the folder as long as the store.
async fn seeded(outgoing: Outgoing) -> (TempDir, Store) {
    let (dir, store) = seed::open().await;
    let mut plan = mail_domain::presets::manual_pop3(
        "me@example.test",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.test".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
    )
    .plan;
    plan.outgoing = outgoing;
    let identities = [
        (ME, "me@example.test", Some("Me"), IsDefault::Default),
        (ALIAS, "alias@example.test", None, IsDefault::Alternate),
    ]
    .map(|(id, email, name, default)| Identity {
        id,
        from: Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        },
        ..seed::identity(&account(), email, default)
    });
    in_write!(store, |write| {
        account::put(
            &mut write,
            &NewAccount {
                id: &account(),
                plan: &plan,
                caps: None,
                at: now(),
            },
        )
        .await
        .unwrap();
        for identity in &identities {
            account::insert_identity(&mut write, identity)
                .await
                .unwrap();
        }
    });
    (dir, store)
}

fn smtp() -> Outgoing {
    Outgoing::Smtp(Endpoint {
        host: "smtp.example.test".to_owned(),
        port: 465,
        tls: Tls::Implicit,
    })
}

/// What a message is, for [`message`].
struct Stored<'a> {
    from: Address,
    to: Vec<Address>,
    cc: Vec<Address>,
    bcc: Vec<Address>,
    /// Header fields beyond the usual ones, each ending `\r\n`.
    extra: &'a str,
    text: &'a str,
    attachment: Option<&'a [u8]>,
}

impl Default for Stored<'_> {
    fn default() -> Self {
        Stored {
            from: addr(Some("Ada Lovelace"), "ada@example.test"),
            to: vec![addr(None, "me@example.test")],
            cc: vec![addr(None, "cara@example.test")],
            bcc: vec![],
            extra: "",
            text: "Shall we say one o'clock?\r\nOr two.",
            attachment: None,
        }
    }
}

/// Store `stored` in the inbox, its bytes a real message carrying its header fields.
async fn message(store: &Store, stored: Stored<'_>) -> MessageId {
    let id = MessageId::generate();
    let rfc = format!("{}@example.test", uuid::Uuid::new_v4());
    let bytes = format!(
        "From: {}\r\nTo: {}\r\nCc: {}\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\n\
         Message-ID: <{rfc}>\r\nSubject: lunch on friday\r\n{}\r\n{}\r\n",
        Address::join(std::slice::from_ref(&stored.from)),
        Address::join(&stored.to),
        Address::join(&stored.cc),
        stored.extra,
        stored.text,
    );
    in_write!(store, |write| {
        let raw = mail_store::blob::put(&mut write, bytes.as_bytes())
            .await
            .unwrap();
        let parts = match stored.attachment {
            Some(bytes) => vec![stored_message::Part {
                name: Some("plan.pdf".to_owned()),
                mime: "application/pdf".to_owned(),
                size: bytes.len() as u64,
                inline: Inline::Attached,
                content: stored_message::Content::Held(
                    mail_store::blob::put(&mut write, bytes).await.unwrap(),
                ),
            }],
            None => Vec::new(),
        };
        let record = stored_message::Record {
            id,
            thread: ThreadId::generate(),
            account: account(),
            key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&rfc).unwrap()),
            rfc_message_id: mail_domain::RfcMessageId::parse(&rfc),
            in_reply_to: None,
            references: vec![],
            date: at(0),
            subject: "lunch on friday".to_owned(),
            from: Some(stored.from),
            reply_to: vec![],
            to: stored.to,
            cc: stored.cc,
            bcc: stored.bcc,
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            role: MailboxRole::Inbox,
            labels: vec![],
            body: stored_message::Body::Whole {
                raw,
                text: Some(stored.text.to_owned()),
            },
            parts,
        };
        stored_message::put_all(&mut write, &[record], at(0))
            .await
            .unwrap();
    });
    id
}

/// What the account's outbox holds that is due at `at`.
async fn due(store: &Store, at: Timestamp) -> Vec<mail_store::outbox::Entry> {
    in_read!(store, |read| mail_store::outbox::due(
        &mut read,
        &account(),
        at
    )
    .await
    .unwrap())
}

/// The message `id`, as it is stored.
async fn held(store: &Store, id: MessageId) -> Message {
    in_read!(store, |read| mail_core::read::message(&mut read, id)
        .await
        .unwrap()
        .expect("the message is stored"))
}

/// The draft `id`, if it is stored.
async fn draft_of(store: &Store, id: DraftId) -> Option<Draft> {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap())
}

fn emails(list: &[Address]) -> Vec<&str> {
    list.iter().map(|a| a.email.as_str()).collect()
}

/// The quoted lines of a reply's text, without their `> `.
fn quoted(text: &str) -> Vec<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("> "))
        .collect()
}

#[tokio::test]
async fn a_reply_to_a_selection_quotes_only_what_was_selected() {
    let (_dir, store) = seeded(smtp()).await;
    let id = message(&store, Stored::default()).await;
    let selected = in_write!(store, |write| compose::draft_answer_in(
        &mut write,
        id,
        Saying {
            to: Answer::Scope(ReplyScope::Sender),
            quote: Quote::Selection("one o'clock\n"),
            body: "",
        },
        at(10),
        &jiff::tz::TimeZone::UTC,
        &mail_logic::compose::Writing::PLAIN,
    )
    .await
    .unwrap());
    assert_eq!(quoted(&selected.text), ["one o'clock"]);
    assert!(
        selected.text.contains(", Ada Lovelace wrote:"),
        "the attribution line stays: {}",
        selected.text
    );
    assert_eq!(emails(&selected.to), ["ada@example.test"]);
    assert_eq!(selected.in_reply_to, Some(id));

    // Nothing but space selected is no selection: the whole of it is quoted.
    let whole = in_write!(store, |write| compose::draft_answer_in(
        &mut write,
        id,
        Saying {
            to: Answer::Scope(ReplyScope::Sender),
            quote: Quote::Selection(" \n "),
            body: "",
        },
        at(10),
        &jiff::tz::TimeZone::UTC,
        &mail_logic::compose::Writing::PLAIN,
    )
    .await
    .unwrap());
    assert_eq!(
        quoted(&whole.text),
        ["Shall we say one o'clock?", "Or two."]
    );
    assert_eq!(
        draft_of(&store, selected.id).await.unwrap().text,
        selected.text
    );
}

#[tokio::test]
async fn a_reply_to_the_list_goes_to_its_list_post_address_and_nobody_else() {
    let (_dir, store) = seeded(smtp()).await;
    let id = message(
        &store,
        Stored {
            extra: "List-Id: Rust <rust.lists.example.test>\r\n\
                    List-Post: <mailto:rust@lists.example.test>\r\n",
            ..Stored::default()
        },
    )
    .await;
    let draft = in_write!(store, |write| compose::draft_answer(
        &mut write,
        id,
        Answer::List,
        Quote::Whole,
        at(10),
        &mail_logic::compose::Writing::PLAIN,
    )
    .await
    .unwrap());
    assert_eq!(emails(&draft.to), ["rust@lists.example.test"]);
    assert!(draft.cc.is_empty() && draft.bcc.is_empty());
    assert_eq!(draft.subject, "Re: lunch on friday");
    assert_eq!(draft.in_reply_to, Some(id), "it threads as a reply");
    assert_eq!(
        quoted(&draft.text),
        ["Shall we say one o'clock?", "Or two."]
    );

    let original = held(&store, id).await;
    assert_eq!(
        emails(&in_read!(store, |read| compose::list_post(
            &mut read, &original
        )
        .await
        .unwrap())),
        ["rust@lists.example.test"]
    );

    for extra in ["", "List-Post: NO\r\n"] {
        let plain = message(
            &store,
            Stored {
                extra,
                ..Stored::default()
            },
        )
        .await;
        let mut write = store.write().await.unwrap();
        let answered = compose::draft_answer(
            &mut write,
            plain,
            Answer::List,
            Quote::Whole,
            at(10),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await;
        assert!(
            matches!(answered, Err(CoreError::Draft(DraftError::NoListPost))),
            "{extra:?}"
        );
    }
}

#[tokio::test]
async fn edit_as_new_copies_recipients_subject_text_and_files_and_answers_nothing() {
    let (_dir, store) = seeded(smtp()).await;
    // A message of the person's own, from the alias, as Sent keeps it: its blind copy named.
    let sent = message(
        &store,
        Stored {
            from: addr(None, "alias@example.test"),
            to: vec![addr(Some("Bea"), "bea@example.test")],
            cc: vec![addr(None, "cara@example.test")],
            bcc: vec![addr(None, "dee@example.test")],
            text: "The plan is attached.\r\n-- \r\nMe",
            attachment: Some(b"%PDF-1.4 plan"),
            ..Stored::default()
        },
    )
    .await;
    let draft = in_write!(store, |write| compose::draft_again(
        &mut write,
        sent,
        at(10),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(
        draft.identity, ALIAS,
        "it leaves from the address it left from"
    );
    assert_eq!(emails(&draft.to), ["bea@example.test"]);
    assert_eq!(emails(&draft.cc), ["cara@example.test"]);
    assert_eq!(emails(&draft.bcc), ["dee@example.test"]);
    assert_eq!(draft.subject, "lunch on friday", "no Re: or Fwd:");
    assert_eq!(
        draft.text, "The plan is attached.\r\n-- \r\nMe",
        "not signed a second time"
    );
    assert_eq!(draft.attachments.len(), 1);
    assert_eq!(draft.attachments[0].name, "plan.pdf");
    assert_eq!(
        in_read!(store, |read| mail_store::blob::get(
            &mut read,
            &draft.attachments[0].blob
        )
        .await
        .unwrap()
        .unwrap()),
        b"%PDF-1.4 plan"
    );
    assert_eq!((draft.in_reply_to, draft.forward_of), (None, None));
    assert_eq!(draft.state, SendState::Editing);
    assert_eq!(
        draft_of(&store, draft.id).await.as_ref(),
        Some(&draft),
        "it is saved"
    );

    // Someone else's message leaves from the address it reached.
    let received = message(&store, Stored::default()).await;
    assert_eq!(
        in_write!(store, |write| compose::draft_again(
            &mut write,
            received,
            at(10),
            &mail_logic::compose::Writing::PLAIN
        )
        .await
        .unwrap())
        .identity,
        ME
    );
}

#[tokio::test]
async fn a_redirect_queues_the_original_unchanged_to_the_new_recipients() {
    let (_dir, store) = seeded(smtp()).await;
    let id = message(
        &store,
        Stored {
            to: vec![addr(None, "alias@example.test")],
            ..Stored::default()
        },
    )
    .await;
    let original = held(&store, id).await;
    let before = in_read!(store, |read| mail_store::blob::get(
        &mut read,
        &original.body.raw().unwrap()
    )
    .await
    .unwrap()
    .unwrap());

    let to = [addr(Some("Bea"), "bea@example.test")];
    let went = in_write!(store, |write| compose::redirect(
        &mut write,
        id,
        &to,
        jiff::SignedDuration::ZERO,
        at(10)
    )
    .await
    .unwrap());
    assert_eq!(went.to, ["bea@example.test"]);

    let due = due(&store, at(20)).await;
    assert_eq!(due.len(), 1, "one submission");
    let ProtoOp::Submit {
        draft,
        raw,
        mail_from,
        rcpt_to,
        ..
    } = &due[0].op
    else {
        panic!("a submission, not {:?}", due[0].op);
    };
    assert_eq!(
        mail_from, "alias@example.test",
        "from the address it reached"
    );
    assert_eq!(rcpt_to, &["bea@example.test".to_owned()]);
    assert!(
        draft_of(&store, *draft).await.is_none(),
        "no draft is made for it"
    );
    let queued = in_read!(store, |read| mail_store::blob::get(&mut read, raw)
        .await
        .unwrap()
        .unwrap());
    assert!(queued.ends_with(&before), "the original goes as it came");
    let text = String::from_utf8(queued).unwrap();
    assert!(text.starts_with("Resent-Date: "), "{text}");
    assert!(
        text.contains("Resent-From: <alias@example.test>\r\n"),
        "{text}"
    );
    assert!(
        text.contains("Resent-To: \"Bea\" <bea@example.test>\r\n"),
        "{text}"
    );
    assert!(text.contains(&format!("Resent-Message-ID: <{draft}@example.test>\r\n")));
}

/// A redirect leaves after the undo-send grace, like any send, and withdrawing it before then
/// takes it out of the outbox.
#[tokio::test]
async fn a_redirect_waits_out_the_grace_and_can_be_withdrawn_until_then() {
    let (_dir, store) = seeded(smtp()).await;
    let id = message(&store, Stored::default()).await;
    let to = [addr(None, "bea@example.test")];
    let grace = jiff::SignedDuration::from_secs(5);

    let went = in_write!(store, |write| compose::redirect(
        &mut write,
        id,
        &to,
        grace,
        at(10)
    )
    .await
    .unwrap());
    assert!(due(&store, at(14)).await.is_empty(), "held for the grace");
    assert_eq!(due(&store, at(15)).await.len(), 1);

    in_write!(store, |write| compose::withdraw_redirect(&mut write, &went)
        .await
        .unwrap());
    assert!(due(&store, at(60)).await.is_empty());

    // One that went on its way is not in the outbox, and withdrawing it is not an error.
    in_write!(store, |write| compose::withdraw_redirect(&mut write, &went)
        .await
        .unwrap());
}

#[tokio::test]
async fn a_redirect_that_cannot_go_as_it_came_is_refused() {
    let to = [addr(None, "bea@example.test")];

    let (_graph_dir, graph) = seeded(Outgoing::Graph).await;
    let id = message(&graph, Stored::default()).await;
    let mut write = graph.write().await.unwrap();
    let redirected =
        compose::redirect(&mut write, id, &to, jiff::SignedDuration::ZERO, at(10)).await;
    drop(write);
    assert!(matches!(
        redirected,
        Err(CoreError::Draft(DraftError::RedirectThroughGraph { .. }))
    ));
    assert!(due(&graph, at(20)).await.is_empty());

    let (_dir, store) = seeded(smtp()).await;
    let id = message(&store, Stored::default()).await;
    let mut write = store.write().await.unwrap();
    let redirected =
        compose::redirect(&mut write, id, &[], jiff::SignedDuration::ZERO, at(10)).await;
    drop(write);
    assert!(matches!(redirected, Err(CoreError::Mime(_))));
    assert!(due(&store, at(20)).await.is_empty());
}
