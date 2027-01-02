//! Toasts and notices: what the window says once, after something happened.
//!
//! Case: One short sentence, sentence case ("Moved to Trash"). What was done has no full stop; what
//! was not opens with "Couldn’t" and ends with one.

use super::because;
use mail_domain::{FollowUp, GraphReach, Membership, Mute, Op, Pin, ReadState, Snooze, Star};
use mail_logic::when::{HourCycle, Stamp, stamp};

/// A message's one-time code, put on the clipboard by Copy Code.
pub const CODE_COPIED: &str = "Code copied";
/// A person's address, put on the clipboard by Copy Address.
pub const ADDRESS_COPIED: &str = "Address copied";

// A folder change, done.
pub fn folder_made(name: &str) -> String {
    format!("Folder “{name}” made")
}

pub fn folder_renamed(from: &str, to: &str) -> String {
    format!("“{from}” renamed to “{to}”")
}

pub fn folder_deleted(name: &str) -> String {
    format!("Folder “{name}” deleted")
}

pub fn folder_deleted_with_mail(name: &str) -> String {
    format!("Folder “{name}” deleted with its mail")
}

pub fn following(name: &str) -> String {
    format!("Following “{name}”")
}

pub fn stopped_following(name: &str) -> String {
    format!("Stopped following “{name}”")
}

/// The clipboard would not take what was copied.
pub const NOT_COPIED: &str = "Couldn\u{2019}t copy that.";
/// A link pressed, and no browser opened it.
pub const LINK_NOT_OPENED: &str = "Couldn\u{2019}t open the link in your browser.";
/// Mail dropped on, or sent to, a folder of an account it is not in.
pub const FOLDER_ELSEWHERE: &str = "Couldn’t move that. The folder is in another account.";

/// A choice shown now that the settings file did not take: it is gone when mailo is opened again.
pub fn not_remembered(why: &str) -> String {
    because("Couldn’t remember that choice", why)
}

/// What is written in a message could not be stored. It is still in the window.
pub fn draft_not_saved(why: &str) -> String {
    because("Couldn’t save your draft", why)
}

/// A window that would not open: `what` is the window, as a person names it. Why goes to the
/// log; the toast says only what did not happen.
pub fn would_not_open(what: &str) -> String {
    format!("Couldn\u{2019}t open {what}.")
}
/// The window `would_not_open` names for a conversation's own window.
pub const A_NEW_WINDOW: &str = "a new window";

/// An account that came while the window was open, added in the Add Account window or by
/// `mailo account add`.
pub fn account_added(address: &str) -> String {
    format!("Added {address}")
}

/// A forward's original message taken off it: the toast that offers it back.
pub const ORIGINAL_LEFT_OUT: &str = "Original message left out";

/// Delete Draft, done: the toast that offers it back.
pub const DRAFT_DELETED: &str = "Draft deleted";

/// Cancel Sending, done: the message is a draft again.
pub const SENDING_CANCELLED: &str = "Sending cancelled";

/// A file saved: the folder it went to, by its name.
pub fn saved_to(path: &std::path::Path) -> String {
    let folder = path.parent().and_then(std::path::Path::file_name);
    match folder.and_then(std::ffi::OsStr::to_str) {
        Some(folder) => format!("Saved to {folder}"),
        None => "Saved".to_owned(),
    }
}

/// Save All, done: how many attachments were written, and the folder's name.
pub fn saved_all(count: usize, folder: &str) -> String {
    match count {
        1 => format!("Saved 1 attachment to {folder}"),
        n => format!("Saved {n} attachments to {folder}"),
    }
}

/// A sign-in that was made, to an account Microsoft then refused what it uses `reach` for: why,
/// in its words.
pub fn mail_refused(address: &str, reach: GraphReach, why: &str) -> String {
    let what = match reach {
        GraphReach::ReadAndSend => "mail access",
        GraphReach::Send => "sending",
    };
    because(
        &format!("Signed in to {address}, but Microsoft refused {what}"),
        why,
    )
}

// An account moved to Microsoft Graph, or not.
pub fn graph_signed_in(name: &str) -> String {
    format!("{name} now uses Microsoft Graph")
}

pub fn graph_waits(name: &str) -> String {
    format!("{name} will use Microsoft Graph once you sign in")
}

pub fn graph_refused(name: &str, why: &str) -> String {
    because(&format!("Couldn’t switch {name} to Microsoft Graph"), why)
}

// A program or script asked to open: shown in its folder instead.
pub fn shown_not_run(name: &str) -> String {
    format!("Couldn’t open “{name}”. It’s a program, so it’s shown in its folder.")
}

// Settings › Vacation Reply, kept.
pub const VACATION_OFF: &str = "Vacation reply off";
/// The reply kept: its subject, and when it runs ([`super::status::vacation::runs`]).
pub fn vacation_saved(subject: &str, runs: &str) -> String {
    format!("Saved: “{subject}”, {runs}")
}

/// Remove from History, done: its Undo puts it back.
pub const REMOVED_FROM_HISTORY: &str = "Removed from History";
/// Clear History, done.
pub const HISTORY_CLEARED: &str = "History cleared";

/// Move To…, done: the folder, and the one it is in now; `None` at the top level.
pub fn folder_moved(name: &str, under: Option<&str>) -> String {
    match under {
        Some(under) => format!("Moved “{name}” to “{under}”"),
        None => format!("Moved “{name}” to the top level"),
    }
}

/// Delete View, done: its Undo puts it back.
pub fn view_deleted(name: &str) -> String {
    format!("View “{name}” deleted")
}

/// Delete Signature, done: its Undo puts it back.
pub fn template_saved(name: &str) -> String {
    format!("Template “{name}” saved")
}

pub fn signature_deleted(name: &str) -> String {
    format!("Signature “{name}” deleted")
}

/// Block Sender, done: what happens to the sender's mail from now on.
pub fn blocked(email: &str) -> String {
    format!("Mail from {email} now goes to Spam")
}

/// Block Sender, refused.
pub fn not_blocked(email: &str, why: &str) -> String {
    because(&format!("Couldn’t block {email}"), why)
}

/// A redirect queued: whom it goes to, as the envelope names them.
pub fn redirected(to: &[String]) -> String {
    format!("Redirected to {}", to.join(", "))
}

/// A redirect, a reply to the list, or Edit as New that did not start: `why` is the core's
/// sentence.
pub fn not_redirected(why: &str) -> String {
    because("Couldn’t redirect that", why)
}

pub fn not_opened(why: &str) -> String {
    because("Couldn’t start that message", why)
}

/// A kept draft that would not open again.
pub fn draft_not_opened(why: &str) -> String {
    because("Couldn’t open that draft", why)
}

/// A forward opened without some of its message's files: they are too large to send, or could
/// not be downloaded.
pub fn forwarded_without(names: &[String]) -> String {
    format!("Couldn’t attach {}.", names.join(", "))
}

/// ⌘K's Forward as Attachment, when the message could not be made.
pub fn not_forwarded_as_attachment(why: &str) -> String {
    because("Couldn’t forward that as an attachment", why)
}
/// An address was taken out of the suggestions.
pub fn suggestion_removed(address: &str) -> String {
    format!("Removed {address} from suggestions")
}
/// Cards were made one.
pub fn merged_contacts(name: &str) -> String {
    format!("Merged into {name}")
}
/// Add to Contacts made a card.
pub fn added_to_contacts(name: &str) -> String {
    format!("Added {name} to Contacts")
}

/// Mail brought back that was all the person's own, which goes back to Sent.
pub const MOVED_TO_SENT: &str = "Moved to Sent";

/// What one operation did, in words: "Archived". A time in it is written as `clock` says.
pub fn performed(op: &Op, zone: &jiff::tz::TimeZone, clock: HourCycle) -> String {
    let when = |at: jiff::Timestamp| stamp(at, zone, Stamp::Weekday, clock);
    match op {
        Op::Archive => "Archived".to_owned(),
        Op::Trash => "Moved to Trash".to_owned(),
        Op::Restore | Op::RestoreFrom(_) => "Moved to Inbox".to_owned(),
        Op::Spam => "Marked as spam".to_owned(),
        Op::SetRead(ReadState::Read) => "Marked as read".to_owned(),
        Op::SetRead(ReadState::Unread) => "Marked as unread".to_owned(),
        Op::SetStar(Star::Starred) => "Starred".to_owned(),
        Op::SetStar(Star::Unstarred) => "Unstarred".to_owned(),
        Op::Flag(hue) => format!("Flagged {hue}"),
        Op::Label(_, Membership::In) => "Labelled".to_owned(),
        Op::Label(_, Membership::Out) => "Label removed".to_owned(),
        Op::SetSnooze(Snooze::Until(at)) => format!("Snoozed until {}", when(*at)),
        Op::SetSnooze(Snooze::Inactive) => "Moved to Inbox".to_owned(),
        Op::SetPin(Pin::Rank(_)) => "Pinned".to_owned(),
        Op::SetPin(Pin::Unpinned) => "Unpinned".to_owned(),
        Op::SetMute(Mute::Muted) => "Muted".to_owned(),
        Op::SetMute(Mute::Unmuted) => "Unmuted".to_owned(),
        Op::SetFollowUp(FollowUp::Until { at, .. }) => {
            format!("Reminder set for {} if no reply", when(*at))
        }
        Op::SetFollowUp(FollowUp::Returned { .. }) => "No reply yet".to_owned(),
        Op::SetFollowUp(FollowUp::Inactive) => "Reminder cleared".to_owned(),
        Op::File(_) | Op::FileFrom(..) => "Moved to folder".to_owned(),
        Op::Copy(_) => "Copied to folder".to_owned(),
        Op::Destroy => "Deleted forever".to_owned(),
    }
}

/// What one gesture did to `count` conversations: "Archived · 3 conversations". One
/// conversation is said as [`performed`] says it.
pub fn performed_on(op: &Op, count: usize, zone: &jiff::tz::TimeZone, clock: HourCycle) -> String {
    let one = performed(op, zone, clock);
    if count == 1 {
        one
    } else {
        format!("{one} · {count} conversations")
    }
}

/// What a gesture says when nothing of it was done.
pub fn not_done(why: &str) -> String {
    because("Couldn’t do that", why)
}

/// What a gesture says when `count` of what it was asked for were not done: `said` of the rest.
pub fn done_but(said: &str, count: usize, why: &str) -> String {
    because(&format!("{said}, but not {count} of them"), why)
}

/// What Undo says for what could not be put back.
pub fn not_undone(why: &str) -> String {
    because("Couldn’t undo that", why)
}

// A calendar invitation and the calendar.
pub fn added_to_calendar(calendar: &str) -> String {
    format!("Added to {calendar}")
}

pub fn handed_to_calendar_app() -> String {
    "Opened in your calendar app".to_owned()
}

pub fn removed_from_calendar(calendar: &str) -> String {
    format!("Removed from {calendar}")
}
pub const NOT_IN_CALENDAR: &str = "It wasn’t in your calendar.";
pub const PROPOSAL_SENT: &str = "Proposal queued for the organiser";

pub fn updated_in_calendar(calendar: &str) -> String {
    format!("Updated in {calendar}")
}

pub fn taken_out_of_calendar(calendar: &str) -> String {
    format!("Removed from {calendar}")
}

/// The body refused what was typed or pressed, and is as it was.
pub const EDIT_REFUSED: &str = "That can’t be done there.";

pub fn no_longer_verified(key: &str) -> String {
    format!("{key} is no longer verified")
}
pub fn added_key(who: &str) -> String {
    format!("Added the key of {who}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was done has no full stop; what was not opens with "Couldn’t" and ends with one.
    #[test]
    fn each_toast_ends_as_its_kind_does() {
        for done in [
            graph_signed_in("Work"),
            graph_waits("Work"),
            VACATION_OFF.to_owned(),
            vacation_saved("Away", "today"),
            blocked("ada@example.test"),
            added_to_contacts("Ada"),
            suggestion_removed("ada@example.test"),
            merged_contacts("Ada"),
            PROPOSAL_SENT.to_owned(),
            updated_in_calendar("Work"),
            taken_out_of_calendar("Work"),
            added_to_calendar("Work"),
        ] {
            assert!(!done.ends_with('.'), "{done}");
        }
        let why = "the disk is full";
        for failed in [
            NOT_COPIED.to_owned(),
            LINK_NOT_OPENED.to_owned(),
            FOLDER_ELSEWHERE.to_owned(),
            not_remembered(why),
            draft_not_saved(why),
            would_not_open("Settings"),
            graph_refused("Work", why),
            shown_not_run("setup.exe"),
            not_blocked("ada@example.test", why),
            not_redirected(why),
            not_opened(why),
            not_forwarded_as_attachment(why),
            not_done(why),
            not_undone(why),
        ] {
            assert!(failed.starts_with("Couldn’t "), "{failed}");
            assert!(failed.ends_with('.'), "{failed}");
        }
    }

    #[test]
    fn a_gesture_on_several_conversations_counts_them() {
        assert_eq!(
            performed_on(&Op::Archive, 1, &jiff::tz::TimeZone::UTC, HourCycle::H23),
            "Archived"
        );
        assert_eq!(
            performed_on(&Op::Archive, 3, &jiff::tz::TimeZone::UTC, HourCycle::H23),
            "Archived · 3 conversations"
        );
        assert_eq!(
            performed_on(&Op::Trash, 2, &jiff::tz::TimeZone::UTC, HourCycle::H23),
            "Moved to Trash · 2 conversations"
        );
    }
}
