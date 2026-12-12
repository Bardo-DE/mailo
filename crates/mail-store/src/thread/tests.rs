use mail_domain::{
    Attachment, Attachments, BlobId, Filter, FollowUp, Hue, Inline, LabelId, MailboxRole,
    Membership, Message, MessageId, Mute, PageReq, PartContent, Pin, ReadState, Snooze, SortDir,
    SortFacts, Star, TextMatch, ThreadId, ThreadSummary,
};
use sqlx::{AssertSqlSafe, Row};

use super::list::{count_builder, page_builder, unread_builder};
use super::*;
use crate::fixture::{self, at, committed, hash, id, label, open, person, record};
use crate::message::{self, Body, Content, Part, Record};
use crate::transaction::sealed::Sealed;
use crate::{Store, Touched};

async fn account() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

fn query(scope: Scope, order: ThreadOrder, dir: SortDir, limit: u32) -> ListQuery {
    ListQuery {
        scope,
        filter: Filter::All,
        now: at(0),
        order,
        dir,
        unread_only: false,
        snoozed_past: None,
        page: PageReq { after: None, limit },
    }
}

/// A tiny deterministic generator: the tests are the same on every run of one seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        usize::try_from(self.next() % bound as u64).unwrap()
    }

    fn pick<T: Clone>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())].clone()
    }

    fn coin(&mut self) -> bool {
        self.below(2) == 0
    }
}

/// The message as the domain's own derivation reads it.
fn domain(stored: &message::Stored) -> Message {
    let r = &stored.record;
    Message {
        id: r.id,
        thread: r.thread,
        account: r.account.clone(),
        key: r.key.clone(),
        date: r.date,
        from: r.from.clone(),
        reply_to: r.reply_to.clone(),
        to: r.to.clone(),
        cc: r.cc.clone(),
        bcc: r.bcc.clone(),
        subject: r.subject.clone(),
        in_reply_to: r.in_reply_to.clone(),
        references: r.references.clone(),
        rfc_message_id: r.rfc_message_id.clone(),
        read: r.read,
        star: r.star,
        flag: r.flag,
        mailbox: r.role,
        labels: r.labels.clone(),
        body: match &r.body {
            Body::Headers => mail_domain::Body::Absent,
            Body::Whole { text, .. } => mail_domain::Body::Present {
                text: text.clone(),
                raw: BlobId::generate(),
            },
        },
        attachments: r
            .parts
            .iter()
            .map(|part| Attachment {
                name: part.name.clone().unwrap_or_else(String::new),
                mime: part.mime.parse().unwrap(),
                size: part.size,
                content: match &part.content {
                    Content::Held(_) => PartContent::Held(BlobId::generate()),
                    Content::InRaw(index) => PartContent::Inside { index: *index },
                    Content::Remote(section) => PartContent::Remote {
                        section: section.clone(),
                    },
                },
                inline: part.inline.clone(),
            })
            .collect(),
    }
}

/// Every thread's stored row is what the domain derives from its messages.
async fn assert_rows_are_derived(store: &Store, threads: &[ThreadId]) {
    let mut read = store.read().await.unwrap();
    for thread in threads {
        let Some(open) = super::open(&mut read, *thread).await.unwrap() else {
            continue;
        };
        let messages: Vec<Message> = open.messages.iter().map(domain).collect();
        let mut derived = ThreadSummary::derive(
            *thread,
            &messages,
            Snooze::Inactive,
            Pin::Unpinned,
            Mute::Unmuted,
            FollowUp::Inactive,
        );
        let facts = SortFacts::of(&messages).unwrap();
        assert_eq!(open.thread.sort_subject, facts.subject);
        assert_eq!(open.thread.sort_sender, facts.sender);
        assert_eq!(open.thread.size, facts.size);
        assert_eq!(open.thread.newest, messages.last().unwrap().id);
        assert_eq!(open.thread.oldest, messages[0].id);
        let people = people(&mut read, &[*thread])
            .await
            .unwrap()
            .remove(thread)
            .unwrap_or_default();
        let mut stored = open.thread.summary(people);
        // A thread's labels are a set: the row keeps them by id, the derivation by first sight.
        stored.labels.sort();
        derived.labels.sort();
        assert_eq!(stored, derived);
    }
}

async fn all_labels(store: &Store, ada: &AccountId) -> Vec<LabelId> {
    let mut labels = Vec::new();
    for name in ["Receipts", "Travel", "Work"] {
        labels.push(label(store, ada, name).await);
    }
    labels
}

fn random_record(
    rng: &mut Rng,
    ada: &AccountId,
    thread: ThreadId,
    n: u32,
    labels: &[LabelId],
) -> Record {
    let mut m = record(ada, thread, n);
    m.date = at(1_000 * i64::try_from(rng.below(6)).unwrap());
    m.subject = rng
        .pick(&[
            "Hello",
            "Re: Hello",
            "Fwd: Lunch  today",
            "lunch today",
            "Zeta",
        ])
        .to_owned();
    m.from = rng.pick(&[
        Some(person("ada@example.test")),
        Some(mail_domain::Address::named(
            "Bob",
            "bob@example.test".parse().unwrap(),
        )),
        Some(person("BOB@example.test")),
        None,
    ]);
    m.to = rng.pick(&[
        vec![],
        vec![person("ada@example.test")],
        vec![person("carol@example.test"), person("Ada@example.test")],
    ]);
    m.cc = rng.pick(&[vec![], vec![person("dave@example.test")]]);
    m.bcc = rng.pick(&[vec![], vec![person("eve@example.test")]]);
    m.read = if rng.coin() {
        ReadState::Read
    } else {
        ReadState::Unread
    };
    m.star = if rng.coin() {
        Star::Starred
    } else {
        Star::Unstarred
    };
    m.flag = rng.pick(&Hue::ALL);
    m.role = rng.pick(&MailboxRole::ALL);
    m.labels = labels
        .iter()
        .copied()
        .filter(|_| rng.below(3) == 0)
        .collect();
    if rng.coin() {
        m.body = Body::Whole {
            raw: hash(1),
            text: rng.coin().then(|| "x".repeat(rng.below(40))),
        };
    }
    m.parts = (0..rng.below(3))
        .map(|at| Part {
            name: rng.coin().then(|| format!("file{at}")),
            mime: "application/pdf".to_owned(),
            size: u64::try_from(rng.below(5_000)).unwrap(),
            inline: if rng.below(3) == 0 {
                Inline::Embedded {
                    cid: mail_domain::ContentId::parse(&format!("cid{at}@example.test")).unwrap(),
                }
            } else {
                Inline::Attached
            },
            content: match rng.below(3) {
                0 => Content::Held(hash(2)),
                1 => Content::InRaw(u32::try_from(at).unwrap()),
                _ => Content::Remote(
                    mail_domain::Section::of(&[u32::try_from(at).unwrap() + 1]).unwrap(),
                ),
            },
        })
        .collect();
    m
}

#[tokio::test]
async fn a_threads_row_is_what_the_domain_derives_from_its_messages_after_every_kind_of_write() {
    for seed in 1..=4u64 {
        let (_dir, store, ada) = account().await;
        let labels = all_labels(&store, &ada).await;
        let threads: Vec<ThreadId> = (0..3).map(|_| ThreadId::generate()).collect();
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let mut next = 0;
        let mut held: Vec<MessageId> = Vec::new();

        let first: Vec<Record> = (0..18)
            .map(|_| {
                next += 1;
                let thread = rng.pick(&threads);
                random_record(&mut rng, &ada, thread, next, &labels)
            })
            .collect();
        held.extend(first.iter().map(|m| m.id));
        fixture::put(&store, &first).await;
        assert_rows_are_derived(&store, &threads).await;

        for _ in 0..30 {
            let some: Vec<MessageId> = held.iter().copied().filter(|_| rng.below(3) == 0).collect();
            match rng.below(8) {
                0 => {
                    let read = if rng.coin() {
                        ReadState::Read
                    } else {
                        ReadState::Unread
                    };
                    committed!(store, w => message::set_read(&mut w, &some, read).await.unwrap());
                }
                1 => {
                    let star = if rng.coin() {
                        Star::Starred
                    } else {
                        Star::Unstarred
                    };
                    committed!(store, w => message::set_star(&mut w, &some, star).await.unwrap());
                }
                2 => {
                    let hues: Vec<_> = some.iter().map(|id| (*id, rng.pick(&Hue::ALL))).collect();
                    committed!(store, w => message::set_flag(&mut w, &hues).await.unwrap());
                }
                3 => {
                    let role = rng.pick(&MailboxRole::ALL);
                    committed!(store, w => message::set_role(&mut w, &some, role, at(77)).await.unwrap());
                }
                4 => {
                    let label = rng.pick(&labels);
                    let membership = if rng.coin() {
                        Membership::In
                    } else {
                        Membership::Out
                    };
                    let changes: Vec<_> = some.iter().map(|id| (*id, label, membership)).collect();
                    committed!(store, w => message::change_labels(&mut w, &changes).await.unwrap());
                }
                5 => {
                    let gone = some.first().copied();
                    held.retain(|id| Some(*id) != gone);
                    let gone: Vec<MessageId> = gone.into_iter().collect();
                    committed!(store, w => message::delete(&mut w, &gone).await.unwrap());
                }
                6 => {
                    if let Some(id) = some.first().copied() {
                        let parts = random_record(&mut rng, &ada, threads[0], 0, &[]).parts;
                        let text = "y".repeat(rng.below(30));
                        committed!(store, w => {
                            for part in &parts {
                                if let Content::Held(held) = part.content {
                                    fixture::blob(&mut w, held).await;
                                }
                            }
                            fixture::blob(&mut w, hash(3)).await;
                            message::set_body(&mut w, id, hash(3), Some(&text), &parts).await.unwrap()
                        });
                    }
                }
                _ => {
                    next += 1;
                    let thread = rng.pick(&threads);
                    let m = random_record(&mut rng, &ada, thread, next, &labels);
                    held.push(m.id);
                    fixture::put(&store, &[m]).await;
                }
            }
            assert_rows_are_derived(&store, &threads).await;
        }
    }
}

/// `n` threads of one message each: thread `i` is dated `i % 7` seconds, subject one of three,
/// sized by `i`, unread when `i` is odd, starred when `i % 3 == 0`.
async fn lined_up(store: &Store, ada: &AccountId, n: u32) -> Vec<ThreadId> {
    let threads: Vec<ThreadId> = (0..n).map(|_| ThreadId::generate()).collect();
    let records: Vec<Record> = (0..n)
        .map(|i| {
            let mut m = record(ada, threads[i as usize], i);
            m.date = at(1_000 * i64::from(i % 7));
            m.subject = ["Apple", "Re: apple", "Banana"][(i % 3) as usize].to_owned();
            m.from = Some(person(&format!("sender{}@example.test", i % 4)));
            m.body = Body::Whole {
                raw: hash(1),
                text: Some("z".repeat(i as usize)),
            };
            m.read = if i % 2 == 1 {
                ReadState::Unread
            } else {
                ReadState::Read
            };
            m.star = if i % 3 == 0 {
                Star::Starred
            } else {
                Star::Unstarred
            };
            m
        })
        .collect();
    fixture::put(store, &records).await;
    threads
}

#[tokio::test]
async fn pages_follow_one_another_without_gaps_or_repeats_in_every_order_and_direction() {
    let (_dir, store, ada) = account().await;
    let threads = lined_up(&store, &ada, 25).await;
    for order in [
        ThreadOrder::Date,
        ThreadOrder::Subject,
        ThreadOrder::Sender,
        ThreadOrder::Size,
        ThreadOrder::Unread,
        ThreadOrder::Starred,
    ] {
        for dir in [SortDir::Asc, SortDir::Desc] {
            let mut seen: Vec<ThreadRow> = Vec::new();
            let mut request = query(Scope::account(&ada), order, dir, 4);
            let mut pages = 0;
            loop {
                let mut read = store.read().await.unwrap();
                let page = page(&mut read, &request).await.unwrap();
                pages += 1;
                assert!(page.items.len() <= 4);
                seen.extend(page.items);
                match page.next {
                    Some(next) => request.page.after = Some(next),
                    None => break,
                }
            }
            assert_eq!(pages, 7, "{order:?} {dir:?}");
            let mut ids: Vec<ThreadId> = seen.iter().map(|row| row.id).collect();
            ids.sort();
            let mut every = threads.clone();
            every.sort();
            assert_eq!(ids, every, "{order:?} {dir:?}: each thread once");
            // The order is the one asked, with the date and then the id breaking ties.
            let key = |row: &ThreadRow| {
                let lead = match order {
                    ThreadOrder::Date => String::new(),
                    ThreadOrder::Subject => row.sort_subject.clone(),
                    ThreadOrder::Sender => row.sort_sender.clone(),
                    ThreadOrder::Size => format!("{:020}", row.size),
                    ThreadOrder::Unread => format!("{:020}", row.unread_count),
                    ThreadOrder::Starred => format!("{:020}", row.starred_count),
                };
                (lead, row.last_date, row.id)
            };
            for pair in seen.windows(2) {
                let (before, after) = (key(&pair[0]), key(&pair[1]));
                match dir {
                    SortDir::Asc => assert!(before < after, "{order:?} {dir:?}"),
                    SortDir::Desc => assert!(before > after, "{order:?} {dir:?}"),
                }
            }
        }
    }
}

/// The ids of every thread a request lists, a page at a time.
async fn listed_through(store: &Store, mut request: ListQuery) -> Vec<ThreadId> {
    let mut seen = Vec::new();
    loop {
        let mut read = store.read().await.unwrap();
        let page = page(&mut read, &request).await.unwrap();
        seen.extend(page.items.iter().map(|row| row.id));
        match page.next {
            Some(next) => request.page.after = Some(next),
            None => return seen,
        }
    }
}

#[tokio::test]
async fn a_filter_cuts_the_list_in_every_order_and_direction_and_pages_through_what_it_keeps() {
    let (_dir, store, ada) = account().await;
    let threads = lined_up(&store, &ada, 25).await;
    for order in [
        ThreadOrder::Date,
        ThreadOrder::Subject,
        ThreadOrder::Sender,
        ThreadOrder::Size,
        ThreadOrder::Unread,
        ThreadOrder::Starred,
    ] {
        for dir in [SortDir::Asc, SortDir::Desc] {
            let mut cut = query(Scope::account(&ada), order, dir, 5);
            cut.filter = Filter::Read(ReadState::Unread);
            let mut unread = query(Scope::account(&ada), order, dir, 5);
            unread.unread_only = true;
            let kept = listed_through(&store, cut).await;
            // Twelve of the twenty-five have an unread message, and the filter keeps the same
            // threads in the same order as the flag of the list does.
            assert_eq!(kept.len(), 12, "{order:?} {dir:?}");
            assert_eq!(
                kept,
                listed_through(&store, unread).await,
                "{order:?} {dir:?}"
            );
        }
    }

    // Every clause the filter has is answered, the text of a body among them.
    let mut found = query(Scope::account(&ada), ThreadOrder::Date, SortDir::Desc, 10);
    found.filter = Filter::Text(TextMatch::Contains("zzz".to_owned()));
    assert_eq!(listed_through(&store, found.clone()).await, [threads[3]]);
    found.filter = Filter::Not(Box::new(found.filter));
    assert_eq!(listed_through(&store, found.clone()).await.len(), 24);
    found.filter = Filter::Nothing;
    assert!(listed_through(&store, found.clone()).await.is_empty());
    // A filter and a scope are both held to.
    found.scope = Scope::role(&ada, MailboxRole::Sent);
    found.filter = Filter::All;
    assert!(listed_through(&store, found).await.is_empty());
}

#[tokio::test]
async fn a_filtered_list_is_read_through_indexes_whatever_the_filter_asks() {
    let (_dir, store, ada) = account().await;
    let travel = label(&store, &ada, "Travel").await;
    lined_up(&store, &ada, 3).await;
    const EXPLAIN: &str = "EXPLAIN QUERY PLAN ";
    for filter in [
        Filter::Read(ReadState::Unread),
        Filter::Starred(Star::Starred),
        Filter::InMailbox(MailboxRole::Inbox),
        Filter::HasLabel(travel),
        Filter::Text(TextMatch::Contains("zzz".to_owned())),
        Filter::And(vec![
            Filter::Read(ReadState::Unread),
            Filter::Not(Box::new(Filter::HasAttachment)),
        ]),
    ] {
        for (scope, order, dir) in [
            (Scope::account(&ada), ThreadOrder::Date, SortDir::Desc),
            (
                Scope::role(&ada, MailboxRole::Inbox),
                ThreadOrder::Date,
                SortDir::Asc,
            ),
            (Scope::label(&ada, travel), ThreadOrder::Date, SortDir::Desc),
            (Scope::account(&ada), ThreadOrder::Subject, SortDir::Desc),
            (Scope::account(&ada), ThreadOrder::Size, SortDir::Asc),
        ] {
            let mut request = query(scope.clone(), order, dir, 50);
            request.filter = filter.clone();
            for few in [false, true] {
                let steps = plan(&store, &mut page_builder(&request, few, EXPLAIN).unwrap()).await;
                assert_no_table_scan(&steps);
            }
        }
    }
}

#[tokio::test]
async fn a_list_is_one_accounts_one_role_one_label_the_unread_and_what_is_not_snoozed() {
    let (_dir, store, ada) = account().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let travel = label(&store, &ada, "Travel").await;
    let (a, b, c, d) = (
        ThreadId::generate(),
        ThreadId::generate(),
        ThreadId::generate(),
        ThreadId::generate(),
    );
    let mut in_inbox = record(&ada, a, 1);
    in_inbox.read = ReadState::Read;
    let mut sent = record(&ada, b, 2);
    sent.role = MailboxRole::Sent;
    sent.labels = vec![travel];
    let mut to_snooze = record(&ada, c, 3);
    to_snooze.labels = vec![travel];
    let theirs = record(&bob, d, 4);
    fixture::put(&store, &[in_inbox, sent, to_snooze, theirs]).await;
    committed!(store, w => set_snooze(&mut w, c, Snooze::Until(at(10_000_000))).await.unwrap());

    let ids = |items: Vec<ThreadRow>| items.into_iter().map(|row| row.id).collect::<Vec<_>>();
    let list = |scope: Scope| query(scope, ThreadOrder::Date, SortDir::Desc, 10);
    let mut read = store.read().await.unwrap();
    let everywhere = Scope {
        account: None,
        place: Place::Everywhere,
    };
    assert_eq!(
        ids(page(&mut read, &list(everywhere)).await.unwrap().items),
        vec![d, c, b, a]
    );
    assert_eq!(
        ids(page(&mut read, &list(Scope::account(&ada)))
            .await
            .unwrap()
            .items),
        vec![c, b, a]
    );
    assert_eq!(
        ids(
            page(&mut read, &list(Scope::role(&ada, MailboxRole::Inbox)))
                .await
                .unwrap()
                .items
        ),
        vec![c, a]
    );
    assert_eq!(
        ids(page(&mut read, &list(Scope::role(&ada, MailboxRole::Sent)))
            .await
            .unwrap()
            .items),
        vec![b]
    );
    assert_eq!(
        ids(page(&mut read, &list(Scope::label(&ada, travel)))
            .await
            .unwrap()
            .items),
        vec![c, b]
    );
    let mut unread = list(Scope::account(&ada));
    unread.unread_only = true;
    assert_eq!(
        ids(page(&mut read, &unread).await.unwrap().items),
        vec![c, b]
    );
    let mut awake = list(Scope::account(&ada));
    awake.snoozed_past = Some(at(5_000_000));
    assert_eq!(
        ids(page(&mut read, &awake).await.unwrap().items),
        vec![b, a]
    );
    awake.snoozed_past = Some(at(10_000_000));
    assert_eq!(
        ids(page(&mut read, &awake).await.unwrap().items),
        vec![c, b, a]
    );

    // A cursor that is not one is refused, not read as a place to start.
    let mut bad = list(Scope::account(&ada));
    bad.page.after = Some(mail_domain::Cursor("nonsense".to_owned()));
    assert!(matches!(
        page(&mut read, &bad).await,
        Err(StoreError::Unreadable { .. })
    ));
}

#[tokio::test]
async fn a_place_of_few_threads_and_a_place_of_many_are_read_alike() {
    let (_dir, store, ada) = account().await;
    lined_up(&store, &ada, 12).await;
    let request = query(
        Scope::role(&ada, MailboxRole::Inbox),
        ThreadOrder::Subject,
        SortDir::Desc,
        5,
    );
    let mut read = store.read().await.unwrap();
    let mut alike = Vec::new();
    for few in [true, false] {
        let rows = page_builder(&request, few, "")
            .unwrap()
            .build()
            .fetch_all(read.connection())
            .await
            .unwrap();
        alike.push(
            rows.iter()
                .map(|row| row_of(row).unwrap())
                .collect::<Vec<_>>(),
        );
    }
    assert_eq!(alike[0].len(), 6, "one more than the page");
    assert_eq!(alike[0], alike[1]);
}

#[tokio::test]
async fn threads_are_counted_by_account_role_and_label_and_by_what_is_unread() {
    let (_dir, store, ada) = account().await;
    let travel = label(&store, &ada, "Travel").await;
    let work = label(&store, &ada, "Work").await;
    let threads: Vec<ThreadId> = (0..4).map(|_| ThreadId::generate()).collect();
    let mut records: Vec<Record> = (0..4)
        .map(|i| record(&ada, threads[i as usize], i))
        .collect();
    records[0].labels = vec![travel];
    records[1].labels = vec![travel, work];
    records[1].read = ReadState::Read;
    records[2].role = MailboxRole::Sent;
    records[2].labels = vec![work];
    records[3].role = MailboxRole::Trash;
    fixture::put(&store, &records).await;
    // A second message of a thread already counted adds nothing to a count of threads.
    fixture::put(&store, &[record(&ada, threads[0], 9)]).await;

    let mut read = store.read().await.unwrap();
    assert_eq!(
        count(&mut read, &Scope::account(&ada), false)
            .await
            .unwrap(),
        4
    );
    assert_eq!(
        count(&mut read, &Scope::account(&ada), true).await.unwrap(),
        3
    );
    assert_eq!(
        count(
            &mut read,
            &Scope {
                account: None,
                place: Place::Everywhere
            },
            false
        )
        .await
        .unwrap(),
        4
    );
    assert_eq!(
        count(&mut read, &Scope::role(&ada, MailboxRole::Inbox), false)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        count(&mut read, &Scope::role(&ada, MailboxRole::Inbox), true)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        count(&mut read, &Scope::label(&ada, travel), false)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        count(&mut read, &Scope::label(&ada, work), true)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        unread_by_role(&mut read, Some(&ada)).await.unwrap(),
        vec![
            (MailboxRole::Inbox, 1),
            (MailboxRole::Sent, 1),
            (MailboxRole::Trash, 1)
        ]
    );
    let mut by_label = unread_by_label(&mut read, None).await.unwrap();
    by_label.sort();
    let mut expected = vec![(travel, 1), (work, 1)];
    expected.sort();
    assert_eq!(by_label, expected);
    assert!(
        unread_by_role(&mut read, Some(&id("nobody")))
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_persons_state_of_a_thread_is_kept_and_read_back() {
    let (_dir, store, ada) = account().await;
    let (a, b) = (ThreadId::generate(), ThreadId::generate());
    fixture::put(&store, &[record(&ada, a, 1), record(&ada, b, 2)]).await;
    let (soon, later, set) = (at(100), at(200), at(50));

    let (_, topics) = committed!(store, w => {
        set_snooze(&mut w, a, Snooze::Until(soon)).await.unwrap();
        set_pin(&mut w, a, Pin::Rank(3)).await.unwrap();
        set_mute(&mut w, a, Mute::Muted).await.unwrap();
        set_follow_up(&mut w, a, FollowUp::Until { at: later, set }).await.unwrap();
        set_follow_up(&mut w, b, FollowUp::Returned { at: soon, set }).await.unwrap();
    });
    assert_eq!(topics.threads, Touched::Some([a, b].into_iter().collect()));
    let mut read = store.read().await.unwrap();
    let row = get(&mut read, a).await.unwrap().unwrap();
    assert_eq!(
        (row.snooze, row.pin, row.mute, row.follow_up),
        (
            Snooze::Until(soon),
            Pin::Rank(3),
            Mute::Muted,
            FollowUp::Until { at: later, set }
        )
    );
    assert_eq!(
        get(&mut read, b).await.unwrap().unwrap().follow_up,
        FollowUp::Returned { at: soon, set }
    );
    assert_eq!(snoozed_due(&mut read, at(99)).await.unwrap(), vec![]);
    assert_eq!(snoozed_due(&mut read, soon).await.unwrap(), vec![a]);
    assert_eq!(
        follow_ups(&mut read)
            .await
            .unwrap()
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        vec![b, a]
    );
    assert_eq!(pinned(&mut read, Some(&ada)).await.unwrap().len(), 1);
    assert!(
        pinned(&mut read, Some(&id("bob")))
            .await
            .unwrap()
            .is_empty()
    );
    drop(read);

    // The person's state survives the thread's messages changing.
    committed!(store, w => message::set_read(&mut w, &[], ReadState::Read).await.unwrap());
    fixture::put(&store, &[record(&ada, a, 5)]).await;
    let mut read = store.read().await.unwrap();
    let row = get(&mut read, a).await.unwrap().unwrap();
    assert_eq!(
        (row.pin, row.mute, row.message_count),
        (Pin::Rank(3), Mute::Muted, 2)
    );
    drop(read);

    committed!(store, w => {
        set_snooze(&mut w, a, Snooze::Inactive).await.unwrap();
        set_pin(&mut w, a, Pin::Unpinned).await.unwrap();
        set_mute(&mut w, a, Mute::Unmuted).await.unwrap();
        set_follow_up(&mut w, a, FollowUp::Inactive).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    let row = get(&mut read, a).await.unwrap().unwrap();
    assert_eq!(
        (row.snooze, row.pin, row.mute, row.follow_up),
        (
            Snooze::Inactive,
            Pin::Unpinned,
            Mute::Unmuted,
            FollowUp::Inactive
        )
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    let ghost = ThreadId::generate();
    assert!(matches!(
        set_mute(&mut write, ghost, Mute::Muted).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        set_pin(&mut write, ghost, Pin::Rank(1)).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        set_snooze(&mut write, ghost, Snooze::Inactive).await,
        Err(StoreError::NotFound { .. })
    ));
    let follow = FollowUp::Until {
        at: at(1),
        set: at(0),
    };
    assert!(matches!(
        set_follow_up(&mut write, ghost, follow).await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn a_thread_is_opened_with_its_messages_oldest_first() {
    let (_dir, store, ada) = account().await;
    let thread = ThreadId::generate();
    let mut late = record(&ada, thread, 1);
    late.date = at(9_000);
    let mut early = record(&ada, thread, 2);
    early.date = at(1_000);
    fixture::put(&store, &[late.clone(), early.clone()]).await;
    let mut read = store.read().await.unwrap();
    let opened = super::open(&mut read, thread).await.unwrap().unwrap();
    assert_eq!(
        opened
            .messages
            .iter()
            .map(|m| m.record.id)
            .collect::<Vec<_>>(),
        vec![early.id, late.id]
    );
    assert_eq!(
        (opened.thread.oldest, opened.thread.newest),
        (early.id, late.id)
    );
    assert_eq!(opened.thread.subject, early.subject, "the oldest message's");
    assert_eq!(opened.thread.preview, None);
    assert_eq!(
        super::open(&mut read, ThreadId::generate()).await.unwrap(),
        None
    );
    assert!(exists(&mut read, thread).await.unwrap());
    let many = get_many(&mut read, &[ThreadId::generate(), thread])
        .await
        .unwrap();
    assert_eq!(many.len(), 1);
}

async fn plan(store: &Store, builder: &mut sqlx::QueryBuilder<sqlx::Sqlite>) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    builder
        .build()
        .fetch_all(read.connection())
        .await
        .unwrap()
        .iter()
        .map(|row| row.try_get::<String, _>("detail").unwrap())
        .collect()
}

fn assert_no_table_scan(plan: &[String]) {
    for step in plan {
        // A scan of a subquery's own rows reads what an index already found.
        let whole = step.starts_with("SCAN")
            && !step.contains("INDEX")
            && !step.starts_with("SCAN (subquery");
        assert!(!whole, "reads a whole table: {plan:#?}");
    }
}

#[tokio::test]
async fn the_hot_list_and_count_reads_use_an_index() {
    let (_dir, store, ada) = account().await;
    let travel = label(&store, &ada, "Travel").await;
    lined_up(&store, &ada, 3).await;
    const EXPLAIN: &str = "EXPLAIN QUERY PLAN ";
    let after = Some(mail_domain::Cursor(format!(
        "1000{}{}",
        '\u{1f}',
        ThreadId::generate().as_uuid().simple()
    )));

    // The list in date order is read from the index of the date, in every place and with a
    // cursor, and is never sorted.
    for scope in [
        Scope::account(&ada),
        Scope::role(&ada, MailboxRole::Inbox),
        Scope::label(&ada, travel),
        Scope {
            account: None,
            place: Place::Everywhere,
        },
    ] {
        for (few, after) in [(false, None), (false, after.clone()), (true, after.clone())] {
            for dir in [SortDir::Asc, SortDir::Desc] {
                let mut request = query(scope.clone(), ThreadOrder::Date, dir, 50);
                request.page.after = after.clone();
                let steps = plan(&store, &mut page_builder(&request, few, EXPLAIN).unwrap()).await;
                assert_no_table_scan(&steps);
                assert!(
                    !steps.iter().any(|step| step.contains("TEMP B-TREE")) || few,
                    "sorts {scope:?}: {steps:#?}"
                );
                if scope.account.is_some() && !few {
                    assert!(
                        steps
                            .iter()
                            .any(|step| step.contains("USING INDEX thread_by_date (account=?")),
                        "{scope:?}: {steps:#?}"
                    );
                }
            }
        }
    }
    // The other orders read an index of their own, whatever else they filter by.
    for order in [
        ThreadOrder::Subject,
        ThreadOrder::Sender,
        ThreadOrder::Size,
        ThreadOrder::Unread,
        ThreadOrder::Starred,
    ] {
        let request = query(Scope::account(&ada), order, SortDir::Desc, 50);
        let steps = plan(&store, &mut page_builder(&request, false, EXPLAIN).unwrap()).await;
        assert_no_table_scan(&steps);
    }
    for scope in [
        Scope::account(&ada),
        Scope::role(&ada, MailboxRole::Inbox),
        Scope::label(&ada, travel),
        Scope {
            account: None,
            place: Place::Role(MailboxRole::Sent),
        },
    ] {
        let steps = plan(&store, &mut count_builder(&scope, true, EXPLAIN)).await;
        // Which index SQLite picks depends on its statistics; that it picks one is the promise.
        assert_no_table_scan(&steps);
    }
    for account in [Some(&ada), None] {
        let steps = plan(
            &store,
            &mut unread_builder(
                include_str!("../../sql/thread/unread_by_role.sql"),
                account,
                " GROUP BY r.role ORDER BY r.role",
                EXPLAIN,
            ),
        )
        .await;
        assert_no_table_scan(&steps);
    }

    // The statements of fixed text.
    let mut read = store.read().await.unwrap();
    for (sql, search) in [
        (
            include_str!("../../sql/thread/snoozed_due.sql"),
            "thread_snoozed",
        ),
        (
            include_str!("../../sql/thread/members_few_role.sql"),
            "thread_role_by_role",
        ),
        (
            include_str!("../../sql/thread/members_few_label.sql"),
            "thread_label_by_label",
        ),
        (
            include_str!("../../sql/thread/exists.sql"),
            "autoindex_thread",
        ),
    ] {
        let steps: Vec<String> = sqlx::query(AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
            .fetch_all(read.connection())
            .await
            .unwrap()
            .iter()
            .map(|row| row.try_get::<String, _>("detail").unwrap())
            .collect();
        assert_no_table_scan(&steps);
        assert!(
            steps.iter().any(|step| step.contains(search)),
            "{sql}: {steps:#?}"
        );
    }
    // Opening one thread's row reads it by its key.
    let mut by_id = sqlx::QueryBuilder::<sqlx::Sqlite>::new(EXPLAIN);
    by_id
        .push(ROW_HEAD)
        .push(" WHERE t.id = ")
        .push_bind(vec![0u8; 16]);
    let steps = plan(&store, &mut by_id).await;
    assert_no_table_scan(&steps);
    assert!(
        steps.iter().any(|step| step.starts_with("SEARCH t")),
        "{steps:#?}"
    );
    let _ = Attachments::None;
}
