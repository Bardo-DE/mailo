//! The outbox pill: "Sending in 5 s · Undo", then the send's own state, with a ring.
//!
//! What it says is [`face`], a function of the send, the stored `SendState` and the time, so the
//! three `Retry` faces are a table in the tests rather than something to catch on screen.

use crate::compose::css;
use mail_ui_kit::widgets::send_mood::SendMood;
use mail_ui_kit::widgets::send_pill::{PillAction, SendPill as Pill};
use ui_components::motion::detail::operation::{Operation, PendingToken};
use ui_components::prelude::*;

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::schedule::Schedule;
use mail_domain::{Retry, SendState};
use mail_ui_model::copy;
use mail_ui_model::settings::WhileQuit;

use super::desk::{Desk, Outgoing, take_back_said};
use super::page::When;
use mail_ui_kit::fetching::delegate::Delegate;
use mail_ui_kit::menus::when_in_sentence;
use mail_ui_kit::view::Shell;

/// How long "Sent" stays before the pill leaves.
const SENT_STAYS: jiff::SignedDuration = jiff::SignedDuration::from_secs(2);

/// The ring beside the words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ring {
    /// Draining over the grace period.
    Countdown,
    /// Waiting on the outbox.
    Spin,
    /// Done.
    Full,
    /// Stopped where it failed: a warning mark, no ring.
    Still,
}

/// Which of the retry faces the pill wears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Calm,
    /// `Retry::After`: it will try again by itself.
    Nudge,
    /// `Retry::NeedsReauth`: the account has to be signed in again.
    Shake,
    /// `Retry::Fatal`: it will not go. `Retry::Unanswered`: it may have gone, and is not tried
    /// again.
    Fatal,
}

/// What the pill's button offers, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// Take back a send in its grace period, or one waiting in the outbox.
    Undo,
    /// Take back a send held for later. The same act as Undo, named for a send hours away.
    Cancel,
    Nothing,
}

/// What the pill shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Face {
    pub text: String,
    pub ring: Ring,
    pub mood: Mood,
    pub offer: Offer,
}

/// The pill for `out`, given what the client says about it now. `None`: the pill is gone.
pub fn face(
    out: &Outgoing,
    state: Option<&SendState>,
    now: Timestamp,
    zone: &TimeZone,
    clock: mail_logic::when::HourCycle,
) -> Option<Face> {
    let calm = |text: String, ring, offer| Face {
        text,
        ring,
        mood: Mood::Calm,
        offer,
    };
    if now < out.due && out.when == When::Now && matches!(state, Some(SendState::Queued)) {
        let left = i64::try_from(out.due.duration_since(now).as_millis())
            .unwrap_or(i64::MAX)
            .max(0);
        let seconds = (left + 999) / 1000;
        return Some(calm(
            format!("Sending in {seconds} s"),
            Ring::Countdown,
            Offer::Undo,
        ));
    }
    let failed = |text: String, mood| Face {
        text,
        ring: Ring::Still,
        mood,
        offer: Offer::Nothing,
    };
    match state? {
        SendState::Editing => None,
        SendState::Queued => Some(calm(
            "Waiting in the outbox".to_owned(),
            Ring::Spin,
            Offer::Undo,
        )),
        SendState::Scheduled { at } => Some(calm(
            format!("Scheduled for {}", when_in_sentence(*at, now, zone, clock)),
            Ring::Full,
            Offer::Cancel,
        )),
        SendState::Sending => Some(calm("Sending…".to_owned(), Ring::Spin, Offer::Nothing)),
        SendState::Sent { at, .. } => (now.duration_since(*at) < SENT_STAYS)
            .then(|| calm("Sent".to_owned(), Ring::Full, Offer::Nothing)),
        SendState::Failed { retry, reason } => {
            let face = match not_sent(retry, reason) {
                Some((text, mood)) => failed(text, mood),
                None => calm("Trying again…".to_owned(), Ring::Spin, Offer::Nothing),
            };
            // Unless it failed for good it is still in the outbox, and can be taken back.
            let offer = if state?.in_outbox() {
                Offer::Cancel
            } else {
                Offer::Nothing
            };
            Some(Face { offer, ..face })
        }
    }
}

/// The tip on a send that stands at `state`: that mailo has to be open when it is due, for a send
/// held for later that nothing would carry once mailo is quit. No account schedules on its server,
/// so every held send waits for a mailo here. `login` is "Check for mail when quit" where the
/// window has a login item to keep it, `None` where it has none, and there a running `mailo
/// watch` (`watched`) is what carries it.
fn note(state: &SendState, login: Option<WhileQuit>, watched: bool) -> Option<&'static str> {
    let carried = match login {
        Some(wanted) => wanted == WhileQuit::On,
        None => watched,
    };
    (matches!(state, SendState::Scheduled { .. }) && !carried)
        .then_some(copy::status::SENDS_WHILE_OPEN)
}

/// Whether the pill has no more to say of a send that stands at `state`: "Sent" has been up its
/// while, it was taken back, or the draft that did not go and is not tried again is `open`, and its
/// page says why.
fn over(state: &SendState, open: bool, now: Timestamp) -> bool {
    match state {
        SendState::Sent { at, .. } => now.duration_since(*at) >= SENT_STAYS,
        SendState::Failed { .. } => open && state.not_sent(),
        SendState::Editing => true,
        SendState::Queued | SendState::Scheduled { .. } | SendState::Sending => false,
    }
}

/// What a send that did not go says, on the pill and over the draft when it is opened. `None`
/// for one being tried again now.
pub(super) fn not_sent(retry: &Retry, reason: &str) -> Option<(String, Mood)> {
    Some(match retry {
        Retry::Now => return None,
        Retry::After(_) => ("Not sent yet · will try again".to_owned(), Mood::Nudge),
        Retry::NeedsReauth | Retry::NeedsGrant => (
            "Not sent · sign in to the account again".to_owned(),
            Mood::Shake,
        ),
        Retry::Fatal => (format!("Not sent: {reason}"), Mood::Fatal),
        Retry::Unanswered => (copy::status::MAY_BE_SENT.to_owned(), Mood::Fatal),
    })
}

impl Face {
    /// How much of the grace period has gone, for the UI kit's ring, which shows what is left. `due` is
    /// when the grace period ends, which a countdown drains towards from `grace` before it. Every
    /// other face has nothing gone.
    fn gone(&self, due: Timestamp, grace: jiff::SignedDuration, now: Timestamp) -> Fraction {
        match self.ring {
            Ring::Countdown => {
                let millis = |span: jiff::SignedDuration| {
                    i64::try_from(span.as_millis()).unwrap_or(i64::MAX)
                };
                let grace = millis(grace).max(1);
                let left = millis(due.duration_since(now)).clamp(0, grace);
                let share = (grace - left) * 1000 / grace;
                Fraction(u16::try_from(share).unwrap_or(1000))
            }
            Ring::Spin | Ring::Full | Ring::Still => Fraction(0),
        }
    }
}

impl Mood {
    /// the UI kit's pill knows two: calm, and danger. A send that will retry by itself is calm; one
    /// that needs the person, or will never go, is danger.
    fn to_kit(self) -> SendMood {
        match self {
            Mood::Calm | Mood::Nudge => SendMood::Calm,
            Mood::Shake | Mood::Fatal => SendMood::Fatal,
        }
    }
}

impl Offer {
    fn to_kit(self) -> PillAction {
        match self {
            Offer::Undo => PillAction::Undo,
            Offer::Cancel => PillAction::Cancel,
            Offer::Nothing => PillAction::Nothing,
        }
    }
}

/// The pill at the bottom right of the window, where the toast is said too: the toast stands over
/// it while both are up.
#[component]
pub fn SendPill(shell: Signal<Shell>) -> Element {
    let Some(desk) = try_use_context::<Desk>() else {
        return rsx! {};
    };
    let token = use_hook(PendingToken::start);
    let mut tick = use_signal(|| 0u64);
    // The client asks for the pass that carries it once it is due (`mail_core::client::fetch`); the
    // pill only says where it is.
    use_future(move || async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if desk.outbox.peek().is_some() {
                tick += 1;
            }
        }
    });
    let _ = tick();
    // Where the send stands, read again with each tick and each move of the store.
    // Whose it is comes with it: one read for the send before says nothing of this one.
    let read = use_resource(move || {
        let _ = tick();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::OUTBOX);
        let draft = desk.outbox.read().as_ref().map(|out| out.draft);
        let client = mail_ui_kit::live::client();
        async move {
            client
                .stored()
                .draft(draft?)
                .await
                // A draft the client cannot read has no state to say.
                .ok()
                .map(|draft| (draft.id, draft.state))
        }
    });
    let state_of = move |draft: mail_domain::DraftId| {
        read.read()
            .clone()
            .flatten()
            .and_then(|(read, state)| (read == draft).then_some(state))
    };
    use_effect(move || {
        let _ = tick();
        let mut outbox = desk.outbox;
        let draft = outbox.read().as_ref().map(|out| out.draft);
        let open = draft.is_some() && shell.read().composing == draft;
        if draft
            .and_then(state_of)
            .is_some_and(|state| over(&state, open, Timestamp::now()))
        {
            outbox.set(None);
        }
    });
    let Some(out) = desk.outbox.read().clone() else {
        return rsx! {};
    };
    let state = state_of(out.draft);
    let now = Timestamp::now();
    let Some(face) = face(
        &out,
        state.as_ref(),
        now,
        &jiff::tz::TimeZone::system(),
        mail_ui_kit::clock::hours(),
    ) else {
        return rsx! {};
    };
    let progress = face.gone(out.due, out.grace, now);
    let operation = match state {
        Some(SendState::Sent { .. }) => Operation::Idle,
        _ => Operation::Running(token),
    };
    let draft = out.draft;
    let login = try_consume_context::<mail_os::login_item::LoginItems>()
        .map(|_| mail_ui_kit::prefs::current().sync.while_quit);
    let watched =
        try_consume_context::<Delegate>().is_some_and(|delegate| (delegate.0)() == Schedule::Watch);
    let note = state
        .as_ref()
        .and_then(|state| note(state, login, watched))
        .map(str::to_owned);
    rsx! {
        div { class: css::send_at,
            Pill {
                note,
                text: face.text,
                progress,
                operation,
                mood: face.mood.to_kit(),
                action: face.offer.to_kit(),
                refusal: out.refused,
                stopped: face.ring == Ring::Still,
                onopen: move |()| {
                    // The desk's task: the pill, and this view with it, goes at once.
                    desk.spawn(super::desk::reopen(desk, shell, draft));
                    let mut outbox = desk.outbox;
                    outbox.set(None);
                },
                ondismiss: move |()| {
                    let mut outbox = desk.outbox;
                    outbox.set(None);
                },
                onundo: move |()| {
                    spawn(async move {
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "refused, it is said on the pill and in the toast; nothing else to do here"
                        )]
                        let _ = take_back_said(desk, shell, draft).await;
                    });
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_send_says_mailo_must_be_open_only_when_nothing_else_would_carry_it() {
        let held = SendState::Scheduled {
            at: Timestamp::from_second(1_000).unwrap(),
        };
        let says = Some(copy::status::SENDS_WHILE_OPEN);
        // (state, the login item's switch where there is one, a watch running, what is said)
        let cases = [
            (held.clone(), Some(WhileQuit::Off), false, says),
            // On macOS the watch running is the app's own, which quitting ends.
            (held.clone(), Some(WhileQuit::Off), true, says),
            (held.clone(), Some(WhileQuit::On), false, None),
            (held.clone(), None, false, says),
            (held, None, true, None),
            (SendState::Queued, Some(WhileQuit::Off), false, None),
        ];
        for (state, login, watched, want) in cases {
            assert_eq!(
                note(&state, login, watched),
                want,
                "{state:?} {login:?} {watched}"
            );
        }
    }

    #[test]
    fn the_pill_lets_go_of_a_send_only_when_it_has_no_more_to_say() {
        let now = Timestamp::from_second(1_000).unwrap();
        let sent = |ago: i64| SendState::Sent {
            at: now - jiff::SignedDuration::from_secs(ago),
            message: None,
        };
        let failed = |retry: Retry| SendState::Failed {
            reason: "refused".to_owned(),
            retry,
        };
        let later = Retry::After(std::time::Duration::from_secs(5));
        // (state, over with its draft closed, and with it open)
        let cases = [
            (SendState::Queued, false, false),
            (SendState::Scheduled { at: now }, false, false),
            (SendState::Sending, false, false),
            (sent(1), false, false),
            (sent(2), true, true),
            // Taken back, here or in another window.
            (SendState::Editing, true, true),
            // Still to leave by itself.
            (failed(Retry::Now), false, false),
            (failed(later), false, false),
            // The person's to mend: said here until its page says it.
            (failed(Retry::NeedsReauth), false, true),
            (failed(Retry::NeedsGrant), false, true),
            (failed(Retry::Fatal), false, true),
            (failed(Retry::Unanswered), false, true),
        ];
        for (state, closed, open) in cases {
            assert_eq!(over(&state, false, now), closed, "{state:?}, closed");
            assert_eq!(over(&state, true, now), open, "{state:?}, open");
        }
    }
}
