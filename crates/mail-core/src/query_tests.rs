//! The search language against the store: what the names a typed line stands for come from, and
//! the store listing what a typed `is:vip` asks for. Reading the line is `mail_logic::query`'s.

use mail_domain::AccountId;
use mail_domain::{Address, Filter, PageReq, Property, Query, Sort, SortDir, TextMatch};
use mail_logic::query::{Known, parse_with};
use mail_logic::search::parse as split;
use mail_store::testing;

fn account(n: u128) -> AccountId {
    mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(n))
}

fn accounts() -> Vec<(String, AccountId)> {
    vec![
        ("work@example.com".to_owned(), account(1)),
        ("me@home.example".to_owned(), account(2)),
        ("me@other.example".to_owned(), account(3)),
    ]
}

fn parse(input: &str) -> Filter {
    let accounts = accounts();
    let known = Known {
        labels: &[],
        accounts: &accounts,
    };
    parse_with(input, &jiff::tz::TimeZone::UTC, &known)
}

fn from(word: &str) -> Filter {
    Filter::From(TextMatch::Contains(word.to_owned()))
}

/// The search box's own split keeps an either-or as one operator, not two words.
#[test]
fn the_search_box_keeps_an_either_or_whole() {
    let accounts = accounts();
    let known = Known {
        labels: &[],
        accounts: &accounts,
    };
    let parsed = split(
        "from:ada OR from:bob lunch ",
        &jiff::tz::TimeZone::UTC,
        &known,
    );
    assert_eq!(
        parsed.operators,
        [Filter::Or(vec![from("ada"), from("bob")])]
    );
    assert_eq!(parsed.operator_tokens, ["from:ada OR from:bob"]);
    assert_eq!(parsed.words, ["lunch"]);
}

/// The other half: the store lists what `is:vip` asks for as the list is when it is asked,
/// by the address alone, and the same filter finds a different set once the list changes.
#[tokio::test]
async fn the_store_lists_the_vips_conversations() {
    let (_dir, store) = testing::open().await;
    let owner = testing::id("a");
    testing::add(&store, &owner, "me@example.test").await;
    // (sender's address, the display name it is written with)
    let senders = [
        (1, "dana@example.test", None),
        (2, "bob@example.test", None),
        (3, "ada@example.test", None),
        (4, "notdana@example.test", None),
        // Anyone can write a VIP's address as their name.
        (5, "mallory@example.test", Some("dana@example.test")),
    ];
    for (n, email, name) in senders {
        let thread = testing::bare_thread(&store, &owner).await;
        let mut record = testing::record(&owner, thread, n);
        record.from = Some(Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        });
        testing::put(&store, &[record]).await;
    }
    let listed = async |typed: &str| -> Vec<String> {
        let query = Query {
            filter: parse(typed),
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 10,
            },
        };
        let mut read = store.read().await.unwrap();
        crate::read::threads(&mut read, &query, testing::at(100_000))
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|summary| summary.from.unwrap().email.to_string())
            .collect()
    };
    assert_eq!(listed("is:vip").await, Vec::<String>::new(), "nobody yet");
    let mut write = store.write().await.unwrap();
    mail_store::contact::put_vip(&mut write, "DANA@example.test", None)
        .await
        .unwrap();
    mail_store::contact::put_vip(&mut write, "bob@example.test", None)
        .await
        .unwrap();
    write.commit().await.unwrap();
    assert_eq!(
        listed("is:vip").await,
        ["bob@example.test", "dana@example.test"],
        "the address alone, not a name that spells it"
    );
    assert_eq!(
        listed("-is:vip").await,
        [
            "mallory@example.test",
            "notdana@example.test",
            "ada@example.test"
        ]
    );
    let mut write = store.write().await.unwrap();
    mail_store::contact::remove_vip(&mut write, "bob@example.test")
        .await
        .unwrap();
    write.commit().await.unwrap();
    assert_eq!(
        listed("is:vip").await,
        ["dana@example.test"],
        "the same filter follows the list"
    );
}
