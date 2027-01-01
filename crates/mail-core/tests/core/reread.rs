//! Mail an older reading got wrong: put right from the stored bytes.

use crate::support::{account, now, store};
use mail_core::fixtures::seed;
use mail_core::reread::read_again;
use mail_domain::{Filter, MessageId, TextMatch, ThreadId};
use mail_store::message::{self, Body, Record};
use mail_store::thread::{Place, Scope};
use tokio_util::sync::CancellationToken;

/// A letter from a shop: its name in Big5 under Microsoft's number for it, its words in HTML alone.
const SHOP: &str = "From: \"=?CP950?B?bW9tb8HKqqu69CA=?=\" <shop@example.test>\r\n\
    To: =?CP950?B?bW9tb8HKqqu69CA=?= <me@example.test>\r\n\
    Subject: Sale\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
    <p>Everything is <b>reduced</b></p>\r\n";

#[tokio::test]
async fn a_garbled_name_and_missing_words_are_read_again_from_the_bytes() {
    let (_dir, store) = store().await;
    let raw = seed::put_blob(&store, SHOP.as_bytes()).await;
    let mut shop = seed::record(&account(), ThreadId::generate(), 1);
    shop.subject = "Opened from a seal".to_owned();
    for address in shop.from.iter_mut().chain(&mut shop.to) {
        address.name = Some("momo\u{fffd}\u{2aa}\u{fffd}".to_owned());
    }
    shop.from.as_mut().unwrap().email = "shop@example.test".parse().unwrap();
    shop.to[0].email = "me@example.test".parse().unwrap();
    shop.body = Body::Whole { raw, text: None };
    let mut fine = seed::record(&account(), ThreadId::generate(), 2);
    fine.from.as_mut().unwrap().name = Some("Ada".to_owned());
    seed::put(&store, &[shop.clone(), fine.clone()]).await;
    seed::mark_reread(&store, shop.id).await;
    seed::mark_reread(&store, fine.id).await;

    let found = async || {
        let everywhere = Scope {
            account: None,
            place: Place::Everywhere,
        };
        let filter = Filter::Text(TextMatch::Contains("reduced".to_owned()));
        let mut read = store.read().await.unwrap();
        mail_store::filter::count(&mut read, &filter, &everywhere, now())
            .await
            .unwrap()
    };
    let held = async |id: MessageId| -> Record {
        let mut read = store.read().await.unwrap();
        message::get(&mut read, id).await.unwrap().unwrap().record
    };
    assert_eq!(found().await, 0);
    let go = CancellationToken::new();
    assert_eq!(read_again(&store, &go).await.unwrap(), 2);

    let shop = held(shop.id).await;
    assert_eq!(shop.from.unwrap().name.as_deref(), Some("momo購物網"));
    assert_eq!(shop.to[0].name.as_deref(), Some("momo購物網"));
    assert_eq!(
        shop.body.text().map(str::trim),
        Some("Everything is reduced")
    );
    assert_eq!(shop.subject, "Opened from a seal", "what reads well stays");
    assert_eq!(held(fine.id).await, fine);
    assert_eq!(found().await, 1, "its words are found by a search");
    assert_eq!(read_again(&store, &go).await.unwrap(), 0, "only once");
}
