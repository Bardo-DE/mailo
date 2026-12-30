//! Tooltips: the name of a control, and its key, shown on hover.
//!
//! Case: A noun or verb phrase in Title Case, no full stop ("Sync", "New Message"). A tip never repeats a visible label.

/// The sidebar's sync mark, with nothing to say.
pub const SYNC: &str = "Sync";

/// The sync mark, with what its line says in a tip's fewer words: "Sync · 3 min ago".
pub fn sync_saying(said: &str) -> String {
    format!("{SYNC} · {said}")
}

/// The update mark, while a newer mailo waits to be put in place: a press quits and opens it.
pub fn restart_to_update(version: &str) -> String {
    format!("Restart to Update · mailo {version}")
}

/// The sync mark while the person has paused every account listed: a press opens the switch.
pub const PAUSED: &str = "Syncing is paused";

/// An account's tile while the person has it paused: "you@example.com · Syncing is paused".
pub fn paused_account(account: &str) -> String {
    format!("{account} · {PAUSED}")
}

/// The sync mark while an account in view waits for its sign-in: a press asks about it again.
pub const SIGN_IN_AGAIN: &str = "Sign In Again";

/// The same, with why the sign-in is wanted: "Sign In Again · Token expired".
pub fn sign_in_again_because(why: &str) -> String {
    format!("{SIGN_IN_AGAIN} · {why}")
}

/// The "+" after the account tiles.
pub const ADD_ACCOUNT: &str = "Add Account";

/// The tile before the accounts', which lists them all.
pub const ALL_ACCOUNTS: &str = "All Accounts";

pub const MORE: &str = "More";
pub const SHOW_SIDEBAR: &str = "Show Sidebar";
pub const SAVE_AS_VIEW: &str = "Save as View";
pub const EDIT_VIEW: &str = "Edit View";
pub const NEW_MESSAGE: &str = "New Message";
/// The list toolbar's button that shows the quick filter's row: what it filters by.
pub const FILTER: &str = "Filter by Unread, Starred or Attachments";

/// The paperclip on a conversation's row: how many files it carries.
pub fn attachments(count: u32) -> String {
    if count == 1 {
        "1 Attachment".to_owned()
    } else {
        format!("{count} Attachments")
    }
}

/// The selection bar's last button: unpick every row.
pub const CLEAR_SELECTION: &str = "Clear Selection";

// The glyph beside a protected message's sender, which opens what is known about it.
/// Encrypted, and opened for reading.
pub const ENCRYPTED: &str = "Encrypted";
/// Signed, and the signature checks.
pub const SIGNED: &str = "Signed";
/// Signed or encrypted, and nothing about it could be confirmed.
pub const NOT_VERIFIED: &str = "Not Verified";

/// The mark in the header of a message that asks for a read receipt, under "Ask each time".
pub const ASKS_FOR_A_RECEIPT: &str = "Asks for a read receipt";

/// The Import sheet's File… button: what it can pick.
pub const CHOOSE_MAIL_FILE: &str = "Choose an mbox, .eml or .emlx file";

/// The Import sheet's Folder… button: what it can pick.
pub const CHOOSE_MAIL_FOLDER: &str =
    "Choose a Maildir, Apple Mail mailboxes or a Thunderbird profile";

/// The pill over a link: a click copies the address.
pub const COPY_LINK: &str = "Copy Link";
