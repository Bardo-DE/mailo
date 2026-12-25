use super::*;
use mail_backends::{Answer, Error, Listing, Page};
use mail_store::testing as seed;

fn at(mailbox: &str) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: mailbox.to_owned(),
        uidvalidity: 1,
        uid: 7,
    }
}

/// A server that finds a message in each of two folders, and is lost after giving the first.
struct LostPartWay;

impl Search for LostPartWay {
    fn search<'a>(
        &'a self,
        _: &'a Filter,
        _: &'a [(LabelId, String)],
        _: usize,
    ) -> Answer<'a, Result<Hits, Error>> {
        let named = |mailbox| mail_backends::Message {
            remote: at(mailbox),
            bytes: Bytes::None,
            seen: None,
            size: None,
        };
        Box::pin(std::future::ready(Ok(Hits::Found {
            found: vec![named("INBOX"), named("Work")],
            total: 2,
        })))
    }
}

impl Pull for LostPartWay {
    fn folders<'a>(
        &'a self,
        _: Option<&'a str>,
        _: &'a CancellationToken,
        _: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>> {
        unreachable!("a search lists no folders")
    }

    fn page<'a>(
        &'a self,
        _: &'a str,
        _: Start<'a>,
        _: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        unreachable!("a search reads no page")
    }

    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        _: Depth,
        _: &'a CancellationToken,
    ) -> Answer<'a, Got<mail_backends::Message>> {
        let first = mail_backends::Message {
            remote: wanted[0].clone(),
            bytes: Bytes::Headers(
                b"From: ada@example.test\r\nSubject: lunch\r\nMessage-ID: <a@example.test>\r\n\r\n"
                    .to_vec(),
            ),
            seen: None,
            size: None,
        };
        Box::pin(std::future::ready(Got {
            got: vec![first],
            end: Err(ProtoError::UnexpectedEof.into()),
        }))
    }
}

/// Held now, it is never marked by a later search, which finds it here already.
#[tokio::test]
async fn what_a_search_brought_before_it_failed_is_marked_as_found() {
    let (_dir, store) = seed::open().await;
    let store = Arc::new(store);
    let account = seed::id("ada");
    seed::add(&store, &account, "ada@example.test").await;
    let courier = Courier {
        mailbox: MailboxRef {
            account: account.clone(),
            path: "INBOX".to_owned(),
        },
        account: account.clone(),
        store: store.clone(),
        wanted: Wanted::default(),
        login: Login::Apart,
        caps: None,
        listed: None,
        sizes: HashMap::new(),
        since: None,
        synced: Vec::new(),
        plan: seed::plan("ada@example.test"),
        untried: crate::runtime::server_drafts::Untried::Off,
    };
    let failed = courier
        .search(
            &LostPartWay,
            &LostPartWay,
            &Filter::All,
            &[],
            Timestamp::now(),
        )
        .await;
    assert!(failed.is_err(), "{failed:?}");

    let held = seed::message_ids(&store, &account).await;
    assert_eq!(held.len(), 1);
    let mut read = store.read().await.unwrap();
    let thread = message::get(&mut read, held[0])
        .await
        .unwrap()
        .expect("it is held")
        .record
        .thread;
    assert_eq!(
        message::found_in(&mut read, &[thread]).await.unwrap(),
        [thread]
    );
}
