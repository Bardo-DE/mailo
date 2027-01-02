use super::*;
use crate::snooze::tests::{day, put_off, store, thread};
use mail_domain::MailboxRole;
use mail_store::Store;

fn inbox(dir: SortDir, limit: u32) -> Query {
    Query {
        filter: mail_logic::mailbox_filter::for_role(MailboxRole::Inbox),
        sort: Sort {
            property: Property::Date,
            dir,
        },
        page: PageReq { after: None, limit },
    }
}

async fn found(store: &Store, which: Which, now: Timestamp) -> Found {
    let mut read = store.read().await.unwrap();
    Conversations {
        scope: Scope::All,
        which,
    }
    .run(&mut read, now)
    .await
    .unwrap()
}

fn numbers(found: &Found) -> Vec<u128> {
    found
        .threads
        .iter()
        .map(|row| row.id.as_uuid().as_u128() - 0x7000)
        .collect()
}

#[tokio::test]
async fn a_snooze_that_ended_is_on_top_of_the_inbox_until_opened() {
    let (_dir, store) = store(4).await;
    put_off(&store, 1, day(2)).await;
    put_off(&store, 2, day(1)).await;
    let listed = |dir, limit| {
        let which = Which::WithReturned {
            query: inbox(dir, limit),
            returned: Filter::All,
        };
        found(&store, which, day(3))
    };
    // The one back last first, then the rest newest first, each once.
    assert_eq!(numbers(&listed(SortDir::Desc, 50).await), [1, 2, 4, 3]);
    // A page that does not reach them has them on top all the same.
    assert_eq!(numbers(&listed(SortDir::Desc, 1).await), [1, 2, 4]);
    // Any other order is the list's own.
    assert_eq!(numbers(&listed(SortDir::Asc, 50).await), [1, 2, 3, 4]);
    assert_eq!(listed(SortDir::Asc, 50).await.above, []);
    // A message to a row.
    let singles = found(
        &store,
        Which::InboxSingles(inbox(SortDir::Desc, 50)),
        day(3),
    )
    .await;
    assert_eq!(numbers(&singles), [1, 2, 4, 3]);
    assert_eq!(singles.messages.len(), 4);
    assert_eq!(singles.above.len(), 2);

    crate::history::record(&store, thread(1), day(3)).await;
    assert_eq!(numbers(&listed(SortDir::Desc, 50).await), [2, 4, 3, 1]);
}
