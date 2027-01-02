//! Buttons: the words on a control a person presses.
//!
//! Case: Title Case ("Sync Now", "New Space"). "…" only when more input follows before anything happens.

/// Beside a person's row in ⌘K: the key that opens them there.
pub const OPEN_PERSON_KEY: &str = "⇥";
/// The end of a line of recipients in the reader, counting those not named; pressed, it names
/// them all.
pub fn more_people(more: usize) -> String {
    format!("+{more}")
}
/// The way out of a window with no account.
pub const ADD_ACCOUNT: &str = "Add Account…";
/// The Folders header's action: a folder at the top.
pub const NEW: &str = "New";
/// The Spaces menu's row, which asks for the name where it stands.
pub const NEW_SPACE: &str = "New Space";
/// Settings › Spaces: the row that opens a new Space's page, before there is one.
pub const NEW_SPACE_ROW: &str = "New Space…";
/// A new Space's page: the button that adds it and turns the windows to it.
pub const CREATE_SPACE: &str = "Create Space";
/// A Space's colours: one more, up to three.
pub const ADD_COLOUR: &str = "Colour";
/// A Space's colours: the swatch after the presets, and the popover it opens.
pub const CUSTOM_COLOUR: &str = "Custom";
/// A Space's page in Settings: the button that asks before deleting it.
pub const DELETE_SPACE: &str = "Delete Space\u{2026}";
/// The question's confirming button when a Space is deleted.
pub const DELETE: &str = "Delete";
/// The button of the alert asking before a folder's mail goes with it.
pub const DELETE_FOLDER_AND_MAIL: &str = "Delete Folder and Mail";
/// The composer's one filled button.
pub const SEND: &str = "Send";
/// The composer's bar button that picks files to send.
pub const ATTACH: &str = "Attach";
/// A sheet's way out that does nothing.
pub const CANCEL: &str = "Cancel";
/// A step of the message text's size.
pub const SMALLER: &str = "Smaller";
pub const BIGGER: &str = "Bigger";
/// The two answers to [`super::confirm::DISCARD_CHANGES`].
pub const DISCARD_CHANGES: &str = "Discard";
pub const KEEP_EDITING: &str = "Keep Editing";
/// A dialog's one button, which closes it.
pub const OK: &str = "OK";
/// The message source sheet's way out.
pub const DONE: &str = "Done";
/// The message source sheet: put all of what it shows on the clipboard.
pub const COPY_ALL: &str = "Copy All";
/// Opens the window on the defaults in place of settings files that cannot be read.
pub const USE_DEFAULTS: &str = "Use Defaults";
/// Ends mailo, leaving unreadable settings files as they are.
pub const QUIT: &str = "Quit";
/// Ends the Undo wait of what has not left, and quits once it has gone.
pub const SEND_NOW: &str = "Send Now";
/// Quits with mail still waiting to leave.
pub const QUIT_ANYWAY: &str = "Quit Anyway";
/// The find card's steps to the match before and the match after.
pub const PREVIOUS: &str = "Previous";
pub const NEXT: &str = "Next";
/// A toast's button that puts back what was just deleted.
pub const UNDO: &str = "Undo";
/// The cross that takes a note about something away.
pub const DISMISS: &str = "Dismiss";
/// Tidy Up's button: archive the conversations it lists.
pub fn archive_count(count: usize) -> String {
    format!("Archive {count}")
}
/// Tidy Up's ages, as its choice names them.
pub const ONE_WEEK: &str = "1 Week";
pub const TWO_WEEKS: &str = "2 Weeks";
pub const ONE_MONTH: &str = "1 Month";
pub const THREE_MONTHS: &str = "3 Months";
/// An account's Check for New Mail, as its choices name them.
pub const AUTOMATICALLY: &str = "Automatically";
pub const MANUALLY: &str = "Manually";
/// "Every Minute", "Every 15 Minutes", "Every Hour": a fixed interval, in whole minutes.
pub fn every_minutes(minutes: u16) -> String {
    match minutes {
        1 => "Every Minute".to_owned(),
        60 => "Every Hour".to_owned(),
        n => format!("Every {n} Minutes"),
    }
}
/// An account's Download Mail From: all of it, or the last so many days.
pub const ALL_MAIL: &str = "All Mail";
pub fn last_days(days: u16) -> String {
    match days {
        365 => "The Last Year".to_owned(),
        n => format!("The Last {n} Days"),
    }
}
/// A POP3 account's Remove from Server.
pub const NEVER: &str = "Never";
pub const WHEN_DELETED_HERE: &str = "When Deleted Here";
pub fn after_days(days: u16) -> String {
    match days {
        1 => "After One Day".to_owned(),
        7 => "After One Week".to_owned(),
        30 => "After One Month".to_owned(),
        n => format!("After {n} Days"),
    }
}
/// Keeps what a form or a field holds.
pub const SAVE: &str = "Save";
pub const DOWNLOAD: &str = "Download";
/// The reader's attachments: every one of them into a folder the person chooses.
pub const SAVE_ALL: &str = "Save All…";
/// Settings' row for the folder Save writes into: pick another.
pub const CHOOSE_FOLDER: &str = "Choose…";
/// Settings' row for the folder Save writes into: back to the system's Downloads folder.
pub const USE_DOWNLOADS: &str = "Use Downloads";
/// The composer's × over a forwarded message: send without it.
pub const LEAVE_OUT_ORIGINAL: &str = "Leave Out the Original";
/// Takes one entry out of a list in Settings.
pub const REMOVE: &str = "Remove";
/// An account's page in Settings: the row that opens a new alias's fields.
pub const ADD_ALIAS: &str = "Add Alias\u{2026}";
/// An alias's fields: the button that takes it off the account.
pub const REMOVE_ALIAS: &str = "Remove Alias…";
/// Settings › General › VIPs: make the address typed, or a suggestion, a VIP.
pub const ADD: &str = "Add";
pub const ADD_KEY: &str = "Add Key";
pub const PASTE_KEY: &str = "Paste Key…";
pub const LOOK_UP_KEY: &str = "Look Up Key…";
pub const LOOK_UP: &str = "Look Up";
pub const PASTE: &str = "Paste…";
pub const LOOK_UP_MORE: &str = "Look Up…";
/// The Rules page's row that makes a rule.
pub const NEW_RULE: &str = "New Rule…";
/// Settings › Keyboard: every key as it ships, shown only while one differs.
pub const RESTORE_DEFAULTS: &str = "Restore Defaults";

/// The sign-in question's answer for an account Microsoft refused over IMAP.
pub const USE_GRAPH: &str = "Use Microsoft Graph";

// Peek: an attachment or a link's card, over the window.
/// Open the part in the app the system gives its kind.
pub const OPEN: &str = "Open";
/// A link's card: go there in the browser.
pub const OPEN_LINK: &str = "Open Link";
/// A link's card: put the address on the clipboard.
pub const COPY_LINK: &str = "Copy Link";

// The line under a message that carries a one-time code.
/// Put the code on the clipboard.
pub const COPY_CODE: &str = "Copy Code";

/// Copy Code's accessible name, which says which code.
pub fn copy_code(code: &str) -> String {
    format!("Copy Code {code}")
}

// The line over a message whose remote images are held back.
/// This conversation's images, now.
pub const LOAD_IMAGES: &str = "Load Images";

/// This sender's images, from now on.
pub fn always_load_from(email: &str) -> String {
    format!("Always Load from {email}")
}

// A message that asks for a read receipt, under "Ask each time": its mark's popover and menu.
/// Queue the receipt the sender asked for.
pub const SEND_RECEIPT: &str = "Send Receipt";
/// Decline it: no receipt goes, and the question is not put again.
pub const DONT_SEND_RECEIPT: &str = "Don’t Send";

// The reader: a calendar invitation's one row.
/// The invitation row's disclosure: the event's facts, its people and its file.
pub const DETAILS: &str = "Details";
/// Under a rule's conditions: one more row.
pub const ADD_CONDITION: &str = "Add Condition";
/// Adds an action to a rule.
pub const ADD_ACTION: &str = "Add Action";
/// A rule's conditions, from rows to the search language as text.
pub const EDIT_AS_TEXT: &str = "Edit as Text";
/// A rule's condition, from text back to rows.
pub const EDIT_AS_CONDITIONS: &str = "Edit as Conditions";
/// Makes mailo the application that opens email links (the launch question, Settings › General).
pub const MAKE_DEFAULT: &str = "Make Default";
/// Declines the launch question for good; Settings › General still offers it.
pub const NOT_NOW: &str = "Not Now";
/// Settings › Vacation Reply: keeps the reply and puts it on the server.
pub const KEEP_REPLY: &str = "Keep Reply";
/// The Saved-view editor's button that forgets the view.
pub const DELETE_VIEW: &str = "Delete View";
/// Asks again for what did not work: a download, a sign-in.
pub const TRY_AGAIN: &str = "Try Again";
/// Sign an account in again, whether or not it has stopped.
pub const SIGN_IN_AGAIN: &str = "Sign In Again";
/// The toast button after leaving a mailing list: archive what it already sent.
pub const ARCHIVE_ALL: &str = "Archive All";

/// Settings › Signatures: the row under an address's signatures that makes another.
pub const NEW_SIGNATURE: &str = "New Signature";
/// A signature's page in Settings: the button that deletes it.
pub const DELETE_SIGNATURE: &str = "Delete Signature";
/// The composer's attachment strip: the button that opens Picture Size, saying the choice.
pub fn picture_size(choice: &str) -> String {
    format!("Picture Size: {choice}")
}
/// The size warning's way to the largest picture size that fits: "Use Medium Pictures".
pub fn use_pictures(choice: &str) -> String {
    format!("Use {choice} Pictures")
}
/// The warning bar's way to add the file the message speaks of.
pub const ATTACH_FILE: &str = "Attach a File…";
/// A warning under Send, once it was pressed: send it as it is.
pub const SEND_ANYWAY: &str = "Send Anyway";
/// The Filter menu's toggles: what each keeps.
pub const FILTER_UNREAD: &str = "Unread";
pub const FILTER_STARRED: &str = "Starred";
pub const FILTER_ATTACHMENTS: &str = "Has Attachments";
/// Takes away everything the Filter menu narrows by: at its end, and in a list it emptied.
pub const CLEAR_FILTERS: &str = "Clear Filters";
/// Take the day picked as the first a list holds mail of.
pub const DATE_AFTER: &str = "After This Day";
/// Take the day picked as the one a list holds mail from before.
pub const DATE_BEFORE: &str = "Before This Day";
// Settings › Contacts.
pub const NEW_CONTACT: &str = "New Contact…";
pub const ADD_CONTACT: &str = "Add Contact";
pub const DELETE_CONTACT: &str = "Delete Contact\u{2026}";
pub const NEW_GROUP: &str = "New Group";
pub const MERGE: &str = "Merge";
pub const DELETE_GROUP: &str = "Delete Group\u{2026}";
pub const CHOOSE_PHOTO: &str = "Choose Photo\u{2026}";
pub const REMOVE_PHOTO: &str = "Remove Photo";
pub const ADD_ADDRESS: &str = "Add Address";

/// Apply Rules' alert: apply the rules and send what they send.
pub const APPLY_AND_SEND: &str = "Apply and Send";

/// Apply Rules' alert: apply the rules but leave out what sends mail.
pub const APPLY_WITHOUT_SENDING: &str = "Apply Without Sending";

/// The relay key row: take the kept key out of the keyring.
pub const FORGET_KEY: &str = "Forget Key";
// The reader: a calendar invitation and the calendar.
/// Puts the invitation's event in the calendar.
pub const ADD_TO_CALENDAR: &str = "Add to Calendar";
/// Takes a cancelled event out of the calendar.
pub const REMOVE_FROM_CALENDAR: &str = "Remove from Calendar";
/// Opens the row that proposes another time to the organiser.
pub const PROPOSE_NEW_TIME: &str = "Propose New Time";
/// Sends the proposed time.
pub const SEND_PROPOSAL: &str = "Send Proposal";
/// Settings › General: lists the calendars to pick from (the system may ask for access first).
pub const CHOOSE_CALENDAR: &str = "Choose\u{2026}";

// Add Account: its buttons, and the disclosure over a server's security and port.
pub const BACK: &str = "Back";
pub const CONTINUE: &str = "Continue";
pub const OPEN_AGAIN: &str = "Open Again";
pub const LEARN_MORE: &str = "Learn More";
pub const USE_APP_PASSWORD: &str = "Use App Password";
pub const COPIED: &str = "Copied";
pub const ADVANCED: &str = "Advanced";
/// On a message encrypted to a key not held: opens the account's page, where one is imported.
pub const IMPORT_KEY: &str = "Import Key…";
/// The same for an S/MIME message.
pub const IMPORT_CERTIFICATE: &str = "Import Certificate…";

// Contact sync: Settings › Account, and Contacts › Address Books.
pub const SYNC_NOW: &str = "Sync Now";
pub const SIGN_IN_FOR_CONTACTS: &str = "Sign In…";
pub const REMOVE_BOOK: &str = "Remove…";
pub const ADD_ADDRESS_BOOK: &str = "Add Address Book";
pub const KEEP_CONTACTS: &str = "Keep Contacts";
pub const REMOVE_CONTACTS: &str = "Remove Contacts";

/// The row on Settings' Profiles page that pushes a new profile's page.
pub const ADD_PROFILE: &str = "Add Profile…";
pub const CREATE_PROFILE: &str = "Create Profile";
pub const RENAME: &str = "Rename";
/// Another profile's window, opened or brought forward.
pub const OPEN_IN_NEW_WINDOW: &str = "Open in Its Window";
pub const REMOVE_PROFILE: &str = "Remove Profile…";
/// Report a Problem: open the project's new-issue page.
pub const OPEN_ISSUE_PAGE: &str = "Open the Issue Page";

// The day and time picker's button, by what the time is for.
pub const SNOOZE: &str = "Snooze";
pub const REMIND_ME: &str = "Remind Me";
pub const SEND_LATER: &str = "Send Later";
pub const CHOOSE: &str = "Choose";

/// The button that clears History, once asked.
pub const CLEAR_HISTORY: &str = "Clear History";

/// The button that deletes a label, once asked.
pub const DELETE_LABEL: &str = "Delete Label";
