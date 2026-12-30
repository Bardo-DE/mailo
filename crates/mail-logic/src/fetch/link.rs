//! One account's connection to its server, as a state machine.
//!
//! [`step`] is the whole of it: a state, an event and the time go in, the next state and the
//! effects the caller must perform come out. Nothing here reads a clock or opens a socket, so the
//! backoff rule is a table in the tests rather than something to wait for.

use jiff::{SignedDuration, Timestamp};
use mail_domain::Retry;
use std::time::Duration;

/// The longest a failing account is left alone between attempts.
///
/// Half an hour. Long enough that a server which is down for the afternoon is not asked every
/// five minutes, short enough that mail is not an hour stale once it comes back.
pub const BACKOFF_CEILING: Duration = Duration::from_secs(30 * 60);

/// How long a dropped connection waits before the one retry that is "at once".
///
/// Not zero: a server that has just reset the connection is no likelier to accept the very next
/// packet, and a loop with no wait is a loop that hammers.
pub const RETRY_NOW: Duration = Duration::from_secs(5);

/// The longest one IMAP `IDLE` is held before it is ended and issued again.
///
/// RFC 2177 has a server drop an idle client after thirty minutes, and asks the client to
/// re-issue IDLE within twenty-nine. Twenty-five leaves room for a slow `DONE` and matches the
/// JMAP event stream's hold. It is also the longest a connection a NAT forgot can go unnoticed
/// while it is parked: the exchange that ends it fails, or the pass after it does.
pub const IDLE_REARM: Duration = Duration::from_secs(25 * 60);

/// The longest a pushed account goes without a pass before the link starts one itself.
///
/// A watch ends each IMAP `IDLE` at [`IDLE_REARM`] (a JMAP stream at its hold) and a pass
/// follows, so a pushed account that has not passed in this long has a watch that went quiet
/// without saying so. Push saves polling; it must not also be the only way the account is looked
/// at, or a watch that hangs takes the account with it.
pub const PUSH_SILENCE: Duration = Duration::from_secs(IDLE_REARM.as_secs() + 5 * 60);

/// Where an account's mail fetching stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// No pass has completed yet. Nothing is known about the mailbox.
    Fresh,
    /// A pass is running.
    Syncing {
        /// Whether this is the pass that fills an empty account.
        first: First,
        /// What the pass is doing now.
        step: Step,
        /// How far through that step, when it knows.
        count: Option<Count>,
        /// The resting state to return to if the pass is cancelled.
        after: Box<Link>,
    },
    /// The last pass finished.
    Current {
        /// When it finished.
        at: Timestamp,
        /// Folders it could not update. Empty when everything went through.
        trouble: Vec<Trouble>,
        /// Whether the server tells us about new mail or we have to ask.
        live: Live,
    },
    /// The last pass failed in a way that waiting may fix.
    Waiting {
        /// When to try again.
        until: Timestamp,
        /// What the server did.
        why: Pause,
        /// Passes failed in a row, which sets how long the next wait is.
        failures: u32,
        /// Whether no pass has ever finished, so that the retry is still the first.
        first: First,
    },
    /// The server rejected the credential. Trying again cannot help and costs a failed login.
    NeedsSignIn {
        why: String,
        /// Whether no pass has ever finished.
        first: First,
    },
    /// The desktop's account service no longer lets Mail use the account. Signing in cannot
    /// help, and nothing is tried until the person allows Mail again.
    NeedsAllow {
        why: String,
        /// Whether no pass has ever finished.
        first: First,
    },
    /// Failed for a reason no retry changes.
    Broken {
        why: String,
        /// Whether no pass has ever finished.
        first: First,
    },
}

/// Whether a pass is the one that fills an account that has never been fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum First {
    /// Nothing has been fetched yet, so an empty list means "not yet" rather than "empty".
    Yes,
    /// The account has been fetched before.
    No,
}

/// How an account hears about new mail between passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    /// We ask on a timer.
    Polling,
    /// The server tells us (IMAP IDLE, JMAP push), so there is no timer.
    Pushed,
}

/// What a pass is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Connecting,
    Folders,
    Headers { mailbox: String },
    Flags,
    Bodies,
    Sending,
}

/// Why the server is being left alone for a while.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pause {
    /// The connection could not be made.
    Unreachable,
    /// The server asked to be left alone, and named how long.
    Throttled,
    /// The keyring this computer keeps the sign-in in is locked or does not answer. No server
    /// was asked.
    Keyring,
    /// The server answered that it could not serve us now.
    ServerBusy {
        /// The server's own words for it, when it gave any, fit to show ([`Pause::busy`]).
        said: Option<String>,
    },
}

/// The most of a server's words that is shown, in characters: a line's worth.
const SAID_AT_MOST: usize = 100;

impl Pause {
    /// A server that cannot serve us now and answered `text`, its words as [`said`] shows them.
    pub fn busy(text: &str) -> Pause {
        Pause::ServerBusy {
            said: said(text, SAID_AT_MOST),
        }
    }
}

/// The most of a reason that is shown where there is room for a sentence or two, in characters.
pub const REASON_AT_MOST: usize = 200;

/// A server's or an issuer's `text` as one line fit to show, of at most `at_most` characters;
/// `None` when it says nothing. The words are a stranger's: a leading response code
/// (`[UNAVAILABLE]`) goes, control and direction characters become spaces, and what is past the
/// limit is cut.
pub fn said(text: &str, at_most: usize) -> Option<String> {
    let words = match text.trim_start().strip_prefix('[') {
        Some(coded) => coded.split_once(']').map_or(text, |(_, words)| words),
        None => text,
    };
    let plain: String = words
        .chars()
        .map(|c| {
            if c.is_control() || crate::attach::is_format(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let line = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line.trim_end_matches('.');
    let said = match line.char_indices().nth(at_most) {
        Some((end, _)) => format!("{}\u{2026}", line[..end].trim_end()),
        None => line.to_owned(),
    };
    (!said.is_empty()).then_some(said)
}

/// Progress through a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub done: u32,
    pub of: u32,
}

/// One thing that went wrong in a pass that otherwise ran, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    /// The mailbox it happened in. `None` for a step that belongs to the account, such as the
    /// rules, the outbox or the folder list.
    pub mailbox: Option<String>,
    /// The decision: wait, ask the user to sign in, or give up on it.
    pub retry: Retry,
    /// What a person is told, as it has always been worded (the mailbox path is already in it
    /// where there is one). `None` when the failure is classified but has nothing to add to a
    /// line the same pass already said, such as an outbox that was refused its credential.
    pub why: Option<String>,
}

impl Trouble {
    /// What this says to a person, when the pass worded none: a classified failure has nothing to
    /// add to a line the same pass already said, but the link keeps one per folder.
    pub fn said(&self) -> String {
        match (&self.why, &self.retry) {
            (Some(why), _) => why.clone(),
            (None, Retry::NeedsReauth) => "The sign-in was refused".to_owned(),
            (None, Retry::NeedsGrant) => "The account needs you to sign in again".to_owned(),
            (None, Retry::After(_)) => "The server asked to wait".to_owned(),
            (None, Retry::Now) => "The connection dropped".to_owned(),
            (None, Retry::Fatal | Retry::Unanswered) => "The server will not do this".to_owned(),
        }
    }

    /// This, with the words a person is told always said: how the link keeps it.
    pub fn worded(self) -> Self {
        Self {
            why: Some(self.said()),
            ..self
        }
    }
}

/// What asked for a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    /// The timer.
    Poll,
    /// The server said something changed.
    Push,
    /// A person pressed sync.
    Manual,
    /// Something here waits for a pass: a message whose time to be sent came, contacts turned on.
    Due,
}

/// Something that happened to the link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Start(Trigger),
    Stepped(Step, Option<Count>),
    Finished {
        trouble: Vec<Trouble>,
    },
    Failed {
        retry: Retry,
        why: String,
        pause: Pause,
    },
    Cancel,
    /// The wake the link asked for has come.
    Tick,
    /// The credential was replaced.
    SignedIn,
    /// The account started or stopped being pushed to.
    Live(Live),
}

/// What the caller must do after a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    RunPass,
    CancelPass,
    /// Send [`Event::Tick`] at this time.
    WakeAt(Timestamp),
}

impl Link {
    /// Whether a pass begun from here is the one that fills an account that has never been
    /// fetched: true from the start until some pass finishes, however many fail on the way.
    pub fn first(&self) -> First {
        match self {
            Link::Fresh => First::Yes,
            Link::Current { .. } => First::No,
            Link::Syncing { first, .. }
            | Link::Waiting { first, .. }
            | Link::NeedsSignIn { first, .. }
            | Link::NeedsAllow { first, .. }
            | Link::Broken { first, .. } => *first,
        }
    }

    /// Why the account is stopped until a person does something, in the server's words and fit to
    /// show; `None` for one that is running or waiting, or was given no reason.
    pub fn reason(&self) -> Option<String> {
        match self.resting() {
            Link::NeedsSignIn { why, .. }
            | Link::NeedsAllow { why, .. }
            | Link::Broken { why, .. } => said(why, REASON_AT_MOST),
            _ => None,
        }
    }

    /// Whether this link shows a pass that finished after an account was signed in, its link
    /// then being `then`. Until one has, a sign-in is not known to have worked.
    pub fn passed_since(&self, then: &Link) -> bool {
        match (self, then.resting()) {
            (Link::Current { at, .. }, Link::Current { at: before, .. }) => at != before,
            (Link::Current { .. }, _) => true,
            _ => false,
        }
    }

    /// Whether a pass is running.
    pub fn is_busy(&self) -> bool {
        matches!(self, Link::Syncing { .. })
    }

    /// The state this link is at rest in: itself, or what a running pass will fall back to.
    pub fn resting(&self) -> &Link {
        match self {
            Link::Syncing { after, .. } => after.resting(),
            other => other,
        }
    }
}

/// How long to wait after `failures` failed passes in a row: the poll interval `every`,
/// doubled each time, up to [`BACKOFF_CEILING`].
pub fn backoff(failures: u32, every: Duration) -> Duration {
    mail_domain::retry::backoff(failures, every, BACKOFF_CEILING)
}

/// What `event` does to `link` at `now`, given the poll interval `every`.
///
/// Pairs not in the table do nothing: the same state and no effects.
pub fn step(link: &Link, event: Event, now: Timestamp, every: Duration) -> (Link, Vec<Effect>) {
    match (link, event) {
        (Link::Syncing { .. }, event) => running(link, event, now, every),
        (Link::Fresh | Link::Current { .. } | Link::Waiting { .. }, Event::Start(_)) => begin(link),
        (Link::Broken { .. }, Event::Start(Trigger::Manual | Trigger::Due)) => begin(link),
        (Link::Current { at, live, .. }, Event::Tick)
            if now >= later(*at, between(*live, every)) =>
        {
            begin(link)
        }
        (Link::Waiting { until, .. }, Event::Tick) if now >= *until => begin(link),
        // A new credential is worth a try for one that was given up on too: what it lacked may be
        // a permission this sign-in has granted.
        (
            Link::NeedsSignIn { .. } | Link::NeedsAllow { .. } | Link::Broken { .. },
            Event::SignedIn,
        ) => begin(link),
        (Link::Current { at, trouble, live }, Event::Live(now_live)) if *live != now_live => {
            let current = Link::Current {
                at: *at,
                trouble: trouble.clone(),
                live: now_live,
            };
            // The timer follows how the account is kept up: the interval when polled, the
            // silence a watch may keep when pushed. Nothing else would wake the link.
            let wake = later(*at, between(now_live, every)).max(now);
            (current, vec![Effect::WakeAt(wake)])
        }
        _ => unchanged(link),
    }
}

fn unchanged(link: &Link) -> (Link, Vec<Effect>) {
    (link.clone(), vec![])
}

/// A pass starts from `from`, which is what a cancel returns to.
fn begin(from: &Link) -> (Link, Vec<Effect>) {
    let syncing = Link::Syncing {
        first: from.first(),
        step: Step::Connecting,
        count: None,
        after: Box::new(from.clone()),
    };
    (syncing, vec![Effect::RunPass])
}

/// What an event does to a running pass.
fn running(link: &Link, event: Event, now: Timestamp, every: Duration) -> (Link, Vec<Effect>) {
    let Link::Syncing { first, after, .. } = link else {
        return unchanged(link);
    };
    match event {
        Event::Stepped(step, count) => {
            let moved = Link::Syncing {
                first: *first,
                step,
                count,
                after: after.clone(),
            };
            (moved, vec![])
        }
        Event::Finished { trouble } => {
            let live = live_of(after);
            (
                Link::Current {
                    at: now,
                    trouble,
                    live,
                },
                vec![Effect::WakeAt(later(now, between(live, every)))],
            )
        }
        Event::Failed { retry, why, pause } => failed(*first, after, retry, why, pause, now, every),
        Event::Cancel => ((**after).clone(), vec![Effect::CancelPass]),
        Event::Live(live) => {
            // Remembered for when the pass finishes, which is when it matters.
            let (rested, _) = step(after, Event::Live(live), now, every);
            let Link::Syncing { step, count, .. } = link else {
                return unchanged(link);
            };
            let kept = Link::Syncing {
                first: *first,
                step: step.clone(),
                count: *count,
                after: Box::new(rested),
            };
            (kept, vec![])
        }
        Event::Start(_) | Event::Tick | Event::SignedIn => unchanged(link),
    }
}

/// A pass failed. `after` is where it began, which holds the failures so far.
fn failed(
    first: First,
    after: &Link,
    retry: Retry,
    why: String,
    pause: Pause,
    now: Timestamp,
    every: Duration,
) -> (Link, Vec<Effect>) {
    let failures = match after {
        Link::Waiting { failures, .. } => failures.saturating_add(1),
        _ => 1,
    };
    // The wait is the server's to choose when it slows us down: capping it would turn "wait an
    // hour" into knocking twice inside it, and a rate limit is the refusal where knocking early
    // lengthens the lockout.
    let ceiling = match pause {
        Pause::Throttled => Duration::MAX,
        Pause::Unreachable | Pause::Keyring | Pause::ServerBusy { .. } => BACKOFF_CEILING,
    };
    let wait = |wait: Duration| {
        let until = later(now, wait);
        (
            Link::Waiting {
                until,
                why: pause,
                failures,
                first,
            },
            vec![Effect::WakeAt(until)],
        )
    };
    match retry {
        // The first failure is most likely a dropped connection, worth a quick second try. One
        // that fails again is a server or a network that is not coming back in seconds, and
        // knocking every few seconds for as long as that lasts is a load on it and on this
        // machine for nothing.
        Retry::Now if failures < 2 => wait(RETRY_NOW),
        Retry::Now => wait(backoff(failures, every).max(RETRY_NOW)),
        Retry::After(named) => wait(named.max(backoff(failures, every)).min(ceiling)),
        Retry::NeedsReauth => (Link::NeedsSignIn { why, first }, vec![]),
        Retry::NeedsGrant => (Link::NeedsAllow { why, first }, vec![]),
        Retry::Fatal | Retry::Unanswered => (Link::Broken { why, first }, vec![]),
    }
}

/// The longest a current link rests before it starts a pass itself: the poll interval, or for a
/// pushed account the [`PUSH_SILENCE`] its watch should never reach.
fn between(live: Live, every: Duration) -> Duration {
    match live {
        Live::Polling => every,
        Live::Pushed => PUSH_SILENCE,
    }
}

/// How the account was being told about mail before the running pass began.
fn live_of(after: &Link) -> Live {
    match after {
        Link::Current { live, .. } => *live,
        _ => Live::Polling,
    }
}

/// `now` plus `wait`, saturating at the end of time rather than panicking on a huge wait.
fn later(now: Timestamp, wait: Duration) -> Timestamp {
    SignedDuration::try_from(wait)
        // A wait too long to be a time delta is the end of time, as the overflow below is.
        .ok()
        // A sum past the last instant is the end of time.
        .and_then(|delta| now.checked_add(delta).ok())
        .unwrap_or(Timestamp::MAX)
}

#[cfg(test)]
mod tests;
