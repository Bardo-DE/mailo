//! Window, sheet, popover and page titles.
//!
//! Case: Title Case ("Edit Space", "Settings").

/// The "+" menu after the account tiles: the accounts the Space can show, and a new one.
pub const ADD_TO_SPACE: &str = "Add to This Space";
/// The list's title when no place is chosen, and the Inbox place's name.
pub const INBOX: &str = "Inbox";
// The rest of mailo's own places, as the sidebar and the list's title name them.
pub const STARRED: &str = "Starred";
pub const SNOOZED: &str = "Snoozed";
pub const ARCHIVE: &str = "Archive";
pub const SENT: &str = "Sent";
pub const DRAFTS: &str = "Drafts";
pub const SCHEDULED: &str = "Scheduled";
pub const SPAM: &str = "Spam";
pub const TRASH: &str = "Trash";
pub const PINNED: &str = "Pinned";
pub const WAITING: &str = "Waiting";
pub const HISTORY: &str = "History";
/// The menu of accounts a new folder can go on.
pub const NEW_FOLDER: &str = "New Folder";
/// The sheet that archives the Inbox's old read conversations.
pub const TIDY_UP: &str = "Tidy Up";

// Settings: the window, its pages, and the pages they push.
pub const SETTINGS: &str = "Settings";
pub const GENERAL: &str = "General";
pub const ACCOUNTS: &str = "Accounts";
pub const ACCOUNT: &str = "Account";
pub const SPACES: &str = "Spaces";
pub const COMPOSING: &str = "Composing";
pub const VIEWING: &str = "Viewing";
pub const NOTIFICATIONS: &str = "Notifications";
pub const PRIVACY: &str = "Privacy";
/// The page of the junk filter's switches.
pub const JUNK_MAIL: &str = "Junk Mail";
pub const RULES: &str = "Rules";
pub const KEYBOARD: &str = "Keyboard";
/// Privacy's page of the senders whose images load.
pub const TRUSTED_SENDERS: &str = "Trusted Senders";
/// The senders whose mail draws no warning, under the trusted senders.
pub const NOT_WARNED_ABOUT: &str = "Not Warned About";
/// The page of the VIPs under Notifications, and the row that opens it.
pub const VIPS: &str = "VIPs";
/// The page of the keys and certificates no account here owns, under Privacy.
pub const OTHER_KEYS: &str = "Other Keys";
/// A rule's page before it is kept.
pub const NEW_RULE: &str = "New Rule";
pub const NEW_CONTACT: &str = "New Contact";
pub const NEW_SPACE: &str = "New Space";
/// The vacation reply's page under Rules.
pub const VACATION_REPLY: &str = "Vacation Reply";
/// Settings' page of every address's signatures.
pub const SIGNATURES: &str = "Signatures";

/// The question when Microsoft refused an account mail over IMAP and Graph would serve it.
pub fn use_graph(name: &str) -> String {
    format!("Use Microsoft Graph for {name}?")
}

// The popover a protected message's glyph opens, titled as the glyph's tip names it.
pub const ENCRYPTED: &str = "Encrypted";
pub const SIGNED: &str = "Signed";
pub const NOT_VERIFIED: &str = "Not Verified";

// A failure in Settings, as its dialog's title; the reason is the dialog's message.
/// A setting, a sender or an account's switch that could not be written: nothing changed.
pub const NOT_SAVED: &str = "The Change Wasn’t Saved";
/// A setting that could not be read from the store, so its group is not drawn.
pub const NOT_READ: &str = "This Couldn’t Be Read";
/// A key the Keyboard page cannot take for an action.
pub const KEY_NOT_USED: &str = "That Key Can’t Be Used";
/// "Check for mail when quit" that the system would not start at login, or stop starting.
pub const LOGIN_ITEM_NOT_CHANGED: &str = "Login Items Weren’t Changed";
/// "Check for mail when quit" that macOS keeps but waits for the person to allow.
pub const ALLOW_LOGIN_ITEM: &str = "Allow mailo in Login Items";
/// Remove Account that did not remove it.
pub const NOT_REMOVED: &str = "The Account Wasn’t Removed";
/// A rule or vacation reply kept here that its server did not take.
pub const NOT_ON_SERVER: &str = "Not Saved on the Server";
/// A rule run on existing mail that stopped.
pub fn did_not_run(name: &str) -> String {
    format!("“{name}” Didn’t Run")
}
/// A key or certificate job (import, save, delete, verify) that failed.
pub const KEYS_FAILED: &str = "That Didn’t Work";

/// Over the reason mailo could not start.
pub const CANNOT_OPEN: &str = "mailo Can’t Open";
/// Asked before the window opens over settings files that are there and cannot be read.
pub const SETTINGS_UNREADABLE: &str = "Some Settings Can’t Be Read";
/// Use Defaults could not set a damaged settings file aside; the reason is the message.
pub const NOT_SET_ASIDE: &str = "The Files Weren’t Set Aside";
/// The sheet that shows a message's header lines as they came.
pub const ALL_HEADERS: &str = "All Headers";
/// The sheet that shows the whole message as it came.
pub const MESSAGE_SOURCE: &str = "Message Source";

/// Settings' address book: its sidebar row and the root of its pane.
pub const CONTACTS: &str = "Contacts";

// Add Account: a step's title.
pub const ADD_ACCOUNT: &str = "Add Account";
pub const CONTINUE_IN_BROWSER: &str = "Continue in your browser";
pub fn sign_in_to(provider: &str) -> String {
    format!("Sign in to {provider}")
}
pub fn signing_in_to(provider: &str) -> String {
    format!("Signing in to {provider}")
}
/// An account kept without its sign-in.
pub fn not_finished(provider: &str) -> String {
    format!("Couldn’t finish adding {provider}")
}
/// A sign-in of an account already here that did not work.
pub const NOT_SIGNED_IN: &str = "Couldn’t sign in";
/// Signed in, and then refused mail access.
pub fn mail_refused(provider: &str) -> String {
    format!("{provider} refused mail access")
}
/// Added and receiving, and refused by the server for sending.
pub fn sending_refused(provider: &str) -> String {
    format!("{provider} refused sending")
}
pub fn not_added(provider: &str) -> String {
    format!("Couldn’t add {provider}")
}

/// The page of Settings › Contacts that says which servers the book is kept in step with.
pub const ADDRESS_BOOKS: &str = "Address Books";

pub const PROFILES: &str = "Profiles";
pub const NEW_PROFILE: &str = "New Profile";
pub const PROFILE_NOT_REMOVED: &str = "The Profile Wasn’t Removed";
pub const PROFILE_NOT_OPENED: &str = "The Profile Wasn’t Opened";
/// The sheet that lists the keyboard shortcuts.
pub const KEYBOARD_SHORTCUTS: &str = "Keyboard Shortcuts";
/// The sheet that shows what a problem report would share.
pub const REPORT_PROBLEM: &str = "Report a Problem";
/// Over which signature an address's messages start with.
pub const SIGNATURE_USED: &str = "Start messages with";
