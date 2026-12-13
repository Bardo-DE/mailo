//! Putting a conversation off, through the store rather than only through the predicate.
//!
//! What matters here is not that `Op::SetSnooze` applies — it is that the conversation *leaves the
//! inbox* and *comes back on its own*, which is the whole of what snoozing means and the part a
//! pure predicate test cannot show.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_core::snooze;
use mail_core::{Arrival, absorb};
use mail_domain::*;
use mail_ui_kit::view;

fn now() -> Timestamp {
    jiff::civil::date(2026, 9, 22)
        .at(6, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

async fn seeded() -> (Store, tempfile::TempDir, ThreadId) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    absorb(
        &store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: "u1".to_owned(),
            },
            raw: b"From: ada@example.test\r\nSubject: deal with this later\r\n\
                   Message-ID: <l@example.test>\r\n\r\nnot now\r\n"
                .to_vec(),
        }],
        false,
        now(),
    )
    .await
    .unwrap();
    let thread = listed(&store, Filter::All, now()).await[0];
    (store, dir, thread)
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

async fn listed(store: &Store, filter: Filter, at: Timestamp) -> Vec<ThreadId> {
    let query = query(filter);
    mail_core::fixtures::in_read!(store, |read| {
        mail_core::read::threads(&mut read, &query, at)
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|t| t.id)
            .collect()
    })
}

async fn next_wake(store: &Store, at: Timestamp) -> Option<Timestamp> {
    mail_core::fixtures::in_read!(store, |read| snooze::next_wake(&mut read, at)
        .await
        .unwrap())
}

/// The inbox as the shell and the CLI list it.
///
/// Asked for rather than restated. The first version of this spelled the filter out here, and
/// so tested a filter the test had written: the CLI was still listing snoozed conversations and
/// every one of these passed. Running `mailo list` found it in a second.
fn inbox() -> Filter {
    mail_logic::mailbox_filter::for_role(MailboxRole::Inbox)
}

#[test]
fn a_snoozed_conversation_leaves_the_inbox_and_returns_by_itself() {
    crate::lane(async move {
        let (store, _dir, thread) = seeded().await;
        assert_eq!(
            listed(&store, inbox(), now()).await,
            vec![thread],
            "it starts here"
        );

        snooze::snooze(&store, thread, "tomorrow", now())
            .await
            .unwrap();

        // Gone from the inbox, findable in Snoozed — at the same instant.
        assert!(
            listed(&store, inbox(), now()).await.is_empty(),
            "still in the inbox"
        );
        assert_eq!(
            listed(&store, mail_logic::mailbox_filter::pending_snooze(), now()).await,
            vec![thread]
        );

        // And back on its own. Nothing ran in between: `SnoozeDue` is resolved against `now` at
        // query time, so the conversation returns whether the client was awake or not.
        let later = now() + jiff::SignedDuration::from_hours(24 * 2);
        assert_eq!(
            listed(&store, inbox(), later).await,
            vec![thread],
            "it did not come back"
        );
        assert!(
            listed(&store, mail_logic::mailbox_filter::pending_snooze(), later)
                .await
                .is_empty(),
            "a due conversation is still listed as snoozed"
        );
    });
}

#[test]
fn the_next_wake_is_the_snooze_still_ahead() {
    crate::lane(async move {
        let (store, _dir, thread) = seeded().await;
        assert_eq!(next_wake(&store, now()).await, None, "nothing snoozed");
        let at = snooze::snooze(&store, thread, "tomorrow", now())
            .await
            .unwrap();
        assert_eq!(next_wake(&store, now()).await, Some(at));
        assert_eq!(next_wake(&store, at).await, None, "due, so not ahead");
    });
}

#[test]
fn waking_one_brings_it_back_before_its_hour() {
    crate::lane(async move {
        let (store, _dir, thread) = seeded().await;
        snooze::snooze(&store, thread, "weekend", now())
            .await
            .unwrap();
        assert!(listed(&store, inbox(), now()).await.is_empty());

        snooze::wake(&store, thread, now()).await.unwrap();

        assert_eq!(listed(&store, inbox(), now()).await, vec![thread]);
        assert!(
            listed(&store, mail_logic::mailbox_filter::pending_snooze(), now())
                .await
                .is_empty()
        );
    });
}

#[test]
fn a_time_it_does_not_understand_changes_nothing() {
    crate::lane(async move {
        // The failure must not be half-applied: a conversation that stayed in the inbox is better
        // than one that vanished to an hour nobody chose.
        let (store, _dir, thread) = seeded().await;
        let why = snooze::snooze(&store, thread, "when pigs fly", now())
            .await
            .unwrap_err()
            .to_string();
        assert!(why.contains("tomorrow"), "{why}");
        assert_eq!(listed(&store, inbox(), now()).await, vec![thread]);
    });
}

#[test]
fn snoozing_does_not_archive_it() {
    crate::lane(async move {
        // Snooze is thread-level state, not a move. A conversation that came back into a folder it
        // was never in would be a different bug wearing the same button.
        let (store, _dir, thread) = seeded().await;
        snooze::snooze(&store, thread, "+2h", now()).await.unwrap();
        let later = now() + jiff::SignedDuration::from_hours(3);
        assert_eq!(
            listed(&store, Filter::InMailbox(MailboxRole::Inbox), later).await,
            vec![thread]
        );
        assert!(
            listed(&store, Filter::InMailbox(MailboxRole::Archive), later)
                .await
                .is_empty()
        );
    });
}

/// The two surfaces must agree about what a place holds.
mod one_definition {
    use super::*;

    #[test]
    fn the_shell_and_the_command_list_the_same_inbox() {
        // They did not. `mailo list` built `Filter::InMailbox(Inbox)` of its own, so the day the
        // window learned to hide a snoozed conversation the command did not — and the tests
        // agreed with the window because they spelled its filter out themselves.
        let from_the_sidebar = view::default_places()
            .into_iter()
            .find(|p| p.id == view::PlaceId::INBOX)
            .expect("an Inbox place")
            .source;
        assert_eq!(
            from_the_sidebar,
            view::Source::Mail(mail_logic::mailbox_filter::for_role(MailboxRole::Inbox))
        );
    }

    #[test]
    fn every_other_place_is_still_just_its_mailbox() {
        // The inbox is the only one that hides a snooze. A conversation you snoozed is not a
        // conversation you lost, so Archive, Sent, Spam and Trash show everything. Archive
        // leaves out what is in the inbox, snoozed or not: that is not archived.
        assert_eq!(
            mail_logic::mailbox_filter::for_role(MailboxRole::Archive),
            Filter::And(vec![
                Filter::InMailbox(MailboxRole::Archive),
                Filter::Not(Box::new(Filter::InMailbox(MailboxRole::Inbox))),
            ])
        );
        for role in [MailboxRole::Spam, MailboxRole::Trash] {
            assert_eq!(
                mail_logic::mailbox_filter::for_role(role),
                Filter::InMailbox(role)
            );
        }
    }
}

/// Pinning, the other thread-level state that nothing could set.
mod pinning {
    use super::*;

    #[test]
    fn pinning_is_a_toggle_and_the_rank_is_when() {
        crate::lane(async move {
            let (store, _dir, thread) = seeded().await;
            assert_eq!(
                cli::snooze::pinned(snooze::pin(&store, thread, now()).await.unwrap()),
                "pinned\n"
            );
            assert_eq!(listed(&store, Filter::Pinned, now()).await, vec![thread]);

            let summary = mail_core::fixtures::in_read!(store, |read| {
                mail_core::read::thread(&mut read, thread)
                    .await
                    .unwrap()
                    .unwrap()
                    .summary
            });
            assert_eq!(
                summary.pin,
                Pin::Rank(now().as_second()),
                "the rank is the moment it was pinned, so the newest sorts first"
            );

            assert_eq!(
                cli::snooze::pinned(snooze::pin(&store, thread, now()).await.unwrap()),
                "unpinned\n"
            );
            assert!(listed(&store, Filter::Pinned, now()).await.is_empty());
        });
    }

    #[test]
    fn a_pinned_conversation_stays_in_the_inbox() {
        crate::lane(async move {
            // Unlike snoozing, which takes it away. A pin is a note to yourself about a conversation
            // you are still dealing with, not a change of where it lives.
            let (store, _dir, thread) = seeded().await;
            snooze::pin(&store, thread, now()).await.unwrap();
            assert_eq!(listed(&store, inbox(), now()).await, vec![thread]);
            assert_eq!(
                listed(&store, Filter::InMailbox(MailboxRole::Inbox), now()).await,
                vec![thread]
            );
        });
    }

    #[test]
    fn pinning_and_snoozing_are_independent() {
        crate::lane(async move {
            // Both are thread-level and neither is a mailbox, so a conversation can be put off *and*
            // kept in view — and the one that is away must still be away.
            let (store, _dir, thread) = seeded().await;
            snooze::pin(&store, thread, now()).await.unwrap();
            snooze::snooze(&store, thread, "tomorrow", now())
                .await
                .unwrap();

            assert_eq!(listed(&store, Filter::Pinned, now()).await, vec![thread]);
            assert_eq!(
                listed(&store, mail_logic::mailbox_filter::pending_snooze(), now()).await,
                vec![thread]
            );
            assert!(
                listed(&store, inbox(), now()).await.is_empty(),
                "pinning brought a snoozed conversation back"
            );
        });
    }

    #[test]
    fn the_sidebar_offers_somewhere_to_find_a_pinned_conversation() {
        let places = view::default_places();
        let pinned = places
            .iter()
            .find(|p| p.id == view::PlaceId::Own(view::OwnPlace::Pinned))
            .expect("no Pinned place");
        assert_eq!(pinned.source, view::Source::Mail(Filter::Pinned));
    }
}
