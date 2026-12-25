//! `mailo search`: the top results, marked, then every other match, newest first.
//!
//! The same [`mail_logic::search::search_list`] the window's list box runs, so `from:ada`, a prefix
//! and a phrase cannot mean one thing here and another there, and the top results are the
//! strip the window draws above its rows.

use super::render_list;
use jiff::Timestamp;
use mail_core::Store;
use mail_domain::{ThreadId, ThreadSummary};
use std::collections::BTreeMap;

/// The column a top result is marked in. Every other line has as many spaces there, so the
/// rows stay aligned.
const TOP: &str = "top ";
const NOT_TOP: &str = "    ";

/// Search every account for `needle`, at most `limit` rows under the top results.
///
/// `label` resolves `label:`, which is the one operator that needs the store. An invalid
/// `re:/pattern/` is the `regex` crate's own message, printed rather than failed on.
pub(super) async fn search(
    store: &Store,
    needle: &str,
    limit: u32,
    label: &(dyn mail_logic::query::Names + Sync),
    now: Timestamp,
    clock: mail_logic::when::HourCycle,
) -> String {
    let mut read = match store.read().await {
        Ok(read) => read,
        Err(why) => return format!("{why}\n"),
    };
    let take = usize::try_from(limit).unwrap_or(usize::MAX);
    // Asked for the top results' worth more, so removing them still leaves `limit` rows.
    let page = mail_logic::search::first(take.saturating_add(mail_logic::search::TOP_LIMIT));
    let searched = match mail_logic::search::search_list(
        needle,
        &mut mail_core::search::StoreSource(&mut read),
        &mail_logic::search::Affinity::default(),
        &jiff::tz::TimeZone::system(),
        label,
        page,
        now,
    )
    .await
    {
        Ok(searched) => searched,
        Err(message) => return format!("{message}\n"),
    };
    let top: Vec<ThreadSummary> = searched
        .top
        .into_iter()
        .map(|(summary, _)| summary)
        .collect();
    let rest: Vec<ThreadSummary> = searched
        .rows
        .into_iter()
        .filter(|row| !top.iter().any(|hit| hit.id == row.id))
        .take(take)
        .collect();
    if top.is_empty() && rest.is_empty() {
        return format!("nothing matches {needle:?}\n");
    }
    let shown: Vec<ThreadId> = top.iter().chain(&rest).map(|row| row.id).collect();
    let attached =
        match mail_core::attachment_words::found_in(&mut read, &searched.prepared.filter, &shown)
            .await
        {
            Ok(attached) => attached.into_iter().collect::<BTreeMap<_, _>>(),
            Err(why) => return format!("{why}\n"),
        };
    let mut out = String::new();
    for (mark, rows) in [(TOP, &top), (NOT_TOP, &rest)] {
        for row in rows {
            for line in render_list(std::slice::from_ref(row), clock).lines() {
                out.push_str(mark);
                out.push_str(line);
                out.push('\n');
            }
            if let Some(name) = attached.get(&row.id) {
                let note = mail_ui_model::copy::status::found_in_attachment(name);
                out.push_str(&format!("{NOT_TOP}    {note}\n"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use mail_core::fixtures::seed;
    use mail_core::{Clock, Store};
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::search::Affinity;
    use std::sync::Arc;

    fn acct_account() -> AccountId {
        mail_domain::id::account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
    }

    fn at(secs: i64) -> Timestamp {
        jiff::Timestamp::from_second(1_700_000_000 + secs).expect("fixture timestamp")
    }

    fn thread_of(n: u128) -> ThreadId {
        ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
    }

    fn message(n: u128, subject: &str, body: &str, secs: i64) -> Message {
        Message {
            id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
            thread: thread_of(n),
            account: acct_account(),
            key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")).unwrap()),
            date: at(secs),
            from: Some(Address {
                name: None,
                email: "a@b.c".parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: subject.to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@b.c")),
            read: ReadState::Read,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Present {
                text: Some(body.to_owned()),
                raw: BlobHash::of(body.as_bytes()),
            },
            attachments: vec![],
        }
    }

    /// A store with one account, so `mailo search` and the window's pipeline see the same rows.
    async fn sqlite_with(rows: &[(&str, &str, i64)]) -> (Arc<Store>, tempfile::TempDir) {
        let (dir, store) = seed::open().await;
        seed::add(&store, &acct_account(), "me@example.test").await;
        let mut write = store.write().await.expect("a write");
        for (i, (subject, body, secs)) in rows.iter().enumerate() {
            let message = message(i as u128, subject, body, *secs);
            if let Body::Present { raw, .. } = &message.body {
                seed::blob(&mut write, *raw).await;
            }
            mail_core::write::apply(
                &mut write,
                &acct_account(),
                &Patch {
                    id: ChangeId::generate(),
                    changes: vec![Change::MessageUpsert(Box::new(message))],
                },
                jiff::Timestamp::now(),
            )
            .await
            .expect("apply");
        }
        write.commit().await.expect("commit");
        (Arc::new(store), dir)
    }

    /// `mailo search` prints the list box's answer: its top results first, marked `top`, then the
    /// other matches newest first. Asked of the pipeline, not restated, so the two cannot drift.
    #[tokio::test]
    async fn cli_search_prints_the_windows_top_results_then_the_rest_newest_first() {
        let (store, _dir) = sqlite_with(&[
            ("compose a reply", "please compose this", 10),
            ("bravo", "compose the note", 20),
            ("charlie", "nothing to see", 30),
            ("delta", "do compose it", 40),
        ])
        .await;
        let now = at(10_000);
        let mail = mail_os::process::mail(&store, None).with_clock(Clock::following(move || now));
        let out = crate::cli::run(
            &mail,
            &crate::cli::Command::Search {
                words: vec!["compose".to_owned()],
                limit: 20,
            },
        )
        .await
        .expect("search");
        let id = |line: &str| line.split_whitespace().next_back().unwrap_or("").to_owned();
        let top: Vec<String> = out
            .lines()
            .filter(|line| line.starts_with("top "))
            .map(id)
            .collect();
        let rest: Vec<String> = out
            .lines()
            .filter(|line| !line.starts_with("top "))
            .map(id)
            .collect();

        let mut read = store.read().await.expect("a read");
        let window = mail_logic::search::search_list(
            "compose",
            &mut mail_core::search::StoreSource(&mut read),
            &Affinity::default(),
            &jiff::tz::TimeZone::system(),
            &mail_logic::query::unnamed,
            mail_logic::search::first(100),
            now,
        )
        .await
        .expect("not a pattern");
        let window_top: Vec<String> = window
            .top
            .iter()
            .map(|(summary, _)| summary.id.to_string())
            .collect();
        let window_rest: Vec<String> = window
            .rows
            .iter()
            .map(|summary| summary.id.to_string())
            .filter(|id| !window_top.contains(id))
            .collect();
        assert_eq!(
            window_top.first(),
            Some(&thread_of(0).to_string()),
            "the subject hit is the best result"
        );
        assert_eq!(top, window_top, "top results, cli:\n{out}");
        assert_eq!(rest, window_rest, "the rest, cli:\n{out}");
        assert_eq!(
            top.len() + rest.len(),
            3,
            "every match once, and only matches:\n{out}"
        );
    }
}
