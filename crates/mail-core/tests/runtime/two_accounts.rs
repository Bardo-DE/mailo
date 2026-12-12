//! Two accounts in one database, which is what this client is for and what nothing tested.
//!
//! Every other suite here creates exactly one account. Someone with a work address and a
//! personal one has two, so "two accounts" is the ordinary
//! case and not an edge one — and the things that can go wrong with it are the ones that only
//! appear with two: a thread merged across accounts, an operation reaching the wrong copy, a
//! label name meaning two different labels, a count that adds up the wrong mailboxes.

use crate::fixture::now;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::{Arrival, absorb};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use tempfile::TempDir;

fn acct_a() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}
fn acct_b() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a2"))
}

async fn store() -> (TempDir, Store) {
    let (dir, store) = seed::open().await;
    for (id, address) in [(acct_a(), "me@example.edu"), (acct_b(), "me@gmail.test")] {
        seed::add(&store, &id, address).await;
    }
    (dir, store)
}

/// Deliver `raw` to `account`, the way a sync does.
async fn deliver(store: &Store, account: AccountId, uidl: &str, raw: &str) {
    absorb(
        store,
        account.clone(),
        MailboxRef {
            account,
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: raw.replace('\n', "\r\n").into_bytes(),
        }],
        false,
        now(),
    )
    .await
    .unwrap();
}

fn query(filter: Filter) -> Query {
    Query {
        filter,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    }
}

async fn listed(store: &Store, filter: Filter) -> Vec<ThreadSummary> {
    in_read!(store, |read| mail_core::read::threads(
        &mut read,
        &query(filter),
        now()
    )
    .await
    .unwrap())
    .items
}

const LIST_MAIL: &str = "From: list@example.test\n\
                         To: everyone@example.test\n\
                         Subject: the announcement\n\
                         Message-ID: <shared@example.test>\n\
                         \n\
                         sent to a list both addresses are on\n";

/// The inbox with no account clause holds both accounts' mail, and an account clause narrows it
/// to one.
///
/// The plan's claim: "a unified inbox is `Filter::All` with no `Account` clause". Asserted,
/// because the alternative — a list that silently shows one account — is the kind of thing a
/// user only notices when mail goes missing.
#[tokio::test]
async fn the_inbox_holds_both_accounts_and_an_account_clause_narrows_to_one() {
    let (_dir, store) = store().await;
    deliver(
        &store,
        acct_a(),
        "u1",
        "From: a@example.edu\nSubject: from campus\nMessage-ID: <n1@x.test>\n\nhi\n",
    )
    .await;
    deliver(
        &store,
        acct_b(),
        "u2",
        "From: b@gmail.test\nSubject: from Gmail\nMessage-ID: <g1@x.test>\n\nhi\n",
    )
    .await;

    let subjects: Vec<String> = listed(&store, Filter::InMailbox(MailboxRole::Inbox))
        .await
        .into_iter()
        .map(|t| t.subject)
        .collect();
    assert_eq!(subjects.len(), 2, "{subjects:?}");
    assert!(subjects.iter().any(|s| s == "from campus"));
    assert!(subjects.iter().any(|s| s == "from Gmail"));

    let only_a = listed(&store, Filter::Account(acct_a())).await;
    assert_eq!(only_a.len(), 1);
    assert_eq!(only_a[0].subject, "from campus");
    assert_eq!(only_a[0].account, acct_a());
}

#[tokio::test]
async fn the_same_message_on_two_accounts_is_two_threads() {
    // acct_a() mailing list both addresses are on, or an address that forwards to the other. Merging
    // them would make one thread whose messages live on two accounts — and then archiving it
    // would have to act on two servers with two credentials, which no operation here can do.
    let (_dir, store) = store().await;
    deliver(&store, acct_a(), "u1", LIST_MAIL).await;
    deliver(&store, acct_b(), "u2", LIST_MAIL).await;

    let both = listed(&store, Filter::All).await;
    assert_eq!(both.len(), 2, "the copies merged into one thread");
    assert_ne!(both[0].id, both[1].id);
    let mut accounts: Vec<AccountId> = both.iter().map(|t| t.account.clone()).collect();
    accounts.sort();
    assert_eq!(
        accounts,
        vec![acct_a().min(acct_b()), acct_a().max(acct_b())],
        "one thread each"
    );
}

#[tokio::test]
async fn a_reply_on_one_account_does_not_join_the_other_accounts_thread() {
    // The same test one step further on: threading looks up `In-Reply-To` scoped by account, so
    // a reply arriving on acct_b() must attach to acct_b()'s copy and not to acct_a()'s.
    let (_dir, store) = store().await;
    deliver(&store, acct_a(), "u1", LIST_MAIL).await;
    deliver(&store, acct_b(), "u2", LIST_MAIL).await;
    deliver(
        &store,
        acct_b(),
        "u3",
        "From: someone@example.test\n\
         Subject: Re: the announcement\n\
         Message-ID: <reply@example.test>\n\
         In-Reply-To: <shared@example.test>\n\
         References: <shared@example.test>\n\
         \n\
         replying\n",
    )
    .await;

    let a_side = listed(&store, Filter::Account(acct_a())).await;
    let b_side = listed(&store, Filter::Account(acct_b())).await;
    assert_eq!(a_side.len(), 1);
    assert_eq!(
        a_side[0].message_count, 1,
        "the reply joined the wrong account"
    );
    assert_eq!(b_side.len(), 1);
    assert_eq!(b_side[0].message_count, 2);
}

#[tokio::test]
async fn archiving_one_accounts_copy_leaves_the_others_alone() {
    let (_dir, store) = store().await;
    deliver(&store, acct_a(), "u1", LIST_MAIL).await;
    deliver(&store, acct_b(), "u2", LIST_MAIL).await;
    let a_thread = listed(&store, Filter::Account(acct_a())).await[0].id;

    let (loaded, messages) = in_read!(store, |read| {
        let loaded = mail_core::read::thread(&mut read, a_thread)
            .await
            .unwrap()
            .unwrap();
        let mut messages = Vec::new();
        for id in &loaded.messages {
            messages.extend(mail_core::read::message(&mut read, *id).await.unwrap());
        }
        (loaded, messages)
    });
    let applied = Op::Archive.apply(
        &Target::Threads(vec![a_thread]),
        &loaded,
        &messages,
        &caps(),
        now(),
    );
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &acct_a(),
        &applied.forward,
        jiff::Timestamp::now()
    )
    .await
    .unwrap());

    assert!(
        listed(
            &store,
            Filter::And(vec![
                Filter::Account(acct_a()),
                Filter::InMailbox(MailboxRole::Inbox)
            ])
        )
        .await
        .is_empty(),
        "acct_a()'s copy was not archived"
    );
    assert_eq!(
        listed(
            &store,
            Filter::And(vec![
                Filter::Account(acct_b()),
                Filter::InMailbox(MailboxRole::Inbox)
            ])
        )
        .await
        .len(),
        1,
        "acct_b()'s copy was archived too"
    );
}

#[tokio::test]
async fn one_label_name_on_two_accounts_is_two_labels() {
    // `UNIQUE (account, name)`, so "travel" on the Gmail account and "travel" on the campus one are
    // different labels — and a message on one must not acquire the other's.
    let (_dir, store) = store().await;
    for account in [acct_a(), acct_b()] {
        in_write!(store, |write| mail_core::write::apply(
            &mut write,
            &account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::LabelUpsert(Label {
                    id: LabelId::generate(),
                    account: account.clone(),
                    name: "travel".to_owned(),
                    color: None,
                    origin: LabelOrigin::Provider,
                })],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap());
    }
    let (a_labels, b_labels) = in_read!(store, |read| (
        mail_store::label::list(&mut read, &acct_a()).await.unwrap(),
        mail_store::label::list(&mut read, &acct_b()).await.unwrap(),
    ));
    assert_eq!(a_labels.len(), 1);
    assert_eq!(b_labels.len(), 1);
    assert_ne!(
        a_labels[0].id, b_labels[0].id,
        "one label serving two accounts"
    );
}

#[tokio::test]
async fn an_unread_count_counts_one_account_or_both_as_asked() {
    let (_dir, store) = store().await;
    deliver(
        &store,
        acct_a(),
        "u1",
        "From: a@example.edu\nSubject: one\nMessage-ID: <n1@x.test>\n\nhi\n",
    )
    .await;
    deliver(
        &store,
        acct_b(),
        "u2",
        "From: b@gmail.test\nSubject: two\nMessage-ID: <g1@x.test>\n\nhi\n",
    )
    .await;
    deliver(
        &store,
        acct_b(),
        "u3",
        "From: b@gmail.test\nSubject: three\nMessage-ID: <g2@x.test>\n\nhi\n",
    )
    .await;

    assert_eq!(
        unread(&store, Filter::Read(ReadState::Unread)).await,
        3,
        "both accounts"
    );
    assert_eq!(
        unread(
            &store,
            Filter::And(vec![
                Filter::Account(acct_b()),
                Filter::Read(ReadState::Unread)
            ])
        )
        .await,
        2
    );
}

/// How many conversations of every account `filter` matches.
async fn unread(store: &Store, filter: Filter) -> u64 {
    let everywhere = mail_store::thread::Scope {
        account: None,
        place: mail_store::thread::Place::Everywhere,
    };
    in_read!(store, |read| mail_store::filter::count(
        &mut read,
        &filter,
        &everywhere,
        now()
    )
    .await
    .unwrap())
}

fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: now(),
    }
}
