//! Hearing what the notification server says about our notifications: which one was clicked, and
//! the activation token the server minted for the click.
//!
//! One listener for the whole process, a task with a session-bus connection of its own, instead of
//! one waiter for each notification shown. The server (the shell's, or any that speaks version 1.2 of
//! the specification) emits `ActivationToken(id, token)` and then `ActionInvoked(id, action)`
//! when the bubble is clicked, and `NotificationClosed(id, reason)` when it goes. `notify-rust`
//! does not surface the first, and a window opened without the token may open behind the one in
//! focus, so the token is the reason this is here.
//!
//! What each signal means is [`Held::hear`], a pure function over what was shown; the bus is the
//! seam around it ([`Clicks`]). Bounded by [`REMEMBERED`]: a server that never says closed
//! must not make a week-long watch grow without end, so the oldest notification is forgotten
//! first and a click on it opens nothing.

use futures_util::StreamExt as _;
use mail_logic::notify::{Act, Opens, act_for};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

/// At most this many notifications are remembered for a click at once.
pub const REMEMBERED: usize = 64;

/// What the server said, after the bus has decoded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Signal {
    /// `ActivationToken(id, token)`, sent before the action it belongs to.
    Token { id: u32, token: String },
    /// `ActionInvoked(id, action)`.
    Invoked { id: u32, action: String },
    /// `NotificationClosed(id, reason)`.
    Closed { id: u32 },
}

/// A click on a notification of ours: what to open, and the token to open it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clicked {
    pub opens: Opens,
    /// What was pressed: the banner itself, or one of its buttons.
    pub act: Act,
    pub token: Option<String>,
}

/// The notifications shown and not yet closed, oldest first.
#[derive(Debug, Default)]
pub struct Held {
    order: VecDeque<u32>,
    opens: HashMap<u32, Opens>,
    replies: HashSet<u32>,
    tokens: HashMap<u32, String>,
}

impl Held {
    /// Remember that notification `id` opens `opens` and, when `reply`, offers a Reply button,
    /// forgetting the oldest past [`REMEMBERED`].
    pub fn show(&mut self, id: u32, opens: Opens, reply: bool) {
        if self.opens.insert(id, opens).is_none() {
            self.order.push_back(id);
        }
        if reply {
            self.replies.insert(id);
        } else {
            self.replies.remove(&id);
        }
        while self.order.len() > REMEMBERED {
            if let Some(old) = self.order.pop_front() {
                self.forget(old);
            }
        }
    }

    fn forget(&mut self, id: u32) {
        self.opens.remove(&id);
        self.replies.remove(&id);
        self.tokens.remove(&id);
        self.order.retain(|held| *held != id);
    }

    /// How many are remembered.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// What follows from `signal`: a click when the bubble itself, or a button it offered, was
    /// pressed on a notification of ours. The action `default` is the key a server invokes for a
    /// click on the bubble; any other action is one of the buttons ([`act_for`]) or nothing we
    /// offered, and a close is only forgotten. Ids that are not ours (another program's
    /// notifications pass this bus too) are ignored.
    pub fn hear(&mut self, signal: Signal) -> Option<Clicked> {
        match signal {
            Signal::Token { id, token } => {
                if self.opens.contains_key(&id) {
                    self.tokens.insert(id, token);
                }
                None
            }
            Signal::Invoked { id, action } => {
                let opens = self.opens.get(&id)?.clone();
                let act = act_for(&action, &opens, self.replies.contains(&id))?;
                Some(Clicked {
                    opens,
                    act,
                    token: self.tokens.get(&id).cloned().filter(|t| !t.is_empty()),
                })
            }
            Signal::Closed { id } => {
                self.forget(id);
                None
            }
        }
    }
}

/// The listener's handle: what [`Desktop`](super::desktop::Desktop) tells it about each
/// notification it shows.
#[derive(Debug, Clone, Default)]
pub struct Clicks {
    held: Arc<Mutex<Held>>,
}

impl Clicks {
    /// Remember what notification `id` opens and whether it offers Reply. Called right after the
    /// server answered `Notify`.
    pub fn show(&self, id: u32, opens: Opens, reply: bool) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .show(id, opens, reply);
    }

    /// Feed one signal through the held notifications.
    pub fn hear(&self, signal: Signal) -> Option<Clicked> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hear(signal)
    }

    /// Listen on `connection` for what the server says, on a task of the current runtime, calling
    /// `on_click` for each press. Subscribed by the time this returns, so a notification shown
    /// after it is heard. A bus that refuses the subscription is said once, and no click is heard.
    pub(super) async fn listening(
        connection: &zbus::Connection,
        on_click: impl Fn(Clicked) + Send + 'static,
    ) -> Clicks {
        let clicks = Clicks::default();
        let heard = clicks.clone();
        match bus::signals(connection).await {
            Ok(mut messages) => {
                tokio::spawn(async move {
                    // Ends when the bus goes away.
                    while let Some(message) = messages.next().await {
                        if let Some(click) = message
                            // a message the bus could not read is not a signal
                            .ok()
                            .and_then(|m| bus::decode(&m))
                            .and_then(|signal| heard.hear(signal))
                        {
                            on_click(click);
                        }
                    }
                });
            }
            Err(e) => log::warn!("notification clicks are not heard: {e}"),
        }
        clicks
    }
}

/// The session bus half: match the three signals and decode them.
mod bus {
    use super::Signal;
    use zbus::message::Type;
    use zbus::{Connection, MatchRule, Message, MessageStream};

    const INTERFACE: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    /// The notification server's signals on `connection`, from now on.
    pub(super) async fn signals(connection: &Connection) -> zbus::Result<MessageStream> {
        let rule = MatchRule::builder()
            .msg_type(Type::Signal)
            .interface(INTERFACE)?
            .path(PATH)?
            .build();
        MessageStream::for_match_rule(rule, connection, Some(64)).await
    }

    pub(super) fn decode(message: &Message) -> Option<Signal> {
        let header = message.header();
        let member = header.member()?;
        let body = message.body();
        match member.as_str() {
            "ActivationToken" => {
                // a signal of another shape is not one of ours
                let (id, token): (u32, String) = body.deserialize().ok()?;
                Some(Signal::Token { id, token })
            }
            "ActionInvoked" => {
                // a signal of another shape is not one of ours
                let (id, action): (u32, String) = body.deserialize().ok()?;
                Some(Signal::Invoked { id, action })
            }
            "NotificationClosed" => {
                // a signal of another shape is not one of ours
                let (id, _reason): (u32, u32) = body.deserialize().ok()?;
                Some(Signal::Closed { id })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::ThreadId;

    fn thread(n: u128) -> Opens {
        Opens::Thread(ThreadId::from_uuid(uuid::Uuid::from_u128(n)))
    }

    fn account() -> mail_domain::AccountId {
        mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc))
    }

    fn token(id: u32, token: &str) -> Signal {
        Signal::Token {
            id,
            token: token.to_owned(),
        }
    }

    fn invoked(id: u32, action: &str) -> Signal {
        Signal::Invoked {
            id,
            action: action.to_owned(),
        }
    }

    #[test]
    fn a_click_opens_what_the_notification_was_about_with_the_token_the_server_sent_first() {
        let mut held = Held::default();
        held.show(7, thread(1), false);
        assert_eq!(
            held.hear(token(7, "tok-7")),
            None,
            "a token alone opens nothing"
        );
        assert_eq!(
            held.hear(invoked(7, "default")),
            Some(Clicked {
                opens: thread(1),
                act: Act::Open,
                token: Some("tok-7".to_owned())
            })
        );
    }

    #[test]
    fn a_server_that_sends_no_token_still_opens_the_message() {
        let mut held = Held::default();
        held.show(1, Opens::Inbox(account()), false);
        assert_eq!(
            held.hear(invoked(1, "default")),
            Some(Clicked {
                opens: Opens::Inbox(account()),
                act: Act::Open,
                token: None
            })
        );
        held.show(2, Opens::Inbox(account()), false);
        held.hear(token(2, ""));
        assert_eq!(
            held.hear(invoked(2, "default")),
            Some(Clicked {
                opens: Opens::Inbox(account()),
                act: Act::Open,
                token: None
            })
        );
    }

    #[test]
    fn nothing_but_the_default_action_on_our_own_notification_opens_anything() {
        let mut held = Held::default();
        held.show(3, thread(3), false);
        let cases = [
            ("an action we never offered", invoked(3, "delete")),
            ("a reply that was not offered", invoked(3, "reply")),
            ("another program's notification", invoked(99, "default")),
            ("a close", Signal::Closed { id: 3 }),
            ("a click after the close", invoked(3, "default")),
        ];
        for (name, signal) in cases {
            assert_eq!(held.hear(signal), None, "{name}");
        }
        assert!(held.is_empty(), "the close forgot it");
    }

    #[test]
    fn a_button_on_our_banner_starts_what_it_says_with_the_token_and_only_once_offered() {
        let mut held = Held::default();
        held.show(4, thread(4), true);
        held.show(5, Opens::Inbox(account()), false);
        held.hear(token(4, "tok-4"));
        assert_eq!(
            held.hear(invoked(4, "archive")),
            Some(Clicked {
                opens: thread(4),
                act: Act::Archive,
                token: Some("tok-4".to_owned())
            })
        );
        assert_eq!(
            held.hear(invoked(4, "reply")).map(|c| c.act),
            Some(Act::Reply)
        );
        assert_eq!(
            held.hear(invoked(5, "archive")),
            None,
            "a summary has no conversation to archive"
        );
    }

    #[test]
    fn another_programs_token_is_not_kept() {
        let mut held = Held::default();
        held.hear(token(50, "theirs"));
        assert!(held.tokens.is_empty());
    }

    #[test]
    fn a_server_that_never_says_closed_cannot_grow_the_memory_without_end() {
        let mut held = Held::default();
        for id in 0..(REMEMBERED as u32 + 10) {
            held.show(id, thread(u128::from(id)), false);
            held.hear(token(id, "t"));
        }
        assert_eq!(held.len(), REMEMBERED);
        assert_eq!(
            held.tokens.len(),
            REMEMBERED,
            "the tokens are forgotten with them"
        );
        assert_eq!(held.hear(invoked(0, "default")), None, "the oldest is gone");
        assert!(
            held.hear(invoked(REMEMBERED as u32 + 9, "default"))
                .is_some()
        );
    }
}
