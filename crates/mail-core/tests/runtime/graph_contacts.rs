//! Graph's contacts against a server in this process, synced as an address book is.

use mail_auth::{Credential, Held, SecretText};
use mail_backends::graph::{Client, GraphContacts};
use mail_core::Store;
use mail_core::contacts::people;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::books;
use mail_domain::pim::vcard::Details;
use mail_store::contact::{self, AddressBook};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// A folder of two contacts, one of which is deleted on the next look, and a look after that
/// which fails on its second page, having said on its first that the other is gone.
async fn graph() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let me = format!("http://{}/v1.0/me", listener.local_addr().unwrap());
    let base = me.clone();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut head = Vec::new();
            let mut buf = [0u8; 4096];
            while !head.windows(4).any(|end| end == b"\r\n\r\n") {
                let read = sock.read(&mut buf).await.unwrap();
                assert!(read > 0, "the request ended before its head did");
                head.extend_from_slice(&buf[..read]);
            }
            let head = String::from_utf8_lossy(&head).into_owned();
            let path = head.split_whitespace().nth(1).unwrap().to_owned();
            let contact = |id: &str, name: &str, address: &str| {
                format!(
                    r#"{{"id":"{id}","@odata.etag":"1","displayName":"{name}",
                        "emailAddresses":[{{"address":"{address}"}}]}}"#
                )
            };
            let gone = |id: &str| format!(r#"{{"id":"{id}","@removed":{{"reason":"deleted"}}}}"#);
            let (status, body) = match path.as_str() {
                "/v1.0/me/contactFolders/F/contacts/delta" => (
                    "200 OK",
                    format!(
                        r#"{{"value":[{},{}],"@odata.deltaLink":"{base}/d1"}}"#,
                        contact("A", "Ann", "ann@example.test"),
                        contact("B", "Bob", "bob@example.test"),
                    ),
                ),
                "/v1.0/me/d1" => (
                    "200 OK",
                    format!(
                        r#"{{"value":[{}],"@odata.deltaLink":"{base}/d2"}}"#,
                        gone("A")
                    ),
                ),
                "/v1.0/me/d2" => (
                    "200 OK",
                    format!(
                        r#"{{"value":[{}],"@odata.nextLink":"{base}/d3"}}"#,
                        gone("B")
                    ),
                ),
                _ => ("500 Internal Server Error", String::new()),
            };
            let answer = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    me
}

async fn names(store: &Store) -> Vec<String> {
    let mut names: Vec<String> = in_read!(store, |read| contact::cards(&mut read).await.unwrap())
        .into_iter()
        .map(|card| card.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn a_contact_deleted_there_goes_here_and_half_a_listing_deletes_nothing() {
    let me = graph().await;
    let (_dir, store) = seed::open().await;
    let token = Credential::OAuth {
        access: SecretText::new("token".to_owned()),
        refresh: SecretText::new("refresh".to_owned()),
        expires_at: jiff::Timestamp::MAX,
        granted: None,
    };
    let client = Client::new(Arc::new(Held::new(token))).unwrap().at(&me);
    let server = GraphContacts::new(client);
    let url = format!("{me}/contactFolders/F");
    in_write!(store, |write| {
        people::create(&mut write, &Details::of("Mine", "mine@example.test"))
            .await
            .unwrap()
    });
    let sync = async || {
        let book = in_read!(store, |read| contact::book(&mut read, &url).await.unwrap());
        let book = book.unwrap_or_else(|| AddressBook {
            url: url.clone(),
            read_only: true,
            ..AddressBook::default()
        });
        books::sync(&server, &store, book).await
    };

    sync().await.unwrap();
    assert_eq!(names(&store).await, ["Ann", "Bob", "Mine"]);
    sync().await.unwrap();
    assert_eq!(names(&store).await, ["Bob", "Mine"]);
    sync().await.expect_err("the listing stopped half way");
    assert_eq!(names(&store).await, ["Bob", "Mine"]);
}
