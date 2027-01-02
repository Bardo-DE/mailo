//! Accessible names: what a screen reader says for a control, including an icon-only button's `label:`.
//!
//! Case: Title Case for a control's name ("Sync Now", "More"); a fuller phrase may carry a value ("Settings for {name}").

use mail_domain::{Attachments, Mute, ReplyMark, ReplyMarks};

/// The count at the end of a line of recipients in the reader: it names them all.
pub fn show_all_people(count: usize) -> String {
    format!("Show All {count} Recipients")
}

// The sidebar.
pub const SIDEBAR: &str = "Sidebar";
/// The divider between the sidebar and the rest of the window.
pub const RESIZE_SIDEBAR: &str = "Resize Sidebar";
/// The divider between the message list and the reader.
pub const RESIZE_LIST: &str = "Resize Message List";
/// The chevron at the foot's right.
pub const SIDEBAR_MENU: &str = "Sidebar Menu";
/// The foot's sync mark.
pub const SYNC_NOW: &str = "Sync Now";
/// The row of account tiles at the sidebar's top.
pub const ACCOUNTS_IN_SPACE: &str = "Accounts in This Space";
/// The Space's name at the head of the sidebar.
pub fn the_space(name: &str) -> String {
    format!("The {name} Space")
}
/// A Space's dot in the sidebar's foot, and its menu.
pub fn space_named(name: &str) -> String {
    format!("{name} Space")
}
/// The handle of a Space's `number`th colour, on the colour field.
pub fn space_colour(number: usize) -> String {
    format!("Colour {number}")
}
/// Settings › Spaces' list under the Spaces, which holds New Space.
pub const ADD_A_SPACE: &str = "Add a Space";
/// The keys Settings list under the keys, which holds Make a Key and Import.
pub const ADD_A_KEY: &str = "Add a Key";
/// Settings › Rules' list under the rules, which holds New Rule.
pub const ADD_A_RULE: &str = "Add a Rule";
/// An account's page in Settings: the list of the other addresses it sends as.
pub const ALIASES: &str = "Aliases";
/// The "+" after the account tiles.
pub const ADD_ACCOUNT: &str = "Add Account";
/// The sync mark while an account in view waits for its sign-in: a press asks about it again.
pub const SIGN_IN_AGAIN: &str = "Sign In Again";

/// The button that signs one account in again, by its name.
pub fn sign_in_again_to(name: &str) -> String {
    format!("Sign In Again to {name}")
}
pub const FAVOURITES: &str = "Favourites";
pub const PLACES: &str = "Places";
pub const FOLDERS: &str = "Folders";

/// An account's page in Settings: the menu of the folder that plays a role, "Sent Folder".
pub fn folder_for(role: &str) -> String {
    format!("{role} Folder")
}

/// A row's menu: "Actions for Projects".
pub fn actions_for(name: &str) -> String {
    format!("Actions for {name}")
}

// The list's toolbar.
pub const SHOW_SIDEBAR: &str = "Show Sidebar";
/// The search shown across the list's header while it narrows the list: a press brings the panel
/// back over it.
pub const EDIT_SEARCH: &str = "Edit Search";
/// The × at the end of the search shown, which lets go of it.
pub const CLEAR_SEARCH: &str = "Clear Search";
pub const EDIT_VIEW: &str = "Edit View";
/// The Saved-view editor's button that forgets the view.
pub const DELETE_VIEW: &str = "Delete View";
pub const NEW_MESSAGE: &str = "New Message";
pub const MORE: &str = "More";
/// The selection bar's button for the actions it has no room for, and their menu.
pub const MORE_ON_SELECTED: &str = "More actions on the selection";
/// The menu the ⋯ opens.
pub const LIST_OPTIONS: &str = "List options";
/// The button whose menu sorts the list and narrows it.
pub const FILTER: &str = "Filter";

// The composer's foot.
/// Send ▾: not "Send", which is the button beside it.
pub const MESSAGE_OPTIONS: &str = "Message Options";

/// A selection bar's button: "Move to Inbox the 3 selected".
pub fn on_selected(action: &str, count: usize) -> String {
    format!("{action} the {count} selected")
}
/// The selection bar's Delete Forever, shown while Trash or Spam is.
pub const DELETE_FOREVER: &str = "Delete Forever";
pub fn delete_selected_forever(count: usize) -> String {
    format!("Delete the {count} selected forever")
}
/// The selection bar's last button: unpick every row.
pub const CLEAR_THE_SELECTION: &str = "Clear the selection";
/// The paperclip on a row whose conversation carries files.
pub const HAS_ATTACHMENTS: &str = "Has Attachments";
/// The mark beside a VIP's name, in a row and the reader: its name and its tooltip.
pub const VIP: &str = "VIP";

/// The pencil on the row of a conversation with a reply still being written.
pub const UNSENT_REPLY: &str = "Unsent reply";
/// The composer's mark: changes that are not saved yet.
pub const NOT_YET_SAVED: &str = "Not saved yet";
/// The composer's mark: the page is kept on this computer.
pub const SAVED_HERE: &str = "Saved on this computer";
/// The composer's mark: the server's copy says what the page says.
pub const SAVED_ON_SERVER: &str = "Saved on the server";
/// The mark on a draft's row whose account keeps drafts on its server, when it is not there.
pub const ONLY_HERE: &str = "Only on this computer";

/// The mark of a send that failed and is not tried again by itself: on the draft's row, on the
/// conversation it answers, and on the sidebar's Drafts.
pub const NOT_SENT: &str = "Not sent";
/// The mark of a send that keeps failing and is still tried: on the same places as [`NOT_SENT`].
pub const NOT_SENT_YET: &str = "Not sent yet";
/// `said` of a send, with the server's words for why.
pub fn with_reason(said: &str, why: &str) -> String {
    format!("{said}: {why}")
}
/// The mark on the row of a draft on its way.
pub const WAITING_TO_SEND: &str = "Waiting to send";
/// The mark on the row of a conversation whose reply is on its way.
pub const REPLY_WAITING: &str = "Reply waiting to send";
/// The same mark while the reply is held for its time.
pub fn reply_leaves(when: &str) -> String {
    format!("Reply leaves {when}")
}
/// The sidebar's foot, while a vacation reply is on with no end.
pub const VACATION_ON: &str = "Vacation reply on";
pub fn vacation_on_until(when: &str) -> String {
    format!("Vacation reply on until {when}")
}
/// The mark on a row of Snoozed: when it comes back.
pub fn snoozed_until(when: &str) -> String {
    format!("Snoozed until {when}")
}
/// The mark on a conversation that has come back from its snooze and not been opened since.
pub fn back_from_snooze(when: &str) -> String {
    format!("Back from snooze, {when}")
}
/// The mark of a muted conversation, on its row and over it when it is open.
pub const MUTED: &str = "Muted";
/// An open conversation's labels and whether it is muted, under its subject.
pub const LABELS_OF_THIS: &str = "Labels";
/// The account's mark on an open message, while there are several: which one it came to.
pub fn came_to(account: &str) -> String {
    format!("Came to {account}")
}
/// The mark on a row of Waiting: when its reminder comes due.
pub fn reminds_you(when: &str) -> String {
    format!("Reminds you {when}")
}

/// A row's name with what one of its marks says: "Sam, Lunch, 10:02, Unsent reply".
pub fn with_mark(row: &str, mark: &str) -> String {
    format!("{row}, {mark}")
}

/// Settings › General › VIPs: a VIP's Remove, for the person it names.
pub fn remove_vip(who: &str) -> String {
    format!("Remove {who} from VIPs")
}

/// Settings › General › VIPs: a suggestion's Add, for the person it names.
pub fn add_vip(who: &str) -> String {
    format!("Add {who} to VIPs")
}

/// The flag before the reader's subject: "Flagged Orange".
pub fn flagged(hue: mail_domain::Hue) -> String {
    format!("Flagged {}", super::menus::hue(hue))
}

/// The contact editor's Save, for the person it names.
pub fn save_contact(address: &str) -> String {
    format!("Save the Name for {address}")
}

/// Remove, beside a sender the person said is fine.
pub fn warn_about_again(sender: &str) -> String {
    format!("Warn About {sender} Again")
}

/// A blocked sender's Remove.
pub fn unblock(sender: &str) -> String {
    format!("Stop Blocking {sender}")
}

/// The field and Add of the blocked senders.
pub const ADD_BLOCKED_SENDER: &str = "Add a Blocked Sender";
/// The field and Add of the trusted senders.
pub const ADD_TRUSTED_SENDER: &str = "Add a Trusted Sender";
/// The field and Add of the senders not warned about.
pub const ADD_NOT_WARNED: &str = "Add a Sender Not to Warn About";

/// A trusted sender's Remove.
pub fn stop_loading_images(sender: &str) -> String {
    format!("Stop Loading Images from {sender}")
}

/// An account's row in Settings, which opens its page.
pub fn details_for(account: &str) -> String {
    format!("Details for {account}")
}

/// A rule page's Save.
pub const SAVE_RULE: &str = "Save Rule";

// Peek.
/// A stored attachment's tile in the reader's strip, which opens it in Peek.
pub fn preview(name: &str) -> String {
    format!("Preview {name}")
}
/// A PDF's page buttons in Peek.
pub const PREVIOUS_PAGE: &str = "Previous Page";
pub const NEXT_PAGE: &str = "Next Page";
// The day and time picker.
/// A button that opens a choice, named with what it holds: "Hour, 14".
pub fn holding(label: &str, value: &str) -> String {
    format!("{label}, {value}")
}
/// The button that takes a chosen time away.
pub fn clear(label: &str) -> String {
    format!("Clear {label}")
}
pub const DAY: &str = "Day";
pub const MONTH: &str = "Month";
pub const YEAR: &str = "Year";
pub const HOUR: &str = "Hour";
pub const MINUTE: &str = "Minute";
// ⌘F's find over the open conversation, in the search card.
/// The card's field while it finds in the message.
pub const FIND_IN_MESSAGE: &str = "Find in Message";
/// Peek showing a link's card.
pub const LINK_DESTINATION: &str = "Link Destination";
/// A PDF's page in Peek, counted from 1: the picture's description.
pub fn page_picture(name: &str, page: u32) -> String {
    format!("{name}, page {page}")
}

// The reader: a calendar invitation's disclosure, named for what pressing it does.
pub const SHOW_DETAILS: &str = "Show Details";
pub const HIDE_DETAILS: &str = "Hide Details";

// The reader: an earlier message folded to one line, named for what pressing it does.
pub fn open_message(sender: &str) -> String {
    format!("Show Message from {sender}")
}
/// A rule's condition row's menu of what it looks at.
pub const CONDITION_FIELD: &str = "Condition field";
/// A rule's condition row's menu of how it tests.
pub const CONDITION_TEST: &str = "Condition test";
/// A rule's condition row's button that takes it away.
pub const REMOVE_CONDITION: &str = "Remove Condition";
/// An account tile's right-click menu.
pub const ACCOUNT_MENU: &str = "Account";
/// The mark on a message that has been replied to.
pub const REPLIED: &str = "Replied";
/// The mark on a message that has been forwarded.
pub const FORWARDED: &str = "Forwarded";
/// What a list row is called, as it is drawn: who, whether it is unread, starred, replied to or
/// forwarded, muted or has attachments, its subject and its date.
pub fn row(
    who: &str,
    unread: bool,
    starred: bool,
    answered: ReplyMarks,
    (mute, files): (Mute, &Attachments),
    subject: &str,
    date: &str,
) -> String {
    let marks = [
        (unread, "unread"),
        (starred, "starred"),
        (answered.contains(ReplyMark::Replied), "replied"),
        (answered.contains(ReplyMark::Forwarded), "forwarded"),
        (mute == Mute::Muted, "muted"),
        (
            matches!(files, Attachments::Present { .. }),
            "has attachments",
        ),
    ]
    .into_iter()
    .filter_map(|(is, word)| is.then_some(word));
    [who]
        .into_iter()
        .chain(marks)
        .chain([subject, date])
        .collect::<Vec<_>>()
        .join(", ")
}

/// A sidebar row or account tile named with the unread count it shows: "Inbox, 65 unread".
pub fn with_unread(name: &str, unread: u64) -> String {
    format!("{name}, {unread} unread")
}

/// A failed attachment's Try Again, naming the file.
pub fn try_again_to_download(name: &str) -> String {
    format!("Try again to download {name}")
}

/// Settings › Signatures: an address's New Signature row.
pub fn new_signature_for(address: &str) -> String {
    format!("New Signature for {address}")
}

/// A template's row in a list of them: its ×, naming the one it deletes.
pub fn delete_template(name: &str) -> String {
    format!("Delete template “{name}”")
}

/// A signature's page: Delete Signature, naming the one it deletes.
pub fn delete_signature(name: &str) -> String {
    format!("Delete Signature {name}")
}

/// The composer's menu of how large pictures are sent.
pub const PICTURE_SIZE: &str = "Picture Size";

/// An attachment tile's menu, naming the file.
pub fn attachment_menu(name: &str) -> String {
    format!("Actions for {name}")
}

/// Settings' Choose… for the folder Save writes into.
pub const CHOOSE_DOWNLOADS_FOLDER: &str = "Choose Folder for Attachments";

// The composer's format bar.
/// The pop-up of text sizes.
pub const TEXT_SIZE: &str = "Text Size";
pub const FONT: &str = "Font";
/// The button that shows the colours, and the row of them.
pub const TEXT_COLOUR: &str = "Text Colour";
/// The pull-down of alignment, indentation and quote level.
pub const PARAGRAPH: &str = "Paragraph";
/// Settings › Contacts: the button beside the search, which makes either.
pub const ADD_CONTACT_OR_GROUP: &str = "Add Contact or Group";

/// The files a message has, or one being written carries.
pub const ATTACHMENTS: &str = "Attachments";
/// The cross on a file of the message being written.
pub fn remove_file(name: &str) -> String {
    format!("Remove {name}")
}

/// A member's remove button on a group's page.
pub fn remove_member(who: &str) -> String {
    format!("Remove {who} from the group")
}

/// A card's photo, where it stands for the person.
pub fn photo_of(name: &str) -> String {
    format!("Photo of {name}")
}
/// The invitation card's Cancel while a new time is being written.
pub const CANCEL_PROPOSAL: &str = "Cancel proposal";
/// The search header's button that asks the servers of the accounts in view to search the line.
pub const SEARCH_ON_SERVER: &str = "Search on Server";
/// The same button once they have answered for this line.
pub const SEARCH_ON_SERVER_AGAIN: &str = "Search on Server Again";

// The window's own controls.
pub const ALL_ACCOUNTS: &str = "All accounts";
pub const WORKING: &str = "Working";
pub const MENU: &str = "Menu";
pub const STAR_THIS: &str = "Star this thread";
pub const UNSTAR_THIS: &str = "Unstar this thread";

pub fn sync_contacts_of(address: &str) -> String {
    format!("Sync Contacts of {address}")
}

pub fn sync_contacts_now(name: &str) -> String {
    format!("Sync Contacts of {name} Now")
}

pub fn sign_in_for_contacts(address: &str) -> String {
    format!("Sign In to Sync Contacts of {address}")
}

pub fn remove_address_book(name: &str) -> String {
    format!("Remove Address Book {name}")
}

/// The sidebar's line that says which profile the window is of.
pub fn profile_shown(name: &str) -> String {
    format!("Profile: {name}")
}

/// Open, on a profile's page.
pub fn open_profile(name: &str) -> String {
    format!("Open {name} in Its Window")
}

/// Remove Profile…, on a profile's page.
pub fn remove_profile(name: &str) -> String {
    format!("Remove Profile {name}")
}

/// The help button beside the search field.
pub const SEARCH_TIPS: &str = "Search Tips";
/// The shortcuts sheet's field.
pub const FILTER_SHORTCUTS: &str = "Search Shortcuts";
/// The text a problem report would share.
pub const REPORT_TEXT: &str = "What Would Be Shared";

/// A field of one of an account's addresses, where it has several.
pub fn for_address(field: &str, address: &str) -> String {
    format!("{field}, {address}")
}
