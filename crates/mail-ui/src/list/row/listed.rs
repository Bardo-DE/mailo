//! What a row of the list stands for, and everything about it that is worked out rather than
//! drawn: its lines, its menu, and what a click on it opens. Pure, so each is a table test; the
//! one component that draws every row is [`super::ListRow`].
//!
//! A conversation and a draft are the same row. Each opens with a click — a conversation in the
//! reader, a draft in the composer, a message held for its time on a page that says when it
//! leaves — and each has its menu on a right click, built here from its own state.

use super::runs;
use mail_domain::{
    Attachments, Draft, DraftId, MessageId, Mute, ReadState, ReplyMarks, SendState, Star, ThreadId,
    ThreadSummary,
};
use mail_ui_kit::list_search::RowHit;
use mail_ui_kit::menus::when_words;
use mail_ui_kit::row_menu::{self as menu, Pick};
use mail_ui_kit::text::sender;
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
    pub emphasis: bool,
    /// What a press on the row reads as: "Open Offsite plans".
    pub label: String,
    /// How many lines of text it draws, which is what its height is computed from.
    pub lines: ThreadLines,
}

/// What a row's mark says of a draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Drafted {
    #[default]
    Nothing,
    /// A conversation with a reply still being written.
    ReplyWaits,
    /// A draft that is only on this computer, though its account keeps drafts on its server.
    OnlyHere,
}

impl Drafted {
    /// The row's name, `label`, with what the mark says.
    pub fn named(self, label: &str) -> String {
        match self {
            Drafted::Nothing => label.to_owned(),
            Drafted::ReplyWaits => copy::aria::with_mark(label, copy::aria::UNSENT_REPLY),
            Drafted::OnlyHere => copy::aria::with_mark(label, copy::aria::ONLY_HERE),
        }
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

/// A draft's line under its subject: its first words, after where it stands in its sending when
/// it is not just a draft.
fn preview(draft: &Draft) -> String {
    let words = mail_domain::message::snippet_of(Some(&draft.text));
    let stands = match draft.state {
        SendState::Editing | SendState::Scheduled { .. } => return words,
        SendState::Queued => copy::status::QUEUED,
        SendState::Sending => copy::status::SENDING,
        SendState::Failed { .. } => copy::status::NOT_SENT,
        SendState::Sent { .. } => copy::status::SENT,
    };
    if words.is_empty() {
        stands.to_owned()
    } else {
        format!("{stands} · {words}")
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
    /// snippet when `snippets` are shown.
    pub fn row(
        &self,
        hit: Option<&RowHit>,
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
                let time = mail_logic::when::listed(at, now, zone, clock);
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
                    emphasis: unread,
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
                    emphasis: false,
                }
            }
        }
    }

    /// The row's right-click menu at `now`: a conversation's actions, as its state offers them;
    /// a draft's Delete Draft, or a held one's Cancel Sending.
    pub fn menu(&self, now: jiff::Timestamp) -> Vec<MenuItem<Pick>> {
        match self {
            Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
                menu::rows(&menu::groups(summary), summary, now)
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
