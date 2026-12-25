//! Menu and section headers and group names: the small heading over rows.
//!
//! Case: One or two words, Title Case when it names a place ("Drafts", "Scheduled"), sentence case otherwise.

// The sidebar's lists.
/// Pinned conversations, people and searches, at the top.
pub const FAVOURITES: &str = "Favourites";
/// The conversations opened and the drafts put aside, until the person clears them.
pub const TODAY: &str = "Today";
pub const PLACES: &str = "Places";
// The "+" menu's groups: accounts to show in the Space, and a new one.
pub const SHOW_HERE: &str = "Show here";
pub const NEW_ACCOUNT: &str = "New account";
pub const LABELS: &str = "Labels";
pub const VIEWS: &str = "Views";
pub const FOLDERS: &str = "Folders";
/// Settings › General › VIPs: the people pinned in a Space who are not VIPs yet, offered.
pub const PINNED_IN_SPACES: &str = "Pinned in your Spaces";

// The list's bands.
pub const YESTERDAY: &str = "Yesterday";
pub const THIS_WEEK: &str = "This week";
pub const OLDER: &str = "Older";
pub const UNREAD: &str = "Unread";
pub const READ: &str = "Read";
/// A search's best matches, over the rest.
pub const TOP_RESULTS: &str = "Top results";
/// What a search of the server found that the list does not hold: the band's header and the
/// chip on each of its rows.
pub const FROM_SERVER: &str = "Server";

// Settings › General's group, and Privacy's.
pub const NOTIFY_FOR_ACCOUNTS: &str = "Notify for accounts";
/// Settings › General: how the window looks.
pub const APPEARANCE: &str = "Appearance";
pub const MAIL: &str = "Mail";
/// Settings › Privacy: what a message's remote content may learn about the reader.
pub const REMOTE_CONTENT: &str = "Remote content";
pub const MESSAGE_LIST: &str = "Message list";
pub const COMPOSING: &str = "Composing";
/// Deleting, and how long Trash and Spam keep mail.
pub const MAILBOXES: &str = "Mailboxes";
/// Settings › Junk Mail: the switches for the senders the filter never calls junk.
pub const NEVER_JUNK_MAIL_FROM: &str = "Never junk mail from";
/// An account's keys and certificates, on its page in Settings.
pub const ENCRYPTION: &str = "Encryption";
/// An account's servers and sign-in, on its page in Settings: the one place a protocol is named.
pub const SERVERS: &str = "Servers";
/// An account's page in Settings: the name its mail goes out under, and the other addresses
/// it sends as.
pub const SENDING_AS: &str = "Sending as";
/// The fields of one alias, or of one being added, on its account's page.
pub const ALIAS: &str = "Alias";

// ⌘K's sections, in the order it draws them.
/// Where the person was: the conversations opened and the drafts put aside.
pub const RECENT: &str = "Recent";
/// The places, and with something typed the people, it names.
pub const PLACES_AND_PEOPLE: &str = "Places and People";
pub const COMMANDS: &str = "Commands";
pub const TEMPLATES: &str = "Templates";
/// A person opened in ⌘K: the conversations they are in, newest first.
pub const WITH_THEM: &str = "Conversations";
/// ⌘K's New Message to…: who to write to.
pub const WRITE_TO: &str = "Write To";
/// A Space's colour: how much grain is over it, 0 to 100.
pub const GRAIN: &str = "Grain";
/// Under a Space's name in ⌘K, saying what it is.
pub const SPACE: &str = "Space";

/// Tidy Up's list of what its button archives.
pub const TO_ARCHIVE: &str = "To archive";

/// The format bar's Paragraph menu: its alignment rows, then its levels.
pub const ALIGNMENT: &str = "Alignment";
pub const LEVELS: &str = "Levels";
pub const FONTS_EVERYWHERE: &str = "Safe Everywhere";
pub const FONTS_THIS_COMPUTER: &str = if cfg!(target_os = "macos") {
    "On This Mac"
} else {
    "On This Computer"
};
// Settings › Contacts: its two lists, and a card's postal addresses.
pub const PEOPLE: &str = "People";
pub const GROUPS: &str = "Groups";
pub const ADDRESSES: &str = "Addresses";
pub const MEMBERS: &str = "Members";
/// Settings › General's third group.
pub const CALENDAR: &str = "Calendar";
/// Settings › General's fourth group: how mailo updates itself.
pub const UPDATES: &str = "Updates";

// Add Account: the parts of the form of typed servers.
pub const INCOMING: &str = "Incoming";
pub const OUTGOING: &str = "Outgoing";
pub const SIGN_IN: &str = "Sign in";

// Settings › Contacts › Contact Sync.
pub const CONTACT_ACCOUNTS: &str = "Accounts";
pub const ADDRESS_BOOKS: &str = "Address books";
pub const ADD_ADDRESS_BOOK: &str = "Add address book";
