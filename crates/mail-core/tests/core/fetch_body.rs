//! `SyncOps::fetch_body`: one message's body, on demand, for a reader that opened it before a
//! sync reached it.
//!
//! The IMAP server is a scripted one on loopback, in this process, so the test is fast and needs
//! no daemon: it answers just enough of the protocol for one `UID FETCH`.

use crate::support::{account, caps, now, with_password};
use mail_auth::ClientRegistry;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_domain::*;
use mail_store::account::{self, NewAccount};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::sync::Arc;
use tempfile::TempDir;

const RAW: &[u8] = b"From: a@example.test\r\nSubject: hello\r\nMessage-ID: <b1@example.test>\r\n\r\nthe body text\r\n";

/// An IMAP account on `port` holding one message, headers only, and its id.
async fn account_with_header_only_message(port: u16) -> (TempDir, Arc<Store>, MessageId) {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let plan = AccountPlan {
        address: "ada@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan: &plan,
            caps: Some(&caps()),
            at: now(),
        },
    )
    .await
    .unwrap());
    seed::folders(&store, &account(), &["INBOX"]).await;
    mail_core::runtime::absorb(
        &store,
        account(),
        MailboxRef {
            account: account(),
            path: "INBOX".to_owned(),
        },
        None,
        vec![mail_core::runtime::Arrival {
            remote: RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 7,
                uid: 5,
            },
            raw: RAW.to_vec(),
        }],
        true,
        now(),
    )
    .await
    .unwrap();
    let id = seed::message_ids(&store, &account()).await.remove(0);
    (dir, store, id)
}

/// Answers one connection: every command succeeds, `SELECT` reports validity 7, and
/// `UID FETCH` returns [`RAW`] as UID 5.
fn serve_one() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let Ok((stream, _)) = listener.accept() else {
            return;
        };
        let mut out = stream.try_clone().unwrap();
        out.write_all(b"* OK ready\r\n").unwrap();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { return };
            let (tag, command) = line.split_once(' ').unwrap_or((&line, ""));
            let command = command.to_ascii_uppercase();
            let reply: Vec<u8> = if command.starts_with("CAPABILITY") {
                format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n").into_bytes()
            } else if command.starts_with("SELECT") || command.starts_with("EXAMINE") {
                format!("* 1 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n{tag} OK [READ-ONLY] done\r\n")
                    .into_bytes()
            } else if command.starts_with("UID FETCH") {
                let mut r = format!("* 1 FETCH (UID 5 BODY[] {{{}}}\r\n", RAW.len()).into_bytes();
                r.extend_from_slice(RAW);
                r.extend_from_slice(format!(")\r\n{tag} OK done\r\n").as_bytes());
                r
            } else {
                format!("{tag} OK done\r\n").into_bytes()
            };
            if out.write_all(&reply).is_err() {
                return;
            }
        }
    });
    port
}

/// The body text the store holds for `id`, if any.
async fn held_body(store: &Store, id: MessageId) -> Option<String> {
    in_read!(store, |read| mail_core::read::message(&mut read, id)
        .await
        .unwrap()
        .unwrap()
        .body
        .text()
        .map(str::to_owned))
}

#[tokio::test]
async fn a_body_fetched_on_demand_is_stored_for_the_reader() {
    let (_dir, store, id) = account_with_header_only_message(serve_one()).await;
    assert!(held_body(&store, id).await.is_none(), "seeded with a body");
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");

    crate::blocking::fetch_body(
        store.clone(),
        secrets.clone(),
        &ClientRegistry::default(),
        id,
        now(),
    )
    .await
    .expect("a reachable server with a good credential delivers the body");

    let body = held_body(&store, id).await.expect("the body was stored");
    assert!(body.contains("the body text"), "{body:?}");
}

#[tokio::test]
async fn answering_downloads_a_body_that_is_not_here_and_only_then() {
    let (_dir, store, id) = account_with_header_only_message(serve_one()).await;
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");
    let mail = crate::blocking::mail(&store, secrets, &ClientRegistry::default(), now());

    mail.sync().ensure_body(id).await.expect("downloaded");
    assert!(held_body(&store, id).await.is_some());
    // The server answered its one connection: asking again reaches for none.
    mail.sync().ensure_body(id).await.expect("nothing to fetch");
}

#[tokio::test]
async fn a_missing_credential_asks_for_a_new_sign_in() {
    let (_dir, store, id) = account_with_header_only_message(1).await;
    let (retry, why) = crate::blocking::fetch_body(
        store,
        mail_auth::Vault::in_memory(),
        &ClientRegistry::default(),
        id,
        now(),
    )
    .await
    .unwrap_err();
    assert_eq!(retry, Retry::NeedsReauth, "{why}");
    assert!(why.contains("no credential stored"), "{why}");
    assert!(!why.contains("mailo "), "core names no command: {why}");
}

#[tokio::test]
async fn an_unreachable_server_can_be_tried_again_later() {
    // Port 1 refuses.
    let (_dir, store, id) = account_with_header_only_message(1).await;
    let secrets = mail_auth::Vault::in_memory();
    with_password(&secrets, "s3cr3t-pass");
    let (retry, why) = crate::blocking::fetch_body(
        store.clone(),
        secrets.clone(),
        &ClientRegistry::default(),
        id,
        now(),
    )
    .await
    .unwrap_err();
    assert!(matches!(retry, Retry::After(_)), "{retry:?}: {why}");
    assert!(held_body(&store, id).await.is_none());
}
