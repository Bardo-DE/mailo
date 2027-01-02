//! Confirmations: the title and body of a sheet that asks before something is done.
//!
//! Case: The question in Title Case as a title, the body in sentence case with full stops; the buttons are [`super::controls`].

/// Asked on a Space's page in Settings before the Space goes: its name, or "this Space".
pub fn delete_space(name: &str) -> String {
    match name.trim() {
        "" => "Delete This Space?".to_owned(),
        name => format!("Delete “{name}”?"),
    }
}

/// What deleting a Space leaves: the mail, which is the accounts'.
pub const DELETE_SPACE_KEEPS: &str = "Your mail won’t be deleted. This can’t be undone.";

/// Asked on a POP3 account's page before Remove from Server is set to anything but Never.
pub const REMOVE_FROM_SERVER: &str = "Remove Mail From the Server?";

/// What choosing Remove from Server after `days` days does: a day count, never zero.
pub fn remove_from_server_after(days: u16) -> String {
    let days = days.max(1);
    format!(
        "Once a message is {days} {} old and kept on this computer, the next check removes the server’s copy. {CANT_BE_UNDONE}",
        if days == 1 { "day" } else { "days" }
    )
}

/// What choosing Remove from Server when deleted here does.
pub const REMOVE_FROM_SERVER_WHEN_DELETED: &str =
    "A message you delete here is removed from the server at the next check. This can’t be undone.";

/// The last line of an alert before something that has no way back.
pub const CANT_BE_UNDONE: &str = "This can’t be undone.";
/// Delete Forever on one message's own row.
pub const DELETE_THIS_MESSAGE: &str = "Delete This Message Forever?";

/// Asked of one conversation, or of several, before it is gone for good.
pub fn delete_conversations(count: usize) -> String {
    match count {
        1 => "Delete This Conversation Forever?".to_owned(),
        count => format!("Delete {count} Conversations Forever?"),
    }
}

/// Asked in a folder's row before the folder goes with the mail in it.
pub fn delete_folder(name: &str) -> String {
    format!("Delete “{name}”?")
}

/// Under [`delete_folder`]: the mail that goes with it.
pub fn delete_folder_loses(messages: &str) -> String {
    format!("The {messages} in it will be deleted too.")
}

/// Tidy Up with nothing to archive at the age chosen.
pub const TIDY_NOTHING: &str = "Nothing that old in the Inbox.";
/// Under Tidy Up's list: what it leaves alone.
pub const TIDY_SKIPS: &str = "Skips starred, pinned, snoozed and waiting mail.";
/// Under Tidy Up's list, when it names only some of what it archives.
pub fn tidy_more(count: usize) -> String {
    format!("{count} more")
}

/// Under [`super::titles::SETTINGS_UNREADABLE`], over each file and why: what each button does.
pub const SETTINGS_UNREADABLE_CHOICE: &str = "Use Defaults sets each file aside as “.bad” and starts from defaults. Quit leaves them as they are.";

/// Asked when mailo is quit while `count` messages have not left.
pub fn still_waiting(count: usize) -> String {
    match count {
        1 => "A Message Is Still Waiting to Send".to_owned(),
        count => format!("{count} Messages Are Still Waiting to Send"),
    }
}

/// Under [`still_waiting`]: what Quit Anyway does with them.
pub fn still_waiting_goes_later(count: usize) -> &'static str {
    match count {
        1 => "If you quit, it’s sent when you next open mailo.",
        _ => "If you quit, they’re sent when you next open mailo.",
    }
}

/// Under [`still_waiting`] once a send has begun: it may settle either way if mailo quits.
pub fn still_waiting_on_its_way(count: usize) -> &'static str {
    match count {
        1 => "If you quit now, it may or may not be sent, so look in Sent.",
        _ => "If you quit now, they may or may not be sent, so look in Sent.",
    }
}

/// Asked once at launch while another application opens email links; Settings › General's row
/// asks the same later.
pub const MAKE_DEFAULT_MAIL: &str = "Make mailo Your Default Mail App?";
/// Under [`MAKE_DEFAULT_MAIL`]: what changes, and where to change it back.
pub const MAKE_DEFAULT_MAIL_BODY: &str =
    "Email links will open a new message in mailo. You can change this in Settings.";

/// Asked on an account's page before Remove takes it from this computer.
pub fn remove_account(address: &str) -> String {
    format!("Remove {address}?")
}
/// What Remove takes and leaves: `mail` is how many messages are here, `server` what becomes of
/// the server's copy ([`MAIL_STAYS_ON_SERVER`] or [`SOME_ONLY_COPY`]), with [`unsent_removed`]
/// after it where there is unsent mail.
pub fn remove_account_body(mail: &str, server: &str) -> String {
    format!(
        "Its {mail} on this computer, folders, rules and saved sign-in are removed. {server} Keys and certificates aren’t removed."
    )
}
pub const MAIL_STAYS_ON_SERVER: &str = "Mail on the server isn’t deleted.";
/// A POP3 account that removes mail from its server leaves no copy there.
pub const SOME_ONLY_COPY: &str = "Some of the mail here may be the only copy.";
/// The drafts and waiting messages that go with the account; `count` is above none.
pub fn unsent_removed(count: usize) -> String {
    match count {
        1 => "1 draft or unsent message is removed too.".to_owned(),
        more => format!("{more} drafts or unsent messages are removed too."),
    }
}

/// Asked on an account's page before Remove Alias takes an address off it.
pub fn remove_alias(address: &str) -> String {
    format!("Remove {address}?")
}
/// What removing an alias changes and takes.
pub const REMOVE_ALIAS_LOSES: &str = "Drafts and templates written as it move to the account’s own address, and its signatures are deleted. This can’t be undone.";

/// Delete Contact…'s question.
pub fn delete_contact(name: &str) -> String {
    match name.trim() {
        "" => "Delete This Contact?".to_owned(),
        name => format!("Delete “{name}”?"),
    }
}

/// Delete Group…'s question.
pub fn delete_group(name: &str) -> String {
    match name.trim() {
        "" => "Delete This Group?".to_owned(),
        name => format!("Delete “{name}”?"),
    }
}

/// What deleting a card leaves.
pub const DELETE_CONTACT_KEEPS: &str = "Mail from and to them is kept. This can’t be undone.";
/// What deleting a card its address book's server has takes, and leaves.
pub const DELETE_SYNCED_CONTACT: &str = "It is removed from the address book on the server too. Mail from and to them is kept. This can’t be undone.";
/// What deleting a group leaves.
pub const DELETE_GROUP_KEEPS: &str = "The people in it stay in Contacts. This can’t be undone.";

/// Asked before Apply Rules on conversations when a rule of the account replies or forwards.
pub const APPLY_RULES_SENDS: &str = "Apply Rules and Send Mail?";

/// What applying rules that reply or forward does.
pub const APPLY_RULES_SENDS_BODY: &str = "Some of your rules reply to or forward mail. Applying them to these conversations can send mail. Mail that comes from a list, a machine or yourself is never answered.";

/// Asked when a page with a Save button would be left with changes.
pub const DISCARD_CHANGES: &str = "Discard Changes?";

/// What leaving that page without saving does.
pub const CHANGES_NOT_SAVED: &str = "They haven’t been saved.";

pub fn remove_book(name: &str) -> String {
    format!("Remove “{name}”?")
}

pub const REMOVE_BOOK_CONTACTS: &str =
    "Keep the contacts it brought, or remove them too? Nothing is deleted on the server.";

/// Asked on a profile's page before it goes.
pub fn remove_profile(name: &str) -> String {
    format!("Remove “{name}”?")
}

/// What removing a profile deletes from this computer, and what it leaves.
pub fn remove_profile_loses(leaving: &mail_core::client::profile::Leaving) -> String {
    let mut said = String::new();
    if leaving.stage == mail_core::client::profile::Stage::Begun {
        said.push_str("Removing this profile was begun and not finished. ");
    }
    match leaving.local.len() {
        0 => said.push_str("It holds no accounts. "),
        1 => said.push_str("It holds 1 account. "),
        n => said.push_str(&format!("It holds {n} accounts. ")),
    }
    said.push_str(
        "Its settings, Spaces, rules and contacts kept only here are deleted from this computer, \
         with any drafts that aren’t on a mail server. ",
    );
    for local in &leaving.local {
        let messages = match local.messages {
            1 => "1 message".to_owned(),
            n => format!("{n} messages"),
        };
        said.push_str(&format!(
            "{} holds {messages} kept only on this computer, which will be gone for good. ",
            local.address
        ));
    }
    said.push_str("Mail on mail servers stays there. ");
    said.push_str(CANT_BE_UNDONE);
    said
}

/// Under [`crate::copy::titles::CLEAR_HISTORY`].
pub const CLEAR_HISTORY: &str =
    "Every conversation this History lists is forgotten. No mail is deleted.";

/// Asked before a label is deleted.
pub fn delete_label(name: &str) -> String {
    format!("Delete the label “{name}”?")
}

/// Under [`delete_label`]: what carries it, and the rules that would make it again.
pub fn delete_label_loses(conversations: usize, rules: usize) -> String {
    let carried = match conversations {
        0 => "No conversation carries it".to_owned(),
        1 => "1 conversation carries it".to_owned(),
        n => format!("{n} conversations carry it"),
    };
    let again = match rules {
        0 => String::new(),
        1 => " 1 rule puts it on mail and will make it again.".to_owned(),
        n => format!(" {n} rules put it on mail and will make it again."),
    };
    format!("{carried}. No mail is deleted.{again}")
}
