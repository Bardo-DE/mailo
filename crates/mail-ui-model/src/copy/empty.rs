//! Empty states: what a list or a pane says when it has nothing to show.
//!
//! Case: Sentence case.

/// A conversation or a draft with no subject, where its subject would be.
pub use mail_domain::NO_SUBJECT;
/// A conversation or a message that names no sender, where its sender would be.
pub const NO_SENDER: &str = "(no sender)";
/// A draft with nobody to go to yet, where its recipients would be.
pub const NO_RECIPIENT: &str = "(no recipient)";
/// Settings › Privacy › Trusted Senders, before anyone is trusted.
pub const NO_TRUSTED_SENDERS: &str = "No trusted senders yet";
/// Settings › General › VIPs, with nobody marked.
/// Settings › Contacts' two lists with nothing in them, and a search that found nobody.
pub const NO_CONTACTS: &str = "No contacts yet";
pub const NO_GROUPS: &str = "No groups yet";
pub const NO_RESULTS: &str = "No results";
/// A rule's label picker and forward address before there is anything to pick.
pub const TYPE_A_LABEL: &str = "Type a name to create a label.";
pub const TYPE_AN_ADDRESS: &str = "Type an address to forward to.";
pub const NO_VIPS: &str = "No VIPs yet";
/// Settings › Accounts › Other Keys, with nothing on it.
pub const NO_OTHER_KEYS: &str = "No other keys or certificates yet";
/// Settings › Accounts, Signatures, Rules, Vacation Reply and Notifications with no account to
/// show or switch, beside an Add Account….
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
