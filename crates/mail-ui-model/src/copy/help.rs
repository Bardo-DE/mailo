//! Help inside the app: what each search word does, the names on the keyboard shortcuts sheet
//! and the words of a problem report. Sentence case for what a word does and for the report's
//! lines; Title Case for the names of commands and groups.

use mail_logic::operators::About;

/// The search panel's heading over the search's words.
pub const SEARCH_TIPS: &str = "Search Tips";
/// The list of search words, narrowed to nothing.
pub const NO_TIP_MATCHES: &str = "No search word matches.";

/// What a search word does.
pub fn search_tip(about: About) -> &'static str {
    match about {
        About::From => "From this person",
        About::To => "Sent to this person",
        About::Cc => "Copied to this person",
        About::Subject => "A word in the subject",
        About::HasAttachment => "With an attachment",
        About::FileName => "An attachment’s name; *.pdf for its ending",
        About::Unread => "Not yet read",
        About::Read => "Already read",
        About::Starred => "Starred",
        About::Unstarred => "Not starred",
        About::Pinned => "Pinned",
        About::Snoozed => "Snoozed",
        About::Muted => "Muted",
        About::Flag => "Flagged in this colour: red, orange, yellow, green, blue, purple or gray",
        About::Kept => "Starred or pinned",
        About::Vip => "Written by a VIP",
        About::MailingList => "From a mailing list",
        About::In => "In a mailbox: inbox, archive, sent, spam, trash",
        About::Category => "A Gmail tab, when the server is searched",
        About::Label => "With this label",
        About::Account => "One account’s mail",
        About::Before => "Dated before this day",
        About::After => "Dated this day or later",
        About::Newer => "In the last days, weeks, months or years (d, w, m, y)",
        About::Older => "Older than days, weeks, months or years (d, w, m, y)",
        About::Larger => "Bigger than this (K, M, G)",
        About::Smaller => "Smaller than this (K, M, G)",
        About::Size => "Bigger (>) or smaller (<) than this",
        About::Not => "Leave these out",
        About::Either => "Either one",
        About::Phrase => "These words together",
        About::Pattern => "A regular expression in subjects and previews",
    }
}

/// The groups of the shortcuts sheet.
pub const CONVERSATIONS: &str = "Conversations";
pub const ACTIONS: &str = "Actions";
pub const WRITING: &str = "Writing";
pub const FORMATTING: &str = "Formatting";
pub const VIEWING: &str = "Finding and Viewing";
pub const WINDOW: &str = "Window";

/// Names of the shortcuts that no menu or setting names already.
pub const OPEN_CONVERSATION: &str = "Open the Conversation";
pub const SELECT_ALL: &str = "Select All";
pub const UNDO: &str = "Undo";
pub const SEARCH: &str = "Search";
pub const FIND_IN_CONVERSATION: &str = "Find in the Conversation";
pub const FIND_NEXT: &str = "Find Next";
pub const FIND_PREVIOUS: &str = "Find Previous";
pub const FILTER_UNREAD: &str = "Show Unread Only";
pub const BOLD: &str = "Bold";
pub const ITALIC: &str = "Italic";
pub const UNDERLINE: &str = "Underline";
pub const STRIKETHROUGH: &str = "Strikethrough";
pub const CODE: &str = "Inline Code";
pub const TEXT_BIGGER: &str = "Bigger Text";
pub const TEXT_SMALLER: &str = "Smaller Text";
pub const ADD_CC: &str = "Add Cc";
pub const ADD_BCC: &str = "Add Bcc";
pub const SEND: &str = "Send";
pub const OPEN_IN_WINDOW: &str = "Open in New Window";
pub const VIEW_SOURCE: &str = "View Source";
pub const ZOOM_IN: &str = "Make Text Bigger";
pub const ZOOM_OUT: &str = "Make Text Smaller";
pub const ZOOM_RESET: &str = "Actual Size";
pub const SWITCH_SPACE: &str = "Switch Space";
pub const CLOSE: &str = "Close";

/// The keys that switch Spaces, as a Mac or another system writes them.
pub fn space_keys(mac: bool) -> &'static str {
    if mac {
        "⌘1 – ⌘9"
    } else {
        "Ctrl+1 – Ctrl+9"
    }
}

/// The shortcuts sheet, searched to nothing.
pub const NO_SHORTCUT_MATCHES: &str = "No shortcut matches.";

/// Over the password field of an identity file being imported.
pub fn identity_file(file: &str) -> String {
    format!("{file} is an identity file. Type its password to import it.")
}

/// What the report sheet says above the text.
pub const REPORT_EXPLAINED: &str = "Names, addresses, servers, folders and subjects are already removed. mailo sends nothing: copy this into a new issue once you have read it.";

/// The report's lines.
pub fn report_version(version: &str) -> String {
    format!("mailo {version}")
}
pub fn report_system(system: &str) -> String {
    format!("System: {system}")
}
pub fn report_accounts(imap: usize, jmap: usize, microsoft: usize, pop3: usize) -> String {
    format!("Accounts: IMAP {imap}, JMAP {jmap}, Microsoft {microsoft}, POP3 {pop3}")
}
pub const REPORT_LOG: &str = "Recent log:";
pub const REPORT_NO_LOG: &str = "Nothing has been logged since mailo opened.";

/// Under the reply of a Microsoft account, whose server answers only contacts from outside.
pub const AWAY_OUTSIDE_CONTACTS: &str =
    "Only your contacts, and people in your organisation, are answered.";

/// Under the field of the sheet that looks a key up.
pub const ASKS_THEIR_DOMAIN: &str = "Only the address’s own domain is asked.";

/// What the sheet says of a key a lookup found, before it is kept.
pub fn found_key(fingerprint: &str) -> String {
    format!("Fingerprint {fingerprint}. It isn’t verified: compare the fingerprint with its owner.")
}
