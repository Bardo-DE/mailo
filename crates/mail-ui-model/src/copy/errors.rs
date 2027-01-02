//! Errors and remedies the window words itself.
//!
//! Case: Sentence case, a capital and a full stop; say what to do when there is something to do.

/// Who a sign-in is for, when the account has no name to say.
pub const THIS_ACCOUNT: &str = "this account";

// A folder change refused.
pub const POP3_NO_FOLDERS: &str = "POP3 has no folders.";
/// A label that was not made: usually because another already has its name, or one the server
/// would take for it.
pub const LABEL_NOT_MADE: &str = "The label couldn’t be made. Another label may already use that name, or one the server would take for it.";
pub const LOCAL_HAS_LABELS: &str = "Local mail has labels, not folders.";
pub const ACCOUNT_GONE: &str = "That account isn’t here any more.";

// A push relay's address refused, said under the field on the account's page.
pub const RELAY_NOT_AN_ADDRESS: &str =
    "Enter the relay\u{2019}s web address, starting with https://.";
pub const RELAY_NOT_HTTPS: &str = "The relay\u{2019}s address must start with https://.";
pub const RELAY_EXTRAS: &str =
    "The relay\u{2019}s address can\u{2019}t have a query, a fragment or a password.";
pub const RELAY_NOT_KEPT: &str = "The relay couldn\u{2019}t be saved. Try again.";

/// Add Account: a provider picked with an address at another provider's own domain (iCloud with
/// a Gmail address, as an Apple ID often is).
pub fn address_at_other_provider(
    address: &str,
    other: &str,
    picked: &str,
    own: &[String],
) -> String {
    let at: Vec<String> = own.iter().map(|domain| format!("@{domain}")).collect();
    let at = match at.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {last}", rest.join(", ")),
    };
    format!(
        "{address} belongs to {other}. {picked} needs your {picked} address, one ending in {at}."
    )
}

pub fn special_folder(path: &str, special: &str) -> String {
    format!("“{path}” is the account’s {special} folder and can’t be changed.")
}

pub fn folder_holds(path: &str, messages: &str) -> String {
    format!("“{path}” holds {messages} and was kept.")
}

/// Why something did not happen when the work doing it broke off; what broke it is in the log.
pub const BROKE_OFF: &str = "it stopped unexpectedly";

/// The step for something asked of an account whose syncing is paused.
pub fn turn_on_syncing(address: &str) -> String {
    format!("Turn on syncing for {address} in Settings")
}

/// A key or file job that stopped before it was done, and why.
pub fn stopped_early(why: &str) -> String {
    format!("Stopped early: {why}")
}

pub fn folder_exists(name: &str) -> String {
    format!("A folder called “{name}” already exists.")
}

pub fn folder_unknown(name: &str) -> String {
    format!("“{name}” is no longer on the server. Sync to refresh.")
}

pub fn folder_has_children(name: &str) -> String {
    format!("“{name}” has folders inside it. Move or delete those first.")
}

pub fn bad_folder_name(name: &str, why: &str) -> String {
    super::because(&format!("“{name}” can’t be a folder name"), why)
}

pub fn nothing_changed(why: &str) -> String {
    super::because("Couldn’t change that", why)
}

// A new folder's name refused before the server is asked.
pub const TYPE_A_NAME: &str = "Type a name first.";
// What Add Address Book says under a field left empty.
pub const TYPE_A_BOOK_ADDRESS: &str = "Type the address book’s address.";
pub const TYPE_A_USER_NAME: &str = "Type the user name.";
pub const TYPE_A_PASSWORD: &str = "Type the password.";
pub const NAME_STARTS_WITH_FLAG: &str = "A folder name can’t start with “\\”.";
pub const NO_SUBFOLDERS: &str = "This server has no subfolders.";

pub fn name_has_delimiter(delimiter: char) -> String {
    format!("A folder name can’t contain “{delimiter}”.")
}

/// A file picked to import that could not be read.
pub fn cannot_read(name: &str) -> String {
    format!("Can’t read {name}.")
}

/// A choice in Settings with nowhere to be written.
pub const NO_CONFIG_DIRECTORY: &str = "There’s nowhere to save this.";

/// A rule or vacation reply kept here that its server did not take.
pub fn not_on_server(why: &str) -> String {
    super::because("Kept on this computer, but the server refused it", why)
}

/// Rules and a reply a server took nothing of, running a script made elsewhere.
pub fn other_script_runs(script: &str) -> String {
    format!("Kept on this computer, but not running: the server runs another script, “{script}”.")
}

/// A vacation reply on a server that sends none.
pub const NO_SERVER_REPLY: &str =
    "Kept on this computer, but this server can’t send vacation replies.";

/// A vacation reply yet to begin, on a server that cannot start one by date.
pub const REPLY_NOT_STARTED: &str = "Kept on this computer, but this server can’t start a reply \
    by date. mailo sends it on the day it starts, if it’s open then.";

/// Under [`super::titles::use_graph`]: why it is asked.
pub const IMAP_REFUSED: &str = "Microsoft refused IMAP for this account, perhaps because it is \
    turned off. Microsoft Graph still works.";

/// A link's card, when the link's text names another place than the one it goes to.
pub fn link_goes_elsewhere(goes_to: &str, claims: &str) -> String {
    format!("This link says {claims} but goes to {goes_to}.")
}

/// Under a message's head when the sender's domain says the server that sent it is not its own.
pub fn may_not_be_from(sender: &str) -> String {
    format!("This may not be from {sender}")
}

/// A Space's name field, emptied.
pub const SPACE_NEEDS_A_NAME: &str = "A Space needs a name.";

/// Why a `keyboard.json` naming one action twice cannot be used.
pub fn key_given_twice(action: &str) -> String {
    format!("{action} is given a key twice.")
}

/// Send pressed with nobody to send to: To's error.
pub const ADD_A_RECIPIENT: &str = "Add at least one person to send to.";

/// A saved file that is no longer where it was saved.
pub fn moved_or_deleted(name: &str) -> String {
    format!("{name} was moved or deleted.")
}

// A failure whose own words are a library's: the detail goes to the log, and the window says
// one of these (`ui::remedy::plainly`).
/// Mail, a rule or a setting kept on this computer that could not be read.
pub const NOT_READ_HERE: &str = "This couldn’t be read from this computer. Try again.";
/// A change that could not be written on this computer.
/// A change asked for as the app was closing, which was not made.
pub const NOT_KEPT_CLOSING: &str = "The app was closing, so the change wasn\u{2019}t saved.";
/// A folder opened from a window that has closed, which was not fetched.
pub const WINDOW_CLOSED: &str = "The window closed before the folder was fetched.";
pub const NOT_KEPT_HERE: &str = "mailo couldn’t write to this computer. Try again.";
/// A file put where only a picture of the body's kinds can go.
pub fn not_a_picture(name: &str) -> String {
    format!("{name} isn’t a PNG, JPEG, GIF or WebP picture, so it can’t go here.")
}
/// A picture that would take the pictures in a body past `limit`.
pub fn pictures_too_large(name: &str, limit: &str) -> String {
    format!("{name} wasn’t added. The pictures would come to more than {limit}.")
}
/// An attachment that could not be written to the downloads folder.
pub const ATTACHMENT_NOT_SAVED: &str = "The attachment couldn’t be saved.";
/// An attachment the system would not open.
pub const ATTACHMENT_NOT_OPENED: &str = "The attachment couldn’t be opened.";
/// A rule run over the mail already here that stopped part way.
pub const RULE_STOPPED: &str = "The rule stopped before it finished. Try again.";
/// A downloaded file the system would not open.
pub const FILE_NOT_OPENED: &str = "The file couldn’t be opened.";
/// A downloaded file the file manager would not show.
pub const FILE_NOT_SHOWN: &str = "The file couldn’t be shown in its folder.";

// Settings › Vacation Reply, refusing what its fields say.
pub const REPLY_NEEDS_SUBJECT: &str = "The reply needs a subject.";
pub const REPLY_NEEDS_BODY: &str = "The reply needs something to say.";
/// “Until” already gone: `when` is it, in the clock's words.
pub fn until_passed(when: &str) -> String {
    format!("“Until” has passed: {when}.")
}
pub const UNTIL_BEFORE_FROM: &str = "“Until” has to be after “From”.";
pub fn not_an_address(word: &str) -> String {
    format!("“{word}” isn’t an address.")
}
pub fn already_sends_as(address: &str) -> String {
    format!("This account already sends as {address}.")
}
pub const ADD_AN_ADDRESS: &str = "Add an address to reply for.";

// Remove Account, refused: why nothing was removed.
pub const ACCOUNT_ALREADY_GONE: &str = "This account is already gone.";
pub const LOCAL_NOT_REMOVABLE: &str = "Local mail can’t be removed like an account.";
pub const KEYRING_WOULD_NOT_FORGET: &str = "The keyring wouldn’t forget the saved sign-in, so nothing was removed. Unlock the keyring and try again.";
pub const STILL_SENDING: &str =
    "A message is still being sent from this account. Remove it once that has finished.";
pub fn nothing_removed(why: &str) -> String {
    format!(
        "{} The saved sign-in is already forgotten, so it will ask you to sign in again.",
        super::because("Nothing was removed", why)
    )
}

/// Why "Check for mail when quit" is off again: the system's reason, and what to do.
pub fn login_item_not_registered(why: &str) -> String {
    format!(
        "{} Try again later.",
        super::because("Mail won’t be checked while mailo is quit", why)
    )
}

/// Why "Check for mail when quit" may still start at login: the system's reason.
pub fn login_item_not_removed(why: &str) -> String {
    super::because("mailo may still check for mail when you log in", why)
}

/// What macOS asks before a login item runs.
pub const ALLOW_LOGIN_ITEM: &str = "To check for mail while mailo is quit, turn mailo on in System Settings › General › Login Items.";

/// A banner's Archive for a conversation this mailbox no longer has.
pub const NOT_ARCHIVED: &str = "Couldn’t archive that conversation.";

/// A `mailto:` link whose message could not be made or opened.
pub fn mailto_not_opened(why: &str) -> String {
    super::because("Couldn’t open that link’s message", why)
}

/// `mailo open` with nothing after it.
pub const OPEN_NEEDS_THREAD: &str = "open needs a thread id: mailo open <thread>";

/// `mailo open` with more than one word after it.
pub const OPEN_TAKES_ONE_THREAD: &str = "open takes one thread id: mailo open <thread>";

/// `mailo open` with something after it that is not a thread id.
pub fn not_a_thread_id(given: &str) -> String {
    format!("{given:?} isn’t a thread id")
}

/// `mailo open --inbox` with no account after it.
pub const OPEN_INBOX_NEEDS_ACCOUNT: &str =
    "open --inbox needs an account id: mailo open --inbox <account>";

/// `mailo open --drafts` with no account after it.
pub const OPEN_DRAFTS_NEEDS_ACCOUNT: &str =
    "open --drafts needs an account id: mailo open --drafts <account>";

/// `mailo open --inbox` with something after it that is not an account id.
pub fn not_an_account_id(given: &str) -> String {
    format!("{given:?} isn’t an account id")
}

// Settings › Contacts.
pub const CONTACT_NEEDS_SOMETHING: &str = "A contact needs a name or an email address.";
pub const CONTACT_GONE: &str = "That contact is no longer here.";
pub const MERGE_NEEDS_TWO: &str = "Choose two or more contacts to merge.";
pub const GROUP_NEEDS_A_NAME: &str = "A group needs a name.";
pub const GROUP_GONE: &str = "That group is no longer here.";
pub const PHOTO_TOO_LARGE: &str = "That picture is too large for a contact. Choose one under 1 MB.";
pub const NOT_A_PICTURE: &str = "That file isn’t a picture Contacts can use.";

/// A synced card or group is its address book's to delete.
pub fn in_address_book(name: &str) -> String {
    format!("“{name}” belongs to a synced address book. Delete it there.")
}

/// A change to something from a book that is only read.
pub fn in_read_only_book(name: &str) -> String {
    format!("“{name}” comes from a read-only address book. Change it there.")
}

/// A read receipt that could not be sent or declined: the mark stays, to try again.
pub const RECEIPT_NOT_KEPT: &str = "The answer to the read receipt couldn’t be kept. Try again.";

/// The relay key could not be kept in, or taken out of, the keyring.
pub const RELAY_KEY_NOT_KEPT: &str = "The relay key couldn’t be kept in the keyring.";

/// A settings change asked of a window that has no settings to change.
pub const NO_SETTINGS_TO_CHANGE: &str = "The window has no settings to change.";
// A calendar invitation and the calendar.
pub const NO_CALENDAR_TO_ADD_TO: &str = "There is no calendar that takes events.";

pub fn calendar_failed(why: &str) -> String {
    super::because("Couldn’t reach your calendar", why)
}

/// What handing an event to the calendar app could not do, said after [`calendar_failed`]'s
/// colon: a lowercase fragment, no full stop.
pub const EVENTS_FOLDER_NOT_MADE: &str = "the events folder couldn’t be made";
/// See [`EVENTS_FOLDER_NOT_MADE`].
pub const EVENT_FILE_NOT_WRITTEN: &str = "the event file couldn’t be written";
/// See [`EVENTS_FOLDER_NOT_MADE`]; `why` is the system's reason.
pub fn event_file_not_opened(why: &str) -> String {
    format!("the event file couldn’t be opened: {why}")
}

pub fn calendar_not_updated(why: &str) -> String {
    super::because("Couldn’t update your calendar", why)
}

/// The sign-in question, asked again after a sign-in that has fetched nothing.
pub const SIGN_IN_DID_NOT_HELP: &str = "Signing in didn’t help.";

/// Add Account, for a sign-in that was made to an account then refused mail access.
pub const MAIL_REFUSED: &str =
    "You’re signed in and the account is kept, but it can’t get mail yet.";
pub const SENDING_REFUSED: &str =
    "The account is kept and receives mail, but the server for sending refused the sign-in.";

// Add Account: why a server will probably not take a password, under its refusal.
pub const GOOGLE_WANTS_APP_PASSWORD: &str =
    "Google takes an app password here, not your account’s password.";
pub const MICROSOFT_REFUSES_PASSWORDS: &str =
    "Microsoft doesn’t take passwords here. Sign in with Microsoft instead.";

// Add Account: why no account came of a sign-in.
pub const SIGN_IN_REFUSED: &str = "That sign-in didn’t work.";
pub const SERVER_UNREACHABLE: &str =
    "The server couldn’t be reached. Check the address and your connection.";
pub const ANSWER_UNREADABLE: &str = "The server’s answer couldn’t be read.";
pub fn needs_client_id(provider: &str) -> String {
    format!("Signing in to {provider} needs a client ID of your own.")
}
pub const SIGN_IN_FORBIDDEN: &str = "Your organisation or the provider doesn’t allow this.";
pub const ACCOUNT_NOT_SAVED: &str = "The account couldn’t be saved.";
pub const KEYRING_NOT_REACHED: &str =
    "The sign-in couldn’t be saved. Unlock or start your system’s keyring, then try again.";
/// The address is at another provider than the one picked; the detail says which.
pub const ADDRESS_ELSEWHERE: &str = "That address is another provider’s.";
/// Over servers only unsigned DNS named, before the password goes to them.
pub const CHECK_THE_SERVERS: &str = "Check these servers. Your password hasn’t been sent.";

/// Add Account: under the field whose text cannot be right.
pub fn field_not_valid(label: &str) -> String {
    format!(
        "The {} isn’t valid. Check it and try again.",
        label.to_lowercase()
    )
}
/// Add Account: the browser sign-in ended before it answered.
pub const SIGN_IN_STOPPED: &str = "The sign-in stopped.";

/// The pill over a link whose words name one place and whose address is another: "Goes to
/// **evil.example**, not bank.example".
pub const GOES_TO: &str = "Goes to ";
pub fn not_the_shown(shown: &str) -> String {
    format!(", not {shown}")
}

/// Under the link field: what was typed is not a link a message can carry.
pub fn not_a_link(typed: &str) -> String {
    format!("“{typed}” isn’t a web or mail link")
}

// Contact sync: why a source did not sync.
pub const CONTACTS_SIGN_IN: &str = "The sign-in no longer works. Sign in again.";
pub const CONTACTS_PERMISSION: &str = "Permission to read contacts is missing.";
pub const CONTACTS_UNREACHABLE: &str = "The server couldn’t be reached. It will be tried again.";
pub const CONTACTS_REFUSED: &str = "The server refused the request. It will be tried again.";
pub const CONTACTS_KEYRING: &str = "The keyring couldn’t be read. Unlock it and try again.";
pub const CONTACTS_FAILED: &str = "Contacts couldn’t be synced. It will be tried again.";

// Why contact sync was not turned on.
pub const CONTACTS_NOT_OFFERED: &str = "This account’s provider has no contacts to sync.";
pub const CONTACTS_CANCELLED: &str = "Sign-in cancelled. Mail works as before.";
pub const CONTACTS_TIMED_OUT: &str = "The sign-in took too long. Mail works as before.";
pub const CONTACTS_NOT_GIVEN: &str =
    "Permission to read contacts wasn’t given. Mail works as before.";
pub const CONTACTS_LEFT_OUT_MAIL: &str = "That sign-in left out access to mail, so it wasn’t kept.";

pub fn contacts_other_account(asked: &str, signed: &str) -> String {
    format!("You signed in as {signed}, not {asked}. Mail works as before.")
}

pub fn contacts_not_turned_on(why: &str) -> String {
    super::because("Couldn’t turn on contact sync", why)
}

pub fn book_not_added(why: &str) -> String {
    super::because("Couldn’t add the address book", why)
}

/// Why a profile could not be named, made or removed, for a person in the window.
pub fn profile(failed: &mail_core::client::profile::Failed) -> String {
    use mail_core::client::profile::{Failed, ProfileError};
    let why = match failed {
        Failed::Refused(why) => why,
        Failed::Other(other) => return other.to_string(),
    };
    match why {
        ProfileError::Unknown(_) => "That profile is no longer there.".to_owned(),
        ProfileError::NameUnusable(_) => {
            "A profile needs a name, and one that doesn’t look like a profile id.".to_owned()
        }
        ProfileError::NameTaken(name) => format!("Another profile is already called “{name}”."),
        ProfileError::DefaultStays => super::status::DEFAULT_PROFILE_STAYS.to_owned(),
        ProfileError::BeingRemoved { name, .. } => {
            format!("“{name}” is partly removed. Remove it to finish.")
        }
        ProfileError::Claimed(name) => {
            format!("Another mailo is checking or removing “{name}”. Try again in a moment.")
        }
        ProfileError::Current(name) => {
            format!("This window shows “{name}”. To remove it, use another profile’s window.")
        }
        ProfileError::InUse(name) => format!(
            "“{name}” is in use by its window, or by a mailo command or mail check running for \
             it. Close that and try again."
        ),
        ProfileError::HasAccounts {
            name, addresses, ..
        } => {
            let count = match addresses.len() {
                1 => "1 account".to_owned(),
                n => format!("{n} accounts"),
            };
            format!(
                "“{name}” still has {count}: {}. Open it and remove each on its Account page in \
                 Settings. Their mail stays on the server.",
                addresses.join(", ")
            )
        }
        ProfileError::HasPrivateKeys { name, .. } => format!(
            "“{name}” still has private keys in the keyring. Open it and delete them in \
             Settings, on each account’s page and in Other Keys under Privacy, keeping a copy of \
             any you need to read old mail."
        ),
        ProfileError::UnreadableAccount(name) => {
            format!("“{name}” holds an account this mailo can’t read, so it can’t be removed.")
        }
        // The rest say which file is at fault, in their own words.
        _ => why.to_string(),
    }
}

// Why mailo could not start, over one button, Quit. Each ends by saying the server's mail is safe.

/// A newer mailo wrote what is here.
pub const STARTUP_NEWER: &str = "A newer version of mailo saved your data here. Update mailo to open it. Your mail on the server is untouched.";
/// No room left to write.
pub const STARTUP_FULL: &str = "The disk is full. Free some space, then open mailo again. Your mail on the server is untouched.";
/// A file that is corrupt; its path follows.
pub const STARTUP_DAMAGED: &str =
    "This file is damaged, and was left as it is. Your mail on the server is untouched.";
/// No directory for this user to keep anything in.
pub const STARTUP_NO_FOLDER: &str = "There is no folder to keep mail in: set HOME or XDG_DATA_HOME. Your mail on the server is untouched.";
/// Any other file or folder that cannot be used; its path and why follow.
pub const STARTUP_UNUSABLE: &str =
    "mailo can’t use its files. Your mail on the server is untouched.";
/// The window itself could not be opened; why follows.
pub const STARTUP_NO_WINDOW: &str =
    "The window couldn’t open. Your mail on the server is untouched.";

/// Under a typed path to a folder a Flatpak does not share, where what is saved would be lost.
pub const NOT_SHARED_BY_SANDBOX: &str = "Use Folder… to save outside Downloads";

pub fn label_exists(name: &str) -> String {
    format!("A label called “{name}” already exists.")
}

pub fn label_is_folder(name: &str) -> String {
    format!(
        "“{name}” is also a folder on the server. Delete it in your webmail, which keeps the mail."
    )
}

/// A label that was gone by the time it was changed.
pub const LABEL_GONE: &str = "That label is gone.";

/// Why text typed for a list of senders was not taken.
pub fn sender_refused(why: &mail_domain::PatternError) -> String {
    use mail_domain::PatternError;
    match why {
        PatternError::Blank => "Type an address or @domain.".to_owned(),
        PatternError::NotASender(_) => "That isn’t an address or @domain.".to_owned(),
        PatternError::PublicDomain(domain) => {
            format!("Anyone can have an address at {domain}, so add its addresses one by one.")
        }
    }
}

/// A lookup that its domain answered with no key.
pub fn no_published_key(address: &str) -> String {
    format!("{address}’s domain publishes no OpenPGP key for it.")
}

#[cfg(test)]
mod profile_tests {
    use mail_core::client::profile::{
        Failed, Leaving, LocalMail, Profile, ProfileError, ProfileId, Stage,
    };

    #[test]
    fn a_refused_removal_says_why_and_who_holds_the_profile() {
        let said = |why| super::profile(&Failed::Refused(why));
        assert!(said(ProfileError::DefaultStays).contains("default profile can’t be removed"));
        let in_use = said(ProfileError::InUse("Work".to_owned()));
        assert!(in_use.contains("“Work” is in use"), "{in_use}");
        assert!(in_use.contains("window"), "{in_use}");
    }

    #[test]
    fn the_question_names_what_is_lost_and_what_stays() {
        let id = ProfileId::try_from("1a2b3c4d".to_owned()).expect("a profile id");
        let asked = crate::copy::confirm::remove_profile_loses(&Leaving {
            profile: Profile::named(id, "Work".to_owned()),
            folder: "profiles/1a2b3c4d".into(),
            local: vec![LocalMail {
                address: "Archive".to_owned(),
                messages: 12,
            }],
            stage: Stage::Untouched,
        });
        for part in [
            "It holds 1 account.",
            "Archive holds 12 messages kept only on this computer",
            "drafts that aren’t on a mail server",
            "Mail on mail servers stays there.",
        ] {
            assert!(asked.contains(part), "no {part:?} in {asked}");
        }
    }
}
