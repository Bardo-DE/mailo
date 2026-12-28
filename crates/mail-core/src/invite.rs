//! Calendar invitations from the reader's side: what a message invites the user to, answering
//! it, and saving it for a calendar.
//!
//! The mail half of scheduling only. The invitation is read from the message's bytes each time
//! (`mail_domain::mime` finds the calendar part, `mail_domain::pim` reads it); the answer goes to the organiser
//! as an iTIP `REPLY` through the outbox like any other message, from the account the invitation
//! came to and as the identity it named; and what was answered is kept beside the message so
//! the reader can show it. Nothing is answered unless the user asks — an automatic "accepted"
//! would tell every sender that this mailbox reads its mail.

use crate::compose::{committed, identity_of, message_of};
use crate::error::CoreError;
use crate::error::Logged;
use crate::message::MessageError;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::pim::ical::{self, Answering, EventZone};
use mail_domain::pim::{Invite, Kind, Me, When};
use mail_domain::*;
use mail_store::{Reads, Write};

/// What `PRODID` says of a calendar object mailo wrote.
fn product() -> String {
    format!("-//mailo//mailo {}//EN", env!("CARGO_PKG_VERSION"))
}

use mail_domain::invite::Answered;

mod calendar;
mod propose;

pub use calendar::{add, calendars, event_in, event_of, follow_answer, follow_cancellation};
use mail_logic::invite::say_when;
pub use propose::{Proposed, propose};

/// The invitation `raw` carries, as the reader shows it to someone whose addresses are `me`.
///
/// `None` when the message carries no calendar object, or one that is not an invitation to show.
/// Pure: the window may call it on bytes it already holds.
pub fn invite_of(raw: &[u8], me: &[EmailAddress]) -> Option<Invite> {
    let part = mail_domain::mime::calendar_part(raw)?;
    // a calendar part that does not parse is no invitation
    let calendar = ical::parse(&part.text).ok()?;
    mail_domain::pim::summarise(&calendar, me)
}

/// Where a message stands as an invitation, for the reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InviteState {
    /// It carries no invitation.
    NotInvite,
    /// Only its headers are here; whether it invites is known once the body arrives.
    Unknown,
    /// It invites, cancels, answers or publishes an event. `answered` is what the user last
    /// answered it on this machine.
    Shown {
        invite: Box<Invite>,
        answered: Option<InviteAnswer>,
    },
}

/// Where `message` stands, read from its stored raw bytes and the account's identities.
pub async fn state(reads: &mut impl Reads, message: &Message) -> Result<InviteState, CoreError> {
    let Some(bytes) = raw_of(reads, message).await? else {
        return Ok(InviteState::Unknown);
    };
    let me = own(reads, message.account.clone()).await;
    let Some(invite) = invite_of(&bytes, &me) else {
        return Ok(InviteState::NotInvite);
    };
    let answered = mail_store::message::invite_answer(reads, message.id).await?;
    Ok(InviteState::Shown {
        invite: Box::new(invite),
        answered,
    })
}

/// An invitation to the reader that asks for a reply, with what a reply to it needs.
struct Asked {
    original: Message,
    bytes: Vec<u8>,
    calendar: ical::Calendar,
    invite: Invite,
    /// The reader's address the invitation lists.
    address: EmailAddress,
    organiser: Address,
    /// The identity that address belongs to: the one the reply leaves as.
    identity: Identity,
}

/// The invitation in `message`, when it is one the reader can reply to: not a cancellation, an
/// answer, an event the reader organised or is not invited to, or one that names no organiser.
async fn asked(reads: &mut impl Reads, message: MessageId) -> Result<Asked, CoreError> {
    let original = message_of(reads, message).await?;
    let bytes = raw_of(reads, &original)
        .await?
        .ok_or(CoreError::from(MessageError::NotDownloaded))?;
    let part =
        mail_domain::mime::calendar_part(&bytes).ok_or(CoreError::from(InviteError::NoCalendar))?;
    let calendar = ical::parse(&part.text)?;
    let mine = addresses(reads, original.account.clone()).await;
    let me: Vec<EmailAddress> = mine.iter().map(|(_, address)| address.clone()).collect();
    let invite = mail_domain::pim::summarise(&calendar, &me)
        .ok_or(CoreError::from(InviteError::NoInvitation))?;
    match invite.kind {
        Kind::Request(_) => {}
        Kind::Cancelled => return Err(CoreError::from(InviteError::EventCancelled)),
        Kind::Reply => return Err(CoreError::from(InviteError::IsAnAnswer)),
        Kind::Published => return Err(CoreError::from(InviteError::PublishedEvent)),
        Kind::Counter | Kind::Refresh => return Err(CoreError::from(InviteError::NothingToAnswer)),
    }
    let address = match &invite.me {
        Me::Invited { address, .. } => address.clone(),
        Me::Organiser => return Err(CoreError::from(InviteError::YouOrganised)),
        Me::NotListed => return Err(CoreError::from(InviteError::NotInvited)),
    };
    let organiser = invite
        .organiser
        .as_ref()
        .ok_or(CoreError::from(InviteError::NoOrganiser))?;
    let organiser = Address {
        name: organiser.name.clone(),
        // An organiser with no usable address cannot be answered.
        email: organiser.email.clone(),
    };
    let identity_id = mine
        .iter()
        .find(|(_, mail)| *mail == address)
        .map(|(id, _)| *id);
    let identity = identity_of(reads, original.account.clone(), identity_id).await?;
    Ok(Asked {
        original,
        bytes,
        calendar,
        invite,
        address,
        organiser,
        identity,
    })
}

/// Answer the invitation in `message`: queue the iTIP reply to its organiser, and record the
/// answer. Answering again sends a new reply, which supersedes the last, and replaces the record.
///
/// The reply leaves from the account the invitation came to, as the identity whose address the
/// invitation lists — the one the organiser's calendar will match the answer to — through the
/// outbox, so nothing here touches the network; the next sync delivers it.
pub async fn answer(
    write: &mut Write,
    message: MessageId,
    attendance: Attendance,
    comment: Option<&str>,
    now: Timestamp,
) -> Result<Answered, CoreError> {
    let Asked {
        original,
        bytes,
        calendar,
        invite,
        address,
        organiser,
        identity,
    } = asked(write, message).await?;
    let event = calendar
        .main_event()
        .ok_or(CoreError::from(InviteError::NoInvitation))?;
    let comment = comment.map(str::trim).filter(|c| !c.is_empty());
    let calendar_text = ical::reply(
        &calendar,
        event,
        &Answering {
            attendee: &address,
            attendance,
            comment,
            at: now,
            product: &product(),
        },
    )?;

    let title = invite.title.as_deref().unwrap_or("(no title)");
    let subject = format!("{}: {title}", verb(attendance));
    let zone = jiff::tz::TimeZone::system();
    let text = human_text(&invite, &identity.from, attendance, comment, &zone);
    let sent = Itip {
        method: "REPLY",
        subject: &subject,
        text: &text,
        calendar: &calendar_text,
    };
    let rcpt_to = queue(
        write,
        &original,
        &bytes,
        &identity.from,
        &organiser,
        &sent,
        now,
    )
    .await?;
    mail_store::message::answer_invite(
        write,
        &InviteAnswer {
            message,
            attendance,
            sequence: invite.sequence,
            comment: comment.map(str::to_owned),
            answered_at: now,
        },
    )
    .await?;
    Ok(Answered {
        attendance,
        to: rcpt_to,
    })
}

/// A message to an organiser that carries one iTIP object, and what a person reads beside it.
struct Itip<'a> {
    /// `REPLY` or `COUNTER`: the object's `METHOD`, said again on its part.
    method: &'a str,
    subject: &'a str,
    text: &'a str,
    calendar: &'a str,
}

/// Queue `itip` from `from` to `to`, in reply to `original`, and return the envelope recipients.
async fn queue(
    write: &mut Write,
    original: &Message,
    bytes: &[u8],
    from: &Address,
    to: &Address,
    itip: &Itip<'_>,
    now: Timestamp,
) -> Result<Vec<String>, CoreError> {
    let id = DraftId::generate();
    let post = mail_domain::mime::calendar_reply(
        bytes,
        &mail_domain::mime::CalendarReply {
            from,
            to,
            subject: itip.subject,
            text: itip.text,
            calendar: itip.calendar,
            method: itip.method,
            id,
            at: now,
        },
    )?;
    let frozen = mail_store::blob::put(write, &post.message).await?;
    // Named like a draft because the outbox keys a submission by one; no draft row exists, which
    // the drain already treats as "nothing to mark", as for a receipt. A reply that left cannot
    // be taken back by a patch; answering again is how.
    let commit = crate::compose::freeze::unattached(
        original.account.clone(),
        id,
        (&post, frozen),
        now,
        crate::compose::freeze::Ids::generate(),
    );
    match crate::write::commit(write, &commit).await {
        Ok(_) => {}
        Err(crate::write::CommitError::NotQueued) => {
            return Err(CoreError::from(InviteError::NotQueued));
        }
        Err(other) => return Err(committed(other)),
    }
    Ok(post.rcpt_to)
}

/// The calendar object in `message`, as it arrived, for saving as an `.ics` file any calendar
/// can import.
pub async fn export(reads: &mut impl Reads, message: MessageId) -> Result<Vec<u8>, CoreError> {
    let original = message_of(reads, message).await?;
    let bytes = raw_of(reads, &original)
        .await?
        .ok_or(CoreError::from(MessageError::NotDownloaded))?;
    let part =
        mail_domain::mime::calendar_part(&bytes).ok_or(CoreError::from(InviteError::NoCalendar))?;
    let mut text = part.text;
    // The line break before a MIME boundary belongs to the boundary, so a part's last content
    // line arrives without its own; a file ends with one (RFC 5545 §3.1).
    if !text.ends_with('\n') {
        text.push_str("\r\n");
    }
    Ok(text.into_bytes())
}

/// The message's stored raw bytes, or `None` when only its headers are here.
async fn raw_of(reads: &mut impl Reads, message: &Message) -> Result<Option<Vec<u8>>, CoreError> {
    let Some(raw) = message.body.raw() else {
        return Ok(None);
    };
    Ok(Some(crate::read::blob(reads, &raw).await?))
}

/// Every address this account answers to — each identity's own and its reply-to — with the
/// identity it belongs to. An invitation sent to any of them is to the user.
pub async fn addresses(
    reads: &mut impl Reads,
    account: AccountId,
) -> Vec<(IdentityId, EmailAddress)> {
    mail_store::account::identities(reads, &account)
        .await
        .or_log_default("the account's identities could not be read")
        .into_iter()
        .flat_map(|identity| {
            [Some(identity.from), identity.reply_to]
                .into_iter()
                .flatten()
                .map(move |address| (identity.id, address.email))
        })
        .collect()
}

/// The reader's addresses on `account`, every identity's From and Reply-To.
pub async fn own(reads: &mut impl Reads, account: AccountId) -> Vec<EmailAddress> {
    addresses(reads, account)
        .await
        .into_iter()
        .map(|(_, address)| address)
        .collect()
}

/// The part a person reads in the answer: who answered what, when, and their note.
fn human_text(
    invite: &Invite,
    from: &Address,
    attendance: Attendance,
    comment: Option<&str>,
    zone: &jiff::tz::TimeZone,
) -> String {
    let who = from.shown();
    let title = invite.title.as_deref().unwrap_or("(no title)");
    // In the event's own zone, which the organiser named. The name of the person's zone would
    // tell whoever is sent the answer which city they are in, so an event with no zone of its
    // own gets their clock with a bare offset. Twenty-four hours is the reading no one takes
    // for the other half of the day.
    let (shown, named) = match &invite.when {
        When::Timed {
            zone: EventZone::Iana(theirs),
            ..
        } => (theirs.clone(), theirs.iana_name().map(str::to_owned)),
        When::Timed {
            zone: EventZone::Rules { tzid, offset },
            ..
        } => (jiff::tz::TimeZone::fixed(*offset), Some(one_line(tzid))),
        When::Timed {
            zone: EventZone::Utc,
            ..
        }
        | When::Unstated
        | When::AllDay { .. }
        | When::Floating { .. } => (zone.clone(), None),
    };
    let when = say_when(&invite.when, &shown, mail_logic::when::HourCycle::H23);
    let mut out = format!(
        "{who} has {} the invitation to \"{}\".\r\n",
        match attendance {
            Attendance::Accepted => "accepted",
            Attendance::Tentative => "tentatively accepted",
            Attendance::Declined => "declined",
        },
        one_line(title)
    );
    out.push_str(&format!("\r\nWhen: {}", when.yours));
    if let When::Timed { start, .. } = &invite.when {
        let named = named.unwrap_or_else(|| start.to_zoned(shown).strftime("UTC%:z").to_string());
        out.push_str(&format!(" ({named})"));
    }
    out.push_str("\r\n");
    if let Some(comment) = comment {
        out.push_str(&format!("\r\n{}\r\n", comment.replace('\n', "\r\n")));
    }
    out
}

/// The word calendars put before an answer's title.
fn verb(attendance: Attendance) -> &'static str {
    match attendance {
        Attendance::Accepted => "Accepted",
        Attendance::Tentative => "Tentative",
        Attendance::Declined => "Declined",
    }
}

/// A value from a stranger's calendar, cut at its first line break so it cannot draw lines of
/// its own in the terminal.
fn one_line(value: &str) -> String {
    value.chars().take_while(|c| !c.is_control()).collect()
}

/// Why an invitation was not read, answered or kept.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InviteError {
    #[error("that message carries no calendar invitation")]
    NoCalendar,
    #[error("that message carries no invitation to answer")]
    NoInvitation,
    #[error("that event was cancelled; there is nothing to answer")]
    EventCancelled,
    #[error("that message is someone's answer to an invitation, not an invitation")]
    IsAnAnswer,
    /// The event was published to be added to a calendar and asks for no answer.
    #[error("that event was published to be added to a calendar and asks for no answer")]
    PublishedEvent,
    #[error("that message asks for nothing the reader can answer with Accept, Maybe or Decline")]
    NothingToAnswer,
    #[error("that event has no time to put in a calendar")]
    NoTimeToKeep,
    /// An event of that length starting then would end past the last time a calendar holds.
    #[error("the event would end too far in the future; propose an earlier time")]
    EndsTooLate,
    #[error("you organised that event")]
    YouOrganised,
    #[error("none of this account's addresses is among that event's attendees")]
    NotInvited,
    #[error("the invitation names no organiser to answer")]
    NoOrganiser,
    #[error("the answer could not be queued")]
    NotQueued,
}

impl InviteError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<mail_logic::remedy::Remedy> {
        match self {
            InviteError::PublishedEvent => Some(mail_logic::remedy::Remedy::SaveInvitation),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the answer says of an event written `times`, from someone whose clock is Taipei's.
    fn answered(times: &str) -> String {
        let raw = format!(
            "From: ada@example.test\r\nTo: me@example.test\r\nMIME-Version: 1.0\r\n\
             Content-Type: text/calendar; charset=UTF-8; method=REQUEST\r\n\r\n\
             BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\n\
             UID:review@example.test\r\nDTSTAMP:20260920T101500Z\r\n\
             {times}\r\nSUMMARY:Design review\r\n\
             ORGANIZER:mailto:ada@example.test\r\n\
             ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:me@example.test\r\n\
             END:VEVENT\r\nEND:VCALENDAR\r\n"
        );
        let invite = invite_of(raw.as_bytes(), &[]).expect("an invitation");
        let from = Address {
            name: Some("Me".to_owned()),
            email: invite.organiser.clone().expect("an organiser").email,
        };
        let zone = jiff::tz::TimeZone::get("Asia/Taipei").expect("the zone");
        human_text(&invite, &from, Attendance::Accepted, None, &zone)
    }

    /// An answer goes to outsiders: it names the zone the organiser wrote, and never the one the
    /// person answering is in.
    #[test]
    fn an_answer_does_not_name_the_person_s_own_zone() {
        let theirs = answered(
            "DTSTART;TZID=Europe/Paris:20261105T140000\r\n\
             DTEND;TZID=Europe/Paris:20261105T150000",
        );
        assert!(
            theirs.contains("When: Thu 5 Nov 2026, 14:00–15:00 (Europe/Paris)\r\n"),
            "{theirs}"
        );
        let utc = answered("DTSTART:20261105T130000Z\r\nDTEND:20261105T140000Z");
        assert!(
            utc.contains("When: Thu 5 Nov 2026, 21:00–22:00 (UTC+08:00)\r\n"),
            "{utc}"
        );
        assert!(
            !theirs.contains("Taipei") && !utc.contains("Taipei"),
            "{theirs}{utc}"
        );
    }
}
