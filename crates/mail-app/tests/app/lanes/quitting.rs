//! Lane 24: quitting while a message has not left. The last window stays and asks; Cancel keeps
//! mailo open, Quit Anyway ends it, and Send Now ends the Undo wait and ends it once the message
//! has gone. A send that fails, or takes too long, ends nothing. Nothing is asked where something
//! else would send the message, where nothing waits, or while another window is open.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mail_domain::{Retry, SendState};
use mail_ui_kit::ending::{Ending, LastWindow, Ways};
use mail_ui_model::copy;
use ui_harness::Harness;

use super::drive::{Drive, Key};
use super::hands::ms;
use super::look::send;
use super::window::{INBOX, Window};

/// The alert's button named `label`, pressed once the alert takes presses.
fn answer(window: &mut Window, label: &str) {
    window.harness.advance(ms(400));
    let at = button(&window.harness, label)
        .unwrap_or_else(|| panic!("no {label} button:\n{}", window.harness.html()));
    window.harness.click(at);
    window.harness.advance(ms(100));
}

/// Each of the alert's buttons is alone in a slot of its own.
fn button(h: &Harness, label: &str) -> Option<ui_components::prelude::Point> {
    (1..=3)
        .map(|n| format!(".ds-alert .ds-alert-slot:nth-of-type({n}) > .ds-button"))
        .find(|button| h.text_of(button).is_some_and(|text| text.trim() == label))
        .and_then(|button| h.centre(&button))
}

fn asks(h: &Harness) -> bool {
    h.count(".ds-alert") == 1
}

fn says(h: &Harness, words: &str) -> bool {
    h.text_of(".ds-alert")
        .is_some_and(|alert| alert.contains(words))
}

/// The window, with the program's ways out recorded: `ended` counts each time it was ended.
/// `carried` says whether something else sends what waits.
async fn open(carried: bool) -> (Window, Ending, Arc<AtomicUsize>) {
    let ended = Arc::new(AtomicUsize::new(0));
    let mut ending = None;
    let window = Window::open_with(
        jiff::Timestamp::now(),
        async |_| {},
        |dir, contexts| {
            // A client of its own over the lane's store, as the program's one client is.
            let store = tokio::task::block_in_place(|| {
                tokio::runtime::Handle::current()
                    .block_on(mail_core::Store::open(&dir.join("mail.db")))
            })
            .expect("the store opens");
            let client = mail_core::client::Client::open(
                Arc::new(store),
                mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
            );
            let count = |ended: &Arc<AtomicUsize>| {
                let ended = Arc::clone(ended);
                Box::new(move || {
                    ended.fetch_add(1, Ordering::SeqCst);
                })
            };
            let made = Ending::new(
                client,
                tokio::runtime::Handle::current(),
                LastWindow::Ends,
                move || carried,
                Ways {
                    ask_to_end: count(&ended),
                    end: count(&ended),
                    open_window: Box::new(|| panic!("a window was open")),
                },
            );
            ending = Some(made.clone());
            contexts.with(made)
        },
    )
    .await;
    (window, ending.expect("made with the window"), ended)
}

/// Write to Ada and press Send: the message waits out Undo. Returns once it is queued.
fn write_and_send(window: &mut Window) {
    window.press(&[], Key::Char('c'), 1);
    window.until("c opens a composer", |h| h.count(".cpage .c-body") == 1);
    window.click(".c-props [data-row=to] .c-pin input");
    window.type_text("ada@example.test");
    window.press(&[], Key::Enter, 1);
    window.click(".c-title input");
    window.type_text(INBOX[0].1);
    window.click(".c-body");
    window.type_text("On its way.");
    window.click(&send());
    window.until("the message waits to go", |h| {
        h.count(".send-at .ds-send-pill-undo") == 1
    });
}

/// Close the only window, as its close button does.
fn close(window: &mut Window, ending: &Ending) -> bool {
    let only = ending.windows();
    assert_eq!(only.len(), 1, "one window is open");
    let closes = ending.close_requested(only[0]);
    window.harness.advance(ms(100));
    closes
}

#[test]
fn closing_the_last_window_over_a_waiting_message_asks_and_cancel_keeps_it_open() {
    crate::lane(async move {
        let (mut window, ending, ended) = open(false).await;
        write_and_send(&mut window);

        assert!(!close(&mut window, &ending), "the window closed unasked");
        window.until("the question is up", asks);
        assert!(says(&window.harness, &copy::confirm::still_waiting(1)));
        assert!(says(
            &window.harness,
            copy::confirm::still_waiting_goes_later(1)
        ));
        answer(&mut window, copy::controls::CANCEL);
        window.until("Cancel takes the question down", |h| !asks(h));
        assert_eq!(ended.load(Ordering::SeqCst), 0);

        // Asked again the next time, and Quit Anyway ends it with the message still queued.
        assert!(!close(&mut window, &ending));
        window.until("the question is up again", asks);
        answer(&mut window, copy::controls::QUIT_ANYWAY);
        window.until("mailo ends", |_| ended.load(Ordering::SeqCst) == 1);
        assert_eq!(window.client.leaving().await.unwrap().len(), 1);
    });
}

#[test]
fn a_message_being_sent_is_not_promised_for_next_time() {
    crate::lane(async move {
        let (mut window, ending, _ended) = open(false).await;
        write_and_send(&mut window);
        let waiting = window.client.leaving().await.unwrap();
        let now = jiff::Timestamp::now();
        mail_core::fixtures::seed::set_draft_state(
            &window.store,
            waiting[0],
            &SendState::Sending,
            now,
        )
        .await;

        ending.quit_requested();
        window.until("the question says it may or may not be sent", |h| {
            says(h, copy::confirm::still_waiting_on_its_way(1))
        });
    });
}

#[test]
fn send_now_waits_for_the_message_to_leave_then_ends() {
    crate::lane(async move {
        let (mut window, ending, ended) = open(false).await;
        write_and_send(&mut window);
        let waiting = window.client.leaving().await.unwrap();

        ending.quit_requested();
        window.until("the question is up", asks);
        answer(&mut window, copy::controls::SEND_NOW);
        window.until("the question says it is sending", |h| {
            says(h, copy::status::SENDING)
        });
        assert!(button(&window.harness, copy::controls::QUIT_ANYWAY).is_some());
        assert_eq!(ended.load(Ordering::SeqCst), 0, "ended before it left");

        let now = jiff::Timestamp::now();
        let sent = SendState::Sent {
            at: now,
            message: None,
        };
        mail_core::fixtures::seed::set_draft_state(&window.store, waiting[0], &sent, now).await;
        window.until("mailo ends once it has gone", |_| {
            ended.load(Ordering::SeqCst) == 1
        });
    });
}

#[test]
fn a_send_that_fails_or_takes_long_ends_nothing() {
    crate::lane(async move {
        let (mut window, ending, ended) = open(false).await;
        write_and_send(&mut window);
        let waiting = window.client.leaving().await.unwrap();

        ending.quit_requested();
        window.until("the question is up", asks);
        answer(&mut window, copy::controls::SEND_NOW);
        // Half a minute of the window's clock, a step at a time so the store can answer each look.
        for _ in 0..70 {
            window.harness.advance(ms(500));
            std::thread::sleep(ms(5));
        }
        window.until("a send that takes long closes the question", |h| !asks(h));
        assert_eq!(ended.load(Ordering::SeqCst), 0);

        ending.quit_requested();
        window.until("it is asked again", asks);
        answer(&mut window, copy::controls::SEND_NOW);
        let now = jiff::Timestamp::now();
        let refused = SendState::Failed {
            reason: "refused".to_owned(),
            retry: Retry::Fatal,
        };
        mail_core::fixtures::seed::set_draft_state(&window.store, waiting[0], &refused, now).await;
        window.until("a send that fails closes the question", |h| !asks(h));
        window.until("the pill says why", |h| {
            h.text_of(".send-at")
                .is_some_and(|pill| pill.contains("Not sent: refused"))
        });
        assert_eq!(ended.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn nothing_is_asked_when_nothing_waits_or_something_else_sends_it() {
    crate::lane(async move {
        let (mut window, ending, ended) = open(false).await;
        assert!(!close(&mut window, &ending), "held while it looks");
        window.until("mailo ends", |_| ended.load(Ordering::SeqCst) == 1);
        assert!(!asks(&window.harness));
    });
    crate::lane(async move {
        let (mut window, ending, ended) = open(true).await;
        write_and_send(&mut window);
        ending.quit_requested();
        window.until("mailo ends", |_| ended.load(Ordering::SeqCst) == 1);
        assert!(!asks(&window.harness));
    });
}
