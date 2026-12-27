//! What the invitation card says, worked out from the invitation. Pure, so every wording is a
//! table test away, and the time zone is an argument so a test can name one.

use crate::reader::css;
use jiff::tz::TimeZone;
use mail_core::client::invite::{repeats_words, say_when};
use mail_domain::pim::ical::{PartStat, Party};
use mail_domain::pim::{Invite, Kind, Me, Revision, When};
use mail_domain::{Attendance, InviteAnswer, MessageId};

/// How many attendees the card names before folding the rest into "+N".
pub const CHIPS: usize = 6;

/// The word at the card's head, which says what the message asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Invitation,
    Updated,
    Cancelled,
    Answer,
    Event,
    Proposal,
    Refresh,
}

impl Tag {
    pub fn word(self) -> &'static str {
        match self {
            Tag::Invitation => "Invitation",
            Tag::Updated => "Updated",
            Tag::Cancelled => "Cancelled",
            Tag::Answer => "Answer",
            Tag::Event => "Event",
            Tag::Proposal => mail_ui_model::copy::fields::PROPOSAL_TAG,
            Tag::Refresh => mail_ui_model::copy::fields::REFRESH_TAG,
        }
    }

    /// The chip that carries the word: accent for the ordinary ones, a failing status for a
    /// cancellation, neutral for an answer or an event.
    pub fn chip(self) -> ui_components::components::controls::chip::ChipVariant {
        use ui_components::components::controls::chip::ChipVariant;
        match self {
            Tag::Invitation | Tag::Updated => ChipVariant::Accent,
            Tag::Cancelled => ChipVariant::Status(false),
            Tag::Answer | Tag::Event | Tag::Proposal | Tag::Refresh => ChipVariant::Neutral,
        }
    }

    /// The title's class: a cancelled event's is struck through.
    pub fn title_class(self) -> String {
        match self {
            Tag::Cancelled => format!("{} {}", css::inv_title, css::cancelled),
            Tag::Invitation
            | Tag::Event
            | Tag::Updated
            | Tag::Answer
            | Tag::Proposal
            | Tag::Refresh => css::inv_title.to_owned(),
        }
    }
}

/// One attendee, as a chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chip {
    pub name: String,
    /// Their answer, in words.
    pub said: &'static str,
    /// The chip's class, which colours its mark by the answer.
    pub class: &'static str,
}

/// Where the reader stands on answering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stand {
    /// Accept, Maybe and Decline are offered. `before` is an answer given to an earlier
    /// version, or recorded in the invitation, said as a sentence.
    Open { before: Option<String> },
    /// Answered, this version: "You accepted", the note sent with it, and Change answer.
    Answered { said: String, note: Option<String> },
    /// Nothing to answer here, and why when the reader would wonder.
    Closed(Option<&'static str>),
}

/// Everything the card draws for one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub message: MessageId,
    pub tag: Tag,
    pub title: String,
    pub when: String,
    /// When it starts, where that is one moment: what a new time is proposed from.
    pub starts: Option<jiff::Timestamp>,
    /// The organiser's time, when it reads differently.
    pub theirs: Option<String>,
    /// Said when the message is about one occurrence of a repeating event.
    pub occurrence: Option<&'static str>,
    pub repeats: Option<String>,
    pub location: Option<String>,
    pub organiser: Option<String>,
    pub attendees: Vec<Chip>,
    pub description: Option<String>,
    /// On an answer: who answered what, and the note they sent.
    pub summary: Option<String>,
    pub comment: Option<String>,
    pub stand: Stand,
    /// What the card offers to do with the calendar.
    pub calendar: Calendar,
    /// Whether Propose New Time is offered: an invitation to the reader that asks for an answer.
    pub propose: bool,
}

/// What the card offers to do with the calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Calendar {
    /// Nothing: an answer, or a request for the latest version.
    None,
    /// Add to Calendar.
    Add,
    /// Remove from Calendar: the event was cancelled.
    Remove,
}

/// The card for `invite` in `message`, with times in `zone` by `clock`.
pub fn card_of(
    message: MessageId,
    invite: &Invite,
    answered: Option<&InviteAnswer>,
    zone: &TimeZone,
    clock: mail_logic::when::HourCycle,
) -> Card {
    let when = say_when(&invite.when, zone, clock);
    let tag = match invite.kind {
        Kind::Request(Revision::First) => Tag::Invitation,
        Kind::Request(Revision::Update { .. }) => Tag::Updated,
        Kind::Cancelled => Tag::Cancelled,
        Kind::Reply => Tag::Answer,
        Kind::Published => Tag::Event,
        Kind::Counter => Tag::Proposal,
        Kind::Refresh => Tag::Refresh,
    };
    let calendar = match invite.kind {
        Kind::Request(_) | Kind::Published | Kind::Counter => Calendar::Add,
        Kind::Cancelled => Calendar::Remove,
        Kind::Reply | Kind::Refresh => Calendar::None,
    };
    let propose =
        matches!(invite.kind, Kind::Request(_)) && matches!(invite.me, Me::Invited { .. });
    let summary = matches!(invite.kind, Kind::Reply).then(|| reply_summary(invite));
    Card {
        message,
        tag,
        title: invite
            .title
            .as_deref()
            .map(one_line)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or_else(|| "(no title)".to_owned()),
        when: when.yours,
        starts: match &invite.when {
            When::Timed { start, .. } => Some(*start),
            _ => None,
        },
        theirs: when.theirs,
        occurrence: invite
            .recurrence_id
            .is_some()
            .then_some("One occurrence of a series"),
        repeats: invite.repeats.as_ref().map(repeats_words),
        location: invite.location.as_deref().map(one_line),
        organiser: invite.organiser.as_ref().map(name_of),
        attendees: invite
            .attendees
            .iter()
            .map(|attendee| {
                let (said, class) = partstat(
                    own_answer(invite, answered, &attendee.party.email).unwrap_or(attendee.answer),
                );
                Chip {
                    name: name_of(&attendee.party),
                    said,
                    class,
                }
            })
            .collect(),
        description: invite
            .description
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
        summary,
        comment: invite.comment.as_deref().map(one_line),
        stand: stand(invite, answered),
        calendar,
        propose,
    }
}

fn stand(invite: &Invite, answered: Option<&InviteAnswer>) -> Stand {
    match invite.kind {
        Kind::Request(_) => {}
        Kind::Cancelled => return Stand::Closed(None),
        Kind::Reply => return Stand::Closed(None),
        Kind::Counter => return Stand::Closed(Some(mail_ui_model::copy::fields::PROPOSAL_NOTE)),
        Kind::Refresh => return Stand::Closed(Some(mail_ui_model::copy::fields::REFRESH_NOTE)),
        Kind::Published => {
            return Stand::Closed(Some("No answer needed."));
        }
    }
    let recorded = match &invite.me {
        Me::Organiser => {
            return Stand::Closed(Some("You organised this event."));
        }
        Me::NotListed => {
            return Stand::Closed(Some("You’re not listed as an attendee."));
        }
        Me::Invited { answer, .. } => *answer,
    };
    match answered {
        Some(answer) if answer.sequence >= invite.sequence => Stand::Answered {
            said: you(answer.attendance).to_owned(),
            note: answer.comment.clone(),
        },
        Some(answer) => Stand::Open {
            before: Some(format!("{} an earlier version.", you(answer.attendance))),
        },
        None => Stand::Open {
            before: match recorded {
                PartStat::NeedsAction => None,
                other => Some(format!("Your answer on record: {}.", partstat(other).0)),
            },
        },
    }
}

/// "You accepted", and its kin.
fn you(attendance: Attendance) -> &'static str {
    match attendance {
        Attendance::Accepted => "You accepted",
        Attendance::Tentative => "You said maybe",
        Attendance::Declined => "You declined",
    }
}

/// On an answer to the reader's invitation: "Charles accepted".
fn reply_summary(invite: &Invite) -> String {
    let answers: Vec<String> = invite
        .attendees
        .iter()
        .map(|attendee| {
            let verb = match attendee.answer {
                PartStat::Accepted => "accepted",
                PartStat::Declined => "declined",
                PartStat::Tentative => "said maybe",
                PartStat::Delegated => "delegated it",
                PartStat::NeedsAction => "hasn’t answered",
            };
            format!("{} {verb}", name_of(&attendee.party))
        })
        .collect();
    if answers.is_empty() {
        "An answer that names nobody".to_owned()
    } else {
        answers.join(", ")
    }
}

/// What this reader answered, for their own chip: the invitation still carries the PARTSTAT it
/// was sent with, so without this the chip says "not answered" beside "You accepted".
fn own_answer(invite: &Invite, answered: Option<&InviteAnswer>, email: &str) -> Option<PartStat> {
    let Me::Invited { address, .. } = &invite.me else {
        return None;
    };
    let answer = answered.filter(|answer| answer.sequence >= invite.sequence)?;
    address
        .eq_ignore_ascii_case(email)
        .then_some(match answer.attendance {
            Attendance::Accepted => PartStat::Accepted,
            Attendance::Tentative => PartStat::Tentative,
            Attendance::Declined => PartStat::Declined,
        })
}

/// An answer in words, and the class of the chip that carries it.
fn partstat(answer: PartStat) -> (&'static str, &'static str) {
    match answer {
        PartStat::Accepted => ("accepted", css::yes),
        PartStat::Declined => ("declined", css::no),
        PartStat::Tentative => ("maybe", css::maybe),
        PartStat::Delegated => ("delegated", css::waiting),
        PartStat::NeedsAction => ("not answered", css::waiting),
    }
}

fn name_of(party: &Party) -> String {
    party
        .name
        .as_deref()
        .map(one_line)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| party.email.to_string())
}

/// A value from a stranger's calendar, cut at its first control character, so a title cannot
/// break into lines of its own.
fn one_line(value: &str) -> String {
    value.chars().take_while(|c| !c.is_control()).collect()
}
