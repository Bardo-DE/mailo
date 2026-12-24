// Its own test binary: it compares timings, which the unit tests running beside it make noisy.
//! How the store behaves with a real mailbox in it.
//!
//! The unit tests hold a handful of messages, which is enough to check *what* a query returns
//! and says nothing about what it costs. The measured maildrop this project was designed around
//! has 2372 messages, a long-lived account has ten times that, and a query that is quadratic in
//! the mailbox is invisible at three rows and unusable at ten thousand.
//!
//! These are not benchmarks and do not assert timings: a loaded CI machine would make that
//! flaky, which is how a performance test gets deleted. They assert the *shape*: that the cost
//! of a page does not grow with the mailbox behind it. A linear scan shows up as a page of 50
//! taking materially longer at 10,000 rows than at 1,000, and that comparison is stable even on
//! a busy machine.
//!
//! The mailbox is filled through the public functions only, in transactions of
//! [`mail_logic::ingest::CHUNK`] messages, as a sync writes it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use mail_domain::{
    AccountId, AccountPlan, Address, AuthPlan, BlobHash, Cursor, DateRange, Endpoint, Filter, Hue,
    Incoming, LabelId, MailboxRole, MessageKey, Outgoing, Page, PageReq, ReadState, RfcMessageId,
    SaslMech, SortDir, Star, TextMatch, ThreadId, Tls, Username,
};
use mail_logic::ingest::CHUNK;
use mail_store::message::{Body, Record};
use mail_store::thread::{ListQuery, Scope, ThreadOrder, ThreadRow};
use mail_store::{Store, account, blob, filter, label, message, search, thread};
use tempfile::TempDir;

/// The best time of three runs of the block, so a scheduling hiccup does not decide the result.
/// The block may await.
macro_rules! best_of_three {
    ($body:block) => {{
        let mut best: Option<Duration> = None;
        for _ in 0..3 {
            let start = Instant::now();
            $body;
            let took = start.elapsed();
            best = Some(best.map_or(took, |held| held.min(took)));
        }
        best.unwrap()
    }};
}

/// An open store holding one account, and the folder it lives in.
#[derive(Debug)]
struct Mailbox {
    _dir: TempDir,
    store: Arc<Store>,
    account: AccountId,
}

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n * 60).unwrap()
}

fn endpoint(host: &str, port: u16) -> Endpoint {
    Endpoint {
        host: host.to_owned(),
        port,
        tls: Tls::Implicit,
    }
}

async fn mailbox() -> Mailbox {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
    let id = AccountId::parse("scale").unwrap();
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(endpoint("imap.example.test", 993)),
        outgoing: Outgoing::Smtp(endpoint("smtp.example.test", 465)),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let mut write = store.write().await.unwrap();
    account::put(
        &mut write,
        &account::NewAccount {
            id: &id,
            plan: &plan,
            caps: None,
            at: at(0),
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    Mailbox {
        _dir: dir,
        store: Arc::new(store),
        account: id,
    }
}

/// Stores the one blob every message of a test names as its raw bytes.
async fn shared_body(store: &Store) -> BlobHash {
    let mut write = store.write().await.unwrap();
    let raw = blob::put(&mut write, b"shared body bytes").await.unwrap();
    write.commit().await.unwrap();
    raw
}

/// Writes `records`, one transaction for each [`CHUNK`] of them.
async fn absorb(store: &Store, records: &[Record]) {
    for chunk in records.chunks(CHUNK) {
        let mut write = store.write().await.unwrap();
        message::put_all(&mut write, chunk, Timestamp::now())
            .await
            .unwrap();
        write.commit().await.unwrap();
    }
}

fn rfc(key: &str) -> RfcMessageId {
    RfcMessageId::parse(key).unwrap()
}

/// A message of `account` in `thread`, in the inbox, dated `n` minutes in, with the shared body.
fn record(account: &AccountId, thread: ThreadId, raw: BlobHash, n: i64) -> Record {
    let key = format!("m{n}@example.test");
    Record {
        id: mail_domain::MessageId::generate(),
        thread,
        account: account.clone(),
        key: MessageKey::Rfc(rfc(&key)),
        rfc_message_id: Some(rfc(&key)),
        in_reply_to: None,
        references: Vec::new(),
        date: at(n),
        subject: format!("subject {n}"),
        from: Some(Address::new("sender@example.test".parse().unwrap())),
        reply_to: Vec::new(),
        to: Vec::new(),
        cc: Vec::new(),
        bcc: Vec::new(),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: Hue::Red,
        role: MailboxRole::Inbox,
        labels: Vec::new(),
        body: Body::Whole {
            raw,
            text: Some(format!("body {n}")),
        },
        parts: Vec::new(),
    }
}

/// `count` messages each in a thread of its own, from one of 97 senders, every one of them
/// mentioning widgets, a third of them unread.
fn mail(account: &AccountId, raw: BlobHash, count: i64) -> Vec<Record> {
    (0..count)
        .map(|n| {
            let mut message = record(account, ThreadId::generate(), raw, n);
            message.subject = format!("message {n} about quarterly widgets");
            message.from = Some(Address::named(
                format!("Sender {}", n % 97),
                format!("s{}@example.test", n % 97).parse().unwrap(),
            ));
            message.read = if n % 3 == 0 {
                ReadState::Unread
            } else {
                ReadState::Read
            };
            message.body = Body::Whole {
                raw,
                text: Some(format!("body of message {n}, mentioning widgets")),
            };
            message
        })
        .collect()
}

/// A mailbox of `count` messages, each its own thread, written in chunks.
async fn filled(count: i64) -> Mailbox {
    let mailbox = mailbox().await;
    let raw = shared_body(&mailbox.store).await;
    absorb(&mailbox.store, &mail(&mailbox.account, raw, count)).await;
    mailbox
}

fn list(scope: Scope, limit: u32, after: Option<Cursor>) -> ListQuery {
    ListQuery {
        scope,
        filter: Filter::All,
        now: at(0),
        order: ThreadOrder::Date,
        dir: SortDir::Desc,
        unread_only: false,
        snoozed_past: None,
        page: PageReq { after, limit },
    }
}

/// One page of the list, in a snapshot of its own as a caller opens one.
async fn listed(store: &Store, query: &ListQuery) -> Page<ThreadRow> {
    let mut read = store.read().await.unwrap();
    thread::page(&mut read, query).await.unwrap()
}

/// One page of a search, in a snapshot of its own.
async fn searched(
    store: &Store,
    account: &AccountId,
    filter: &Filter,
    limit: u32,
) -> Page<ThreadRow> {
    let mut read = store.read().await.unwrap();
    let mut query = list(Scope::account(account), limit, None);
    query.filter = filter.clone();
    thread::page(&mut read, &query).await.unwrap()
}

/// How many threads of the account match, in a snapshot of its own.
async fn counted(store: &Store, account: &AccountId, filter: &Filter) -> u64 {
    let mut read = store.read().await.unwrap();
    filter::count(&mut read, filter, &Scope::account(account), at(0))
        .await
        .unwrap()
}

fn contains(needle: &str) -> TextMatch {
    TextMatch::Contains(needle.to_owned())
}

#[tokio::test]
async fn a_page_of_the_inbox_costs_the_same_at_ten_thousand_as_at_one_thousand() {
    // The property that decides whether this is usable on a real account. The list is keyset
    // paginated and ordered by an indexed column, so the first page should cost what a page
    // costs, not what the mailbox costs.
    let small = filled(1_000).await;
    let large = filled(10_000).await;

    assert_eq!(
        counted(&small.store, &small.account, &Filter::All).await,
        1_000
    );
    assert_eq!(
        counted(&large.store, &large.account, &Filter::All).await,
        10_000
    );

    let small_page = list(Scope::role(&small.account, MailboxRole::Inbox), 50, None);
    let large_page = list(Scope::role(&large.account, MailboxRole::Inbox), 50, None);
    let at_1k = best_of_three!({
        listed(&small.store, &small_page).await;
    });
    let at_10k = best_of_three!({
        listed(&large.store, &large_page).await;
    });

    eprintln!("first page: 1k={at_1k:?}  10k={at_10k:?}");
    // Ten times the rows must not cost ten times the time. Four is loose enough to survive a
    // busy machine and tight enough that a full scan, which would be ~10x, fails.
    assert!(
        at_10k < at_1k * 4 + Duration::from_millis(5),
        "a page got dramatically slower with more mail behind it: 1k={at_1k:?} 10k={at_10k:?}"
    );
}

#[tokio::test]
async fn paging_to_the_end_does_not_get_slower_as_it_goes() {
    // Keyset pagination exists so that page 100 costs what page 1 costs. With OFFSET it would
    // not, and the list would crawl exactly when someone is scrolling back through a year.
    let mailbox = filled(10_000).await;
    let scope = Scope::account(&mailbox.account);

    let head = list(scope.clone(), 50, None);
    let first_page = best_of_three!({
        listed(&mailbox.store, &head).await;
    });

    // Walk 40 pages in, then measure again from there.
    let mut cursor = None;
    for _ in 0..40 {
        let page = listed(&mailbox.store, &list(scope.clone(), 50, cursor.clone())).await;
        if page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    let deep_page = list(scope, 50, cursor);
    let deep = best_of_three!({
        listed(&mailbox.store, &deep_page).await;
    });

    eprintln!("page 1={first_page:?}  page 41={deep:?}");
    assert!(
        deep < first_page * 4 + Duration::from_millis(5),
        "paging got slower the deeper it went: first={first_page:?} deep={deep:?}"
    );
}

#[tokio::test]
async fn search_stays_usable_on_a_full_mailbox() {
    // FTS5 is an index; `LIKE '%needle%'` is not. If search ever stopped using the index this is
    // where it shows, because every message here contains the word.
    let mailbox = filled(10_000).await;

    let filter = Filter::Text(contains("widgets"));
    let elapsed = best_of_three!({
        searched(&mailbox.store, &mailbox.account, &filter, 50).await;
    });
    let found = searched(&mailbox.store, &mailbox.account, &filter, 50).await;

    eprintln!("search over 10k: {elapsed:?}, {} hits", found.items.len());
    assert_eq!(found.items.len(), 50, "the page should be full");
    assert!(
        elapsed < Duration::from_millis(500),
        "search took {elapsed:?} on 10k messages"
    );
}

#[tokio::test]
async fn top_hits_of_a_common_word_cost_less_than_listing_it() {
    // The point of `top_hits`: scoring is bounded by the window it is handed, not by how many
    // messages the word is in. Here it is in all ten thousand. The window is listed once, as a
    // caller lists its first page, and only the ranking is timed: a strip that cost as much as
    // the list again would double every keystroke.
    let mailbox = filled(10_000).await;

    let filter = Filter::Text(contains("widgets"));
    let window: Vec<ThreadId> = searched(&mailbox.store, &mailbox.account, &filter, 200)
        .await
        .items
        .into_iter()
        .map(|row| row.id)
        .collect();
    // Taken in turn, so that a busy moment of the machine falls on both and not on one alone.
    let (mut threads, mut top) = (Duration::MAX, Duration::MAX);
    for _ in 0..10 {
        let start = Instant::now();
        searched(&mailbox.store, &mailbox.account, &filter, 50).await;
        threads = threads.min(start.elapsed());

        let start = Instant::now();
        let mut read = mailbox.store.read().await.unwrap();
        search::top_hits(&mut read, &filter, 5, &window)
            .await
            .unwrap();
        top = top.min(start.elapsed());
    }
    let mut read = mailbox.store.read().await.unwrap();
    let found = search::top_hits(&mut read, &filter, 5, &window)
        .await
        .unwrap();

    eprintln!("top_hits over a window of 200 in 10k: {top:?}   page(): {threads:?}");
    assert_eq!(found.len(), 5);
    assert!(
        top <= threads + Duration::from_millis(5),
        "top_hits {top:?} is not bounded by its window: page() took {threads:?}"
    );
}

#[tokio::test]
async fn an_unread_count_does_not_read_the_mailbox() {
    // Every count of a place runs this each time a commit touches the conversations. A count
    // that scans is a count that makes the whole window pause each time a message arrives.
    let mailbox = filled(10_000).await;

    let filter = Filter::And(vec![
        Filter::InMailbox(MailboxRole::Inbox),
        Filter::Read(ReadState::Unread),
    ]);
    let elapsed = best_of_three!({
        counted(&mailbox.store, &mailbox.account, &filter).await;
    });
    // The badges a window shows are one statement over every role.
    let badges = best_of_three!({
        let mut read = mailbox.store.read().await.unwrap();
        thread::unread_by_role(&mut read, Some(&mailbox.account))
            .await
            .unwrap();
    });
    eprintln!("unread count over 10k: {elapsed:?}; the badges of every role: {badges:?}");
    assert!(
        elapsed < Duration::from_millis(500),
        "counting unread took {elapsed:?}"
    );
    assert!(
        badges < Duration::from_millis(500),
        "counting the unread of every role took {badges:?}"
    );
}

/// How long a first sync spends writing, which is the part a user watches.
mod ingest_throughput {
    use super::*;

    /// `count` messages from minute `from` on, each in `thread` if given and else in a thread of
    /// its own.
    fn batch(
        account: &AccountId,
        raw: BlobHash,
        from: i64,
        count: i64,
        thread: Option<ThreadId>,
    ) -> Vec<Record> {
        (from..from + count)
            .map(|n| record(account, thread.unwrap_or_else(ThreadId::generate), raw, n))
            .collect()
    }

    #[tokio::test]
    async fn a_first_sync_of_a_real_maildrop_is_not_something_you_wait_out() {
        // 2372 is the maildrop this project was measured against. A first sync fetches in
        // batches, so this is the store's share of that time, not the network's.
        let mailbox = mailbox().await;
        let raw = shared_body(&mailbox.store).await;
        let start = Instant::now();
        for b in 0..5 {
            absorb(
                &mailbox.store,
                &batch(&mailbox.account, raw, b * 500, 500, None),
            )
            .await;
        }
        let elapsed = start.elapsed();
        let each = elapsed / 2_500;
        eprintln!("2500 messages absorbed in {elapsed:?} ({each:?} each)");

        assert_eq!(
            counted(&mailbox.store, &mailbox.account, &Filter::All).await,
            2_500
        );
        assert!(
            elapsed < Duration::from_secs(20),
            "absorbing a real maildrop took {elapsed:?}"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_write_queued_behind_a_big_ingest_waits_for_a_chunk_and_not_for_the_batch() {
        // A sync writes a chunk to a transaction so that the click that stars a message does not
        // wait for a mailbox. Nothing else holds it to that: write a batch of ten chunks while a
        // small write is made again and again beside it, and the longest the small one waited
        // has to be a fraction of the whole. One transaction for the batch would make it the
        // whole. A ratio, not a time, as every test here: a busy machine slows both alike.
        let mailbox = mailbox().await;
        let store = mailbox.store.clone();
        let raw = shared_body(&store).await;
        let seed = batch(&mailbox.account, raw, 0, 10, None);
        absorb(&store, &seed).await;
        let message = seed[0].id;

        let big = batch(&mailbox.account, raw, 1_000, 2_000, None);
        let done = Arc::new(AtomicBool::new(false));
        let ingesting = tokio::spawn({
            let (store, done) = (store.clone(), done.clone());
            async move {
                let start = Instant::now();
                absorb(&store, &big).await;
                done.store(true, Ordering::SeqCst);
                start.elapsed()
            }
        });
        let mut worst = Duration::ZERO;
        let mut writes = 0;
        let mut star = Star::Starred;
        while !done.load(Ordering::SeqCst) {
            let start = Instant::now();
            let mut write = store.write().await.unwrap();
            message::set_star(&mut write, &[message], star)
                .await
                .unwrap();
            write.commit().await.unwrap();
            worst = worst.max(start.elapsed());
            writes += 1;
            star = match star {
                Star::Starred => Star::Unstarred,
                Star::Unstarred => Star::Starred,
            };
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let whole = ingesting.await.unwrap();
        eprintln!("{writes} small writes beside a {whole:?} ingest; the longest waited {worst:?}");
        assert!(
            writes >= 5,
            "only {writes} small writes were made during the ingest: it was too short to tell"
        );
        assert!(
            worst * 2 < whole,
            "a small write waited {worst:?} of an ingest that took {whole:?}: the batch is one transaction"
        );
    }

    #[tokio::test]
    async fn absorbing_into_a_long_thread_does_not_get_slower_as_the_thread_grows() {
        // A thread's row is recomputed from its messages when a write touches it. That is fine
        // per chunk and quadratic if a mailing-list thread is absorbed one chunk at a time,
        // which is exactly how a sync arrives.
        let mailbox = mailbox().await;
        let raw = shared_body(&mailbox.store).await;
        let thread = ThreadId::generate();
        let chunk = i64::try_from(CHUNK).unwrap();

        let first = {
            let records = batch(&mailbox.account, raw, 0, chunk, Some(thread));
            let start = Instant::now();
            absorb(&mailbox.store, &records).await;
            start.elapsed()
        };
        // Eight more chunks into the same thread, so that it holds 1800 when the last is
        // written and is the tenth.
        for b in 1..9 {
            let records = batch(&mailbox.account, raw, b * chunk, chunk, Some(thread));
            absorb(&mailbox.store, &records).await;
        }
        let last = {
            let records = batch(&mailbox.account, raw, 9 * chunk, chunk, Some(thread));
            let start = Instant::now();
            absorb(&mailbox.store, &records).await;
            start.elapsed()
        };

        eprintln!(
            "chunk into an empty thread: {first:?}; into a {}-message thread: {last:?}",
            9 * chunk
        );
        assert!(
            last < first * 8 + Duration::from_millis(50),
            "absorbing got much slower as the thread grew: first={first:?} last={last:?}"
        );
    }
}

/// The query shapes the search language made reachable.
///
/// `from:ada is:unread after:2026-01-01` is `Filter::And` of three clauses, a shape nothing
/// else in this application asks the store for. A query language that produces shapes the SQL
/// builder answers by reading the whole mailbox is a slower search than the one it replaced, so
/// the shapes are measured rather than assumed.
mod the_search_language {
    use super::*;

    async fn timed(mailbox: &Mailbox, name: &str, filter: Filter) -> Duration {
        let elapsed = best_of_three!({
            searched(&mailbox.store, &mailbox.account, &filter, 50).await;
        });
        let hits = searched(&mailbox.store, &mailbox.account, &filter, 50)
            .await
            .items
            .len();
        eprintln!("{name:<44} {elapsed:>10?}  {hits} hits");
        elapsed
    }

    fn from_s1() -> Filter {
        Filter::From(contains("s1@example.test"))
    }

    fn after_5000() -> Filter {
        Filter::Date(DateRange {
            from: Some(at(5_000)),
            to: None,
        })
    }

    #[tokio::test]
    async fn every_shape_the_language_can_build_stays_usable() {
        let mailbox = filled(10_000).await;

        let cases: Vec<(&str, Filter)> = vec![
            ("from:s1", from_s1()),
            ("subject:widgets", Filter::Subject(contains("widgets"))),
            ("is:unread", Filter::Read(ReadState::Unread)),
            ("is:starred", Filter::Starred(Star::Starred)),
            ("has:attachment", Filter::HasAttachment),
            ("is:pinned", Filter::Pinned),
            ("is:snoozed", Filter::Snoozed),
            // The clauses that read a message and not the thread's row: sizes come from the
            // stored column, and the copied and the VIPs are answered without a scan of text.
            ("larger:1K", Filter::Larger(1024)),
            ("smaller:1K", Filter::Smaller(1024)),
            ("cc:s1", Filter::Cc(contains("s1@"))),
            ("is:vip", Filter::Vip),
            (
                "from the address s1@…",
                Filter::FromAddress("s1@example.test".parse().unwrap()),
            ),
            ("after:…", after_5000()),
            ("-from:s1", Filter::Not(Box::new(from_s1()))),
            (
                "from:s1 is:unread",
                Filter::And(vec![from_s1(), Filter::Read(ReadState::Unread)]),
            ),
            (
                "from:s1 widgets after:… is:unread",
                Filter::And(vec![
                    from_s1(),
                    Filter::Text(contains("widgets")),
                    after_5000(),
                    Filter::Read(ReadState::Unread),
                ]),
            ),
        ];

        let mut slowest = Duration::ZERO;
        let mut worst = "";
        for (name, filter) in cases {
            let elapsed = timed(&mailbox, name, filter).await;
            if elapsed > slowest {
                slowest = elapsed;
                worst = name;
            }
        }
        // Generous against a loaded machine and still far under the threshold where a search
        // box stops feeling immediate. What this catches is a shape answered by reading the
        // mailbox, which is hundreds of milliseconds at this size, not tens.
        assert!(
            slowest < Duration::from_millis(500),
            "{worst:?} took {slowest:?} on 10k messages"
        );
    }

    #[tokio::test]
    async fn adding_a_term_does_not_cost_more_than_the_terms_it_narrows() {
        // The property that makes a query language safe to offer: each clause you add finds
        // less, so it must not take longer. A builder that evaluated clauses independently and
        // intersected afterwards would fail this.
        let mailbox = filled(10_000).await;

        let one = from_s1();
        let three = Filter::And(vec![
            from_s1(),
            Filter::Read(ReadState::Unread),
            after_5000(),
        ]);
        let single = best_of_three!({
            searched(&mailbox.store, &mailbox.account, &one, 50).await;
        });
        let narrowed = best_of_three!({
            searched(&mailbox.store, &mailbox.account, &three, 50).await;
        });
        eprintln!("one clause {single:?}, three clauses {narrowed:?}");
        assert!(
            narrowed < single * 4,
            "narrowing made it slower: one={single:?} three={narrowed:?}"
        );
    }
}

/// What a list of one mailbox or one label costs when most of the store is somewhere else.
mod membership {
    use super::*;

    const THREADS: i64 = 40_000;

    /// The role of the `i`th thread of a long-lived account's spread: most in the archive and the
    /// inbox, a few dozen drafts.
    fn role_of(i: i64) -> MailboxRole {
        match i {
            _ if i % 800 == 7 => MailboxRole::Drafts,
            _ if i % 1000 < 400 => MailboxRole::Inbox,
            _ if i % 1000 < 880 => MailboxRole::Archive,
            _ if i % 1000 < 960 => MailboxRole::Sent,
            _ if i % 1000 < 990 => MailboxRole::Trash,
            _ => MailboxRole::Spam,
        }
    }

    /// A mailbox of [`THREADS`] threads of one message each, spread as a long-lived account's
    /// are, a couple of hundred of them carrying the returned label.
    async fn skewed() -> (Mailbox, LabelId) {
        let mailbox = mailbox().await;
        let raw = shared_body(&mailbox.store).await;
        let mut write = mailbox.store.write().await.unwrap();
        let tag = label::create(&mut write, &mailbox.account, "Projects")
            .await
            .unwrap();
        write.commit().await.unwrap();
        let records: Vec<Record> = (0..THREADS)
            .map(|i| {
                let mut message = record(&mailbox.account, ThreadId::generate(), raw, i);
                message.body = Body::Headers;
                message.role = role_of(i);
                message.read = if i % 3 == 0 {
                    ReadState::Unread
                } else {
                    ReadState::Read
                };
                if i % 200 == 3 {
                    message.labels = vec![tag];
                }
                message
            })
            .collect();
        absorb(&mailbox.store, &records).await;
        (mailbox, tag)
    }

    fn unread_in(role: MailboxRole) -> Filter {
        Filter::And(vec![
            Filter::InMailbox(role),
            Filter::Read(ReadState::Unread),
        ])
    }

    /// Not a test of anything but a measurement: `cargo nextest run -p mail-store --release
    /// --run-ignored only -E 'test(membership_costs)'`, then read the numbers it prints. The
    /// lists and counts are the ones the window asks for, on the public store API.
    #[tokio::test]
    #[ignore = "a measurement; run it by name in release mode"]
    async fn membership_costs() {
        let (mailbox, tag) = skewed().await;
        let Mailbox { store, account, .. } = &mailbox;
        assert_eq!(
            counted(store, account, &Filter::All).await,
            u64::try_from(THREADS).unwrap()
        );

        let places = [
            ("inbox", Scope::role(account, MailboxRole::Inbox)),
            ("archive", Scope::role(account, MailboxRole::Archive)),
            ("drafts", Scope::role(account, MailboxRole::Drafts)),
            ("label", Scope::label(account, tag)),
        ];
        for (name, scope) in places {
            let query = list(scope, 50, None);
            let took = best_of_three!({
                listed(store, &query).await;
            });
            let got = listed(store, &query).await.items.len();
            eprintln!("list  {name:<10} {took:>10.2?}  ({got} rows)");
        }

        let mut filters: Vec<(&str, Filter)> = MailboxRole::ALL
            .into_iter()
            .map(|role| (role.as_str(), unread_in(role)))
            .collect();
        filters.push(("label", Filter::HasLabel(tag)));
        for (name, filter) in filters {
            let took = best_of_three!({
                counted(store, account, &filter).await;
            });
            let n = counted(store, account, &filter).await;
            eprintln!("count {name:<10} {took:>10.2?}  ({n})");
        }
        let all_badges = best_of_three!({
            for role in MailboxRole::ALL {
                counted(store, account, &unread_in(role)).await;
            }
        });
        eprintln!("count all six unread badges {all_badges:>10.2?}");
        let by_role = best_of_three!({
            let mut read = store.read().await.unwrap();
            thread::unread_by_role(&mut read, Some(account))
                .await
                .unwrap();
        });
        eprintln!("unread_by_role, the same six in one statement {by_role:>10.2?}");
    }
}

/// Not a test of anything but a measurement: `cargo nextest run -p mail-store --release
/// --run-ignored only -E 'test(ingest_costs)'`, then read the numbers it prints. Messages as real
/// mail has them: two recipients, one cc, three references, a label, an attachment and a body of
/// a few hundred bytes, written in chunks as a sync writes them.
#[tokio::test]
#[ignore = "a measurement; run it by name in release mode"]
async fn ingest_costs() {
    const MESSAGES: i64 = 2_000;
    let mailbox = mailbox().await;
    let Mailbox { store, account, .. } = &mailbox;
    let raw = shared_body(store).await;
    let (tag, attachment) = {
        let mut write = store.write().await.unwrap();
        let tag = label::create(&mut write, account, "Receipts")
            .await
            .unwrap();
        let attachment = blob::put(&mut write, b"attachment bytes").await.unwrap();
        write.commit().await.unwrap();
        (tag, attachment)
    };
    let person = |name: &str, n: i64| {
        Address::named(
            format!("{name} {n}"),
            format!("{name}{n}@example.test").parse().unwrap(),
        )
    };
    let records: Vec<Record> = (0..MESSAGES)
        .map(|n| {
            let mut m = record(account, ThreadId::generate(), raw, n);
            m.to = vec![person("to", n % 50), person("other", n % 70)];
            m.cc = vec![person("cc", n % 30)];
            m.references = (0..3)
                .map(|r| rfc(&format!("ref{r}-{n}@example.test")))
                .collect();
            m.labels = vec![tag];
            m.body = Body::Whole {
                raw,
                text: Some(format!("body of message {n}: ").repeat(16)),
            };
            m.parts = vec![message::Part {
                name: Some(format!("report {n}.pdf")),
                mime: "application/pdf".to_owned(),
                size: 40_000,
                inline: mail_domain::Inline::Attached,
                content: message::Content::Held(attachment),
            }];
            m
        })
        .collect();

    let start = Instant::now();
    absorb(store, &records).await;
    let took = start.elapsed();
    eprintln!(
        "ingest {MESSAGES} messages in chunks of {CHUNK}: {took:.2?}, {:.0} us a message",
        took.as_secs_f64() * 1e6 / MESSAGES as f64
    );
}
