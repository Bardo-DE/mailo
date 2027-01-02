//! A reply leaves from the address the original reached: mail to an alias is answered from the
//! alias, a forward of it is sent from it too, and mail to the account’s own address from that;
//! a copy to myself follows a draft to the address it is moved to.

use crate::support::{account, now};
use mail_core::compose::DraftError;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::identity;
use mail_core::{Arrival, Store, absorb, compose};
use mail_domain::account::Typed;
use mail_domain::presets::{self, Manual};
use mail_domain::*;
use mail_store::account::{self, NewAccount};
use tempfile::TempDir;

const ME: &str = "me@example.test";
const ALIAS: &str = "press@example.test";

/// A store in a scratch directory holding one IMAP account at [`ME`], its own identity named
/// "Me", and an alias at [`ALIAS`] added as Settings adds one.
async fn store() -> (TempDir, Store, Identity) {
    let (dir, store) = seed::open().await;
    let plan = presets::manual(
        ME,
        &Manual {
            imap: mail_domain::Endpoint {
                host: "imap.example.test".to_owned(),
                port: 993,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.test".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
        now(),
    )
    .plan;
    let own = Identity {
        from: Address {
            name: Some("Me".to_owned()),
            ..seed::person(ME)
        },
        ..seed::identity(&account(), ME, IsDefault::Default)
    };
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
        account::insert_identity(&mut write, &own).await.unwrap()
    });
    seed::folders(&store, &account(), &["INBOX"]).await;
    let alias = identity::add_alias(
        &store,
        account(),
        &Typed {
            name: "Me at the Press".to_owned(),
            email: ALIAS.to_owned(),
            reply_to: String::new(),
        },
    )
    .await
    .expect("the alias is added");
    (dir, store, alias)
}

/// Deliver a message from Ada to `to`, Cc Bea, and return its id.
async fn delivered(store: &Store, uidl: &str, to: &str) -> MessageId {
    delivered_saying(store, uidl, to, "\r\nHello.\r\n").await
}

/// [`delivered`], with `rest` after its own header lines: any more of them, a blank line, and the
/// body.
async fn delivered_saying(store: &Store, uidl: &str, to: &str, rest: &str) -> MessageId {
    let raw = format!(
        "From: Ada <ada@example.test>\r\nTo: {to}\r\nCc: bea@example.test, {ME}\r\n\
         Subject: The {uidl}\r\nDate: Mon, 5 Oct 2026 09:00:00 +0000\r\n\
         Message-ID: <{uidl}@example.test>\r\n{rest}"
    );
    absorb(
        store,
        account(),
        MailboxRef {
            account: account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: raw.into_bytes(),
        }],
        false,
        now(),
    )
    .await
    .expect("the message is absorbed");
    in_read!(store, |read| mail_store::message::by_rfc_id(
        &mut read,
        &account(),
        &mail_domain::RfcMessageId::parse(&format!("{uidl}@example.test")).unwrap(),
    )
    .await
    .expect("the store answers")
    .expect("the message is stored"))
}

/// The draft `id`, as it is stored.
async fn draft_of(store: &Store, id: DraftId) -> Draft {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap()
        .unwrap())
}

/// The identities of the account, as they are stored.
async fn identities(store: &Store) -> Vec<Identity> {
    in_read!(store, |read| mail_store::account::identities(
        &mut read,
        &account()
    )
    .await
    .unwrap())
}

/// The plan of the account, as it is stored.
async fn plan(store: &Store) -> AccountPlan {
    in_read!(store, |read| mail_store::account::get(
        &mut read,
        &account()
    )
    .await
    .unwrap()
    .unwrap()
    .plan)
}

#[tokio::test]
async fn a_reply_to_mail_for_an_alias_is_drafted_from_the_alias() {
    let (_dir, store, alias) = store().await;
    let own = in_read!(store, |read| compose::identity_of(
        &mut read,
        account(),
        None
    )
    .await)
    .expect("the account's own identity");

    let to_alias = delivered(&store, "alias", &format!("Me at the Press <{ALIAS}>")).await;
    let reply = in_write!(store, |write| compose::draft_reply(
        &mut write,
        to_alias,
        ReplyScope::All,
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(reply.identity, alias.id, "the reply leaves from the alias");
    assert_eq!(
        draft_of(&store, reply.id).await.identity,
        alias.id,
        "and is saved so"
    );
    // Reply All copies neither of the person's own addresses back to them.
    let everyone: Vec<&str> = reply
        .to
        .iter()
        .chain(&reply.cc)
        .map(|a| a.email.as_str())
        .collect();
    assert_eq!(everyone, ["ada@example.test", "bea@example.test"]);

    let forward = in_write!(store, |write| compose::draft_forward(
        &mut write,
        to_alias,
        &[],
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(
        forward.identity, alias.id,
        "the forward leaves from the alias"
    );

    // Mail to the account's own address is answered from it, alias or not.
    let to_me = delivered(&store, "own", ME).await;
    let reply = in_write!(store, |write| compose::draft_reply(
        &mut write,
        to_me,
        ReplyScope::Sender,
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(reply.identity, own.id);

    // Once the alias is gone its draft is the account's own, and a new reply is too.
    identity::remove_alias(&store, alias.id).await.unwrap();
    let reply = in_write!(store, |write| compose::draft_reply(
        &mut write,
        to_alias,
        ReplyScope::Sender,
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(reply.identity, own.id);
}

#[tokio::test]
async fn the_plan_keeps_a_copy_of_every_alias_and_the_own_address_stays() {
    let (_dir, store, alias) = store().await;
    assert_eq!(plan(&store).await.identities, identities(&store).await);

    let renamed = identity::set_name(&store, account(), "  Ada Lovelace ")
        .await
        .unwrap();
    assert_eq!(renamed.from.name.as_deref(), Some("Ada Lovelace"));
    let edited = identity::edit(
        &store,
        alias.id,
        &Typed {
            name: String::new(),
            email: "news@example.test".to_owned(),
            reply_to: "desk@example.test".to_owned(),
        },
    )
    .await
    .unwrap();
    assert_eq!(edited.from.name, None, "a blank name is no name");
    assert_eq!(
        edited.reply_to.map(|a| a.email).as_deref(),
        Some("desk@example.test")
    );
    assert_eq!(plan(&store).await.identities, identities(&store).await);

    // The own address is the one the account signs in as: it is renamed, never readdressed or
    // removed. A typed address that is not one is refused.
    let moved = Typed {
        email: "elsewhere@example.test".to_owned(),
        ..Typed::of(&renamed)
    };
    assert!(matches!(
        identity::edit(&store, renamed.id, &moved).await,
        Err(mail_core::CoreError::Draft(DraftError::OwnAddressStays))
    ));
    assert!(matches!(
        identity::remove_alias(&store, renamed.id).await,
        Err(mail_core::CoreError::Draft(DraftError::OwnAddressStays))
    ));
    let nowhere = Typed {
        email: "no-at-sign".to_owned(),
        ..Typed::default()
    };
    assert!(matches!(
        identity::add_alias(&store, account(), &nowhere).await,
        Err(mail_core::CoreError::Address(_))
    ));
    // An address the account has already is refused by its type, whatever its case.
    let again = Typed {
        email: "News@Example.test".to_owned(),
        ..Typed::default()
    };
    assert!(matches!(
        identity::add_alias(&store, account(), &again).await,
        Err(mail_core::CoreError::Draft(
            DraftError::AlreadySendsAs { .. }
        ))
    ));
    assert_eq!(identities(&store).await.len(), 2);
}

#[tokio::test]
async fn a_copy_to_myself_is_added_once_and_follows_the_draft_to_another_address() {
    let (_dir, store, alias) = store().await;
    let copying = |to| mail_logic::compose::Writing {
        copy_myself: Some(to),
        ..mail_logic::compose::Writing::PLAIN
    };
    let started = async |to: &[Address], copy| {
        in_write!(store, |write| compose::draft_new(
            &mut write,
            account(),
            to,
            "",
            "",
            now(),
            &copying(copy)
        )
        .await
        .unwrap())
    };
    let draft = started(&[], mail_logic::compose::Myself::Bcc).await;
    let bcc: Vec<&str> = draft.bcc.iter().map(|a| a.email.as_str()).collect();
    assert_eq!(bcc, [ME]);
    let to_myself = started(&draft.bcc, mail_logic::compose::Myself::Cc).await;
    assert!(
        to_myself.cc.is_empty(),
        "the address is already on it: {to_myself:?}"
    );

    let moved = in_write!(store, |write| compose::move_draft_to_identity(
        &mut write,
        draft.id,
        alias.id,
        now()
    )
    .await
    .unwrap());
    assert_eq!(moved.identity, alias.id);
    let bcc: Vec<&str> = moved.bcc.iter().map(|a| a.email.as_str()).collect();
    assert_eq!(
        bcc,
        [ALIAS],
        "the copy goes to the address it now leaves from"
    );
    assert_eq!(draft_of(&store, draft.id).await, moved, "and is saved so");
}

/// A message that came with HTML alone is quoted, and passed on, by the words of its HTML.
#[tokio::test]
async fn a_message_with_html_alone_is_answered_and_forwarded_with_its_words() {
    let (_dir, store, _) = store().await;
    let html = "Content-Type: text/html; charset=utf-8\r\n\r\n\
                <p>Lunch is at <b>noon</b>.</p>\r\n";
    let original = delivered_saying(&store, "html", ME, html).await;
    let reply = in_write!(store, |write| compose::draft_reply(
        &mut write,
        original,
        ReplyScope::Sender,
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert!(reply.text.contains("Lunch is at noon."), "{:?}", reply.text);
    let forward = in_write!(store, |write| compose::draft_forward(
        &mut write,
        original,
        &[],
        "",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    let said = forward.text_with_original();
    assert!(said.contains("Lunch is at noon."), "{said:?}");
}

/// A forwarded message with formatting goes as it was: its link, the picture its HTML shows, by
/// the same `Content-ID`, and the words beside them in the plain part, all under what was
/// written.
#[tokio::test]
async fn a_forward_sends_the_link_the_picture_and_the_plain_words() {
    let (_dir, store, _) = store().await;
    let rest = "MIME-Version: 1.0\r\nContent-Type: multipart/related; boundary=b\r\n\r\n\
                --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
                <p>See <a href=\"https://example.test/menu\">the menu</a>.</p>\
                <img src=\"cid:logo@example.test\"><script>alert(1)</script>\r\n\
                --b\r\nContent-Type: image/png\r\nContent-ID: <logo@example.test>\r\n\
                Content-Disposition: inline; filename=logo.png\r\n\
                Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
    let original = delivered_saying(&store, "formatted", ME, rest).await;
    let forward = in_write!(store, |write| compose::draft_forward(
        &mut write,
        original,
        &[Address::new("cy@example.test".parse().unwrap())],
        "Look.",
        now(),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert!(!forward.text.contains("menu"), "{:?}", forward.text);

    let parts: Vec<(BlobHash, Vec<u8>)> = in_read!(store, |read| {
        let mut parts = Vec::new();
        for blob in forward.blobs() {
            parts.push((
                blob,
                mail_store::blob::get(&mut read, &blob)
                    .await
                    .unwrap()
                    .unwrap(),
            ));
        }
        parts
    });
    let identity = identities(&store)
        .await
        .into_iter()
        .find(|identity| identity.id == forward.identity)
        .unwrap();
    let sent = mail_domain::mime::build(
        &forward,
        &identity,
        None,
        &parts,
        mail_domain::mime::Disclosure::HideBlind,
    )
    .unwrap();
    let sent = mail_domain::mime::parse(&sent).unwrap();

    let text = sent.text.unwrap();
    for said in [
        "Look.",
        "---------- Forwarded message ----------",
        "the menu",
    ] {
        assert!(text.contains(said), "{said} in {text:?}");
    }
    let html = sent.html.unwrap();
    for held in [
        "Look.",
        "href=\"https://example.test/menu\"",
        "src=\"cid:logo@example.test\"",
    ] {
        assert!(html.contains(held), "{held} in {html}");
    }
    assert!(
        !html.contains("alert") && !html.contains("data-mailo"),
        "{html}"
    );
    let pictures: Vec<_> = sent
        .attachments
        .iter()
        .filter_map(|part| match &part.inline {
            Inline::Embedded { cid } => Some((cid.as_str(), part.bytes.as_slice())),
            Inline::Attached => None,
        })
        .collect();
    assert_eq!(
        pictures,
        [("logo@example.test", b"\x89PNG\r\n\x1a\n".as_slice())]
    );
}
