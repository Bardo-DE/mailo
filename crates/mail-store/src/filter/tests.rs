//! The SQL of a filter against the pure `Filter::fit`: for random filters over random mail, the
//! threads the SQL selects are exactly those `fit` accepts.

use std::collections::{BTreeSet, HashMap};

use jiff::Timestamp;
use mail_domain::{
    AccountId, Address, Attachment, Category, DateRange, EmailAddress, FileNameMatch, Filter,
    FolderRoles, Inline, LabelId, MailboxRef, MailboxRole, MatchCtx, MessageId, PageReq,
    PartContent, Pin, Placing, ReadState, Section, Snooze, Star, TextMatch, ThreadId,
    ThreadSummary, Via,
};
use sqlx::{QueryBuilder, Row, Sqlite};

use super::*;
use crate::fixture::{self, at, committed, hash, id, listed, open, record};
use crate::message::{self, Body, Content, Part, Record};
use crate::thread::{self, Place};
use crate::transaction::sealed::Sealed;
use crate::{Store, folder};

/// A tiny deterministic generator: the run is the same every time.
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

/// Words chosen in pairs that a text search must treat alike or apart: accents, case, a percent
/// and an underscore that `LIKE` would take for wildcards, a long s.
const WORDS: &[&str] = &[
    "lunch", "friday", "résumé", "resume", "ada", "lovelace", "invoice", "50%", "café", "meeting",
    "Ünicode", "plain", "re", "ſtraße", "strasse", "a_b",
];

/// The folders each account has on its server.
const FOLDERS: &[&str] = &["INBOX", "Projects/2026", "Trash", "Elsewhere"];

/// The folders a move or a copy may be queued into: one a message may be held in, and one not.
const MOVES: &[&str] = &["Projects/2026", "Elsewhere"];

/// Threads 0 to 3 are ada's, the rest eve's.
const THREADS: usize = 6;
const ADA_THREADS: usize = 4;

/// The instant the data is dated around, in ms.
const NOW_MS: i64 = 10_000_000_000;

fn thread_at(index: usize) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + index as u128))
}

fn address_of(word: usize) -> String {
    let local: String = WORDS[word]
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    format!("{local}@example.test")
}

/// A person by word: the same spelling, name and all, wherever it appears.
fn person_of(word: usize) -> Address {
    Address {
        name: word.is_multiple_of(2).then(|| WORDS[word].to_owned()),
        email: address_of(word).parse().unwrap(),
    }
}

fn words(rng: &mut Rng, most: usize) -> String {
    let count = 1 + rng.below(most);
    (0..count)
        .map(|_| WORDS[rng.below(WORDS.len())])
        .collect::<Vec<_>>()
        .join(" ")
}

fn people(rng: &mut Rng, most: usize) -> Vec<Address> {
    (0..rng.below(most + 1))
        .map(|_| person_of(rng.below(WORDS.len())))
        .collect()
}

fn random_record(
    rng: &mut Rng,
    account: &AccountId,
    thread: ThreadId,
    n: u32,
    labels: &[LabelId],
) -> Record {
    let mut r = record(account, thread, n);
    let seconds = i64::try_from(rng.below(4 * 86_400)).unwrap();
    let millis = i64::try_from(rng.below(1_000)).unwrap();
    r.date = at(NOW_MS - 1_000 * seconds + millis);
    r.subject = words(rng, 3);
    r.from = (rng.below(6) != 0).then(|| person_of(rng.below(WORDS.len())));
    r.to = people(rng, 2);
    r.cc = people(rng, 1);
    r.bcc = people(rng, 1);
    r.read = if rng.coin() {
        ReadState::Read
    } else {
        ReadState::Unread
    };
    r.star = if rng.coin() {
        Star::Starred
    } else {
        Star::Unstarred
    };
    r.flag = rng.pick(&mail_domain::Hue::ALL);
    r.role = rng.pick(&MailboxRole::ALL);
    r.labels = labels
        .iter()
        .copied()
        .filter(|_| rng.below(3) == 0)
        .collect();
    if rng.coin() {
        r.body = Body::Whole {
            raw: hash(1),
            text: Some(words(rng, 3)),
        };
    }
    r.parts = (0..rng.below(3))
        .map(|at| Part {
            name: rng
                .coin()
                .then(|| format!("{}.pdf", WORDS[rng.below(WORDS.len())])),
            mime: "application/pdf".to_owned(),
            size: u64::try_from(rng.below(60)).unwrap(),
            inline: Inline::Attached,
            content: Content::Remote(Section::of(&[u32::try_from(at).unwrap() + 1]).unwrap()),
        })
        .collect();
    r
}

/// What `fit` is asked of one thread, besides its summary.
struct Facts {
    summary: ThreadSummary,
    corpus: String,
    folders: Vec<mail_domain::Placed>,
    sizes: Vec<u64>,
    via: Vec<Via>,
    cc: Vec<Address>,
    attachments: Vec<Attachment>,
}

struct World {
    _dir: tempfile::TempDir,
    store: Store,
    accounts: [AccountId; 2],
    labels: Vec<LabelId>,
    records: Vec<Record>,
    facts: Vec<Facts>,
    vips: Vec<EmailAddress>,
    now: Timestamp,
}

/// Mail written through the real write functions, with its server addresses, queued moves and
/// copies, snoozes, pins and VIPs laid over it as the other modules do.
async fn build(seed: u64) -> World {
    let (dir, store) = open().await;
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let ada = id("ada");
    let eve = id("eve");
    fixture::add(&store, &ada, "ada@example.test").await;
    fixture::add(&store, &eve, "eve@example.test").await;
    let labels = vec![
        fixture::label(&store, &ada, "work").await,
        fixture::label(&store, &ada, "personal").await,
    ];
    let accounts = [ada.clone(), eve.clone()];
    for account in &accounts {
        committed!(store, w => {
            for path in FOLDERS {
                folder::put(&mut w, account, &fixture::folder(account, path, None)).await.unwrap();
            }
            sqlx::query("UPDATE folder SET role = 'trash' WHERE account = ? AND path = 'Trash'")
                .bind(account.as_str())
                .execute(w.connection())
                .await
                .unwrap();
        });
    }

    let mut records = Vec::new();
    for n in 1..=(14 + rng.below(12)) {
        let index = rng.below(THREADS);
        let account = if index < ADA_THREADS { &ada } else { &eve };
        let held = if index < ADA_THREADS {
            &labels[..]
        } else {
            &[]
        };
        records.push(random_record(
            &mut rng,
            account,
            thread_at(index),
            u32::try_from(n).unwrap(),
            held,
        ));
    }
    fixture::put(&store, &records).await;
    // Through a list, not, or not known: most of the last, as a message is first written.
    let mut vias: HashMap<MessageId, Via> = HashMap::new();
    for r in &records {
        let via = rng.pick(&[Via::List, Via::Direct, Via::Direct, Via::Unknown]);
        committed!(store, w => message::set_via(&mut w, r.id, via).await.unwrap());
        vias.insert(r.id, via);
    }

    // Server addresses, and the moves and copies queued and not yet confirmed.
    let mut placing: HashMap<MessageId, Placing> = HashMap::new();
    let mut uid = 0u32;
    for r in &records {
        let mut place = Placing::default();
        for path in FOLDERS {
            if rng.below(3) == 0 {
                uid += 1;
                place.addresses.push(MailboxRef {
                    account: r.account.clone(),
                    path: (*path).to_owned(),
                });
                let (r, path, uid) = (r, *path, uid);
                committed!(store, w => {
                    let folder_id = folder::id_of(&mut w, &r.account, path).await.unwrap().unwrap();
                    sqlx::query(
                        "INSERT INTO remote_imap (folder, uidvalidity, uid, message) VALUES (?, 7, ?, ?)",
                    )
                    .bind(folder_id)
                    .bind(i64::from(uid))
                    .bind(crate::codec::id_blob(r.id.as_uuid()))
                    .execute(w.connection())
                    .await
                    .unwrap();
                });
            }
        }
        let queued = [
            ("copy", (rng.below(4) == 0).then(|| rng.below(MOVES.len()))),
            ("file", (rng.below(4) == 0).then(|| rng.below(MOVES.len()))),
        ];
        for (kind, to) in queued {
            let Some(to) = to else { continue };
            let path = MOVES[to];
            let going = MailboxRef {
                account: r.account.clone(),
                path: path.to_owned(),
            };
            if kind == "copy" {
                place.copying.push(going);
            } else {
                place.moving.push(going);
            }
            committed!(store, w => {
                let folder_id = folder::id_of(&mut w, &r.account, path).await.unwrap().unwrap();
                let queued: i64 = sqlx::query_scalar(
                    "INSERT INTO outbox (account, kind, op, folder, next_attempt, created_at, undo) \
                     VALUES (?, ?, '{}', ?, 0, 0, '[]') RETURNING id",
                )
                .bind(r.account.as_str())
                .bind(kind)
                .bind(folder_id)
                .fetch_one(w.connection())
                .await
                .unwrap();
                sqlx::query("INSERT INTO pending_change (message, outbox, changes) VALUES (?, ?, '[]')")
                    .bind(crate::codec::id_blob(r.id.as_uuid()))
                    .bind(queued)
                    .execute(w.connection())
                    .await
                    .unwrap();
            });
        }
        placing.insert(r.id, place);
    }

    // Snoozes either side of now, pins, mutes, and VIPs.
    let mut vips: Vec<EmailAddress> = Vec::new();
    for index in 0..THREADS {
        let snooze = match rng.below(3) {
            0 => Snooze::Until(at(NOW_MS + i64::try_from(rng.below(2_000)).unwrap() - 1_000)),
            _ => Snooze::Inactive,
        };
        let pin = if rng.below(3) == 0 {
            Pin::Rank(i64::try_from(index).unwrap())
        } else {
            Pin::Unpinned
        };
        committed!(store, w => {
            if thread::exists(&mut w, thread_at(index)).await.unwrap() {
                thread::set_snooze(&mut w, thread_at(index), snooze).await.unwrap();
                thread::set_pin(&mut w, thread_at(index), pin).await.unwrap();
                let mute = if index % 3 == 0 {
                    mail_domain::Mute::Muted
                } else {
                    mail_domain::Mute::Unmuted
                };
                thread::set_mute(&mut w, thread_at(index), mute).await.unwrap();
            }
        });
    }
    for word in 0..WORDS.len() {
        if rng.below(5) == 0 {
            let email = person_of(word).email;
            vips.push(email.clone());
            committed!(store, w => {
                sqlx::query("INSERT INTO vip (address) VALUES (lower(?))")
                    .bind(email.as_str())
                    .execute(w.connection())
                    .await
                    .unwrap();
            });
        }
    }

    // What `fit` is asked: the summaries as the store reads them, and the rest from the data.
    let now = Timestamp::from_nanosecond(i128::from(NOW_MS) * 1_000_000 + 500_000).unwrap();
    let mut read = store.read().await.unwrap();
    let mut roles: HashMap<AccountId, FolderRoles> = HashMap::new();
    for account in &accounts {
        roles.insert(
            account.clone(),
            folder::roles(&mut read, account).await.unwrap(),
        );
    }
    let ids: Vec<ThreadId> = (0..THREADS).map(thread_at).collect();
    let rows = thread::get_many(&mut read, &ids).await.unwrap();
    let mut crowd = thread::people(&mut read, &ids).await.unwrap();
    let mut facts = Vec::new();
    for row in rows {
        let of_thread: Vec<&Record> = records.iter().filter(|r| r.thread == row.id).collect();
        let corpus = of_thread
            .iter()
            .map(|r| {
                let names: Vec<&str> = r.parts.iter().filter_map(|p| p.name.as_deref()).collect();
                mail_logic::search::message_index(
                    &r.subject,
                    r.from.as_ref(),
                    &r.to,
                    &r.cc,
                    r.body.text(),
                    &names,
                )
            })
            .collect::<Vec<_>>()
            .join(" ");
        let sizes: Vec<i64> = sqlx::query_scalar("SELECT size FROM message WHERE thread = ?")
            .bind(crate::codec::id_blob(row.id.as_uuid()))
            .fetch_all(read.connection())
            .await
            .unwrap();
        facts.push(Facts {
            corpus,
            folders: of_thread
                .iter()
                .flat_map(|r| placing[&r.id].placed(r.role, &roles[&r.account]))
                .collect(),
            sizes: sizes
                .into_iter()
                .map(|s| u64::try_from(s).unwrap())
                .collect(),
            via: of_thread.iter().map(|r| vias[&r.id]).collect(),
            cc: of_thread.iter().flat_map(|r| r.cc.clone()).collect(),
            attachments: of_thread
                .iter()
                .flat_map(|r| &r.parts)
                .map(|part| Attachment {
                    name: part.name.clone().unwrap_or_default(), // unnamed is the empty name
                    mime: "application/pdf".parse().unwrap(),
                    size: part.size,
                    content: PartContent::Remote {
                        section: Section::root(),
                    },
                    inline: part.inline.clone(),
                })
                .collect(),
            summary: row
                .clone()
                .summary(crowd.remove(&row.id).unwrap_or_default()),
        });
    }
    drop(read);
    World {
        _dir: dir,
        store,
        accounts,
        labels,
        records,
        facts,
        vips,
        now,
    }
}

impl World {
    /// The threads `fit` accepts.
    fn by_fit(&self, filter: &Filter) -> BTreeSet<ThreadId> {
        self.facts
            .iter()
            .filter(|f| {
                filter.fit(&MatchCtx {
                    summary: &f.summary,
                    corpus: Some(&f.corpus),
                    folders: &f.folders,
                    sizes: &f.sizes,
                    via: &f.via,
                    cc: &f.cc,
                    vips: &self.vips,
                    attachments: &f.attachments,
                    now: self.now,
                })
            })
            .map(|f| f.summary.id)
            .collect()
    }

    /// The threads the SQL selects.
    async fn by_sql(&self, filter: &Filter) -> BTreeSet<ThreadId> {
        let mut read = self.store.read().await.unwrap();
        let page = listed(
            &mut read,
            filter,
            &everywhere(),
            self.now,
            &PageReq {
                after: None,
                limit: 1_000,
            },
        )
        .await
        .unwrap();
        let counted = count(&mut read, filter, &everywhere(), self.now)
            .await
            .unwrap();
        assert_eq!(counted, page.items.len() as u64, "count of {filter:?}");
        page.items.into_iter().map(|row| row.id).collect()
    }
}

fn everywhere() -> Scope {
    Scope {
        account: None,
        place: Place::Everywhere,
    }
}

/// A needle for the clauses that compare a value: a word, part of one, or two.
fn like_text(rng: &mut Rng) -> TextMatch {
    let word = WORDS[rng.below(WORDS.len())];
    match rng.below(4) {
        0 => TextMatch::Exact(word.to_owned()),
        1 => TextMatch::Exact(word.to_ascii_uppercase()),
        2 => TextMatch::Contains(word.chars().take(3).collect()),
        _ => TextMatch::Contains(word.to_owned()),
    }
}

/// A needle for `filename:`: part of a name, or the extension every named part here has.
fn file_name(rng: &mut Rng) -> FileNameMatch {
    let word = WORDS[rng.below(WORDS.len())];
    match rng.below(3) {
        0 => FileNameMatch::Contains(word.to_ascii_uppercase()),
        1 => FileNameMatch::Contains(word.chars().take(3).collect()),
        _ => FileNameMatch::Extension("PDF".to_owned()),
    }
}

/// A needle for the full-text clause: words, as the index has them. A phrase is one word, for
/// the words with one token; where a phrase spans messages the pure text is one string and the
/// index is a row for each message.
fn full_text(rng: &mut Rng) -> TextMatch {
    let one: Vec<&str> = WORDS
        .iter()
        .copied()
        .filter(|w| mail_domain::filter::search_tokens(w).len() == 1)
        .collect();
    match rng.below(3) {
        0 => TextMatch::Exact(rng.pick(&one).to_owned()),
        1 => TextMatch::Contains(WORDS[rng.below(WORDS.len())].to_owned()),
        _ => TextMatch::Contains(format!(
            "{} {}",
            WORDS[rng.below(WORDS.len())],
            WORDS[rng.below(WORDS.len())]
        )),
    }
}

fn leaf(rng: &mut Rng, world: &World) -> Filter {
    let dates: Vec<Timestamp> = world.records.iter().map(|r| r.date).collect();
    let near = |rng: &mut Rng| {
        let date = rng.pick(&dates);
        let nanos = [-1i128, 0, 1, 500_000][rng.below(4)];
        Timestamp::from_nanosecond(date.as_nanosecond() + nanos).unwrap()
    };
    match rng.below(34) {
        0 => Filter::All,
        1 => Filter::Nothing,
        2 => Filter::HasAttachment,
        3 => Filter::Snoozed,
        4 => Filter::SnoozeDue,
        5 => Filter::Pinned,
        6 => Filter::Account(rng.pick(&world.accounts)),
        7 => Filter::InMailbox(rng.pick(&MailboxRole::ALL)),
        8 => Filter::Read(if rng.coin() {
            ReadState::Read
        } else {
            ReadState::Unread
        }),
        9 => Filter::Starred(if rng.coin() {
            Star::Starred
        } else {
            Star::Unstarred
        }),
        10 => Filter::HasLabel(rng.pick(&world.labels)),
        11 | 12 => Filter::InFolder(MailboxRef {
            account: rng.pick(&world.accounts),
            path: rng.pick(FOLDERS).to_owned(),
        }),
        13 => Filter::From(like_text(rng)),
        14 => Filter::To(like_text(rng)),
        15 => Filter::Cc(like_text(rng)),
        16 => {
            let email = address_of(rng.below(WORDS.len()));
            let email = if rng.coin() {
                email.to_ascii_uppercase()
            } else {
                email
            };
            Filter::FromAddress(email.parse().unwrap())
        }
        17 => Filter::Vip,
        18 => Filter::Subject(like_text(rng)),
        19..=21 => Filter::Text(full_text(rng)),
        22 => Filter::Larger(rng.below(140) as u64),
        23 => Filter::Smaller(rng.below(140) as u64),
        24 => Filter::NewerThan(u32::try_from(rng.below(4)).unwrap()),
        25 => Filter::OlderThan(u32::try_from(rng.below(4)).unwrap()),
        26 | 27 => Filter::Date(DateRange {
            from: rng.coin().then(|| near(rng)),
            to: rng.coin().then(|| near(rng)),
        }),
        28 => Filter::Category(Category::Promotions),
        29 => Filter::FileName(file_name(rng)),
        30 => Filter::MailingList,
        31 => Filter::Muted,
        32 => Filter::Flag(rng.pick(&mail_domain::Hue::ALL)),
        _ => Filter::Text(full_text(rng)),
    }
}

fn random_filter(rng: &mut Rng, world: &World, depth: usize) -> Filter {
    if depth == 0 || rng.below(3) == 0 {
        return leaf(rng, world);
    }
    let children = |rng: &mut Rng| -> Vec<Filter> {
        (0..rng.below(4))
            .map(|_| random_filter(rng, world, depth - 1))
            .collect()
    };
    match rng.below(3) {
        0 => Filter::And(children(rng)),
        1 => Filter::Or(children(rng)),
        _ => Filter::Not(Box::new(random_filter(rng, world, depth - 1))),
    }
}

#[tokio::test]
async fn the_sql_of_a_filter_selects_exactly_what_the_pure_fit_accepts() {
    let (mut checked, mut accepted, mut rejected) = (0usize, 0usize, 0usize);
    for seed in 1..=8u64 {
        let world = build(seed).await;
        let mut rng = Rng(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
        // Every kind of clause alone, so none goes unasked, and then filters built of them.
        let mut filters: Vec<Filter> = (0..120).map(|_| leaf(&mut rng, &world)).collect();
        filters.extend((0..120).map(|_| random_filter(&mut rng, &world, 3)));
        for filter in &filters {
            let by_fit = world.by_fit(filter);
            let by_sql = world.by_sql(filter).await;
            assert_eq!(
                by_sql, by_fit,
                "seed {seed}, filter {filter:?}\n  fit selected {by_fit:?}\n  sql selected {by_sql:?}"
            );
            checked += 1;
            accepted += by_fit.len();
            rejected += world.facts.len() - by_fit.len();
        }
    }
    // The data and the filters are varied enough to be asked something of: neither everything
    // nor nothing is what they select.
    assert!(checked >= 1_900, "{checked}");
    assert!(
        accepted * 50 > rejected,
        "{accepted} accepted, {rejected} rejected"
    );
    assert!(
        rejected * 50 > accepted,
        "{accepted} accepted, {rejected} rejected"
    );
}

#[tokio::test]
async fn a_clause_and_its_negation_split_the_threads_with_no_third_value() {
    let world = build(99).await;
    let all: BTreeSet<ThreadId> = world.facts.iter().map(|f| f.summary.id).collect();
    // A sender with no name, a message with no sender, a thread with no recipients, a thread with
    // nothing snoozed or pinned: each leaves a column NULL that a careless clause would say
    // nothing of, under a `Not` as well.
    let clauses = [
        Filter::From(TextMatch::Contains("ada".to_owned())),
        Filter::From(TextMatch::Exact(String::new())),
        Filter::To(TextMatch::Contains("a".to_owned())),
        Filter::To(TextMatch::Exact(String::new())),
        Filter::Cc(TextMatch::Contains("e".to_owned())),
        Filter::FromAddress("ada@example.test".parse().unwrap()),
        Filter::Vip,
        Filter::Snoozed,
        Filter::SnoozeDue,
        Filter::Pinned,
        Filter::Muted,
        Filter::Flag(mail_domain::Hue::Red),
        Filter::HasAttachment,
        Filter::FileName(FileNameMatch::Extension("pdf".to_owned())),
        Filter::Larger(10),
        Filter::Smaller(10),
        Filter::Text(TextMatch::Contains("lunch".to_owned())),
        Filter::InFolder(MailboxRef {
            account: id("ada"),
            path: "INBOX".to_owned(),
        }),
    ];
    for clause in clauses {
        let yes = world.by_sql(&clause).await;
        let no = world.by_sql(&Filter::Not(Box::new(clause.clone()))).await;
        assert!(yes.is_disjoint(&no), "{clause:?}");
        assert_eq!(
            yes.union(&no).copied().collect::<BTreeSet<_>>(),
            all,
            "{clause:?}"
        );
    }
}

#[test]
fn a_needle_is_a_pattern_where_percent_underscore_and_backslash_are_themselves() {
    assert_eq!(
        pattern(&TextMatch::Contains("50%_a\\".to_owned())),
        "%50\\%\\_a\\\\%"
    );
    assert_eq!(pattern(&TextMatch::Exact("a_b".to_owned())), "a\\_b");
}

#[tokio::test]
async fn a_percent_in_a_needle_does_not_match_every_subject() {
    let (_dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    let (thread, other) = (ThreadId::generate(), ThreadId::generate());
    let mut a = record(&ada, thread, 1);
    a.subject = "Save 50% today".to_owned();
    let mut b = record(&ada, other, 2);
    b.subject = "Save 500 today".to_owned();
    fixture::put(&store, &[a, b]).await;

    let mut read = store.read().await.unwrap();
    let filter = Filter::Subject(TextMatch::Contains("50%".to_owned()));
    let found = listed(
        &mut read,
        &filter,
        &everywhere(),
        at(0),
        &PageReq {
            after: None,
            limit: 10,
        },
    )
    .await
    .unwrap();
    let ids: Vec<ThreadId> = found.items.iter().map(|row| row.id).collect();
    assert_eq!(ids, [thread]);
}

/// How the engine runs a list of `filter`, one line a step.
async fn plan(store: &Store, filter: &Filter) -> Vec<String> {
    let mut builder = QueryBuilder::<Sqlite>::new(
        "EXPLAIN QUERY PLAN SELECT t.id FROM thread t JOIN message n ON n.id = t.newest WHERE ",
    );
    push(&mut builder, filter, at(0));
    builder.push(" ORDER BY t.last_date DESC, t.id DESC LIMIT 20");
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

#[tokio::test]
async fn a_filter_of_the_relational_columns_reads_no_table_whole_but_the_list_itself() {
    let (_dir, store) = open().await;
    let ada = id("ada");
    let filters = [
        Filter::InMailbox(MailboxRole::Inbox),
        Filter::HasLabel(LabelId::generate()),
        Filter::FromAddress("ada@example.test".parse().unwrap()),
        Filter::To(TextMatch::Contains("bob".to_owned())),
        Filter::Cc(TextMatch::Contains("bob".to_owned())),
        Filter::Larger(100),
        Filter::Smaller(100),
        Filter::MailingList,
        Filter::Not(Box::new(Filter::MailingList)),
        Filter::And(vec![
            Filter::Account(ada),
            Filter::Read(ReadState::Unread),
            Filter::Not(Box::new(Filter::Starred(Star::Starred))),
        ]),
    ];
    for filter in filters {
        for step in plan(&store, &filter).await {
            // The list walks `thread` by an index; `n` is found by its key.
            let whole = step.starts_with("SCAN") && !step.contains("INDEX");
            assert!(!whole, "{filter:?} reads a whole table: {step}");
        }
    }
}

#[tokio::test]
async fn a_message_is_in_a_folder_only_while_it_is_filed_there_and_not_moving_away() {
    let (_dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    committed!(store, w => {
        for path in ["INBOX", "Projects/2026", "Elsewhere"] {
            folder::put(&mut w, &ada, &fixture::folder(&ada, path, None)).await.unwrap();
        }
    });
    let thread = ThreadId::generate();
    let r = record(&ada, thread, 1);
    fixture::put(&store, std::slice::from_ref(&r)).await;
    let held = |path: &'static str| {
        Filter::InFolder(MailboxRef {
            account: id("ada"),
            path: path.to_owned(),
        })
    };
    let listed = |filter: Filter| {
        let store = &store;
        async move {
            let mut read = store.read().await.unwrap();
            count(&mut read, &filter, &everywhere(), at(0))
                .await
                .unwrap()
        }
    };
    assert_eq!(listed(held("INBOX")).await, 0, "no address, not there");

    let address = |path: &'static str, uid: i64| {
        let (store, ada, message) = (&store, ada.clone(), r.id);
        async move {
            committed!(store, w => {
                let folder_id = folder::id_of(&mut w, &ada, path).await.unwrap().unwrap();
                sqlx::query("INSERT INTO remote_imap (folder, uidvalidity, uid, message) VALUES (?, 1, ?, ?)")
                    .bind(folder_id)
                    .bind(uid)
                    .bind(crate::codec::id_blob(message.as_uuid()))
                    .execute(w.connection())
                    .await
                    .unwrap();
            });
        }
    };
    address("INBOX", 1).await;
    assert_eq!(listed(held("INBOX")).await, 1);

    // Held in a user folder as well, a copy filed in the inbox is listed in both.
    address("Projects/2026", 1).await;
    assert_eq!(listed(held("Projects/2026")).await, 1);

    // A move into Elsewhere takes it out of both, and lists it there, until the server has
    // answered. A user folder's mail is archived mail, which the move has filed it as.
    let queue = |kind: &'static str, path: &'static str| {
        let (store, ada, message) = (&store, ada.clone(), r.id);
        async move {
            committed!(store, w => {
                let folder_id = folder::id_of(&mut w, &ada, path).await.unwrap().unwrap();
                let outbox: i64 = sqlx::query_scalar(
                    "INSERT INTO outbox (account, kind, op, folder, next_attempt, created_at, undo) \
                     VALUES (?, ?, '{}', ?, 0, 0, '[]') RETURNING id",
                )
                .bind(ada.as_str())
                .bind(kind)
                .bind(folder_id)
                .fetch_one(w.connection())
                .await
                .unwrap();
                sqlx::query("INSERT INTO pending_change (message, outbox, changes) VALUES (?, ?, '[]')")
                    .bind(crate::codec::id_blob(message.as_uuid()))
                    .bind(outbox)
                    .execute(w.connection())
                    .await
                    .unwrap();
            });
        }
    };
    queue("file", "Elsewhere").await;
    assert_eq!(listed(held("INBOX")).await, 0);
    assert_eq!(listed(held("Projects/2026")).await, 0);
    assert_eq!(
        listed(held("Elsewhere")).await,
        0,
        "still filed in the inbox"
    );
    let file = |role: &'static str| {
        let (store, message) = (&store, r.id);
        async move {
            committed!(store, w => {
                sqlx::query("UPDATE message SET role = ? WHERE id = ?")
                    .bind(role)
                    .bind(crate::codec::id_blob(message.as_uuid()))
                    .execute(w.connection())
                    .await
                    .unwrap();
            });
        }
    };
    file("archive").await;
    assert_eq!(listed(held("Elsewhere")).await, 1);
    file("trash").await;
    assert_eq!(listed(held("Elsewhere")).await, 0, "trashed since");
    file("inbox").await;
    assert_eq!(listed(held("Elsewhere")).await, 0, "no address there yet");

    // A queued copy stands for an address in its folder, and a move into that same folder is not
    // a move away from it.
    queue("copy", "Elsewhere").await;
    assert_eq!(listed(held("Elsewhere")).await, 1);
    assert_eq!(listed(held("INBOX")).await, 0);
}

#[tokio::test]
async fn a_queued_copy_lists_a_message_in_its_folder_before_the_server_answers() {
    let (_dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    committed!(store, w => {
        for path in ["INBOX", "Elsewhere"] {
            folder::put(&mut w, &ada, &fixture::folder(&ada, path, None)).await.unwrap();
        }
    });
    let r = record(&ada, ThreadId::generate(), 1);
    fixture::put(&store, std::slice::from_ref(&r)).await;
    committed!(store, w => {
        let inbox = folder::id_of(&mut w, &ada, "INBOX").await.unwrap().unwrap();
        let elsewhere = folder::id_of(&mut w, &ada, "Elsewhere").await.unwrap().unwrap();
        sqlx::query("INSERT INTO remote_imap (folder, uidvalidity, uid, message) VALUES (?, 1, 1, ?)")
            .bind(inbox)
            .bind(crate::codec::id_blob(r.id.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
        let outbox: i64 = sqlx::query_scalar(
            "INSERT INTO outbox (account, kind, op, folder, next_attempt, created_at, undo) \
             VALUES (?, 'copy', '{}', ?, 0, 0, '[]') RETURNING id",
        )
        .bind(ada.as_str())
        .bind(elsewhere)
        .fetch_one(w.connection())
        .await
        .unwrap();
        sqlx::query("INSERT INTO pending_change (message, outbox, changes) VALUES (?, ?, '[]')")
            .bind(crate::codec::id_blob(r.id.as_uuid()))
            .bind(outbox)
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    for (path, expected) in [("INBOX", 1), ("Elsewhere", 1), ("Projects/2026", 0)] {
        let filter = Filter::InFolder(MailboxRef {
            account: ada.clone(),
            path: path.to_owned(),
        });
        let counted = count(&mut read, &filter, &everywhere(), at(0))
            .await
            .unwrap();
        assert_eq!(counted, expected, "{path}");
    }
}
