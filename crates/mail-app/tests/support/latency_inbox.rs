//! The inbox `native_latency` times against: one account, [`THREADS`] conversations of a few
//! kilobytes of HTML each, and the window's configuration over it.

use mail_core::fixtures::seed;
use mail_core::{Arrival, Store, absorb};
use mail_domain::*;
use mail_ui_kit::appearance::WindowDirs;
use std::sync::Arc;
use ui_blitz::{NetPolicy, PrintOutcome};
use ui_harness::{Clock, HarnessConfig, Viewport};

use crate::store::acct_account;

pub const VIEW: Viewport = Viewport {
    width: 1200,
    height: 800,
    scale_percent: 100,
};

/// Conversations in the inbox: more than a page, so the list is as long as it gets.
pub const THREADS: usize = 300;

/// What the subjects are about; a search for one of these finds a fifth of the inbox.
pub const TOPICS: [&str; 5] = ["invoices", "travel", "hiring", "roadmap", "lunches"];

/// An HTML newsletter-sized body: a few kilobytes of markup, the shape that costs a render.
fn raw(n: usize, date: &str) -> Vec<u8> {
    let topic = TOPICS[n % TOPICS.len()];
    let paragraphs = format!("<p>About {topic}, item {n}, and what comes next.</p>").repeat(40);
    format!(
        "From: sender{n}@example.test\r\nTo: me@example.test\r\n\
         Subject: Note {n} about {topic}\r\nDate: {date}\r\n\
         Message-ID: <latency{n}@example.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/html; charset=utf-8\r\n\r\n\
         <html><body><h1>Note {n}</h1>{paragraphs}</body></html>\r\n"
    )
    .into_bytes()
}

/// A store in `dir` with one account and [`THREADS`] conversations of one message each.
pub async fn seeded(dir: &std::path::Path) -> Arc<Store> {
    let store = Store::open(&dir.join("mail.db"))
        .await
        .expect("the store opens");
    seed::add(&store, &acct_account(), "me@example.test").await;
    seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    let now = jiff::Timestamp::now();
    let arrivals = (0..THREADS)
        .map(|n| {
            let date = jiff::fmt::rfc2822::to_string(
                &(now - jiff::SignedDuration::from_mins(n as i64 + 1))
                    .to_zoned(jiff::tz::TimeZone::UTC),
            )
            .expect("a date");
            Arrival {
                remote: RemoteRef::Pop {
                    uidl: format!("latency{n}"),
                },
                raw: raw(n, &date),
            }
        })
        .collect();
    absorb(
        &store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        arrivals,
        false,
        now,
    )
    .await
    .unwrap();
    Arc::new(store)
}

pub fn config(store: &Arc<Store>, dir: &std::path::Path) -> HarnessConfig {
    let dirs = WindowDirs {
        config: dir.join("config"),
        state: dir.join("state"),
    };
    let printer = mail_ui::reader::print::Printer::with_dialog(|_, _| Ok(PrintOutcome::Cancelled));
    let contexts = mail_ui::ui::native::contexts(
        mail_core::client::Client::open(
            Arc::clone(store),
            mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
        ),
        mail_ui_kit::view::Appearance::default(),
        None,
        Some(dirs),
        mail_ui_model::ask::Open::raise(),
    )
    .with(printer);
    HarnessConfig::new(VIEW)
        .with_net(NetPolicy::Local)
        .with_clock(Clock::Virtual)
        .with_contexts(contexts)
}
