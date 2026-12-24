//! The window's end of handing a conversation to the mailo that is already running: the queue of
//! asks it reads, on the thread that draws (`ui::handoff::use_handoff`).
//!
//! What answers from outside is [`mail_os::handoff::serve`]: the session bus, or on macOS a
//! socket and the application's own events; nothing on Windows. It says URIs and a token, and
//! here they become [`Open`]s: `mailo:thread/<id>` for a conversation, `mailo:inbox/<account>`
//! for an account's inbox (a summary banner's click), `mailo:activate` for the window itself.
//! The window opens the conversation where the person is already reading and raises itself with
//! the token (`ui_blitz::WindowHandle::focus_with_token`), which on Wayland is how a compositor
//! lets a window that exists take the keyboard. A token is good once, so only the first ask of a
//! call has it.
//!
//! The other end, [`mail_os::handoff::deliver`], is the client's, and what an ask is is
//! [`mail_ui_model::ask`]'s: both are below the window, so `mailo open` and the intents can hand
//! an ask over without it.

use mail_core::client::profile::ProfileId;
use mail_os::handoff::{Asked, Serving};
use mail_ui_model::ask::{ActivationToken, Open, opens_of};
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What the window reads requests from, as a root context.
///
/// The queue outlives the window that reads it: mailo.app goes on with no window open
/// (`crate::background`), and a request that comes then (the Dock icon clicked, a banner's
/// `mailo open`, a `mailto:` link) must still be answered. The window that reads the queue gives
/// it back when it closes ([`Reading`]); a request that finds it given back has the app open a
/// window again ([`Requests::open_with`]), which takes the queue and reads what waited in it.
#[derive(Clone)]
pub struct Requests {
    slot: Arc<Mutex<Slot>>,
    sender: UnboundedSender<Open>,
    /// What answers from outside, held so it goes on for as long as the window's contexts do.
    _serving: Option<Arc<Serving>>,
}

/// The queue, while no window reads it, and how a window is opened to read it.
struct Slot {
    queue: Option<UnboundedReceiver<Open>>,
    /// Opens a window that will read the queue; true when one is on its way.
    open: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    /// A window is on its way and has not taken the queue yet: the launch's first, or one opened
    /// for a request. Another request meanwhile waits for it rather than opening a second.
    coming: bool,
    /// Whether the Dock icon is heard already: AppKit takes one delegate, set once.
    reopen_heard: bool,
}

impl std::fmt::Debug for Requests {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Requests(..)")
    }
}

impl Requests {
    /// A queue with nobody serving it, for a test to push into.
    pub fn local() -> (Requests, UnboundedSender<Open>) {
        let (sender, queue) = unbounded_channel();
        let requests = Requests {
            slot: Arc::new(Mutex::new(Slot {
                queue: Some(queue),
                open: None,
                coming: true,
                reopen_heard: false,
            })),
            sender: sender.clone(),
            _serving: None,
        };
        (requests, sender)
    }

    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The queue, for the window that reads it on the thread that draws, until it closes: `None`
    /// while another window reads it.
    pub fn take(&self) -> Option<Reading> {
        let mut slot = self.slot();
        let queue = slot.queue.take()?;
        slot.coming = false;
        Some(Reading {
            queue: Some(queue),
            slot: Arc::clone(&self.slot),
        })
    }

    /// Have `open` open a window to read the queue when a request comes while none does. It
    /// answers whether a window is on its way. Set by the launched app; a test's queue has none,
    /// and a request to it simply waits.
    pub fn open_with(&self, open: impl Fn() -> bool + Send + Sync + 'static) {
        self.slot().open = Some(Arc::new(open));
    }

    /// Queue what was asked from outside.
    fn hear(&self, asked: Asked) {
        let token = asked.token.and_then(ActivationToken::new);
        for open in opens_of(&asked.uris, token) {
            self.send(open);
        }
    }

    /// Queue `request`, and open a window for it when none reads the queue.
    fn send(&self, request: Open) {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "the receiver lives in this queue's slot or in the window reading it, so a send fails only once the app is ending"
        )]
        let _ = self.sender.send(request);
        self.wanted();
    }

    /// Open a window when the queue waits in the slot with nobody coming for it.
    fn wanted(&self) {
        let open = {
            let mut slot = self.slot();
            if slot.queue.is_none() || slot.coming {
                return;
            }
            let Some(open) = slot.open.clone() else {
                return;
            };
            slot.coming = true;
            open
        };
        if !open() {
            self.slot().coming = false;
        }
    }

    /// Have the Dock icon clicked again raise the window, or open one when none is open (macOS;
    /// elsewhere there is nothing to hear). Main thread only, and only once the event loop exists;
    /// false when it could not. Each window that reads the queue asks; the first is heard, and
    /// the rest are told it is.
    pub(crate) fn hear_reopen(&self) -> bool {
        if std::mem::replace(&mut self.slot().reopen_heard, true) {
            return true;
        }
        let heard = self.clone();
        let set = mail_os::handoff::hear_reopen(move || heard.send(Open::raise()));
        if !set {
            // Not heard, so the next window to read the queue asks again.
            self.slot().reopen_heard = false;
        }
        set
    }
}

/// The queue as the window that reads it holds it: given back to its [`Requests`] when the
/// window closes, so the next request opens a window again.
pub struct Reading {
    queue: Option<UnboundedReceiver<Open>>,
    slot: Arc<Mutex<Slot>>,
}

impl std::fmt::Debug for Reading {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reading(..)")
    }
}

impl Reading {
    /// The next request, or `None` once the app is ending.
    pub async fn recv(&mut self) -> Option<Open> {
        self.queue.as_mut()?.recv().await
    }

    /// The next request already queued, if there is one.
    pub fn try_recv(&mut self) -> Option<Open> {
        self.queue.as_mut()?.try_recv().ok()
    }
}

impl Drop for Reading {
    fn drop(&mut self) {
        let mut slot = self.slot.lock().unwrap_or_else(PoisonError::into_inner);
        slot.queue = self.queue.take();
    }
}

/// Start answering from outside, on `runtime` where that is a task, or `None` where there is
/// nothing to answer on. Where another window already answers, this one simply is not handed to.
pub fn serve(profile: &ProfileId, runtime: &tokio::runtime::Handle) -> Option<Requests> {
    let (mut requests, _sender) = Requests::local();
    let heard = requests.clone();
    let serving = mail_os::handoff::serve(profile, runtime, move |asked| heard.hear(asked))
        .map_err(|e| eprintln!("opening a conversation from outside is off: {e}"))
        // Said above; the window runs without it.
        .ok()??;
    requests._serving = Some(Arc::new(serving));
    Some(requests)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::ThreadId;
    use mail_ui_model::ask::{Ask as _, Thread};

    fn thread() -> ThreadId {
        ThreadId::from_uuid(uuid::Uuid::from_u128(0x1234))
    }

    #[test]
    fn what_is_asked_from_outside_is_queued_with_its_token_and_nothing_asked_raises_the_window() {
        let (requests, _sender) = Requests::local();
        let mut queue = requests.take().expect("the queue, once");
        requests.hear(Asked {
            uris: vec![Thread(thread()).uri()],
            token: Some("xdg-1".to_owned()),
        });
        assert_eq!(
            queue.try_recv(),
            Some(Open::new(Thread(thread()), ActivationToken::new("xdg-1")))
        );
        requests.hear(Asked {
            uris: Vec::new(),
            token: None,
        });
        assert_eq!(queue.try_recv(), Some(Open::raise()));
    }

    #[test]
    fn a_request_with_no_window_reading_opens_one_and_only_one() {
        let (requests, _sender) = Requests::local();
        let opened = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        requests.open_with({
            let opened = Arc::clone(&opened);
            move || {
                opened.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                true
            }
        });
        let count = || opened.load(std::sync::atomic::Ordering::SeqCst);

        // The launch's first window is on its way: a URL that came with the launch waits for it.
        requests.send(Open::raise());
        assert_eq!(count(), 0, "the first window is coming");
        let mut first = requests.take().expect("the first window takes the queue");
        assert_eq!(first.try_recv(), Some(Open::raise()));

        // While a window reads, a request is its.
        requests.send(Open::new(Thread(thread()), None));
        assert_eq!(count(), 0);
        assert!(requests.take().is_none(), "one window reads it");

        // The window closes and gives the queue back, with what it had not read.
        drop(first);
        requests.send(Open::raise());
        assert_eq!(count(), 1, "the Dock icon opens a window");
        requests.send(Open::raise());
        assert_eq!(count(), 1, "a second click waits for the window on its way");

        let mut again = requests.take().expect("the new window takes the queue");
        assert_eq!(again.try_recv(), Some(Open::new(Thread(thread()), None)));
        assert_eq!(again.try_recv(), Some(Open::raise()));
        assert_eq!(again.try_recv(), Some(Open::raise()));
    }

    #[test]
    fn a_window_that_could_not_open_is_tried_again_at_the_next_request() {
        let (requests, _sender) = Requests::local();
        drop(requests.take());
        let tries = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        requests.open_with({
            let tries = Arc::clone(&tries);
            move || {
                tries.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                false
            }
        });
        requests.send(Open::raise());
        requests.send(Open::raise());
        assert_eq!(tries.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn a_queue_with_no_way_to_open_a_window_keeps_what_it_is_sent() {
        let (requests, _sender) = Requests::local();
        drop(requests.take());
        requests.send(Open::raise());
        let mut later = requests.take().expect("given back");
        assert_eq!(later.try_recv(), Some(Open::raise()));
    }
}
