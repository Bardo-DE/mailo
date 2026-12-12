//! Calendar invitations in the reader: a card at the top of the message that carries one, the
//! three answers, and saving the event for a calendar.
//!
//! Whether a message invites is read from its stored raw bytes, so finding out reads a blob.
//! That is done off the thread that draws, for the messages the reader has open and nowhere
//! else — it is reached from [`draw::Invitation`] only, and a test counts the reads of the app's
//! [`Looks`](mail_core::client::message::Looks) — and the answer is kept per message and body there, like
//! the receipt bar's. A message whose body has not
//! been fetched shows no card: fetching it to find out would be a POP3 `RETR`, which marks it
//! read.
//!
//! What an invitation says and what answering does are [`mail_core::client::invite`]'s, the module
//! `mailo invite` uses, so the window and the command cannot disagree. Opening a message answers
//! nothing: an automatic "accepted" would tell every sender that this mailbox reads its mail, so
//! the only path to [`mail_core::client::invite::answer`] here is a press of Send.

pub mod card;
pub mod draw;

/// The card for an invitation, which Peek draws for a calendar file as well.
pub use card::card_of;
use card::{CHIPS, Calendar, Card, Stand};
pub use draw::Invitation;

use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::message::{Invited, Looks};
use mail_domain::*;
use mail_logic::when::HourCycle;
use std::path::Path;

/// The card for what a message was found to invite to, with times in the reader's zone by
/// their `clock`.
fn card_from(message: MessageId, invited: &Invited, clock: HourCycle) -> Card {
    card_of(
        message,
        &invited.invite,
        invited.answered.as_ref(),
        &jiff::tz::TimeZone::system(),
        clock,
    )
}

/// The card already found for `message` holding `body`, if it has been looked at. `Some(None)`
/// is a message that was looked at and invites to nothing.
pub fn cached(
    looks: &Looks,
    message: MessageId,
    body: Option<BlobHash>,
    clock: HourCycle,
) -> Option<Option<Card>> {
    looks
        .invite_cached(message, body)
        .map(|invited| invited.map(|invited| card_from(message, &invited, clock)))
}

/// [`cached`], else read from the client and remembered. `None` when the message carries no
/// invitation, or only its headers are here. This reads a blob: it runs on a blocking thread,
/// for a message the reader has open, and nowhere else.
pub async fn lookup(
    looks: &Looks,
    client: &Client,
    message: MessageId,
    body: Option<BlobHash>,
    clock: HourCycle,
) -> Option<Card> {
    client
        .looking(looks)
        .invite(message, body)
        .await
        .map(|invited| card_from(message, &invited, clock))
}

/// Answer `message`'s invitation through [`mail_core::client::invite::answer`], and read its card back so
/// the reader shows what the client holds. The window calls it only from Send.
///
/// Returns what the toast says — the first line of the command's answer, which names who the
/// answer goes to; the rest tells a terminal to run `mailo sync`, which the window does itself —
/// and the card as it now stands.
pub async fn answer(
    looks: &Looks,
    client: &Client,
    message: MessageId,
    attendance: Attendance,
    note: Option<&str>,
    now: Timestamp,
    clock: HourCycle,
) -> Result<(String, Option<Card>), String> {
    let answered = client
        .invite()
        .answer(message, attendance, note, now)
        .await
        .map_err(|why| why.to_string())?;
    let said = mail_os::said::invite::said(&answered);
    let card = client
        .looking(looks)
        .invite_again(message)
        .await
        .map(|invited| card_from(message, &invited, clock));
    Ok((toast_text(&said), card))
}

/// Write `message`'s calendar object into `dir` as an `.ics` file named for the event, never
/// over a file already there. Returns what the toast says: where it went.
pub async fn save_ics(
    client: &Client,
    message: MessageId,
    title: &str,
    dir: &Path,
) -> Result<std::path::PathBuf, String> {
    let bytes = client
        .invite()
        .export(message)
        .await
        .map_err(|why| why.to_string())?;
    let stem = match title.trim() {
        "" | "(no title)" => "invitation",
        named => named,
    };
    mail_core::client::attach::write_new(dir, &format!("{stem}.ics"), &bytes).map_err(String::from)
}

/// The first line of `said`, starting with a capital.
fn toast_text(said: &str) -> String {
    let first = said.lines().next().unwrap_or_default().trim();
    let mut chars = first.chars();
    match chars.next() {
        Some(head) => head.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
