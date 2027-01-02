//! Field labels, placeholders and help lines.
//!
//! Case: Labels in sentence case ("Display name"); help lines are sentences, with a capital and a full stop.

/// ⌘F's field over the open conversation, while nothing is typed.
pub const FIND: &str = "Find";
/// The composer's emoji picker: its field's label and placeholder. A field that searches says
/// "Search", as Settings › Contacts' does.
pub const SEARCH_EMOJI: &str = "Search emoji";
/// The composer's To field, while nobody is in it.
pub const ADD_A_PERSON: &str = "Add a person";
/// The saved-view sheet: an example of a name, and of a search it can list.
pub const SAVED_VIEW_NAME_EXAMPLE: &str = "Receipts";
pub const SAVED_VIEW_QUERY_EXAMPLE: &str = "from:shop.example has:attachment";
/// Its search while the view lists what it was saved with, which no words are kept of.
pub const SAVED_VIEW_QUERY_KEPT: &str = "What it was saved with";
/// The chip that says the card finds in the open message and not in the mail.
pub const IN_THIS_MESSAGE: &str = "In This Message";
/// A folder's name, being written: the field's label and a rename's placeholder.
pub const FOLDER_NAME: &str = "Folder name";
/// A new folder's row and its field's placeholder.
pub const NEW_FOLDER: &str = "New folder";
/// Tidy Up's choice of how old a conversation must be.
pub const OLDER_THAN: &str = "Older than";
/// A person's name in the contact editor: the field's label and placeholder.
pub const NAME: &str = "Name";
/// A Space's page in Settings: its name's field, and what the field is called to a screen reader.
pub const SPACE_NAME: &str = "Space name";
/// A Space's page in Settings, and a label's editor: the row of its colours.
pub const COLOUR: &str = "Colour";
/// A Space's page in Settings: its own theme, System, Light or Dark.
pub const APPEARANCE: &str = "Appearance";
/// The saved-view sheet: what the view's list sorts by.
pub const SORT_BY: &str = "Sort by";

// Settings › General's footnotes, each said only where a choice is unclear without it.
/// An account's switch: keep every message and attachment on this computer.
pub const DOWNLOAD_ALL_MAIL: &str = "Download all mail";
/// An account's page: whether its new mail notifies, and whether its contacts are kept in step.
pub const NOTIFY_OF_NEW_MAIL: &str = "Notify about new mail";
pub const SYNC_CONTACTS: &str = "Sync contacts";
/// An account's page: how often a timed pass checks it.
pub const CHECK_FOR_NEW_MAIL: &str = "Check for new mail";
/// An account's page: how far back its mail is downloaded.
pub const DOWNLOAD_MAIL_FROM: &str = "Download mail from";
/// A POP3 account's page: when the server's copy of a message goes.
pub const REMOVE_FROM_SERVER: &str = "Remove from server";
/// The keys Settings lists: the row that imports an OpenPGP key.
pub const OPENPGP_KEY: &str = "OpenPGP Key";
/// The keys Settings lists: the row that imports an S/MIME certificate or identity.
pub const SMIME_CERTIFICATE: &str = "S/MIME Certificate";

/// Redirect…'s one field: whom the message goes to, as the To row takes them.
pub const REDIRECT_TO: &str = "Redirect to";
pub const SOMEONE: &str = "name@example.com";
/// Under Redirect…'s field, before anything is typed.
pub const REDIRECT_HELP: &str = "Return sends it unchanged, from you.";
/// Under Redirect…'s field when Return is pressed with nothing typed.
pub const REDIRECT_TO_NOBODY: &str = "Type an address.";

/// Under the import's destination while that is an account's folder: this one leaves the computer.
pub const IMPORT_UPLOADS: &str = "Uploaded to the account";

/// The composer's body, while nothing is written in it.
pub const WRITE_OR_SLASH: &str = "Write, or type / for more";

/// ⌘K's field, while it is empty.
pub const SEARCH_EVERYTHING: &str = "Search mail, places and commands";

// Peek's facts about a calendar file, a contact card or a forwarded message.
pub const WHEN: &str = "When";
pub const WHERE: &str = "Where";
pub const ORGANISER: &str = "Organiser";
pub const REPEATS: &str = "Repeats";
pub const EMAIL: &str = "Email";
/// Settings › General › VIPs: the address to make a VIP, and its example.
pub const VIP_ADDRESS: &str = "Email address";
pub const VIP_ADDRESS_EXAMPLE: &str = "name@example.com";
/// The field that adds to a list of senders.
pub const SENDER: &str = "Address or @domain";
pub const SENDER_EXAMPLE: &str = "name@example.com or @example.com";
pub const PHONE: &str = "Phone";
pub const ORGANISATION: &str = "Organisation";
pub const FROM: &str = "From";
/// The composer's header row of the signature the message ends with.
pub const SIGNATURE: &str = "Signature";
pub const TO: &str = "To";
pub const DATE: &str = "Date";

// A rule's conditions, built from menus: what is looked at, how, and (for a state) which.
pub const SUBJECT: &str = "Subject";
pub const MESSAGE_TEXT: &str = "Message text";
pub const LABEL: &str = "Label";
/// Whether it came through a mailing list, and the two answers.
pub const MAILING_LIST: &str = "Mailing list";
pub const CAME_THROUGH: &str = "yes";
pub const CAME_DIRECT: &str = "no";
pub const ATTACHMENT: &str = "Attachment";
pub const ATTACHMENT_NAME: &str = "Attachment name";
pub const STATUS: &str = "Status";
pub const RECEIVED_BEFORE: &str = "Received before";
pub const RECEIVED_AFTER: &str = "Received after";
pub const CONTAINS: &str = "contains";
pub const LACKS: &str = "doesn’t contain";
pub const IS: &str = "is";
pub const IS_NOT: &str = "isn’t";
pub const HAS_ONE: &str = "has one";
pub const HAS_NONE: &str = "has none";
pub const UNREAD: &str = "Unread";
pub const READ: &str = "Read";
pub const STARRED: &str = "Starred";
pub const NOT_STARRED: &str = "Not starred";
pub const PINNED: &str = "Pinned";
pub const SNOOZED: &str = "Snoozed";
/// A date or a time nobody has chosen yet.
pub const A_DATE: &str = "Choose a Date";
pub const A_NEW_TIME: &str = "Choose a Time";
/// The row a rule's conditions sit in: every one has to match.
pub const WHEN_ALL_MATCH: &str = "When all of these match";
/// A rule's condition that there is no `what`.
pub fn without(what: &str) -> String {
    format!("No {}", what.to_lowercase())
}
/// A rule's conditions on one line, when any one of them is enough.
pub fn any_of(each: &[String]) -> String {
    each.join(" or ")
}
/// The same row, when any one of them is enough.
pub const WHEN_ANY_MATCH: &str = "When any of these match";
/// The choice between the two, and its words.
pub const MATCHES: &str = "Match";
pub const ALL_OF_THEM: &str = "All";
pub const ANY_OF_THEM: &str = "Any";
// A rule's size and age conditions.
pub const SIZE: &str = "Size";
pub const AGE: &str = "Age";
pub const IS_LARGER: &str = "is larger than";
pub const IS_SMALLER: &str = "is smaller than";
pub const IS_NEWER: &str = "is newer than";
pub const IS_OLDER: &str = "is older than";
/// Under a rule's conditions when one is a size: the server may count a message's size otherwise.
pub const SIZE_COUNTED_HERE: &str =
    "Sizes are counted on this computer, so a server may count a message differently.";
/// A size condition's field, while it is empty.
pub const A_SIZE: &str = "5M";
/// An age condition's field, while it is empty.
pub const AN_AGE: &str = "30d";
/// The switch under a rule's actions that runs it over the mail already here.
pub const APPLY_TO_EXISTING: &str = "Also apply to mail already here";
/// A rule's condition written as text: the field's name and its example.
pub const CONDITION: &str = "Condition";
pub const CONDITION_EXAMPLE: &str = "from:bank.example subject:statement";
/// Settings › General: which application opens email links.
pub const DEFAULT_MAIL_APP: &str = "Default mail app";
/// The application that opens email links, when it is mailo.
pub const THIS_APP: &str = "mailo";
/// The application that opens email links, when there is none.
pub const NO_MAIL_APP: &str = "None";

// Settings › Vacation Reply's form.
/// The switch, and its row.
pub const VACATION_REPLY: &str = "Vacation reply";
pub const AWAY_SUBJECT_EXAMPLE: &str = "Away until the 12th";
/// The reply's body: its row, its accessible name and its placeholder.
pub const REPLY: &str = "Reply";
pub const REPLY_BODY: &str = "The reply’s text";
pub const REPLY_TEXT: &str = "Reply text";
/// The addresses the reply answers mail for.
pub const ANSWERS_MAIL_TO: &str = "Answers mail to";
/// The name an account's own address goes out under, on its page in Settings.
pub const FULL_NAME: &str = "Full name";
/// Where replies to an alias go, when not to the alias itself.
pub const REPLY_TO: &str = "Reply-To";
/// What the name fields hold before anything is typed.
pub const FULL_NAME_EXAMPLE: &str = "Ada Lovelace";
/// What an alias's address field holds before anything is typed.
pub const ALIAS_EXAMPLE: &str = "ada@example.com";
/// What an alias's Reply-To field holds before anything is typed: the alias itself.
pub const REPLY_TO_EXAMPLE: &str = "The alias itself";
/// When it starts and stops; `FROM` is the start's.
pub const UNTIL: &str = "Until";
/// What a vacation reply with no start, and with no end, says of each.
pub const FROM_NOW: &str = "Now";
pub const UNTIL_OFF: &str = "Turned Off";

/// The file dialog's filter for `/` › Image: the pictures a body can show.
pub const PICTURES: &str = "Pictures";
/// The name a picture pasted into the body goes by, on the draft and in the message.
pub const PASTED_IMAGE: &str = "Pasted image.png";

/// An account's page in Settings: the rows of its servers and sign-in, by what each is.
pub mod account {
    pub const RECEIVING: &str = "Receiving";
    pub const SENDING: &str = "Sending";
    pub const SIGNS_IN: &str = "Signs in";
    /// A Microsoft 365 account's relay, through which Graph pushes new mail
    /// (`settings_window::push_relay`): the row's label, and the field's name to a screen reader.
    pub const PUSH_RELAY: &str = "Push relay";
    /// The field's placeholder while no relay is set.
    pub const PUSH_RELAY_EXAMPLE: &str = "https://relay.example.com/path-secret";
    /// What the ⓘ beside it says.
    pub const PUSH_RELAY_HELP: &str =
        "New mail arrives at once through a relay you deploy. Leave it empty to check on a timer.";

    // The rows the person edits on the account's page.
    /// The account's own name, written in the sidebar in place of its address.
    pub const DESCRIPTION: &str = "Description";
    /// The switch that pauses an account's syncing.
    pub const SYNC: &str = "Sync";
    pub const SYNC_THIS_ACCOUNT: &str = "Sync this account";
    /// The switch that keeps an account's labels on its server.
    pub const KEEP_LABELS_ON_THE_SERVER: &str = "Keep labels on the server";

    // The folders picked for roles, in the order the page lists them.
    pub const DRAFTS: &str = "Drafts";
    pub const SENT: &str = "Sent";
    pub const JUNK: &str = "Junk";
    pub const TRASH: &str = "Trash";
    pub const ARCHIVE: &str = "Archive";
    /// How much of the account's storage its server says is used.
    pub const STORAGE: &str = "Storage";
}

// A signature's page in Settings.
/// Its name's field, as a screen reader hears it.
pub const SIGNATURE_NAME: &str = "Signature name";
/// Which signature a new message starts with, and which a reply or a forward does.
pub const SIGN_NEW_MESSAGES: &str = "New messages";
pub const SIGN_REPLIES: &str = "Replies and forwards";
/// The choice of starting with no signature.
pub const NO_SIGNATURE: &str = "None";
// A person's card in Settings › Contacts, and a group's page.
pub const SEARCH_CONTACTS: &str = "Search contacts";
pub const ANOTHER_EMAIL: &str = "Add an address";
pub const ANOTHER_PHONE: &str = "Add a number";
pub const STREET: &str = "Street";
pub const CITY: &str = "City";
pub const REGION: &str = "State or region";
pub const POSTAL_CODE: &str = "Postal code";
pub const COUNTRY: &str = "Country";
pub const NOTE: &str = "Note";
pub const PHOTO: &str = "Photo";
pub const GROUP_NAME: &str = "Group name";
pub const ADD_MEMBERS: &str = "Add people by address";

/// The file dialog's filter for a contact's photo.
pub const PICTURE_FILES: &str = "Picture";

/// A Reply rule's field: the days it leaves before it answers the same sender again.
pub const REPLY_AGAIN_AFTER: &str = "Reply again after (days)";

/// What that field means.
pub const REPLY_AGAIN_FOOTER: &str =
    "A sender is answered once, then again only after this many days.";

/// The privacy relay's key, kept in the keyring.
pub const RELAY_KEY: &str = "Relay key";

/// The relay key's field, while none is kept.
pub const RELAY_KEY_PLACEHOLDER: &str = "Paste the key";

/// The relay key's field, once one is kept.
pub const RELAY_KEY_PLACEHOLDER_KEPT: &str = "Kept in the keyring";

/// The relay's address, while none is typed.
pub const RELAY_EXAMPLE: &str = "https://camo.example.com";

/// The proxy's address, while none is typed.
pub const PROXY_EXAMPLE: &str = "socks5h://127.0.0.1:9050";

/// What is wrong with the privacy relay or proxy chosen, said under the field that holds it. Until
/// it is mended, images wait rather than load straight from the sender.
pub fn route_problem(problem: crate::settings::RouteProblem) -> &'static str {
    use crate::settings::RouteProblem;
    match problem {
        RouteProblem::Relay => {
            "Use the relay\u{2019}s https:// address, such as https://camo.example.com."
        }
        RouteProblem::RelayKey => "Paste the key the relay was set up with.",
        RouteProblem::Proxy => {
            "Use an http://, https:// or socks5h:// address, such as socks5h://127.0.0.1:9050."
        }
    }
}
/// Settings › General: which calendar Add to Calendar uses.
pub const CALENDAR_FOR_INVITATIONS: &str = "Calendar for invitations";
/// The first of the calendar choices: whichever calendar takes events first.
pub const SEND_FROM: &str = "Send new messages from";
pub const AUTOMATIC: &str = "Automatic";
pub const FIRST_CALENDAR: &str = "First available";
/// The one calendar a handed-over event goes to where nothing lists calendars.
pub const DEFAULT_CALENDAR_APPLICATION: &str = "Default calendar application";
/// The proposed time's label.
pub const NEW_TIME: &str = "New time";
/// The card of an attendee's proposed time, and of a request for the latest version.
pub const PROPOSAL_NOTE: &str = "Proposes another time.";
pub const REFRESH_NOTE: &str = "Asks for the latest version.";
/// The tags at the head of those cards.
pub const PROPOSAL_TAG: &str = "Proposal";
pub const REFRESH_TAG: &str = "Refresh";
/// Settings › General's calendar row, before the calendars are listed: a calendar was chosen.
pub const CHOSEN_CALENDAR: &str = "Chosen";
/// The placeholder of the note beside an answer or a proposed time (its label is [`NOTE`]).
pub const NOTE_PLACEHOLDER: &str = "Add a note (optional)";

// Add Account: the list.
pub const SEARCH_PROVIDERS: &str = "Search providers";
pub const SEARCH: &str = "Search";
pub const PROVIDERS: &str = "Providers";
/// The row for any server that speaks the open protocols, in the list and in the add menu, and
/// what its server is called in a sentence.
pub const ANY_SERVER: &str = "IMAP or POP3";
pub const YOUR_EMAIL_SERVER: &str = "your email server";

// Add Account: the forms' labels, each with what its empty field shows.
pub const EMAIL_ADDRESS: &str = "Email address";
pub const EMAIL_ADDRESS_EXAMPLE: &str = "name@example.org";
pub const PASSWORD: &str = "Password";
pub const PASSWORD_HINT: &str = "Password or app password";
pub const APP_PASSWORD: &str = "App password";
pub const APP_PASSWORD_HINT: &str = "Paste your app password";
pub const SERVER_TYPE: &str = "Server type";
pub const INCOMING_SERVER: &str = "Server";
pub const INCOMING_SERVER_EXAMPLE: &str = "mail.example.org";
pub const SECURITY: &str = "Security";
/// Under the Security row of a draft to be signed or encrypted.
pub const PROTECTED_STAYS_HERE: &str = "Signed and encrypted drafts stay on this computer: a copy would be sent in the clear elsewhere.";
pub const PORT: &str = "Port";
pub const OUTGOING_SERVER: &str = "Outgoing server";
pub const OUTGOING_SERVER_EXAMPLE: &str = "smtp.example.org";
pub const OUTGOING_SECURITY: &str = "Outgoing security";
pub const OUTGOING_PORT: &str = "Outgoing port";
pub const SESSION_ADDRESS: &str = "Server web address";
pub const SESSION_ADDRESS_EXAMPLE: &str = "https://mail.example.org/session";
pub const ACCESS_TOKEN: &str = "Access token";
pub const ACCESS_TOKEN_HINT: &str = "Paste your token";
pub const USER_NAME: &str = "User name";
pub const USER_NAME_HINT: &str = "Same as your address";
// How a server speaks and is secured, as providers write it in their own help.
pub const IMAP: &str = "IMAP";
pub const POP3: &str = "POP3";
pub const JMAP: &str = "JMAP";
pub const SECURE_FROM_THE_START: &str = "Secure from the start (SSL/TLS)";
pub const SECURE_AFTER_CONNECTING: &str = "Secure after connecting (STARTTLS)";

/// The field a link is typed into.
pub const PASTE_A_LINK: &str = "Paste a link, then Enter";

// An address book added on its own.
pub const BOOK_ADDRESS: &str = "Server address";
pub const BOOK_ADDRESS_EXAMPLE: &str = "dav.example.org";

pub const PROFILE_NAME: &str = "Profile Name";

// The day and time picker.
/// Why its button cannot be pressed, while the choice is a time gone by.
pub const ALREADY_PASSED: &str = "Already passed";
/// The days named rather than dated on the day's wheel.
pub const YESTERDAY: &str = "Yesterday";
pub const TODAY: &str = "Today";
pub const TOMORROW: &str = "Tomorrow";

/// The rows of the keys list that add an OpenPGP key without a file.
pub const PASTED_KEY: &str = "Pasted OpenPGP key";
pub const KEY_BY_ADDRESS: &str = "OpenPGP key by address";

/// What an import of pasted keys calls what it read.
pub const PASTED_TEXT: &str = "The pasted text";
