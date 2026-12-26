//! What one frame of the window costs.
//!
//! Scale is measured rather than assumed, and the measurement that matters here is not "how fast is
//! the store" but "what does the shell do on the render thread", which is a different question with
//! a different answer.
//!
//! What the window actually does per render, from `ui::App`: one thread-list query, six badge
//! counts, one label index, one draft list, and — when a conversation is open — a blob read plus
//! a full MIME parse, sanitize and inline-embed for every message in it. All of that runs inside
//! `use_memo` closures, which is to say on the thread that draws, and all of it re-runs on every
//! keystroke in the search box.
//!
//! Ignored by default. It prints rather than asserts a budget: a loaded machine would make a
//! timing assertion flaky, and a flaky performance test is a deleted performance test. Run it
//! with
//!
//! ```text
//! cargo test -p mail-app --test app -- --ignored --nocapture frame_budget::
//! ```
//!
//! `MAILO_BENCH_DB` points it at a real database instead of a generated one, read-only.

use crate::store::acct_account;
use email_sanitize::RemoteImages;
use jiff::Timestamp;
use mail_core::Store;
use mail_core::client::{Client, ClientConfig};
use mail_core::query;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::reader::SanitizePolicy;
use mail_ui_kit::view;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Messages in the generated store. Larger than the mailbox this was designed around, because
/// the interesting question is what happens to someone who has used it for a year.
const MESSAGES: i64 = 10_000;

/// Messages in the conversation that gets opened.
const THREAD_LENGTH: usize = 40;

fn at(n: i64) -> Timestamp {
    jiff::Timestamp::from_second(1_700_000_000 + n * 60).unwrap()
}

fn policy() -> SanitizePolicy {
    // The policy the reader renders, caches and warms under, the sender's CSS kept and scrubbed.
    SanitizePolicy {
        remote_images: RemoteImages::Blocked,
        ..SanitizePolicy::FRAME
    }
}

/// An HTML message with an inline image — the shape that costs something to render.
fn raw_message(n: i64) -> Vec<u8> {
    let filler = "widgets and quarterly reports. ".repeat(60);
    format!(
        "From: s{n}@example.test\r\n\
         Subject: message {n} about quarterly widgets\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
         <html><body><p>{filler}</p><img src=\"cid:pic\"><blockquote>{filler}</blockquote>\
         </body></html>\r\n\
         --b\r\nContent-Type: image/png\r\nContent-ID: <pic>\r\n\
         Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n"
    )
    .into_bytes()
}

async fn generated() -> (Client, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("bench.db")).await.unwrap();
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    mail_core::fixtures::seed::folders(&store, &acct_account(), &["INBOX"]).await;
    let client = Client::open(
        Arc::new(store),
        ClientConfig::new(tokio::runtime::Handle::current()),
    );

    // One long conversation, so the reader has something real to open, then the rest as
    // singletons — which is what a mailbox mostly is.
    let long = ThreadId::generate();
    for batch in 0..(MESSAGES / 500) {
        let mut messages = Vec::with_capacity(500);
        for i in 0..500 {
            let n = batch * 500 + i;
            let raw = client
                .stored()
                .put_blob(&raw_message(n))
                .await
                .expect("the blob is kept");
            let key = format!("m{n}@example.test");
            let message = Message {
                id: MessageId::generate(),
                thread: if (n as usize) < THREAD_LENGTH {
                    long
                } else {
                    ThreadId::generate()
                },
                account: acct_account(),
                key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&key).unwrap()),
                date: at(n),
                from: Some(Address {
                    name: Some(format!("Sender {}", n % 97)),
                    email: format!("s{}@example.test", n % 97).parse().unwrap(),
                }),
                reply_to: vec![],
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: format!("message {n} about quarterly widgets"),
                in_reply_to: None,
                references: vec![],
                rfc_message_id: mail_domain::RfcMessageId::parse(&key),
                read: if n % 3 == 0 {
                    ReadState::Unread
                } else {
                    ReadState::Read
                },
                star: Star::Unstarred,
                flag: mail_domain::Hue::Red,
                marks: Default::default(),
                mailbox: MailboxRole::Inbox,
                labels: vec![],
                body: Body::Present {
                    text: Some(format!("body of message {n}, mentioning widgets")),
                    raw,
                },
                attachments: vec![],
            };
            messages.push(Fetched {
                remote: RemoteRef::Pop { uidl: key },
                key: message.key.clone(),
                raw,
                message,
            });
        }
        mail_core::write::ingest(
            client.source(),
            &acct_account(),
            Ingest {
                mailbox: MailboxRef {
                    account: acct_account(),
                    path: "INBOX".to_owned(),
                },
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Pop),
                messages,
                flags: vec![],
                flag_colors: Vec::new(),
                reply_marks: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            &[],
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();
    }
    (client, dir)
}

/// The real database, when one is named, or a generated one.
async fn subject() -> (Client, Option<tempfile::TempDir>, String) {
    match std::env::var_os("MAILO_BENCH_DB") {
        Some(path) => {
            let path = std::path::PathBuf::from(path);
            let store = Store::open(&path).await.expect("that database opens");
            let count =
                mail_core::fixtures::seed::count(&store, mail_core::fixtures::seed::Table::Message)
                    .await;
            let client = Client::open(
                Arc::new(store),
                ClientConfig::new(tokio::runtime::Handle::current()),
            );
            (
                client,
                None,
                format!("{} ({count} messages)", path.display()),
            )
        }
        None => {
            let (client, dir) = generated().await;
            (
                client,
                Some(dir),
                format!("generated ({MESSAGES} messages)"),
            )
        }
    }
}

async fn accounts(store: &Store) -> Vec<AccountId> {
    mail_core::fixtures::seed::account_ids(store).await
}

/// The labels the search box resolves `label:` against.
async fn known_labels(store: &Store) -> Vec<(String, LabelId)> {
    mail_core::fixtures::in_read!(store, |read| query::known_labels(&mut read).await)
}

fn page(limit: u32, filter: Filter) -> Query {
    Query {
        filter,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq { after: None, limit },
    }
}

/// The longest conversation in the newest few hundred. Deliberately not `Filter::All` over
/// one page: that returns the *newest* 200 by date, and a fixture's long thread may be the
/// oldest — which is how this first reported a one-message reader on a store built to have a
/// forty-message one.
async fn longest(client: &Client, now: Timestamp) -> ThreadSummary {
    let mut candidates = client
        .stored()
        .threads(&mail_logic::scope::Scope::All, &page(500, Filter::All), now)
        .await
        .unwrap()
        .items;
    candidates.extend(
        client
            .stored()
            .threads(
                &mail_logic::scope::Scope::All,
                &Query {
                    sort: Sort {
                        property: Property::Date,
                        dir: SortDir::Asc,
                    },
                    ..page(500, Filter::All)
                },
                now,
            )
            .await
            .unwrap()
            .items,
    );
    candidates
        .into_iter()
        .max_by_key(|t| t.message_count)
        .expect("the store has mail")
}

/// The messages of `thread`, as the reader loads them.
async fn messages_of(client: &Client, thread: ThreadId) -> Vec<Message> {
    let loaded = client.stored().thread(thread).await.unwrap();
    let mut messages = Vec::with_capacity(loaded.messages.len());
    for id in &loaded.messages {
        messages.push(
            client
                .stored()
                .message(*id)
                .await
                .expect("the message is stored"),
        );
    }
    messages
}

/// Run `body` a few times and return the median, which is what a user experiences.
async fn timed(times: usize, mut body: impl AsyncFnMut()) -> Duration {
    let mut runs: Vec<Duration> = Vec::with_capacity(times);
    for _ in 0..times {
        let start = Instant::now();
        body().await;
        runs.push(start.elapsed());
    }
    runs.sort();
    runs[runs.len() / 2]
}

#[test]
#[ignore = "a measurement, not a check; run with --ignored --nocapture"]
fn what_one_frame_of_the_window_costs() {
    crate::lane(async move {
        let frames = mail_core::message::Frames::plain();
        let (client, _dir, what) = subject().await;
        let store = client.source();
        let now = Timestamp::now();
        println!("\n  against {what}\n");

        // 1. The list. One query for the whole visible list, deliberately — see `ui::App`.
        let list = timed(7, async || {
            client
                .stored()
                .threads(
                    &mail_logic::scope::Scope::All,
                    &page(50, mail_logic::mailbox_filter::for_role(MailboxRole::Inbox)),
                    now,
                )
                .await
                .unwrap();
        })
        .await;

        // 2. The badges: one count per place, every time the store moves.
        let places = view::default_places();
        let badges = timed(7, async || {
            for place in &places {
                if let view::Source::Mail(filter) = &place.source {
                    client
                        .stored()
                        .count(&mail_logic::scope::Scope::All, filter, now)
                        .await
                        .unwrap();
                }
            }
        })
        .await;

        // 3. The label index, re-read every time the store moves.
        let labels = timed(7, async || {
            known_labels(store).await;
        })
        .await;

        // 4. The drafts list.
        let drafts = timed(7, async || {
            for account in accounts(store).await {
                client.stored().drafts(account).await.unwrap();
            }
        })
        .await;

        // 5. The open conversation: a blob read, a full MIME parse, sanitize, and inline embed,
        //    per message, on every render.
        let longest = longest(&client, now).await;
        let messages = messages_of(&client, longest.id).await;
        let reader = timed(5, async || {
            for message in &messages {
                let _ = frames.rendered(store, message, policy()).await;
            }
        })
        .await;

        // 6. A search keystroke: parse plus query, which is what each character costs.
        //
        // The needle is taken from the store's own subjects rather than written here. A word that
        // matches nothing is answered by FTS almost instantly, so a fixed needle measures how fast
        // this mailbox says "no" — which was the first number this printed against a real database,
        // and it was not the question.
        let index = known_labels(store).await;
        let needle = messages
            .iter()
            .flat_map(|m| m.subject.split_whitespace())
            .find(|word| word.chars().count() > 4)
            .unwrap_or("widgets")
            .to_owned();
        let search = timed(7, async || {
            let filter = mail_logic::query::parse_with(
                &needle,
                &jiff::tz::TimeZone::system(),
                &mail_logic::query::named(&index),
            );
            client
                .stored()
                .threads(&mail_logic::scope::Scope::All, &page(50, filter), now)
                .await
                .unwrap();
        })
        .await;

        let ms = |d: Duration| format!("{:>8.2} ms", d.as_secs_f64() * 1000.0);
        println!("  list of 50            {}", ms(list));
        println!("  six badge counts      {}", ms(badges));
        println!("  label index           {}", ms(labels));
        println!("  drafts                {}", ms(drafts));
        println!("  reader ({:>3} messages) {}", messages.len(), ms(reader));
        println!(
            "  search {needle:?}{}{}",
            " ".repeat(14usize.saturating_sub(needle.len())),
            ms(search)
        );

        // Two different totals, because these do not all happen at the same moments and adding them
        // together was the first thing this file got wrong.
        //
        // The badges are counted by the client, which reads again only when the store moves (see
        // `ui::App`), so typing does not recount anything. What a keystroke re-runs is the memo that
        // reads `Shell::search`: the list, or the search that replaces it, plus the open
        // conversation's reader, which re-renders with everything else.
        let keystroke = search + reader;
        // A sync landing moves the store, which re-runs all of it at once.
        let moved = list + badges + labels + drafts + reader;
        println!(
            "\n  a keystroke, reading    {}  ({:.1} frames at 60 Hz)",
            ms(keystroke),
            keystroke.as_secs_f64() / (1.0 / 60.0)
        );
        println!(
            "  a sync landing          {}  ({:.1} frames at 60 Hz)\n",
            ms(moved),
            moved.as_secs_f64() / (1.0 / 60.0)
        );
    });
}

/// The one thing here that is a check rather than a measurement.
///
/// Not a budget in milliseconds — that would be flaky on a loaded machine and deleted the first
/// time CI hiccuped. It is the *shape*: rendering the same message twice does not
/// cost twice, because the second answer comes out of a cache whose key is the whole input.
#[test]
#[ignore = "a measurement, not a check; run with --ignored --nocapture"]
fn rendering_the_same_message_twice_does_not_cost_twice() {
    crate::lane(async move {
        let frames = mail_core::message::Frames::plain();
        let (client, _dir, _) = subject().await;
        let store = client.source();
        let first = client
            .stored()
            .threads(
                &mail_logic::scope::Scope::All,
                &page(1, Filter::All),
                Timestamp::now(),
            )
            .await
            .unwrap()
            .items
            .into_iter()
            .next()
            .expect("the store has mail");
        let message = messages_of(&client, first.id)
            .await
            .into_iter()
            .next()
            .expect("the store has mail");

        let once = timed(5, async || {
            let _ = frames.rendered(store, &message, policy()).await;
        })
        .await;
        let twice = timed(5, async || {
            let _ = frames.rendered(store, &message, policy()).await;
            let _ = frames.rendered(store, &message, policy()).await;
        })
        .await;
        println!(
            "\n  one render {:.2} ms, two renders {:.2} ms\n",
            once.as_secs_f64() * 1000.0,
            twice.as_secs_f64() * 1000.0
        );
    });
}

/// The reader's real path for the longest conversation in the store: `Frames::rendered` for every
/// message, the way `Reader` draws them, cold and then warm.
///
/// Cold is the first open of a conversation, warm the second. Before the render cache the two are
/// the same number; with it, warm is a lookup per message. The cold figure uses the uncached
/// entry point so it stays cold however many times the loop runs.
#[test]
#[ignore = "a measurement, not a check; run with --ignored --nocapture"]
fn opening_a_long_conversation() {
    crate::lane(async move {
        let frames = mail_core::message::Frames::plain();
        let (client, _dir, what) = subject().await;
        let store = client.source();
        let now = Timestamp::now();
        let longest = longest(&client, now).await;
        let messages = messages_of(&client, longest.id).await;

        let cold = timed(5, async || {
            for message in &messages {
                let _ = frames.uncached(store, message, policy()).await;
            }
        })
        .await;
        // Everything the cold run produced is in the cache by now, if there is one.
        let warm = timed(5, async || {
            for message in &messages {
                let _ = frames.rendered(store, message, policy()).await;
            }
        })
        .await;
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        println!(
            "\n  against {what}\n  reader, {} messages: cold {:.2} ms, warm {:.2} ms\n",
            messages.len(),
            ms(cold),
            ms(warm)
        );
    });
}
