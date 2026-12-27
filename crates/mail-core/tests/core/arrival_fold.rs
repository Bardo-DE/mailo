//! The arrival fold, held to arriving one operation at a time: each written to the store before
//! the next is decided, every question asked of the store again.
//!
//! [`sequentially`] is that way, kept here as the oracle: the message is re-read after each
//! operation, the store is asked where a message is listed, a label is made when a rule names one
//! that is not there, and each operation is queued and written on its own. Random rules over
//! random arrivals, some in muted conversations, are run through it and through
//! [`mail_core::arrival::arrive`] on identical stores, and everything either could be seen to do
//! is compared.

use super::arrival::*;
use crate::support::account;
use jiff::Timestamp;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_domain::rule::{self, one_message};
use mail_domain::*;
use proptest::prelude::*;

// ---------------------------------------------------------------------------------------
// The oracle
// ---------------------------------------------------------------------------------------

#[derive(Debug, Default, PartialEq)]
struct Ran {
    acted: Vec<(MessageId, Vec<String>)>,
    queued: usize,
    examined: usize,
    muted: Vec<MessageId>,
    left: Vec<(MessageId, RuleAction)>,
}

/// The message `id`, if the store holds it.
async fn held(store: &Store, id: MessageId) -> Option<Message> {
    in_read!(store, |read| mail_core::read::message(&mut read, id)
        .await
        .unwrap())
}

async fn sequentially(
    store: &Store,
    caps: &AccountCaps,
    arrived: &[MessageId],
    now: Timestamp,
) -> Ran {
    let rules = rules(store).await;
    let ordered = rule::ordered(&rules);
    let mut ran = Ran::default();
    for id in arrived {
        let Some(message) = held(store, *id).await else {
            continue;
        };
        if message.account != account() || message.mailbox != MailboxRole::Inbox {
            continue;
        }
        if !ordered.is_empty() {
            rules_over(store, caps, &ordered, message, now, &mut ran).await;
        }
        muted(store, caps, *id, now, &mut ran).await;
    }
    ran
}

async fn muted(store: &Store, caps: &AccountCaps, id: MessageId, now: Timestamp, ran: &mut Ran) {
    let Some(message) = held(store, id).await else {
        return;
    };
    if thread_mute(store, message.thread).await != Mute::Muted {
        return;
    }
    ran.queued += perform(store, caps, &Op::SetRead(ReadState::Read), &message, now).await;
    let message = held(store, id).await.unwrap();
    if message.mailbox == MailboxRole::Inbox {
        ran.queued += perform(store, caps, &Op::Archive, &message, now).await;
    }
    ran.muted.push(id);
}

async fn rules_over(
    store: &Store,
    caps: &AccountCaps,
    rules: &[&Rule],
    mut message: Message,
    now: Timestamp,
    ran: &mut Ran,
) {
    ran.examined += 1;
    let mut fired = Vec::new();
    let vips: Vec<mail_domain::EmailAddress> =
        in_read!(store, |read| mail_store::contact::vips(&mut read)
            .await
            .unwrap())
        .iter()
        .map(|vip| vip.address.parse().unwrap())
        .collect();
    for rule in rules {
        let summary = one_message(&message);
        let corpus = match &message.body {
            Body::Present { text, .. } => text.as_deref(),
            Body::Absent => None,
        };
        let folders = in_read!(store, |read| mail_core::read::placed(&mut read, message.id)
            .await
            .unwrap());
        let sizes = [mail_domain::filter::message_size(&message)];
        let via = in_read!(store, |read| mail_store::message::via_of(
            &mut read, message.id
        )
        .await
        .unwrap());
        let ctx = MatchCtx {
            summary: &summary,
            corpus,
            folders: &folders,
            sizes: &sizes,
            via: &[via],
            cc: &message.cc,
            vips: &vips,
            attachments: &message.attachments,
            now,
        };
        if !rule.fits(&ctx) {
            continue;
        }
        fired.push(rule.name.clone());
        for action in &rule.actions {
            if action.speaks() {
                // A message a rule asked to hear of is said once; the fold hands over each once.
                let again = *action == RuleAction::Notify
                    && ran.left.contains(&(message.id, RuleAction::Notify));
                if !again {
                    ran.left.push((message.id, action.clone()));
                }
                continue;
            }
            let op = match action {
                RuleAction::Label(name) => Op::Label(
                    label_named(store, name, LabelOrigin::User).await,
                    Membership::In,
                ),
                RuleAction::File(path) => {
                    Op::File(label_named(store, path, LabelOrigin::Provider).await)
                }
                RuleAction::Archive => Op::Archive,
                RuleAction::Trash => Op::Trash,
                RuleAction::Spam => Op::Spam,
                RuleAction::MarkRead => Op::SetRead(ReadState::Read),
                RuleAction::Star => Op::SetStar(Star::Starred),
                RuleAction::MarkUnread => Op::SetRead(ReadState::Unread),
                _ => continue,
            };
            ran.queued += perform(store, caps, &op, &message, now).await;
            message = held(store, message.id).await.unwrap();
        }
        if rule.after == AfterMatch::Stop {
            break;
        }
    }
    if !fired.is_empty() {
        ran.acted.push((message.id, fired));
    }
}

async fn label_named(store: &Store, name: &str, origin: LabelOrigin) -> LabelId {
    let labels = labels(store).await;
    let found = labels
        .iter()
        .find(|l| l.name == name)
        .or_else(|| labels.iter().find(|l| l.name.eq_ignore_ascii_case(name)));
    if let Some(label) = found {
        return label.id;
    }
    let label = Label {
        id: LabelId::generate(),
        account: account(),
        name: name.to_owned(),
        color: None,
        origin,
    };
    let patch = Patch {
        id: ChangeId::generate(),
        changes: vec![Change::LabelUpsert(label.clone())],
    };
    in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &account(),
        &patch,
        jiff::Timestamp::now()
    )
    .await
    .unwrap());
    label.id
}

async fn perform(
    store: &Store,
    caps: &AccountCaps,
    op: &Op,
    message: &Message,
    now: Timestamp,
) -> usize {
    let (thread, messages) = in_read!(store, |read| {
        let thread = mail_core::read::thread(&mut read, message.thread)
            .await
            .unwrap()
            .unwrap();
        let mut messages = Vec::with_capacity(thread.messages.len());
        for id in &thread.messages {
            messages.push(
                mail_core::read::message(&mut read, *id)
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        (thread, messages)
    });
    let applied = op.apply(
        &Target::Messages(vec![message.id]),
        &thread,
        &messages,
        caps,
        now,
    );
    if applied.forward.changes.is_empty() {
        return 0;
    }
    let commit = applied.into_commit(message.account.clone(), now, true);
    let written = in_write!(store, |write| mail_core::write::commit(&mut write, &commit)
        .await
        .unwrap());
    written.queued.iter().flatten().count()
}

// ---------------------------------------------------------------------------------------
// The scenarios
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RuleSpec {
    filter: usize,
    actions: Vec<usize>,
    stop: bool,
}

#[derive(Debug, Clone)]
struct MessageSpec {
    sender: usize,
    thread: usize,
    sent: bool,
}

#[derive(Debug, Clone)]
struct Scenario {
    rules: Vec<RuleSpec>,
    messages: Vec<MessageSpec>,
    muted: [bool; 2],
    gmail: bool,
}

const SENDERS: [&str; 3] = ["ada@example.test", "bob@example.test", "news@lists.example"];

fn filter_of(n: usize) -> Filter {
    let at = |path: &str| MailboxRef {
        account: account(),
        path: path.to_owned(),
    };
    match n % 9 {
        0 => Filter::All,
        1 => from("ada"),
        2 => from("lists"),
        3 => Filter::Read(ReadState::Read),
        4 => Filter::Read(ReadState::Unread),
        5 => Filter::Not(Box::new(from("ada"))),
        6 => Filter::InFolder(at("INBOX")),
        7 => Filter::InFolder(at("Projects")),
        _ => Filter::Starred(Star::Starred),
    }
}

fn action_of(n: usize) -> RuleAction {
    match n % 12 {
        0 => RuleAction::MarkRead,
        1 => RuleAction::MarkUnread,
        2 => RuleAction::Star,
        3 => RuleAction::Archive,
        4 => RuleAction::Trash,
        5 => RuleAction::Spam,
        6 => RuleAction::Label("Bills".to_owned()),
        7 => RuleAction::Label("bills".to_owned()),
        8 => RuleAction::File("Projects".to_owned()),
        9 => RuleAction::File("Later".to_owned()),
        10 => RuleAction::Notify,
        _ => RuleAction::Forward("friend@elsewhere.example".to_owned()),
    }
}

fn scenario() -> impl Strategy<Value = Scenario> {
    let rule = (
        0..9usize,
        prop::collection::vec(0..12usize, 1..4),
        any::<bool>(),
    )
        .prop_map(|(filter, actions, stop)| RuleSpec {
            filter,
            actions,
            stop,
        });
    let message =
        (0..3usize, 0..2usize, prop::bool::weighted(0.15)).prop_map(|(sender, thread, sent)| {
            MessageSpec {
                sender,
                thread,
                sent,
            }
        });
    (
        prop::collection::vec(rule, 0..4),
        prop::collection::vec(message, 1..5),
        [any::<bool>(), any::<bool>()],
        any::<bool>(),
    )
        .prop_map(|(rules, messages, muted, gmail)| Scenario {
            rules,
            messages,
            muted,
            gmail,
        })
}

/// What either way of arriving could be seen to do.
#[derive(Debug, PartialEq)]
struct Seen {
    ran: Ran,
    states: Vec<State>,
    ops: Vec<ProtoOp>,
    labels: Vec<(String, LabelOrigin)>,
    muted: Vec<Mute>,
}

fn thread_id(n: usize) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7100 + n as u128))
}

/// How mail that has arrived is acted on.
#[derive(Debug, Clone, Copy)]
enum Way {
    /// One operation at a time, each written before the next is decided.
    Sequentially,
    /// The arrival fold.
    Fold,
}

/// The scenario set up in a fresh store, and arrived: by `way`.
async fn run(scenario: &Scenario, way: Way) -> Seen {
    let (_dir, store, raw) = fixture().await;
    // The folders the rules file into and ask about, as the server lists them.
    seed::folders(&store, &account(), &["INBOX", "Projects", "Later"]).await;
    for (n, spec) in scenario.rules.iter().enumerate() {
        let mut r = rule(
            n as u32 + 1,
            &format!("rule {n}"),
            filter_of(spec.filter),
            spec.actions.iter().map(|a| action_of(*a)).collect(),
        );
        r.id = RuleId::from_uuid(uuid::Uuid::from_u128(0x5100 + n as u128));
        if spec.stop {
            r.after = AfterMatch::Stop;
        }
        put_rule(&store, &r).await;
    }
    let caps = if scenario.gmail { gmail() } else { folders() };
    // The conversations exist before the mail under test: one earlier message in each.
    let older: Vec<Fetched> = (0..2)
        .map(|t| {
            let mut m = arriving(100 + t as u32, "ada@example.test", MailboxRole::Inbox, raw);
            m.message.id = MessageId::from_uuid(uuid::Uuid::from_u128(0x1100 + t as u128));
            m.message.thread = thread_id(t);
            m.message.date = at(-1000 + t as i64);
            m
        })
        .collect();
    ingested(&store, older).await;
    for (t, muted) in scenario.muted.iter().enumerate() {
        if *muted {
            set_mute(&store, thread_id(t), Mute::Muted).await;
        }
    }
    let fresh: Vec<Fetched> = scenario
        .messages
        .iter()
        .enumerate()
        .map(|(n, spec)| {
            let mailbox = if spec.sent {
                MailboxRole::Sent
            } else {
                MailboxRole::Inbox
            };
            let mut m = arriving(n as u32 + 1, SENDERS[spec.sender], mailbox, raw);
            m.message.id = MessageId::from_uuid(uuid::Uuid::from_u128(0x1000 + n as u128));
            m.message.thread = thread_id(spec.thread);
            m
        })
        .collect();
    let new = arrived(&ingested(&store, fresh).await);
    let ran = match way {
        Way::Sequentially => sequentially(&store, &caps, &new, at(500)).await,
        Way::Fold => fold(&store, &caps, &new, at(500)).await,
    };

    let mut ids: Vec<MessageId> = seed::message_ids(&store, &account()).await;
    ids.sort();
    let mut labels: Vec<(String, LabelOrigin)> = labels(&store)
        .await
        .into_iter()
        .map(|l| (l.name, l.origin))
        .collect();
    labels.sort_by(|a, b| a.0.cmp(&b.0));
    let mut states = Vec::with_capacity(ids.len());
    for id in &ids {
        states.push(state(&store, *id).await);
    }
    let mut muted = Vec::with_capacity(2);
    for t in 0..2 {
        muted.push(thread_mute(&store, thread_id(t)).await);
    }
    Seen {
        ran,
        states,
        ops: outbox(&store).await,
        labels,
        muted,
    }
}

async fn fold(store: &Store, caps: &AccountCaps, arrived: &[MessageId], now: Timestamp) -> Ran {
    use mail_logic::arrival::ArrivalEffect;
    let ran = in_write!(store, |write| mail_core::arrival::arrive(
        &mut write,
        &account(),
        true,
        caps,
        arrived,
        mail_logic::junk::Policy::default(),
        now
    )
    .await
    .unwrap());
    Ran {
        acted: ran.acted,
        queued: ran.queued,
        examined: ran.examined,
        muted: ran.muted,
        left: ran
            .effects
            .into_iter()
            .map(|effect| match effect {
                ArrivalEffect::Notice(message) => (message, RuleAction::Notify),
                ArrivalEffect::RuleSend(request) => (request.message, request.action),
            })
            .collect(),
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// Whatever the rules and whatever arrives, the fold leaves the store, the outbox and the
    /// caller as the sequential way did.
    #[test]
    fn the_fold_does_what_arriving_one_operation_at_a_time_did(scenario in scenario()) {
        // The runtime is the test's own: proptest runs a plain function.
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let before = runtime.block_on(run(&scenario, Way::Sequentially));
        let after = runtime.block_on(run(&scenario, Way::Fold));
        prop_assert_eq!(&after.ran, &before.ran);
        prop_assert_eq!(&after.states, &before.states);
        prop_assert_eq!(&after.ops, &before.ops);
        prop_assert_eq!(&after.labels, &before.labels);
        prop_assert_eq!(&after.muted, &before.muted);
    }
}
