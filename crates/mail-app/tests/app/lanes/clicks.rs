//! Lane 19: a notification's click. The banner's conversation reaches the running window as a
//! request (`ui/handoff`); here the socket or bus is left out and the request is pushed straight
//! into the window's queue. The window shows it in a Space that holds its account: the one it is
//! in when that one does, else the first that does, switched to as ⌘1-9 would. Two accounts, two
//! Spaces, and nothing reaches the desktop: the store and config are a `TempDir`'s.

use mail_core::{Arrival, Store, absorb};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{Filter, MailboxRef, RemoteRef, SyncCursor, ThreadId};
use mail_ui::ui::native::Requests;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::space::{self, Mail};
use mail_ui_model::ask::ActivationToken;
use mail_ui_model::ask::{Inbox, Open, Thread};
use tokio::sync::mpsc::UnboundedSender;

use super::look::listed;
use super::seed::with_account;
use super::window::{Window, account, hours_ago, subjects_of};

/// The second account, at home.
fn home() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"))
}

/// Its address.
const HOME: &str = "me@home.test";

/// The one conversation in its Inbox.
const SUBJECT: &str = "Dinner on Sunday";

/// Add the home account and deliver [`SUBJECT`] into its Inbox.
async fn with_home(store: &Store) {
    with_account(store, home(), HOME).await;
    let raw = format!(
        "From: Mum <mum@home.test>\r\nTo: Me <{HOME}>\r\nSubject: {SUBJECT}\r\nDate: {}\r\n\
         Message-ID: <home0@home.test>\r\n\r\nCome round at six.\r\n",
        hours_ago(1)
    );
    absorb(
        store,
        home(),
        MailboxRef {
            account: home(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: "home0".to_owned(),
            },
            raw: raw.into_bytes(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is absorbed");
}

/// The home conversation's id.
async fn dinner(store: &Store) -> ThreadId {
    listed(store, Filter::Account(home()), jiff::Timestamp::now())
        .await
        .iter()
        .find(|thread| thread.subject == SUBJECT)
        .map(|thread| thread.id)
        .expect("the home conversation")
}

/// The window over both accounts, with two Spaces: "Work" over `work` and "Home" over `home`,
/// the window in Work; and the queue a click's request is pushed into.
async fn two_spaces(work: Vec<AccountId>, home: Vec<AccountId>) -> (Window, UnboundedSender<Open>) {
    let (requests, queue): (Requests, UnboundedSender<Open>) = Requests::local();
    let window = Window::open_with(jiff::Timestamp::now(), with_home, move |dir, contexts| {
        let look = ui_components::prelude::SpaceLook::default;
        let spaces = space::built(
            vec![
                ("Work".to_owned(), look(), Mail::of(work)),
                ("Home".to_owned(), look(), Mail::of(home)),
            ],
            0,
        );
        let dirs = WindowDirs {
            config: dir.join("config"),
            state: dir.join("state"),
        };
        space::save(Some(&dirs), &spaces).expect("the Spaces are written");
        contexts.with(requests)
    })
    .await;
    (window, queue)
}

/// The name of the Space the window is in, as its sidebar's head shows it.
fn space_shown(window: &Window) -> String {
    window.text(".ds-space-head")
}

/// The Space the window last wrote as the one it is in.
fn space_stored(window: &Window) -> String {
    space::stored(&window.dirs())
        .map(|spaces| spaces.current().name.clone())
        .unwrap_or_default()
}

/// A click on a banner for home mail, made while the window is in Work, which holds only the
/// work account: the window moves to Home and the reader shows the conversation there.
#[test]
fn a_click_moves_the_window_to_the_space_that_holds_the_messages_account() {
    crate::lane(async move {
        let (mut window, queue) = two_spaces(vec![account()], vec![home()]).await;
        assert!(
            space_shown(&window).contains("Work"),
            "{}",
            space_shown(&window)
        );
        assert_eq!(
            window.harness.count(".reader-head h2"),
            0,
            "a reader opened unasked"
        );

        let thread = dinner(&window.store).await;
        queue
            .send(Open::new(Thread(thread), ActivationToken::new("click-1")))
            .expect("the window's queue");
        window.until("the reader shows the home conversation", |h| {
            h.text_of(".reader-head h2")
                .is_some_and(|heading| heading.contains(SUBJECT))
        });
        assert!(
            space_shown(&window).contains("Home"),
            "{}",
            space_shown(&window)
        );
        assert_eq!(space_stored(&window), "Home", "the switch was not written");
        // Home's Inbox is read once the space has switched, as the reader's conversation is.
        window.until("the list is Home's Inbox", |h| subjects_of(h) == [SUBJECT]);
    });
}

/// The same click while the window is in a Space that holds the home account too: it stays.
#[test]
fn a_click_stays_in_the_space_the_window_is_in_when_it_holds_the_account() {
    crate::lane(async move {
        let (mut window, queue) = two_spaces(vec![account(), home()], vec![home()]).await;
        let thread = dinner(&window.store).await;
        queue
            .send(Open::new(Thread(thread), None))
            .expect("the window's queue");
        window.until("the reader shows the home conversation", |h| {
            h.text_of(".reader-head h2")
                .is_some_and(|heading| heading.contains(SUBJECT))
        });
        assert!(
            space_shown(&window).contains("Work"),
            "{}",
            space_shown(&window)
        );
        assert_eq!(space_stored(&window), "Work");
    });
}

/// A summary's click asks for the home account's inbox, from Work with a work conversation open:
/// the window moves to Home and shows its Inbox, nothing open.
#[test]
fn a_summarys_click_shows_its_accounts_inbox_in_the_space_that_holds_it() {
    crate::lane(async move {
        let (mut window, queue) = two_spaces(vec![account()], vec![home()]).await;
        window.click(".list .ds-thread");
        window.until("a work conversation is open", |h| {
            h.count(".reader-head h2") == 1
        });
        queue
            .send(Open::new(Inbox(home()), None))
            .expect("the window's queue");
        window.until("the window is in Home", |h| {
            h.text_of(".ds-space-head")
                .is_some_and(|name| name.contains("Home"))
        });
        window.until("Home's Inbox, nothing open", |h| {
            h.count(".reader-head h2") == 0
                && h.text_of(".list .ds-thread-sub")
                    .is_some_and(|subject| subject.contains(SUBJECT))
        });
    });
}
