//! Empty states: what a list or a pane says when it has nothing to show.
//!
//! Case: Sentence case.

use mail_logic::place_id::{OwnPlace, PlaceId};

/// A conversation or a draft with no subject, where its subject would be.
pub use mail_domain::NO_SUBJECT;
/// A conversation or a message that names no sender, where its sender would be.
pub const NO_SENDER: &str = "(no sender)";
/// A draft with nobody to go to yet, where its recipients would be.
pub const NO_RECIPIENT: &str = "(no recipient)";
/// Settings › Privacy › Trusted Senders, before anyone is called fine.
pub const NO_SENDERS_FINE: &str = "You haven’t told mailo any sender is fine";

/// Settings › Privacy › Trusted Senders, before anyone is trusted.
pub const NO_TRUSTED_SENDERS: &str = "No trusted senders yet";
/// Settings › Junk Mail › Blocked Senders, before anyone is blocked.
pub const NO_BLOCKED_SENDERS: &str = "No blocked senders";
/// Settings › General › VIPs, with nobody marked.
/// Settings › Contacts' list of people with nobody in it, and a search that found nobody.
pub const NO_CONTACTS: &str = "No contacts yet";
pub const NO_RESULTS: &str = "No results";
/// A rule's label picker and forward address before there is anything to pick.
pub const TYPE_A_LABEL: &str = "Type a name to create a label.";
pub const TYPE_AN_ADDRESS: &str = "Type an address to forward to.";
pub const NO_VIPS: &str = "No VIPs yet";
/// Settings › Privacy › Other Keys, with nothing on it.
pub const NO_OTHER_KEYS: &str = "No other keys or certificates yet";
/// Settings › Account, Signatures, Rules and Vacation Reply with no account to show, beside an
/// Add Account….
pub const ADD_AN_ACCOUNT_FIRST: &str = "Add an account first.";

/// The list with nothing left in it once the quick filter's toggles narrowed it.
pub const NOTHING_MATCHES_FILTER: &str = "Nothing here matches the filter";
/// Move to… and Copy to… on an account with no folder of its own to offer.
pub const NO_FOLDERS: &str = "No folders";
/// Move to… and Copy to…, when nothing typed names one of the folders.
pub const NO_FOLDER_MATCHES: &str = "No folder matches.";

/// The label picker, on an account with no label to offer.
pub const NO_LABELS: &str = "No labels";
/// The label picker, when nothing typed names one.
pub const NO_LABEL_MATCHES: &str = "No label matches.";
/// The rule editor's pickers, when nothing typed names a row.
pub const NOTHING_MATCHES: &str = "Nothing matches.";
/// A list of templates, with none saved.
pub const NO_TEMPLATES: &str = "No templates";
/// ⌘K's New from Template…, when nothing typed names one of the templates.
pub const NO_TEMPLATE_MATCHES: &str = "No template matches.";
/// ⌘K's New Message to…, when the book holds nobody the text names.
pub const NO_ONE_FOUND: &str = "No one found";
/// The emoji picker, before any emoji has been picked.
pub const NO_RECENT_EMOJI: &str = "Emoji you pick appear here.";
/// The emoji picker, when nothing typed names one.
pub fn no_emoji_called(typed: &str) -> String {
    format!("No emoji called “{typed}”.")
}

/// The reader column with no conversation open.
pub const NO_MESSAGE_SELECTED: &str = "No message selected";

/// A contact card with no name in it.
pub const NO_NAME: &str = "(no name)";

/// A signature's page once the signature is gone, after a change to it was refused.
pub const SIGNATURE_GONE: &str = "This signature was deleted, so the change wasn’t kept.";

/// The list with no account to show mail of.
pub const NO_ACCOUNT: &str = "No account";

/// The list of a search that matched nothing, naming what was searched for.
pub fn no_results(needle: &str) -> String {
    format!("No results for \u{201c}{needle}\u{201d}")
}

/// The list of a place that holds nothing: what would be there. A label, a folder and a saved
/// view are named by the header above, so they say the same.
pub fn nothing_in(place: &PlaceId) -> &'static str {
    let PlaceId::Own(own) = place else {
        return "No messages here";
    };
    match own {
        OwnPlace::Inbox => "No mail in the Inbox",
        OwnPlace::Starred => "No starred messages",
        OwnPlace::Snoozed => "Nothing is snoozed",
        OwnPlace::Archive => "No archived mail",
        OwnPlace::Sent => "No sent mail",
        OwnPlace::Drafts => "No drafts",
        OwnPlace::Scheduled => "Nothing is waiting to be sent",
        OwnPlace::Spam => "No spam",
        OwnPlace::Trash => "The Trash is empty",
        OwnPlace::Pinned => "No pinned messages",
        OwnPlace::Waiting => "Nothing is waiting for a reply",
        OwnPlace::History => "Messages you open show here",
        OwnPlace::Vips => "No mail from your VIPs",
    }
}
/// In place of a draft's page: it is not there, it has gone out, or it is being written in
/// another window.
pub const DRAFT_GONE: &str = "That draft is gone.";
pub const DRAFT_SENT: &str = "That message has been sent.";
pub const DRAFT_ELSEWHERE: &str = "That draft is open in another window.";

/// Over a page whose draft was changed or removed under it while it had unsaved words.
pub const DRAFT_KEPT_APART: &str =
    "This draft was changed or removed elsewhere. Yours is kept here.";
/// The Signatures page of an account that sends no mail.
pub const ACCOUNT_SENDS_NONE: &str = "This account doesn’t send mail.";
