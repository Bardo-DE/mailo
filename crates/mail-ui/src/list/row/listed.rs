//! What a row of the list stands for, and everything about it that is worked out rather than
//! drawn: its lines, its menu, and what a click on it opens. Pure, so each is a table test; the
//! one component that draws every row is [`super::ListRow`].
//!
//! A conversation and a draft are the same row. Each opens with a click — a conversation in the
//! reader, a draft in the composer, a message held for its time on a page that says when it
//! leaves — and each has its menu on a right click, built here from its own state.

use super::runs;
use mail_core::client::compose::Kept;
use mail_core::client::query::{Held, HeldSend};
use mail_domain::{
    Attachments, Draft, DraftId, FollowUp, MessageId, Mute, ReadState, ReplyMarks, ReplyStands,
    Retry, SendState, Snooze, Star, ThreadId, ThreadSummary,
};
use mail_logic::mailbox_filter::pending_snooze;
use mail_ui_kit::comes_back::Due;
use mail_ui_kit::list_search::RowHit;
use mail_ui_kit::menus::{when_in_sentence, when_words};
use mail_ui_kit::row_menu::{self as menu, Pick};
use mail_ui_kit::text::sender;
use mail_ui_kit::view::Source;
use mail_ui_kit::widgets::thread_height::ThreadLines;
use mail_ui_model::copy;
use mail_ui_model::selection::Click;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::prelude::*;

/// One row of the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    Thread(ThreadSummary),
    /// One message, in a place listed a message to a row: the message as a conversation of one
    /// (`mail_core::client::testing::core::single::alone`), under its conversation's id, and which message it is. Its
    /// menu is what that message is offered, and acts on it alone.
    Message(ThreadSummary, MessageId),
    /// A conversation as History lists it: a conversation's row whose time is when it was
    /// opened.
    Opened(ThreadSummary, jiff::Timestamp),
    Draft(Draft),
}

/// What a row draws.
#[derive(Debug, Clone, PartialEq)]
pub struct RowModel {
    pub name: String,
    pub subject: TextLine,
    pub snippet: Option<TextLine>,
    pub time: String,
    /// That time in full, which resting on it says.
    pub stamp: String,
    pub emphasis: bool,
    /// What a press on the row reads as: "Open Offsite plans".
    pub label: String,
    /// How many lines of text it draws, which is what its height is computed from.
    pub lines: ThreadLines,
    /// Where the row's time is when it comes back: why, and what its mark says.
    pub due: Option<(Due, String)>,
    /// What the mark of a conversation back from its snooze says, until it is opened.
    pub back: Option<String>,
}

/// What a row's mark says of a draft.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Drafted {
    #[default]
    Nothing,
    /// A conversation with a reply still being written.
    ReplyWaits,
    /// A conversation whose reply is on its way.
    ReplyLeaving,
    /// A conversation whose reply is held for its time, with what the mark says of it.
    ReplyHeld(String),
    /// A send that failed and needs the person: the draft's row, or the conversation it answers.
    /// With what the mark says of it.
    NotSent(String),
    /// A send that keeps failing and is still tried, likewise.
    Retrying(String),
    /// A draft on its way.
    Leaving,
    /// A draft that is only on this computer, though its account keeps drafts on its server.
    OnlyHere,
}

impl Drafted {
    /// What the row of a conversation says of the reply that stands as `stands`.
    pub fn of_reply(
        stands: ReplyStands,
        now: jiff::Timestamp,
        zone: &jiff::tz::TimeZone,
        clock: mail_logic::when::HourCycle,
    ) -> Drafted {
        match stands {
            ReplyStands::Failed => Drafted::NotSent(copy::aria::NOT_SENT.to_owned()),
            ReplyStands::Written => Drafted::ReplyWaits,
            ReplyStands::Leaving => Drafted::ReplyLeaving,
            ReplyStands::Scheduled { at } => Drafted::ReplyHeld(copy::aria::reply_leaves(
                &when_in_sentence(at, now, zone, clock),
            )),
        }
    }

    /// What a draft's own row says, the draft in `state` and kept as `kept` says. A held one says
    /// when it leaves where its time is, so it has no clock.
    pub fn of_draft(state: &SendState, kept: Option<Kept>) -> Drafted {
        match ReplyStands::of(state) {
            Some(ReplyStands::Failed) => Drafted::NotSent(match state {
                SendState::Failed { retry, reason } => trouble(
                    Some(retry),
                    mail_logic::fetch::said(reason, mail_logic::fetch::REASON_AT_MOST).as_deref(),
                ),
                _ => copy::aria::NOT_SENT.to_owned(),
            }),
            Some(ReplyStands::Leaving) => Drafted::Leaving,
            _ if kept == Some(Kept::Here) => Drafted::OnlyHere,
            _ => Drafted::Nothing,
        }
    }

    /// This, with what the outbox says of a send that has not gone ([`HeldSend`]), which the
    /// draft's state alone does not: why, and that one still tried has failed for a while. A
    /// failure that needs the person wins over one that is tried again, and either over a reply
    /// being written.
    pub fn over(self, held: Option<&HeldSend>) -> Drafted {
        let Some(HeldSend {
            what: Held::Draft { failed, .. },
            why,
            ..
        }) = held
        else {
            return self;
        };
        let words = trouble(failed.as_ref(), why.as_deref());
        match failed {
            Some(retry) if !retry.tries_again() => Drafted::NotSent(words),
            _ if matches!(self, Drafted::NotSent(_)) => self,
            _ => Drafted::Retrying(words),
        }
    }

    /// The mark's words.
    pub fn name(&self) -> Option<&str> {
        match self {
            Drafted::Nothing => None,
            Drafted::ReplyWaits => Some(copy::aria::UNSENT_REPLY),
            Drafted::ReplyLeaving => Some(copy::aria::REPLY_WAITING),
            Drafted::ReplyHeld(words) => Some(words),
            Drafted::NotSent(words) | Drafted::Retrying(words) => Some(words),
            Drafted::Leaving => Some(copy::aria::WAITING_TO_SEND),
            Drafted::OnlyHere => Some(copy::aria::ONLY_HERE),
        }
    }

    /// The row's name, `label`, with what the mark says.
    pub fn named(&self, label: &str) -> String {
        match self.name() {
            None => label.to_owned(),
            Some(mark) => copy::aria::with_mark(label, mark),
        }
    }
}

/// What the mark says of a send that has not gone: "Not sent yet" for one still tried, else
/// what it needs, with `why` after it.
fn trouble(failed: Option<&Retry>, why: Option<&str>) -> String {
    let needs = failed.filter(|retry| !retry.tries_again());
    // Only an attempt made again at once has no words, and that one needs nobody.
    let said = needs
        .and_then(copy::status::send_trouble)
        .unwrap_or(copy::aria::NOT_SENT_YET);
    match why {
        Some(why) => copy::aria::with_reason(said, why),
        None => said.to_owned(),
    }
}

/// A place whose rows' time is when each comes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuePlace {
    Snoozed,
    Waiting,
}

/// Which of those places the list shows: its place lists `source`, unless a search `replaced` it.
pub fn due_place(source: Option<&Source>, replaced: bool) -> Option<DuePlace> {
    match source {
        _ if replaced => None,
        Some(Source::Waiting) => Some(DuePlace::Waiting),
        Some(Source::Mail(filter)) if *filter == pending_snooze() => Some(DuePlace::Snoozed),
        _ => None,
    }
}

/// When `summary` comes back, as its row in `place` says it: a snooze still ahead of `now` in
/// Snoozed, a reminder still waiting in Waiting. Anywhere else, and for a reminder that has come
/// back, `None`.
pub fn due(place: Option<DuePlace>, summary: &ThreadSummary, now: jiff::Timestamp) -> Option<Due> {
    match place? {
        DuePlace::Snoozed => match summary.snooze {
            Snooze::Until(at) if at > now => Some(Due::Snoozed(at)),
            _ => None,
        },
        DuePlace::Waiting => match summary.follow_up {
            FollowUp::Until { at, .. } => Some(Due::Reminder(at)),
            FollowUp::Inactive | FollowUp::Returned { .. } => None,
        },
    }
}

/// What a click on a row opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    /// The conversation, as the click asks: opened, or picked with the others.
    Thread(ThreadId, Click),
    /// One message of the conversation, opened alone: a plain click on a message's own row.
    Message(ThreadId, MessageId),
    /// A Shift-click on a message's own row: the range is of rows, from the anchor row to this
    /// one, and the message says which row it is.
    Range(MessageId),
    /// The draft, in the composer; one held for its time, on its page.
    Draft(DraftId),
}

/// A draft's line under its subject: its first words, after "Sent" once it has left. Where else it
/// stands in its sending is its mark's to say ([`Drafted::of_draft`]).
fn preview(draft: &Draft) -> String {
    let words = mail_domain::message::snippet_of(Some(&draft.text));
    let SendState::Sent { .. } = draft.state else {
        return words;
    };
    if words.is_empty() {
        copy::status::SENT.to_owned()
    } else {
        format!("{} · {words}", copy::status::SENT)
    }
}

impl Listed {
    /// The row's key in the list.
    pub fn key(&self) -> String {
        match self {
            Listed::Thread(summary) | Listed::Opened(summary, _) => summary.id.to_string(),
            Listed::Message(_, message) => message.to_string(),
            Listed::Draft(draft) => draft.id.to_string(),
        }
    }

    /// The subject, or what stands for one.
    pub fn subject(&self) -> String {
        let subject = match self {
            Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
                &summary.subject
            }
            Listed::Draft(draft) => &draft.subject,
        };
        mail_domain::subject_or_none(subject).into_owned()
    }

    /// When a draft is held to leave; `None` for any other row.
    pub fn held(&self) -> Option<jiff::Timestamp> {
        match self {
            Listed::Draft(Draft {
                state: SendState::Scheduled { at },
                ..
            }) => Some(*at),
            _ => None,
        }
    }

    /// How many lines of text the row draws when `snippets` are shown: what its height is
    /// computed from, known without working out the row (`row` agrees with it).
    pub fn lines(&self, snippets: bool) -> ThreadLines {
        match self {
            Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
                lines(snippets && !summary.snippet.is_empty())
            }
            // A draft's row is one height whatever it says: the line is kept when it is empty.
            Listed::Draft(_) => lines(snippets && self.held().is_none()),
        }
    }

    /// The row as drawn at `now` in `zone`, its hours by `clock`: with a search's marks (`hit`), and a line of
    /// snippet when `snippets` are shown. In a place whose rows say when they come back, a
    /// conversation that comes back says that (`place`).
    pub fn row(
        &self,
        hit: Option<&RowHit>,
        place: Option<DuePlace>,
        snippets: bool,
        now: jiff::Timestamp,
        zone: &jiff::tz::TimeZone,
        clock: mail_logic::when::HourCycle,
    ) -> RowModel {
        let subject = self.subject();
        match self {
            Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
                // While a search is active the snippet is cut around its first match, and both
                // lines mark.
                let (subject_marks, snippet, snippet_marks) = match hit {
                    Some(hit) => (&hit.subject[..], &hit.snippet, &hit.snippet_marks[..]),
                    None => (&[][..], &summary.snippet, &[][..]),
                };
                let snippet =
                    (snippets && !snippet.is_empty()).then(|| runs(snippet, snippet_marks));
                let name = sender(summary);
                let at = match self {
                    Listed::Opened(_, opened) => *opened,
                    _ => summary.last_date,
                };
                let due = due(place, summary, now);
                let time = match due {
                    Some(due) => when_words(due.at(), now, zone, clock),
                    None => mail_logic::when::listed(at, now, zone, clock),
                };
                let stamp = mail_logic::when::stamp(
                    due.map_or(at, |due| due.at()),
                    zone,
                    mail_logic::when::Stamp::Full,
                    clock,
                );
                let due = due.map(|due| {
                    let when = when_in_sentence(due.at(), now, zone, clock);
                    (due, due.name(&when))
                });
                let back = mail_logic::snooze::back_since(summary, now).map(|at| {
                    copy::aria::back_from_snooze(&mail_logic::when::listed(at, now, zone, clock))
                });
                let unread = summary.read == ReadState::Unread;
                let starred = summary.star == Star::Starred;
                RowModel {
                    label: copy::aria::row(
                        &name,
                        unread,
                        starred,
                        summary.marks,
                        (summary.mute, &summary.attachments),
                        &subject,
                        &time,
                    ),
                    name,
                    // With none, the words a draft with none says.
                    subject: if summary.subject.trim().is_empty() {
                        TextLine::from(subject)
                    } else {
                        runs(&summary.subject, subject_marks)
                    },
                    lines: lines(snippet.is_some()),
                    snippet,
                    time,
                    stamp,
                    emphasis: unread,
                    due,
                    back,
                }
            }
            Listed::Draft(draft) => {
                // Each by name where there is one, as a message's row names its sender.
                let who = draft
                    .to
                    .iter()
                    .map(|to| to.name.clone().unwrap_or_else(|| to.email.to_string()))
                    .collect::<Vec<_>>()
                    .join(", ");
                // A held one says when it leaves where the time is; any other, when it was last
                // touched, and its first words on the snippet's line.
                let (time, snippet) = match self.held() {
                    Some(at) => (when_words(at, now, zone, clock), None),
                    None => (
                        mail_logic::when::listed(draft.updated, now, zone, clock),
                        snippets.then(|| TextLine::from(preview(draft))),
                    ),
                };
                let name = if who.is_empty() {
                    copy::empty::NO_RECIPIENT.to_owned()
                } else {
                    who
                };
                RowModel {
                    label: copy::aria::row(
                        &name,
                        false,
                        false,
                        ReplyMarks::empty(),
                        // A draft's row draws neither.
                        (Mute::Unmuted, &Attachments::None),
                        &subject,
                        &time,
                    ),
                    name,
                    subject: TextLine::from(subject),
                    lines: lines(snippet.is_some()),
                    snippet,
                    time,
                    stamp: mail_logic::when::stamp(
                        self.held().unwrap_or(draft.updated),
                        zone,
                        mail_logic::when::Stamp::Full,
                        clock,
                    ),
                    emphasis: false,
                    due: None,
                    back: None,
                }
            }
        }
    }

    /// The row's right-click menu at `now`: a conversation's actions, as its state offers them
    /// where `place` is listed ([`mail_ui_kit::bin::filed_shown`]); a draft's Delete Draft, or a
    /// held one's Cancel Sending.
    pub fn menu(
        &self,
        now: jiff::Timestamp,
        place: Option<mail_domain::MailboxRole>,
    ) -> Vec<MenuItem<Pick>> {
        match self {
            Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
                let seen = mail_core::client::conversation::seen_in(place, summary);
                menu::rows(&menu::groups(&seen), &seen, now)
            }
            Listed::Draft(_) => menu::draft_rows(self.held().is_some()),
        }
    }

    /// What `click` on the row opens. A draft is not picked with others: any click opens it. A
    /// message's plain click opens it alone; Ctrl picks its conversation, which is what every
    /// action on the selection reaches, and Shift picks the rows to it.
    pub fn open(&self, click: Click) -> Opens {
        match self {
            Listed::Thread(summary) | Listed::Opened(summary, _) => {
                Opens::Thread(summary.id, click)
            }
            Listed::Message(summary, message) => match click {
                Click::Plain => Opens::Message(summary.id, *message),
                Click::Toggle => Opens::Thread(summary.id, click),
                Click::Range => Opens::Range(*message),
            },
            Listed::Draft(draft) => Opens::Draft(draft.id),
        }
    }
}

fn lines(snippet: bool) -> ThreadLines {
    if snippet {
        ThreadLines::Three
    } else {
        ThreadLines::Two
    }
}
