//! The client over real stores: values shared, read again when a commit touches what they read
//! and not otherwise, gathered, dropped, and heard from another process.

use jiff::Timestamp;
use mail_core::client::query::{Accounts, Counts};
use mail_core::client::testing::{PausedRuntime, paused_runtime, seed, shared_runtime};
use mail_core::client::{Changed, Client, ClientConfig, ClientError, Live, Query, Snapshot, Watch};
use mail_core::fixtures::in_write;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{Filter, Property, ReadState, Sort, SortDir, Threading, View, ViewId, ViewKind};
use mail_store::{Areas, Read, Store, Topics, Touched};
use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

/// `work`, run to its end on the shared runtime from the test's own thread: the store is opened
/// and written on the runtime the client reads on.
fn run<T>(work: impl Future<Output = T>) -> T {
    shared_runtime().block_on(work)
}

fn account(n: u128) -> AccountId {
    account_id_from_uuid(uuid::Uuid::from_u128(n))
}

fn view(name: &str) -> View {
    View {
        id: ViewId::generate(),
        name: name.to_owned(),
        kind: ViewKind::Query,
        filter: Filter::Read(ReadState::Unread),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        group_by: None,
        threading: Threading::Threaded,
        hover: Vec::new(),
    }
}

/// A client with threads of its own over `store`.
fn client(store: &Arc<Store>) -> Client {
    Client::open(store.clone(), ClientConfig::new(shared_runtime()))
}

/// A store on disk, so it has readers beside its writer, and the directory it is in.
fn on_disk() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = run(seed::open());
    (Arc::new(store), dir)
}

/// The account `n`, written with `address`.
fn add(store: &Store, n: u128, address: &str) {
    run(seed::add(store, &account(n), address));
}

/// `view`, written and committed.
fn put_view(store: &Store, view: &View) {
    run(async {
        in_write!(store, |write| mail_store::view::put(&mut write, view)
            .await
            .unwrap())
    });
}

/// Wait until `done` holds, or fail saying `what`.
fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "{what} did not happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A client on a paused clock that starts now, and when it starts: its time moves only as
/// [`Client::advance`] moves it, so a test that needs time to pass says so and never sleeps.
fn paused(store: &Arc<Store>) -> (Client, Timestamp, PausedRuntime) {
    let at = Timestamp::now();
    let (handle, runtime) = paused_runtime();
    (
        Client::open(store.clone(), ClientConfig::paused(at, handle)),
        at,
        runtime,
    )
}

/// Wait until the account's link is busy: a pass has begun on it.
fn busy(client: &Client, account: &AccountId) {
    let fetched = client.fetched().expect("fetching");
    until("a pass running", || {
        fetched
            .borrow()
            .links
            .get(account)
            .is_some_and(mail_core::fetch::Link::is_busy)
    });
}

/// Wait until nothing has been read for a while: settled, so a count of readings is final.
///
/// The while is real: the client's change thread gathers the commits that come together in real
/// thread time, which no clock a test holds can move.
fn settled(client: &Client) {
    until("the client settling", || client.idle());
    std::thread::sleep(Duration::from_millis(250));
    until("the client settling", || client.idle());
}

/// A query that counts its readings and reads how many views there are, with what it reads as
/// part of it. Two are the same query when their names are.
#[derive(Clone)]
struct Counted {
    name: &'static str,
    runs: Arc<AtomicUsize>,
    /// Held by a reading until something is sent, when there is one.
    gate: Option<Arc<tokio::sync::Mutex<UnboundedReceiver<()>>>>,
}

impl PartialEq for Counted {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}
impl Eq for Counted {}

impl Counted {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            runs: Arc::new(AtomicUsize::new(0)),
            gate: None,
        }
    }

    /// One whose readings each wait for a word on the sender returned.
    fn gated(name: &'static str) -> (Self, UnboundedSender<()>) {
        let (tx, rx) = unbounded_channel();
        let mut query = Self::new(name);
        query.gate = Some(Arc::new(tokio::sync::Mutex::new(rx)));
        (query, tx)
    }

    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}

impl Query for Counted {
    type Output = usize;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::VIEWS)
    }

    async fn run(&self, read: &mut Read, _now: Timestamp) -> Result<usize, ClientError> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        if let Some(gate) = &self.gate {
            gate.lock().await.recv().await.unwrap();
        }
        Ok(mail_store::view::list(read).await?.len())
    }
}

/// The same, reading only summaries: a write to views is nothing to it. One of its kind.
#[derive(Clone)]
struct Unrelated(Arc<AtomicUsize>);

impl PartialEq for Unrelated {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for Unrelated {}

impl Query for Unrelated {
    type Output = ();

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::THREADS)
    }

    async fn run(&self, _read: &mut Read, _now: Timestamp) -> Result<(), ClientError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn value<T: Send + Sync + 'static>(live: &Live<T>) -> Option<Arc<T>> {
    match live.snapshot() {
        Snapshot::Ready { value, .. } => Some(value),
        _ => None,
    }
}

#[test]
fn two_asking_the_same_query_share_one_value_and_one_reading() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let query = Counted::new("views");

    let one = client.live(query.clone());
    let two = client.live(query.clone());
    assert_eq!(*one.wait(), 0);
    settled(&client);

    assert_eq!(query.runs(), 1);
    assert_eq!(value(&two).as_deref(), Some(&0));
}

#[test]
fn a_caller_that_must_have_a_value_before_it_goes_on_waits_for_it() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let read = client.live(Counted::new("waited"));
    assert_eq!(
        read.wait_for(std::time::Duration::from_secs(10)).as_deref(),
        Some(&0)
    );
}

#[test]
fn a_commit_reads_again_what_reads_what_it_touched_and_nothing_else() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let views = client.live(Counted::new("views"));
    let unrelated_runs = Arc::new(AtomicUsize::new(0));
    let _unrelated = client.live(Unrelated(unrelated_runs.clone()));
    views.wait();
    settled(&client);

    put_view(&store, &view("Unread"));

    until("the view count reading 1", || {
        value(&views).as_deref() == Some(&1)
    });
    settled(&client);
    assert_eq!(
        unrelated_runs.load(Ordering::SeqCst),
        1,
        "read again for views"
    );
}

#[test]
fn commits_that_come_together_are_read_again_once_or_twice_not_each_time() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let query = Counted::new("views");
    let views = client.live(query.clone());
    views.wait();
    settled(&client);

    for n in 0..40 {
        put_view(&store, &view(&format!("View {n}")));
    }

    until("every view counted", || {
        value(&views).as_deref() == Some(&40)
    });
    settled(&client);
    let again = query.runs() - 1;
    assert!(
        (1..=3).contains(&again),
        "forty commits read the value again {again} times"
    );
}

#[test]
fn a_value_that_goes_stale_while_it_is_read_is_read_again_after() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let (query, open) = Counted::gated("views");
    let views = client.live(query.clone());
    until("the first reading to begin", || query.runs() == 1);

    put_view(&store, &view("During"));
    // The change thread gathers the commit on a real thread's time, which no clock moves.
    std::thread::sleep(Duration::from_millis(250));
    open.send(()).unwrap();
    open.send(()).unwrap();

    until("the view counted", || value(&views).as_deref() == Some(&1));
    settled(&client);
    assert_eq!(query.runs(), 2);
}

#[test]
fn an_account_removed_takes_its_labels_with_it() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let (one, two) = (account(1), account(2));
    add(&store, 1, "one@example.test");
    add(&store, 2, "two@example.test");
    run(seed::label(&store, &one, "Travel"));
    run(seed::label(&store, &two, "Work"));
    let accounts = client.live(Accounts);
    let labels = |accounts: &[mail_core::client::query::Account]| -> Vec<String> {
        accounts
            .iter()
            .flat_map(|account| account.labels().iter().map(|label| label.name.clone()))
            .collect()
    };
    assert_eq!(labels(&accounts.wait()), ["Travel", "Work"]);

    run(async {
        in_write!(store, |write| mail_store::account::remove(&mut write, &one)
            .await
            .unwrap())
    });

    until("the account gone", || {
        value(&accounts).is_some_and(|now| now.len() == 1)
    });
    assert_eq!(labels(&value(&accounts).unwrap()), ["Work"]);
}

#[test]
fn counts_answer_each_filter_beside_it() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    add(&store, 1, "one@example.test");
    let every = |filter| (mail_logic::scope::Scope::All, filter);
    let unread = every(Filter::Read(ReadState::Unread));
    let nothing = every(Filter::Nothing);
    let counts = client.live(Counts(vec![unread.clone(), nothing.clone()]));

    let counted = counts.wait();

    assert_eq!(Counts::of(&counted, &nothing), Some(0));
    assert_eq!(Counts::of(&counted, &unread), Some(0));
    assert_eq!(Counts::of(&counted, &every(Filter::All)), None, "not asked");
}

#[test]
fn a_change_is_told_and_the_same_answer_is_not() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let mut views = client.live(Counted::new("views"));
    views.wait();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    // The first reading has been told already; take it.
    runtime.block_on(async {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long to wait for the first reading, not a failure"
        )]
        let _ = tokio::time::timeout(Duration::from_millis(50), views.changed()).await;
    });

    // A commit to views that leaves their count as it was: read again, and not news.
    let kept = view("Kept");
    put_view(&store, &kept);
    runtime.block_on(async {
        assert!(views.changed().await);
    });
    put_view(&store, &kept);
    settled(&client);
    let told = runtime.block_on(async {
        tokio::time::timeout(Duration::from_millis(200), views.changed())
            .await
            .is_ok()
    });
    assert!(!told, "the same count was told as a change");
}

#[test]
fn a_reading_that_finds_the_same_answer_is_still_told_as_read_with_the_generation_it_read_at() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let mut views = client.live(Counted::new("views"));
    views.wait();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let read_at = |views: &Live<usize>| match views.snapshot() {
        Snapshot::Ready { as_of, .. } => as_of,
        _ => panic!("not read"),
    };
    let kept = view("Kept");
    put_view(&store, &kept);
    settled(&client);
    // Take what has been told so far.
    runtime.block_on(async {
        while tokio::time::timeout(Duration::from_millis(50), views.read_again())
            .await
            .is_ok()
        {}
    });
    let was = read_at(&views);

    // A commit that leaves the count as it was: not news, but a front end waiting for the
    // generation it wrote at is told a reading ended, and finds it newer.
    put_view(&store, &kept);
    runtime.block_on(async {
        let told = tokio::time::timeout(Duration::from_secs(5), views.read_again()).await;
        assert_eq!(told, Ok(true), "a reading of the same answer was not told");
    });
    assert!(read_at(&views) > was, "the reading is not newer");
}

#[test]
fn a_stopped_client_reads_nothing_more() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let query = Counted::new("views");
    let views = client.live(query.clone());
    views.wait();
    client.clone().shutdown(Duration::from_secs(2));

    // Every thread has ended, since shutdown waited for them: nothing is left to read it.
    put_view(&store, &view("After"));

    assert_eq!(query.runs(), 1);
    assert_eq!(value(&views).as_deref(), Some(&0));
}

#[test]
fn a_change_anywhere_is_told_to_whoever_follows_the_store() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let moved = client.moved();
    let at = *moved.borrow();

    put_view(&store, &view("Here"));
    until("a commit here told", || *moved.borrow() > at);
}

/// What time a reading was made at: a query that reads only the clock.
#[derive(Clone, PartialEq, Eq)]
struct Now;

impl Query for Now {
    type Output = Timestamp;

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::CLOCK)
    }

    async fn run(&self, _: &mut Read, now: Timestamp) -> Result<Timestamp, ClientError> {
        Ok(now)
    }
}

#[test]
fn a_new_clock_reads_again_what_reads_the_clock_at_its_time() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let ahead = Timestamp::now() + jiff::SignedDuration::from_hours(24);
    let now = client.live(Now);
    now.wait();

    client.set_clock(mail_core::mail::Clock::following(move || ahead));

    until("the clock's time read", || {
        value(&now).as_deref() == Some(&ahead)
    });
}

#[test]
fn a_conversation_that_is_not_there_is_none_not_a_failure() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let gone = client.live(mail_core::client::query::Conversation(
        mail_domain::ThreadId::generate(),
    ));
    gone.wait();

    assert!(matches!(gone.snapshot(), Snapshot::Ready { value, .. } if value.is_none()));
}

/// A conversation says every address the person sends from on its account, an alias too, and not
/// the Reply-To their answers go to, which may be others'.
#[test]
fn a_conversation_knows_the_addresses_its_account_sends_from() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    add(&store, 1, "one@example.test");
    let mut message = mail_domain::testing::message(1, "ada@example.test", "s", "t");
    message.account = account(1);
    message.body = mail_domain::Body::Absent;
    let thread = message.thread;
    let patch = mail_domain::Patch {
        id: mail_domain::ChangeId::generate(),
        changes: vec![mail_domain::Change::MessageUpsert(Box::new(message))],
    };
    let own = mail_domain::Identity {
        account: account(1),
        ..mail_domain::testing::identity()
    };
    let alias = mail_domain::Identity {
        id: mail_domain::IdentityId::generate(),
        from: mail_domain::Address::new("alias@example.test".parse().unwrap()),
        reply_to: Some(mail_domain::Address::new(
            "team@example.test".parse().unwrap(),
        )),
        default: mail_domain::IsDefault::Alternate,
        ..own.clone()
    };
    run(async {
        in_write!(store, |write| {
            mail_core::write::apply(&mut write, &account(1), &patch, Timestamp::now())
                .await
                .unwrap();
            for identity in [&own, &alias] {
                mail_store::account::insert_identity(&mut write, identity)
                    .await
                    .unwrap();
            }
        });
    });

    let held = client.live(mail_core::client::query::Conversation(thread));
    held.wait();
    let Snapshot::Ready { value, .. } = held.snapshot() else {
        panic!("the conversation could not be read");
    };
    let messages = value.as_ref().as_ref().expect("the conversation");
    let own: Vec<&str> = messages.own.iter().map(|own| own.as_str()).collect();
    assert_eq!(own, ["me@example.test", "alias@example.test"]);
}

/// `ticket`, waited for.
fn done<D>(ticket: mail_core::client::Ticket<D>) -> Option<mail_core::client::Acted<D>> {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(ticket)
}

#[test]
fn a_command_is_done_off_the_callers_thread_and_says_its_generation() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    add(&store, 1, "one@example.test");
    let before = *store.generation().borrow();

    let acted = done(client.act(mail_core::client::Perform {
        ops: vec![(
            mail_domain::On::Conversation(mail_domain::ThreadId::generate()),
            mail_domain::Op::Archive,
        )],
        delete: mail_logic::erase::Delete::ToTrash,
    }))
    .expect("done");

    // A conversation that is not there is not acted on, and says so.
    assert!(acted.done.done.is_empty());
    let [(_, why)] = &acted.done.refused[..] else {
        panic!("one refused");
    };
    assert_eq!(
        *why.fault(),
        mail_core::client::Fault::Refused(mail_logic::act::Refused::Gone)
    );
    assert!(acted.generation >= before);
}

#[test]
fn what_one_action_did_is_taken_back_in_one_commit() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    add(&store, 1, "one@example.test");
    let threads = [1, 2].map(|n| {
        let thread = mail_domain::ThreadId::generate();
        run(seed::put(&store, &[seed::record(&account(1), thread, n)]));
        thread
    });
    let archived = done(
        client.act(mail_core::client::Perform {
            ops: threads
                .map(|thread| {
                    (
                        mail_domain::On::Conversation(thread),
                        mail_domain::Op::Archive,
                    )
                })
                .to_vec(),
            delete: mail_logic::erase::Delete::ToTrash,
        }),
    )
    .expect("done");
    let undos: Vec<_> = archived
        .done
        .done
        .into_iter()
        .map(|(_, _, undo)| undo)
        .collect();
    assert_eq!(undos.len(), 2);
    let before = *store.generation().borrow();

    let took = done(client.act(mail_core::client::TakeBack(undos))).expect("done");

    assert_eq!(took.done.back.len(), 2);
    assert_eq!(took.generation.0, before.0 + 1);
}

/// The commit of `Perform` for `op` on each of `threads`, and what came of it.
fn performed(
    client: &Client,
    threads: &[mail_domain::ThreadId],
    op: &mail_domain::Op,
) -> mail_core::client::act::Performed {
    done(
        client.act(mail_core::client::Perform {
            ops: threads
                .iter()
                .map(|thread| (mail_domain::On::Conversation(*thread), op.clone()))
                .collect(),
            delete: mail_logic::erase::Delete::ToTrash,
        }),
    )
    .expect("done")
    .done
}

/// What `why` refuses, as the act says it.
fn refusal(why: &mail_core::client::CallError) -> mail_logic::act::Refused {
    match why.fault() {
        mail_core::client::Fault::Refused(why) => *why,
        other => panic!("not a refusal: {other:?}"),
    }
}

#[test]
fn one_refused_among_several_says_why_and_keeps_no_other_from_being_done_or_taken_back() {
    use mail_domain::{On, Op};
    use mail_logic::act::Refused;
    let (store, _dir) = on_disk();
    let client = client(&store);
    add(&store, 1, "one@example.test");
    let here = seed_conversation(&store);
    let gone = mail_domain::ThreadId::generate();

    let first = performed(&client, &[gone, here], &Op::Archive);
    let [(on, _, undo)] = &first.done[..] else {
        panic!("one done: {first:?}");
    };
    assert_eq!(*on, On::Conversation(here));
    let [(on, why)] = &first.refused[..] else {
        panic!("one refused: {first:?}");
    };
    assert_eq!((*on, refusal(why)), (On::Conversation(gone), Refused::Gone));
    let again = performed(&client, &[here], &Op::Archive);
    assert_eq!(refusal(&again.refused[0].1), Refused::Already);

    // Nothing in the inbox is there to delete for good, and the one that is not there is said too.
    let erased = done(client.act(mail_core::client::Destroy(vec![
        On::Conversation(here),
        On::Conversation(gone),
    ])))
    .expect("done")
    .done;
    let why: Vec<_> = erased.refused.iter().map(|(_, why)| refusal(why)).collect();
    assert_eq!(why, [Refused::NothingToDelete, Refused::Gone]);
    let back = done(client.act(mail_core::client::TakeBack(vec![undo.clone()])))
        .expect("done")
        .done;
    assert_eq!((back.back.len(), back.refused.len()), (1, 0));
}

#[test]
fn what_a_server_turned_down_is_listed_for_the_accounts_shown_until_it_is_put_away() {
    use mail_core::client::query::NotDone;
    use mail_domain::{Op, Retry, Star};
    use mail_logic::scope::Scope;
    let (store, _dir) = on_disk();
    let client = client(&store);
    let one = imap_account(&store, 1);
    let thread = mail_domain::ThreadId::generate();
    let record = seed::record(&one, thread, 1);
    let at = mail_domain::RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid: 1,
    };
    run(async {
        seed::put(&store, std::slice::from_ref(&record)).await;
        seed::folders(&store, &one, &["INBOX"]).await;
        seed::remote_at(&store, &one, &at, record.id).await;
    });
    let refused = |op: Op| {
        assert_eq!(performed(&client, &[thread], &op).done.len(), 1, "{op:?}");
        run(async {
            in_write!(store, |write| {
                let due = mail_store::outbox::due(&mut write, &one, Timestamp::MAX)
                    .await
                    .unwrap();
                let settled = mail_store::outbox::Settle::Failed {
                    reason: "read-only".to_owned(),
                    retry: Retry::Fatal,
                };
                mail_store::outbox::settle(&mut write, due[0].id, settled, Timestamp::now())
                    .await
                    .unwrap()
            })
        });
    };
    let kept = |scope: Scope| client.live(NotDone(scope)).wait().to_vec();
    // That it was read is mailo's own to mark, and no news.
    refused(Op::SetRead(ReadState::Read));
    assert!(kept(Scope::All).is_empty());
    refused(Op::SetStar(Star::Starred));
    let listed = kept(Scope::Accounts(vec![one.clone()]));
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].why, "read-only");
    assert!(kept(Scope::Accounts(vec![account(9)])).is_empty());

    done(client.act(mail_core::client::act::PutAway(vec![listed[0].id])))
        .expect("done")
        .done
        .unwrap();
    until("put away", || kept(Scope::All).is_empty());
}

/// A send with no draft behind it has no row to say it has not gone: it is listed from the
/// outbox while it waits there after a failure, and no longer once it has gone.
#[test]
fn a_send_with_no_draft_is_listed_while_it_waits_after_a_failure() {
    use mail_core::client::query::{Held, Unsent};
    use mail_domain::{ChangeId, DeliveryReport, DraftId, OutboxId, Patch, RemoteIntent, Retry};
    use mail_logic::scope::Scope;
    use mail_store::outbox::{Queued, Settle};
    let (store, _dir) = on_disk();
    let client = client(&store);
    let one = imap_account(&store, 1);
    let queue = |bytes: &[u8]| -> OutboxId {
        run(async {
            in_write!(store, |write| {
                let raw = mail_store::blob::put(&mut write, bytes).await.unwrap();
                let intent = RemoteIntent::Send {
                    draft: DraftId::generate(),
                    raw,
                    mail_from: "me@example.test".to_owned(),
                    rcpt_to: vec!["bea@example.test".to_owned()],
                    delivery: DeliveryReport::Unrequested,
                };
                let (op, messages) = mail_store::outbox::resolve(&mut write, &one, &intent)
                    .await
                    .unwrap()
                    .expect("a submission is asked of the server");
                let undo = Patch {
                    id: ChangeId::generate(),
                    changes: Vec::new(),
                };
                let queued = Queued {
                    account: &one,
                    op: &op,
                    intent: &intent,
                    raw: Some(raw),
                    messages: &messages,
                    undo: &undo,
                    undo_blobs: &[],
                    forward: None,
                    now: Timestamp::now(),
                };
                mail_store::outbox::enqueue(&mut write, &queued)
                    .await
                    .unwrap()
            })
        })
    };
    let settle = |id: OutboxId, how: Settle| {
        run(async {
            in_write!(store, |write| mail_store::outbox::settle(
                &mut write,
                id,
                how,
                Timestamp::now()
            )
            .await
            .unwrap())
        });
    };
    let refused = || Settle::Failed {
        reason: "535 refused".to_owned(),
        retry: Retry::NeedsReauth,
    };
    let redirect = queue(b"Resent-From: me@example.test\r\nSubject: hi\r\n\r\nbody\r\n");
    // A read receipt that does not leave is not worth a word.
    let receipt =
        queue(b"Subject: Read: hi\r\nContent-Type: multipart/report; boundary=b\r\n\r\n--b--\r\n");
    let listed = || client.live(Unsent(Scope::All)).wait().to_vec();
    assert!(listed().is_empty(), "nothing has failed yet");

    settle(receipt, refused());
    settle(redirect, refused());
    until("the redirect listed", || listed().len() == 1);
    let held = listed();
    assert_eq!(
        held[0].what,
        Held::Redirect {
            to: "bea@example.test".to_owned()
        }
    );
    assert_eq!(held[0].why.as_deref(), Some("535 refused"));

    settle(redirect, Settle::Ok);
    until("the redirect gone", || listed().is_empty());
}

#[test]
fn what_was_given_before_a_stop_is_still_done() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let ticket = client.act(mail_core::client::Destroy(vec![
        mail_domain::On::Conversation(mail_domain::ThreadId::generate()),
    ]));
    client.clone().shutdown(Duration::from_secs(2));

    assert_eq!(done(ticket).map(|acted| acted.done.refused.len()), Some(1));
}

/// An IMAP account `n` in `store`, as Add Account leaves one.
fn imap_account(store: &Store, n: u128) -> AccountId {
    let manual = mail_domain::presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let address = format!("me{n}@nowhere.example");
    let preset = mail_domain::presets::manual(&address, &manual, Timestamp::now());
    let id = account(n);
    run(async {
        in_write!(store, |write| mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &id,
                plan: &preset.plan,
                caps: Some(&preset.expected_caps),
                at: Timestamp::now(),
            },
        )
        .await
        .unwrap())
    });
    run(seed::add_identity(
        store,
        &id,
        &address,
        mail_domain::IsDefault::Default,
    ));
    id
}

/// No account's server pushes.
fn no_pushers<'a>(
    _: &'a Store,
    _: &'a mail_logic::accounts::Accounts,
) -> mail_core::schedule::Local<'a, Vec<AccountId>> {
    Box::pin(async { Vec::new() })
}

/// The threads that asked which accounts push, by [`recording_pushers`].
static ASKED_ON: Mutex<Vec<std::thread::ThreadId>> = Mutex::new(Vec::new());

/// [`no_pushers`], noting the thread it was asked on.
fn recording_pushers<'a>(
    store: &'a Store,
    accounts: &'a mail_logic::accounts::Accounts,
) -> mail_core::schedule::Local<'a, Vec<AccountId>> {
    ASKED_ON.lock().unwrap().push(std::thread::current().id());
    no_pushers(store, accounts)
}

/// Seams that reach no server: each pass is counted and ends at once having fetched nothing.
fn counting() -> (mail_core::client::fetch::Seams, Arc<Mutex<Vec<AccountId>>>) {
    use mail_core::sync::report::{AccountReport, Counts, PassEnd};
    let passes = Arc::new(Mutex::new(Vec::new()));
    let counted = passes.clone();
    let seams = mail_core::client::fetch::Seams {
        pass: Arc::new(move |_, _, account, _| {
            counted.lock().unwrap().push(account.clone());
            Box::pin(async move {
                Ok(vec![PassEnd::Finished(AccountReport {
                    account,
                    address: String::new(),
                    counts: Counts::default(),
                    trouble: vec![],
                })])
            })
        }),
        listen: Arc::new(|_, _, _, _, _| {
            Box::pin(async {
                Err(mail_logic::schedule::Lost {
                    retry: mail_domain::Retry::Fatal,
                    why: "no watch here".to_owned(),
                })
            })
        }),
        pushers: Arc::new(no_pushers),
        announce: None,
        daemon: Arc::new(|| mail_logic::schedule::Daemon::Absent),
        schedule: Arc::new(|| mail_logic::schedule::Schedule::Window),
        folder: Arc::new(|_, _, _, _| Box::pin(async { Err("no folders here".to_owned()) })),
        timing: mail_logic::schedule::Timing {
            beat: Duration::ZERO,
            first: Duration::ZERO,
            ..mail_logic::schedule::Timing::default()
        },
    };
    (seams, passes)
}

#[test]
fn a_client_fetches_on_a_thread_of_its_own_the_accounts_it_has_and_those_added_after() {
    let (store, _dir) = on_disk();
    let first = imap_account(&store, 1);
    let client = client(&store);
    let (seams, passes) = counting();
    assert!(client.fetched().is_none(), "nothing fetches until asked");

    // Run on a task of the client's own, and started once: the second asking does nothing.
    client.fetch(seams.clone());
    client.fetch(seams);
    let fetched = client.fetched().expect("fetching");
    until("the account it had fetched", || {
        passes.lock().unwrap().contains(&first)
            && fetched
                .borrow()
                .links
                .get(&first)
                .is_some_and(|link| matches!(link, mail_core::fetch::Link::Current { .. }))
    });

    let later = imap_account(&store, 2);
    until("the account added fetched", || {
        passes.lock().unwrap().contains(&later) && fetched.borrow().links.contains_key(&later)
    });
    assert_eq!(passes.lock().unwrap().len(), 2, "each fetched once");
    client.shutdown(Duration::from_secs(1));
}

/// A panic while the scheduler answers something ends what it was doing, not fetching: it begins
/// again, and the accounts are fetched.
#[test]
fn fetching_begins_again_after_it_panics() {
    let (store, _dir) = on_disk();
    let account = imap_account(&store, 1);
    let client = client(&store);
    let (mut seams, passes) = counting();
    seams.timing.retry = Duration::ZERO;
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let asking = asked.clone();
    // The scheduler asks it before anything else it does for an account.
    seams.schedule = Arc::new(move || {
        let before = asking.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert_ne!(before, 0, "a seam that panics once");
        mail_logic::schedule::Schedule::Window
    });
    client.fetch(seams);
    until("the pass after the panic", || {
        passes.lock().unwrap().contains(&account)
    });
    assert!(asked.load(std::sync::atomic::Ordering::SeqCst) > 1);
    client.shutdown(Duration::from_secs(1));
}

/// A pass is handed the client's own `wanted`: what a window asks of its client reaches the
/// passes that client runs, and a second client's passes do not hear it.
#[test]
fn a_pass_is_handed_what_its_clients_window_wants() {
    let (store, _dir) = on_disk();
    let account = imap_account(&store, 1);
    let client = client(&store);
    let other = self::client(&store);
    let thread = mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(11));
    client.wanted().ask_first(&[thread]);
    let (mut seams, passes) = counting();
    let heard: Arc<Mutex<Vec<Vec<mail_domain::ThreadId>>>> = Arc::default();
    let hearing = heard.clone();
    let inner = seams.pass.clone();
    seams.pass = Arc::new(move |store, started, account, hooks| {
        hearing.lock().unwrap().push(hooks.wanted.first());
        inner(store, started, account, hooks)
    });
    client.fetch(seams);
    until("the pass", || passes.lock().unwrap().contains(&account));
    assert_eq!(heard.lock().unwrap()[0], [thread]);
    assert!(other.wanted().first().is_empty());
    client.shutdown(Duration::from_secs(1));
}

/// A send in `account`'s outbox that is due at `due`.
fn queue_send(store: &Store, account: &AccountId, due: Timestamp) {
    run(async {
        let identity = {
            let mut read = store.read().await.unwrap();
            mail_store::account::identities(&mut read, account)
                .await
                .unwrap()
                .remove(0)
                .id
        };
        let draft = seed::draft(account, identity, "queued", 1);
        let raw = mail_domain::BlobHash::of(b"raw message");
        in_write!(store, |write| {
            seed::blob(&mut write, raw).await;
            mail_store::draft::put(&mut write, &draft).await.unwrap();
            mail_core::write::enqueue(
                &mut write,
                account,
                mail_domain::RemoteIntent::Send {
                    draft: draft.id,
                    raw,
                    mail_from: "me1@nowhere.example".to_owned(),
                    rcpt_to: vec!["you@example.test".to_owned()],
                    delivery: mail_domain::DeliveryReport::Unrequested,
                },
                &mail_domain::Patch {
                    id: mail_domain::ChangeId::generate(),
                    changes: Vec::new(),
                },
                None,
                due,
            )
            .await
            .unwrap()
        })
    });
}

/// `seams` with every pass held, once it has begun, until the returned gate is opened.
fn held(seams: &mut mail_core::client::fetch::Seams) -> CancellationToken {
    let gate = CancellationToken::new();
    let inner = seams.pass.clone();
    let waiting = gate.clone();
    seams.pass = Arc::new(move |store, started, account, hooks| {
        let (inner, waiting) = (inner.clone(), waiting.clone());
        Box::pin(async move {
            waiting.cancelled().await;
            inner(store, started, account, hooks).await
        })
    });
    gate
}

#[test]
fn a_send_already_due_when_fetching_begins_goes_with_the_first_pass_and_is_not_asked_for_again() {
    let (store, _dir) = on_disk();
    let one = imap_account(&store, 1);
    queue_send(
        &store,
        &one,
        Timestamp::now() - jiff::SignedDuration::from_secs(5),
    );
    let (client, _, _runtime) = paused(&store);
    let (seams, passes) = counting();
    client.fetch(seams);
    until("the first pass", || passes.lock().unwrap().len() == 1);
    // Longer than the outbox waits before looking again.
    client.advance(Duration::from_secs(61));
    assert_eq!(passes.lock().unwrap().len(), 1, "asked for again");
    client.shutdown(Duration::from_secs(1));
}

#[test]
fn a_send_that_comes_due_while_its_account_is_fetching_is_asked_for_when_the_pass_ends_and_once() {
    let (store, _dir) = on_disk();
    let one = imap_account(&store, 1);
    let (client, at, _runtime) = paused(&store);
    let (mut seams, passes) = counting();
    let gate = held(&mut seams);
    // A pass is counted only once it is let go of, so none is counted while the link is busy.
    client.fetch(seams);
    busy(&client, &one);
    let due = at + jiff::SignedDuration::from_millis(200);
    queue_send(&store, &one, due);
    // Past due, the link still busy: nothing can have been asked for.
    client.advance(Duration::from_millis(600));
    assert!(passes.lock().unwrap().is_empty(), "the pass is still held");
    gate.cancel();
    // At least one: the outbox may still have been reading when the pass was let go, and then it
    // finds the account free and asks at once.
    until("the first pass", || !passes.lock().unwrap().is_empty());
    // Otherwise it looks again a second after it found the account busy.
    until("the send's own pass", || {
        client.advance(Duration::from_secs(1));
        passes.lock().unwrap().len() == 2
    });
    // Longer than the outbox waits before looking again.
    client.advance(Duration::from_secs(61));
    assert_eq!(passes.lock().unwrap().len(), 2, "asked for more than once");
    client.shutdown(Duration::from_secs(1));
}

#[test]
fn two_sends_due_at_one_instant_ask_their_account_once() {
    let (store, _dir) = on_disk();
    let one = imap_account(&store, 1);
    let (client, at, _runtime) = paused(&store);
    let (mut seams, passes) = counting();
    seams.timing.beat = Duration::from_secs(3600);
    client.fetch(seams);
    until("fetching to begin", || {
        client
            .fetched()
            .is_some_and(|fetched| fetched.borrow().began)
    });
    let due = at + jiff::SignedDuration::from_millis(300);
    queue_send(&store, &one, due);
    queue_send(&store, &one, due);
    client.advance(Duration::from_millis(300));
    until("the account asked for a pass", || {
        !passes.lock().unwrap().is_empty()
    });
    // Longer than the outbox waits before looking again.
    client.advance(Duration::from_secs(61));
    assert_eq!(passes.lock().unwrap().len(), 1, "asked once per instant");
    client.shutdown(Duration::from_secs(1));
}

#[test]
fn stopping_ends_a_pass_in_flight_and_waits_for_it() {
    let (store, _dir) = on_disk();
    imap_account(&store, 1);
    let client = client(&store);
    let (mut seams, _passes) = counting();
    let begun = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (began, finished) = (begun.clone(), ended.clone());
    // A pass that goes on until it is told to end, as one parked in a socket does.
    seams.pass = Arc::new(move |_, _, account, hooks| {
        began.store(true, Ordering::SeqCst);
        let cancel = hooks
            .cancel
            .get(&account)
            .expect("a signal to end it")
            .clone();
        let finished = finished.clone();
        Box::pin(async move {
            cancel.cancelled().await;
            // Ending takes a moment, which a stop that does not wait would not give it.
            tokio::time::sleep(Duration::from_millis(50)).await;
            finished.store(true, Ordering::SeqCst);
            Err("ended".to_owned())
        })
    });
    client.fetch(seams);
    until("the pass begun", || begun.load(Ordering::SeqCst));
    assert!(!ended.load(Ordering::SeqCst));

    client.shutdown(Duration::from_secs(3));
    assert!(
        ended.load(Ordering::SeqCst),
        "stopped with the pass still running"
    );
}

#[test]
fn asking_to_fetch_reads_the_store_on_the_fetching_thread_and_not_the_askers() {
    let (store, _dir) = on_disk();
    let first = imap_account(&store, 1);
    let client = client(&store);
    let (mut seams, passes) = counting();
    let asker = std::thread::current().id();
    let readers = &ASKED_ON;
    seams.pushers = Arc::new(recording_pushers);
    client.fetch(seams);
    assert!(
        !readers.lock().unwrap().contains(&asker),
        "the store was read on the asker's thread"
    );
    until("the account fetched", || {
        passes.lock().unwrap().contains(&first)
    });
    assert!(!readers.lock().unwrap().is_empty());
    assert!(!readers.lock().unwrap().contains(&asker));
    client.shutdown(Duration::from_secs(1));
}

#[test]
fn a_send_that_comes_due_asks_its_account_for_a_pass_then() {
    let (store, _dir) = on_disk();
    let one = imap_account(&store, 1);
    let (client, at, _runtime) = paused(&store);
    let (mut seams, passes) = counting();
    // Not the first pass's to carry: that one is a while off.
    seams.timing.beat = Duration::from_secs(3600);
    client.fetch(seams);
    until("fetching to begin", || {
        client
            .fetched()
            .is_some_and(|fetched| fetched.borrow().began)
    });
    assert!(passes.lock().unwrap().is_empty());

    let due = at + jiff::SignedDuration::from_millis(300);
    queue_send(&store, &one, due);
    client.advance(Duration::from_millis(299));
    assert!(
        passes.lock().unwrap().is_empty(),
        "not before the send was due"
    );
    client.advance(Duration::from_millis(1));
    until("the account asked for a pass", || {
        passes.lock().unwrap().contains(&one)
    });
    client.shutdown(Duration::from_secs(1));
}

/// A conversation of account 1 in the inbox, as a sync leaves one.
fn seed_conversation(store: &Store) -> mail_domain::ThreadId {
    let thread = mail_domain::ThreadId::generate();
    run(seed::put(store, &[seed::record(&account(1), thread, 1)]));
    thread
}

#[test]
fn what_reads_the_clock_is_read_again_when_a_snooze_ends_with_nobody_asking() {
    let (store, _dir) = on_disk();
    add(&store, 1, "one@example.test");
    let thread = seed_conversation(&store);
    let (client, at, _runtime) = paused(&store);
    let now = client.live(Now);
    now.wait();

    // The store keeps a time to the millisecond, so the snooze is set on one, cut down so the
    // 400 ms the clock is moved by still reaches it.
    let ends = (at + jiff::SignedDuration::from_millis(400))
        .round(
            jiff::TimestampRound::new()
                .smallest(jiff::Unit::Millisecond)
                .mode(jiff::RoundMode::Trunc),
        )
        .unwrap();
    run(mail_core::act::perform(
        &store,
        mail_domain::On::Conversation(thread),
        mail_domain::Op::SetSnooze(mail_domain::Snooze::Until(ends)),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    ))
    .expect("snoozed");
    assert_eq!(run(client.next_clock()), Some(ends));
    // The commit is gathered for a moment of the runtime's time, which here moves only when
    // moved: 50 ms is past the gathering, so the clock task hears of the snooze and finds its
    // end, and the rest of the 400 ms then reaches it.
    client.advance(Duration::from_millis(50));
    settled(&client);
    client.advance(Duration::from_millis(350));

    until("the clock read again once the snooze ended", || {
        value(&now).is_some_and(|read| *read >= ends)
    });
    assert_eq!(run(client.next_clock()), None, "nothing more to wake for");
}

/// A reading that panics.
#[derive(Clone, PartialEq, Eq)]
struct Panics;

impl Query for Panics {
    type Output = ();

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::VIEWS)
    }

    async fn run(&self, _read: &mut Read, _now: Timestamp) -> Result<(), ClientError> {
        panic!("boom")
    }
}

/// A reading that panics fails that reading and nothing else: the reader thread lives, the entry
/// can be read again, and the client goes on answering what is asked of it.
#[test]
fn a_reading_that_panics_is_a_failed_reading_and_the_client_goes_on() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let live = client.live(Panics);
    let failed = |live: &Live<()>| {
        matches!(
            live.snapshot(),
            Snapshot::Failed {
                error: ClientError::Panicked(_),
                ..
            }
        )
    };
    until("the panic said", || failed(&live));
    // Another commit reads it again, and the other readings are served by the same threads.
    put_view(&store, &view("one"));
    let counted = client.live(Counted::new("after"));
    until("the other reading", || value(&counted).is_some());
}

/// What a commit to `areas` and nothing else says moved.
fn touching(areas: Areas) -> Changed {
    Changed::from(Topics {
        areas,
        ..Topics::default()
    })
}

/// Hearing only some topics: what moves others is not heard.
#[test]
fn a_caller_hears_only_the_topics_it_asked_for() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let mut drafts = client.moved_for(Watch::DRAFTS);
    let all = client.moved();
    client.invalidate(touching(Areas::VIEWS));
    assert!(
        all.has_changed().unwrap(),
        "the whole counter moves for anything"
    );
    assert!(!drafts.has_changed().unwrap(), "drafts did not move");
    client.invalidate(touching(Areas::DRAFTS | Areas::VIEWS));
    assert!(drafts.has_changed().unwrap());
    assert_eq!(*drafts.borrow_and_update(), 1);
    // The same topics share one counter.
    assert_eq!(*client.moved_for(Watch::DRAFTS).borrow(), 1);
}

/// A query that reads only the drafts, counting its readings.
#[derive(Clone)]
struct OnDrafts(Arc<AtomicUsize>);

impl PartialEq for OnDrafts {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for OnDrafts {}

impl Query for OnDrafts {
    type Output = ();

    fn reads(&self, changed: &Changed) -> bool {
        changed.touches(Watch::DRAFTS)
    }

    async fn run(&self, _read: &mut Read, _now: Timestamp) -> Result<(), ClientError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A burst of commits to the mail itself (what ingesting a thousand messages is, as the client
/// hears it) wakes nobody who asked for the drafts, and reads nothing that reads only them.
#[test]
fn a_thousand_commits_to_the_mail_do_not_wake_the_drafts() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let runs = Arc::new(AtomicUsize::new(0));
    let drafts = client.live(OnDrafts(runs.clone()));
    drafts.wait();
    settled(&client);
    let before = runs.load(Ordering::SeqCst);
    let mut heard = client.moved_for(Watch::DRAFTS);
    heard.borrow_and_update();
    let mail = Changed::from(Topics {
        threads: Touched::All,
        areas: Areas::LABELS,
        ..Topics::default()
    });
    for _ in 0..1000 {
        client.invalidate(mail.clone());
    }
    settled(&client);
    assert!(!heard.has_changed().unwrap(), "the drafts did not move");
    assert_eq!(
        runs.load(Ordering::SeqCst),
        before,
        "nothing read the drafts again"
    );
}

/// A value asked for by id is read off the caller's thread, kept, and left out when the
/// conversation is not there.
#[test]
fn summaries_asked_by_id_leave_out_what_is_not_there() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let missing = mail_domain::ThreadId::generate();
    let live = client.live(mail_core::client::query::Summaries(vec![missing]));
    assert!(live.wait().is_empty());
}

/// Each account's pace is read for the accounts asked, in the order asked.
#[test]
fn paces_are_read_for_the_accounts_asked_in_order() {
    let (store, _dir) = on_disk();
    add(&store, 1, "one@example.test");
    add(&store, 2, "two@example.test");
    let client = client(&store);
    let live = client.live(mail_core::client::query::Paces(vec![
        account(2),
        account(1),
    ]));
    let paces = live.wait();
    let ids: Vec<AccountId> = paces.iter().map(|(id, _)| id.clone()).collect();
    assert_eq!(ids, vec![account(2), account(1)]);
}

/// A view kept, forgotten, and a label made go through the client's act thread and say what
/// came of them.
#[test]
fn a_keep_is_written_by_the_act_thread_and_says_what_came_of_it() {
    use mail_core::client::act::Keep;
    let (store, _dir) = on_disk();
    add(&store, 1, "one@example.test");
    let client = client(&store);
    let kept = view("Unread");
    let ticket = client.act(Keep::View(kept.clone()));
    let acted = futures_block(ticket).expect("done");
    assert_eq!(acted.done, Ok(None));
    assert_eq!(views_held(&store).len(), 1);
    let ticket = client.act(Keep::ForgetView(kept.id));
    assert_eq!(futures_block(ticket).unwrap().done, Ok(None));
    assert!(views_held(&store).is_empty());
    let ticket = client.act(Keep::Label {
        account: account(1),
        name: "Receipts".to_owned(),
    });
    let Ok(Some(_)) = futures_block(ticket).unwrap().done else {
        panic!("a label was made");
    };
}

/// The saved views the store holds.
fn views_held(store: &Store) -> Vec<View> {
    run(async {
        let mut read = store.read().await.unwrap();
        mail_store::view::list(&mut read).await.unwrap()
    })
}

fn futures_block<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

/// A label of mail kept here, or of a POP3 account, is the organisation that account has: it is
/// read with the account, like an IMAP account's.
#[test]
fn a_local_accounts_labels_are_read_with_it() {
    let (store, _dir) = on_disk();
    let preset = mail_domain::presets::local_folders(Timestamp::now());
    let id = account(3);
    run(async {
        in_write!(store, |write| mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &id,
                plan: &preset.plan,
                caps: Some(&preset.expected_caps),
                at: Timestamp::now(),
            },
        )
        .await
        .unwrap())
    });
    run(seed::label(&store, &id, "Kept"));
    let client = client(&store);
    let read = run(client.read(mail_core::client::query::Accounts)).unwrap();
    let names: Vec<&str> = read[0].labels().iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Kept"]);
}

/// The privacy relay's key lives in the keyring and nowhere else: kept, read back, and forgotten
/// by keeping nothing.
#[test]
fn the_relay_key_is_kept_in_the_keyring() {
    let (store, _dir) = on_disk();
    let client = client(&store);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let handle = runtime.handle().clone();
    let keyring = mail_auth::Vault::in_memory();
    let held = keyring.clone();
    client.reach(mail_core::client::Reach::new(move |store| {
        mail_core::Mail::new(store, handle.clone()).with_vault(held.clone())
    }));
    assert_eq!(run(client.net().relay_key()), Ok(None), "none kept yet");
    run(client.net().set_relay_key("  s3cret ")).unwrap();
    assert_eq!(run(client.net().relay_key()), Ok(Some("s3cret".to_owned())));
    run(client.net().set_relay_key("")).unwrap();
    assert_eq!(
        run(client.net().relay_key()),
        Ok(None),
        "an empty key forgets it"
    );
}

/// A change that has a bug in it.
struct Breaks;

impl mail_core::client::Act for Breaks {
    type Done = ();

    async fn run(self, _: &Store, _: jiff::Timestamp) {
        panic!("a bug in a change");
    }
}

/// A change that does nothing and says so.
struct Fine;

impl mail_core::client::Act for Fine {
    type Done = u8;

    async fn run(self, _: &Store, _: jiff::Timestamp) -> u8 {
        7
    }
}

#[test]
fn a_change_that_panics_is_not_done_and_the_next_one_still_is() {
    let (store, _dir) = on_disk();
    let client = client(&store);

    assert!(
        done(client.act(Breaks)).is_none(),
        "the ticket says not done"
    );
    let next = done(client.act(Fine)).expect("the act thread went on");
    assert_eq!(next.done, 7);
}
