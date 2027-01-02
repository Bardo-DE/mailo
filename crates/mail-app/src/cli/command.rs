//! The words of the command line, read by clap.
//!
//! A doc comment here is what `mailo --help` prints of the command or the option under it. What
//! each command does is [`super::run`]'s and [`super::exec`]'s.

use super::account_settings::{AliasCommand, Check};
use super::conversation::{FlagColour, LabelCommand, Threads};
use super::edit::{Edit, Urgency};
use super::groups::GroupCommand;
use super::people::{Sender, VipCommand};
use super::signature::SignatureCommand;
use super::view::ViewCommand;
use super::{contacts, invite, pgp, profile, rules, smime};
use clap::builder::{BoolValueParser, NonEmptyStringValueParser, TypedValueParser};
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};
use mail_core::account::Receive;
use mail_core::compose::Carry;
use mail_domain::presets::{Manual, ManualPop3};
use mail_domain::*;
use mail_logic::account::Setup;
use mail_logic::reader::Pages;
use std::convert::Infallible;
use std::path::PathBuf;

/// Reads the words of `$words` and holds them as `$typed`, by `$as_typed`: for a command whose
/// options together say one thing, so that what runs it is handed that and not the options.
macro_rules! read_as {
    ($words:ty => $typed:ty, $as_typed:expr) => {
        impl clap::FromArgMatches for $typed {
            fn from_arg_matches(matches: &clap::ArgMatches) -> Result<Self, clap::Error> {
                let words = <$words as clap::FromArgMatches>::from_arg_matches(matches)?;
                let typed: fn($words) -> Result<$typed, clap::Error> = $as_typed;
                typed(words)
            }

            fn update_from_arg_matches(
                &mut self,
                matches: &clap::ArgMatches,
            ) -> Result<(), clap::Error> {
                *self = Self::from_arg_matches(matches)?;
                Ok(())
            }
        }

        impl clap::Args for $typed {
            fn augment_args(command: clap::Command) -> clap::Command {
                <$words as clap::Args>::augment_args(command)
            }

            fn augment_args_for_update(command: clap::Command) -> clap::Command {
                <$words as clap::Args>::augment_args_for_update(command)
            }
        }
    };
}
pub(super) use read_as;

/// An option with no value, held as what it says: `on` when it is given, `off` when it is not.
pub(super) fn flag<T: Clone + Send + Sync + 'static>(
    off: T,
    on: T,
) -> impl TypedValueParser<Value = T> {
    BoolValueParser::new().map(move |given| if given { on.clone() } else { off.clone() })
}

/// Read, write and organise mail from a terminal. With no command, open the window.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(name = "mailo", version)]
pub struct Cli {
    /// Run over that profile's mail instead of the default's; before the command
    // Given twice, the last one counts.
    #[arg(long, value_name = "ID-OR-NAME", overrides_with = "profile",
          value_parser = NonEmptyStringValueParser::new())]
    pub profile: Option<String>,
    /// Write `mailo.settings.toml`, the schema a desktop's Settings app draws mailo's page from.
    // Packaging runs this; a person reading the list has no use for it.
    #[arg(long, value_name = "DIR", hide = true, exclusive = true)]
    pub write_schema: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// What the user asked for.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Open the window: on a conversation, on an account's inbox, or writing to a mailto: link
    Open {
        /// `<thread-id>`, `--reply <thread-id>`, `--archive <thread-id>`, `--inbox <account-id>`,
        /// `--drafts <account-id>` or `mailto:…`
        // Read by `mail_ui_model::ask::parse_args`, as a banner's click and a second `mailo` are.
        #[arg(
            value_name = "WHAT",
            required = true,
            allow_hyphen_values = true,
            trailing_var_arg = true
        )]
        what: Vec<String>,
    },
    /// Conversations in a mailbox, newest first
    List {
        #[arg(value_enum, default_value_t = Place::Inbox)]
        place: Place,
        /// How many to list
        #[arg(default_value_t = ROWS)]
        limit: u32,
    },
    /// A conversation and its messages, each with its id for `reply`
    Show {
        /// Its id, as `list` prints it
        thread: ThreadId,
    },
    /// Search every account
    ///
    /// The words may be: from:ada to:bob subject:lunch is:unread is:starred is:list in:archive
    /// has:attachment before:2026-01-01 after:2025-12-25 -from:newsletter filename:*.pdf, or a
    /// quoted phrase. Words in attached files held here are found too. The best few come first,
    /// marked top, then the newest first.
    Search {
        #[arg(required = true, value_parser = word)]
        words: Vec<String>,
        /// How many to list
        #[arg(long, default_value_t = ROWS)]
        limit: u32,
    },
    /// The saved views: searches kept under a name
    View {
        #[command(subcommand)]
        verb: Option<ViewCommand>,
    },
    /// How much mail each mailbox holds, and how much is unread
    Status,

    /// Start a reply to a message; the body is read from stdin
    Reply {
        /// The message's id, as `show` prints it
        message: MessageId,
        /// Answer everyone the message went to
        #[arg(long = "all", action = ArgAction::SetTrue,
              value_parser = flag(ReplyScope::Sender, ReplyScope::All))]
        scope: ReplyScope,
        #[arg(skip)]
        body: String,
    },
    /// Forward a message; the covering note is read from stdin
    Forward {
        /// The message's id, as `show` prints it
        message: MessageId,
        /// Who it goes to: a@b[,c@d], or a contact group's name
        // A forward has no recipients of its own, and nothing here adds one to a draft.
        #[arg(long, required = true, value_name = "ADDRESSES")]
        to: Vec<Recipients>,
        /// Carry the message itself as an attachment, not its text
        #[arg(long = "attached", action = ArgAction::SetTrue,
              value_parser = flag(Carry::Inline, Carry::Attached))]
        carry: Carry,
        #[arg(skip)]
        body: String,
    },
    /// Start a new message; the body is read from stdin
    Compose(Compose),
    /// Start a new draft that says what a message here said, to send it again
    Again {
        /// The message's id, as `show` prints it
        message: MessageId,
    },
    /// Pass a message on as it came, from who sent it
    Redirect {
        /// The message's id, as `show` prints it
        message: MessageId,
        /// Who it goes to: a@b[,c@d], or a contact group's name
        #[arg(long, required = true, value_name = "ADDRESSES")]
        to: Vec<Recipients>,
    },
    /// Drafts, and where each one got to; or all that one says
    Drafts {
        /// The draft's id
        draft: Option<DraftId>,
    },
    /// Change a draft: who it goes to, what it says
    Edit(Edit),
    /// Delete a draft
    Discard {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
    },
    /// Put a file on a draft
    Attach {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
        path: PathBuf,
    },
    /// What a draft is carrying
    Attached {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
    },
    /// Take a file back off a draft
    Detach {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
        /// Its number, as `attached` prints it
        index: usize,
    },
    /// Queue a draft for the next sync
    Send {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
        /// Hold it until then, in the words `snooze` takes: tomorrow, +2h, 2026-09-25 09:00
        // The rest of the line, so a date and a time need no quotes.
        #[arg(long, num_args = 1.., value_name = "WHEN")]
        at: Vec<String>,
        /// Send it unencrypted; a signature it asks for stays
        #[arg(long)]
        without_encryption: bool,
    },
    /// Take back a send that has not left; it is a draft again
    Unsend {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
    },
    /// Drafts kept to start messages from, on this computer only
    Template {
        #[command(subcommand)]
        verb: Option<TemplateCommand>,
    },
    /// Set the signature of an account from stdin, or take it off; or keep several
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Signature {
        #[command(subcommand)]
        verb: Option<SignatureCommand>,
        /// The account it signs for
        // clap asks for it unless a verb is given.
        #[arg(required = true, value_parser = lowercase)]
        address: Option<String>,
        /// Take it off
        #[arg(long)]
        clear: bool,
        #[arg(skip)]
        text: String,
    },

    /// File conversations in Archive
    Archive(Threads),
    /// Move conversations to Trash, to be deleted by the window when Delete means that in Settings
    Trash(Threads),
    /// Move conversations back to the inbox; out of Spam, this says they are not spam
    Restore(Threads),
    /// Move conversations to Spam, and teach the junk filter
    Spam(Threads),
    /// Delete for good what conversations hold in Trash or Spam
    Erase {
        #[command(flatten)]
        on: Threads,
        /// Delete it; this cannot be taken back
        #[arg(long = "yes", action = ArgAction::SetTrue,
              value_parser = flag(Consent::Ask, Consent::Given))]
        consent: Consent,
    },
    /// Mark conversations read
    Read(Threads),
    /// Mark conversations unread
    Unread(Threads),
    /// Star conversations
    Star(Threads),
    /// Take the star off conversations
    Unstar(Threads),
    /// Flag conversations in a colour, or take the flag off
    Flag {
        #[arg(value_enum)]
        colour: FlagColour,
        #[command(flatten)]
        on: Threads,
    },
    /// Keep new mail in conversations out of the inbox
    Mute(Threads),
    /// Let new mail in conversations into the inbox again
    Unmute(Threads),
    /// Labels: the ones there are, and putting them on conversations
    Label {
        #[command(subcommand)]
        verb: Option<LabelCommand>,
    },
    /// Move conversations out of the inbox into a folder, or a label
    Move {
        /// The folder's path, or the label's name
        folder: String,
        #[command(flatten)]
        on: Threads,
    },
    /// Put conversations in a folder too, or under a label, and leave them where they are
    Copy {
        /// The folder's path, or the label's name
        folder: String,
        #[command(flatten)]
        on: Threads,
    },
    /// Bring a conversation back at a time unless somebody answers it before
    Remind {
        /// Its id, as `list` prints it
        thread: ThreadId,
        /// When, in the words `snooze` takes; or off
        #[arg(required = true)]
        when: Vec<String>,
    },
    /// Put a conversation off until later
    Snooze {
        /// Its id, as `list` prints it
        thread: ThreadId,
        /// later, tonight, tomorrow, weekend, monday…sunday, +2h, +3d, or a date like 2026-09-25
        #[arg(required = true)]
        when: Vec<String>,
    },
    /// Bring a snoozed conversation back now
    Wake {
        /// Its id, as `list` prints it
        thread: ThreadId,
    },
    /// Keep a conversation in view, or unpin it again
    Pin {
        /// Its id, as `list` prints it
        thread: ThreadId,
    },
    /// What is attached to a message
    Attachments {
        /// The message's id, as `show` prints it
        message: MessageId,
    },
    /// Write one of a message's attachments out
    Save {
        /// The message's id, as `show` prints it
        message: MessageId,
        /// Its number, as `attachments` prints it
        index: usize,
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// A message or a conversation as a printable HTML document
    Print {
        /// A conversation's id or a message's
        // Only the store can say which it is, as for `unsubscribe`.
        #[arg(value_name = "THREAD-OR-MESSAGE")]
        target: uuid::Uuid,
        /// Where to write it, or - for standard output. Without it: standard output when that is
        /// not a terminal, else a new file here named from the subject
        #[arg(long, value_name = "FILE")]
        out: Option<PrintTo>,
        /// Start each message on a page of its own
        #[arg(long = "page-per-message", action = ArgAction::SetTrue,
              value_parser = flag(Pages::Flow, Pages::PerMessage))]
        pages: Pages,
    },
    /// Leave the mailing list a message came through
    ///
    /// One-click where the list offers it, else a queued message. A web page is printed, not
    /// opened.
    Unsubscribe {
        /// A conversation's id or a message's
        #[arg(value_name = "THREAD-OR-MESSAGE")]
        target: uuid::Uuid,
        /// Only list the ways out
        #[arg(long = "show", action = ArgAction::SetTrue,
              value_parser = flag(UnsubscribeStep::Act, UnsubscribeStep::Show))]
        step: UnsubscribeStep,
    },
    /// Send the read receipt a message asks for; `show` says which messages ask
    Receipt {
        /// The message's id, as `show` prints it
        message: MessageId,
        /// Decline to send it
        #[arg(long = "decline", action = ArgAction::SetTrue,
              value_parser = flag(ReceiptAnswer::Sent, ReceiptAnswer::Declined))]
        answer: ReceiptAnswer,
    },
    /// The calendar invitation a message carries: show it, answer it, or save it. The calendar file
    /// kept in step is the window's to write
    Invite(invite::InviteCommand),

    /// The people whose mail matters most
    Vip {
        #[command(subcommand)]
        verb: Option<VipCommand>,
    },
    /// Send a sender's new mail to Spam on every account; with nothing, list who is blocked
    Block {
        /// Their address, @domain for everyone at one, or a conversation's id for whoever wrote
        /// in it last
        #[arg(value_name = "ADDRESS-OR-DOMAIN-OR-THREAD")]
        sender: Option<Sender>,
    },
    /// Stop blocking a sender
    Unblock {
        /// Their address or @domain, as `block` lists it
        #[arg(value_name = "ADDRESS-OR-DOMAIN")]
        sender: SenderPattern,
    },
    /// Report a conversation as phishing: it goes to Spam and the server is told
    Phishing {
        /// Its id, as `list` prints it
        thread: ThreadId,
    },
    /// Take a phishing report back: the mark goes, and what is in Spam returns to the inbox
    NotPhishing {
        /// Its id, as `list` prints it
        thread: ThreadId,
    },
    /// The groups of the address book, which a message can be written to by name
    Group {
        #[command(subcommand)]
        verb: Option<GroupCommand>,
    },
    /// The address book: the contacts that match the words, as a recipient field offers them
    Contacts(contacts::Contacts),
    /// What to do with mail as it arrives
    Rules(rules::Rules),
    /// Rules on the server, over ManageSieve
    Sieve(rules::Sieve),
    /// An away reply, run by the server
    Vacation(rules::Away),

    /// The accounts, and what each still needs
    Account {
        #[command(subcommand)]
        verb: Option<AccountCommand>,
    },
    /// The folders each server lists
    Folder {
        #[command(subcommand)]
        verb: Option<FolderCommand>,
    },
    /// Fetch mail, and send anything queued
    Sync {
        /// Fetch only this folder of this account, followed or not
        #[arg(long, num_args = 2, value_names = ["ACCOUNT", "PATH"])]
        folder: Option<Vec<String>>,
    },
    /// Keep fetching until stopped, announcing new mail
    Watch {
        /// Announce nothing, whatever `mailo notify` says
        // It can only silence: turning notifications on for one run while the setting says off
        // would be a second way to say what `notify on` already says.
        #[arg(long = "no-notify", action = ArgAction::SetTrue,
              value_parser = flag(WatchNotify::AsSet, WatchNotify::Never))]
        notify: WatchNotify,
        /// When another watch is running, wait and take over when it ends
        #[arg(long)]
        wait: bool,
    },
    /// Serve your mail to your own AI assistant, over MCP
    ///
    /// An assistant that speaks the Model Context Protocol starts this itself. It can
    /// search, read and sort the mail of every account in mailo and write drafts; it cannot send or
    /// delete.
    Mcp,
    /// Every setting of the window; or one, to read or change
    Settings {
        /// Its name, as the list prints it: reading.mark_read
        // Several of one group with only the group's name.
        key: Option<String>,
        /// What to set it to; a list is separated by commas, and "" empties one
        value: Option<String>,
        /// Set it to what it is unless somebody chooses
        #[arg(long, requires = "key", conflicts_with = "value")]
        default: bool,
    },
    /// Turn new-mail notifications on or off, or say which they are
    Notify { set: Option<Switch> },
    /// Keep every attachment of an account here too, or say how much of each account is here
    Offline {
        account: Option<String>,
        #[arg(requires = "account")]
        set: Option<Switch>,
    },
    /// Bring in mail from a file or a folder; running it again adds nothing already there
    ///
    /// An mbox (Google Takeout's too), a Maildir, one .eml or a folder of them, Apple Mail's
    /// mailboxes (an export or its .emlx files) or a Thunderbird profile.
    Import {
        path: PathBuf,
        /// Upload it into a folder on an IMAP account, instead of keeping it on this computer
        #[arg(long, num_args = 2, value_names = ["ACCOUNT", "FOLDER"])]
        to_mailbox: Option<Vec<String>>,
    },
    /// Write the messages a search finds to files
    Export(Export),
    /// OpenPGP keys, yours and your correspondents'
    #[command(subcommand)]
    Pgp(pgp::PgpCommand),
    /// S/MIME certificates, yours and your correspondents'
    #[command(subcommand)]
    Smime(smime::SmimeCommand),
    /// The provider icons beside the accounts
    #[command(subcommand)]
    Icons(IconsCommand),
    /// The profiles, each with mail and accounts of its own
    Profile {
        #[command(subcommand)]
        verb: Option<profile::ProfileCommand>,
    },
    /// Print the script that completes mailo's commands in a shell
    Completions { shell: clap_complete::Shell },
}

/// How many conversations are listed unless a number is given.
pub(super) const ROWS: u32 = 20;

/// What `mailo list` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Place {
    Inbox,
    Archive,
    Sent,
    Drafts,
    Trash,
    Spam,
    /// Put off, and not yet due.
    Snoozed,
    /// Kept in view.
    Pinned,
}

/// `on` or `off`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

impl From<Switch> for mail_logic::notify::Setting {
    fn from(switch: Switch) -> Self {
        match switch {
            Switch::On => Self::On,
            Switch::Off => Self::Off,
        }
    }
}

impl From<Switch> for mail_logic::offline::Keep {
    fn from(switch: Switch) -> Self {
        match switch {
            Switch::On => Self::Everything,
            Switch::Off => Self::Bodies,
        }
    }
}

/// Where `mailo print` puts the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrintTo {
    /// `--out -`, or no `--out` with standard output redirected.
    Stdout,
    /// `--out FILE`: that file, as asked.
    File(PathBuf),
    /// A new file in this directory, named from the subject, never over an existing one.
    Into(PathBuf),
}

impl std::str::FromStr for PrintTo {
    type Err = Infallible;

    fn from_str(typed: &str) -> Result<Self, Infallible> {
        Ok(match typed {
            "-" => PrintTo::Stdout,
            path => PrintTo::File(path.into()),
        })
    }
}

/// Whether `unsubscribe` acts or only says what it would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsubscribeStep {
    /// `--show`: list the ways out and which one would be taken.
    Show,
    /// Take the preferred way out.
    Act,
}

/// Whether one `mailo watch` announces new mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchNotify {
    /// As `mailo notify` last said, which is on until someone says otherwise.
    AsSet,
    /// `--no-notify`.
    Never,
}

/// Whether the user has already agreed: to use what discovery finds, or to remove an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// `--yes`.
    Given,
    /// Show it and ask, or refuse where nobody can be asked.
    Ask,
}

/// Who one `--to` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recipients {
    /// `a@b[,c@d]`: at least one.
    Addresses(Vec<Address>),
    /// A contact group, by its name: whoever it holds when the message is made.
    Group(String),
}

impl std::str::FromStr for Recipients {
    type Err = String;

    fn from_str(typed: &str) -> Result<Self, String> {
        let name = typed.trim();
        // Every address has an @ in it.
        if !name.is_empty() && !name.contains('@') {
            return Ok(Recipients::Group(name.to_owned()));
        }
        let addresses =
            mail_core::compose::addresses::parse_addresses(typed).map_err(super::remedy::error)?;
        if addresses.is_empty() {
            return Err("there is no address in it".to_owned());
        }
        Ok(Recipients::Addresses(addresses))
    }
}

/// `mailo template …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum TemplateCommand {
    /// Every template
    List,
    /// Keep a draft as a template
    Save {
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
        /// What to call it; the subject without one
        name: Vec<String>,
    },
    /// Start a new draft from a template, and print the draft's id
    Use {
        /// The template's id, as `template list` prints it
        template: TemplateId,
        /// Who it goes to, instead of the template's own: a@b[,c@d], or a
        /// contact group's name
        #[arg(long, value_name = "ADDRESSES")]
        to: Vec<Recipients>,
    },
    /// Give a template another name; rules that reply with it follow
    Rename {
        /// The template's id, as `template list` prints it
        template: TemplateId,
        #[arg(required = true)]
        name: Vec<String>,
    },
    /// Change a template's words to the text on stdin, and its subject with --subject; its
    /// recipients and files stay. New words are plain text, without the old ones' formatting and
    /// pictures. With nothing on stdin the words stay.
    Edit {
        /// The template's id, as `template list` prints it
        template: TemplateId,
        /// The subject messages started from it have
        #[arg(long)]
        subject: Option<String>,
        /// What stdin held, read by [`super::exec::prepare`].
        #[arg(skip)]
        text: String,
    },
    /// Put a template into a draft, under what is written and above its signature and quoted
    /// original
    Insert {
        /// The template's id, as `template list` prints it
        template: TemplateId,
        /// The draft's id, as `drafts` prints it
        draft: DraftId,
    },
    /// Delete a template
    Delete {
        /// The template's id, as `template list` prints it
        template: TemplateId,
    },
}

/// `mailo account …`.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum AccountCommand {
    /// The accounts, and what each still needs
    List,
    /// Add an account; set MAILO_PASSWORD for one that signs in with a password
    ///
    /// An unknown domain is looked up and its servers shown for confirmation first; --yes accepts
    /// them.
    Add(AccountAdd),
    /// What the lookup of an address's servers finds, without adding anything
    Discover { address: String },
    /// What removing an account takes from this computer; --yes removes it
    Remove {
        address: String,
        /// Remove it, its mail here and its saved sign-in
        #[arg(long = "yes", action = ArgAction::SetTrue,
              value_parser = flag(Consent::Ask, Consent::Given))]
        consent: Consent,
    },
    /// Stop syncing an account; its mail stays here
    Pause { address: String },
    /// Sync a paused account again
    Resume { address: String },
    /// Call an account something other than its address in the window, or its address again
    Name { address: String, name: Vec<String> },
    /// The name an account's mail goes out under, or none
    Sender { address: String, name: Vec<String> },
    /// The other addresses an account sends as
    #[command(subcommand)]
    Alias(AliasCommand),
    /// How often an account is checked, and how much of it is kept here
    Check(Check),
    /// Sync the contacts a Google or Microsoft account keeps, or stop
    Contacts { address: String, set: Switch },
    /// Keep an account's labels on its server too, where it takes them, or here alone
    Labels { address: String, set: Switch },
    /// The relay that pushes a Microsoft 365 account's new mail, or off
    Relay {
        address: String,
        /// The relay's address, or off
        url: Option<String>,
    },
}

/// `mailo icons …`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
pub enum IconsCommand {
    /// Fetch each account's provider icon again
    Refresh,
}

/// `mailo folder …`.
///
/// Every change names its account. A folder name means nothing without one, and guessing the
/// account for something that deletes is not a default worth having.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum FolderCommand {
    /// The folders of every account, or of one
    List { account: Option<String> },
    /// Make a folder
    New { account: String, name: String },
    /// Rename a folder
    Rename {
        account: String,
        old: String,
        new: String,
    },
    /// Delete a folder; on Gmail this removes a label and deletes no message
    Delete {
        account: String,
        name: String,
        /// Delete it even when it holds mail
        #[arg(long = "with-messages", action = ArgAction::SetTrue,
              value_parser = flag(NonEmpty::Refuse, NonEmpty::Allow))]
        non_empty: NonEmpty,
    },
    /// Follow a folder
    Subscribe { account: String, name: String },
    /// Stop following a folder
    Unsubscribe { account: String, name: String },
    /// Use a folder as the account's Sent, Archive, Drafts, Trash or Spam
    Use {
        account: String,
        #[arg(value_enum)]
        role: Role,
        /// The folder's path; the server's own choice without one
        name: Option<String>,
    },
}

/// What a folder is used as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Role {
    Archive,
    Sent,
    Drafts,
    Trash,
    Spam,
}

impl From<Role> for MailboxRole {
    fn from(role: Role) -> Self {
        match role {
            Role::Archive => MailboxRole::Archive,
            Role::Sent => MailboxRole::Sent,
            Role::Drafts => MailboxRole::Drafts,
            Role::Trash => MailboxRole::Trash,
            Role::Spam => MailboxRole::Spam,
        }
    }
}

/// A message that answers nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compose {
    /// The sending account, when there is a choice.
    pub from: Option<String>,
    pub to: Vec<Recipients>,
    pub cc: Vec<Recipients>,
    pub bcc: Vec<Recipients>,
    pub subject: String,
    /// Read from stdin, by [`super::exec::prepare`].
    pub body: String,
    pub receipt: ReceiptRequest,
    /// What OpenPGP does to it when it is sent.
    pub openpgp: Option<Mode>,
    /// What S/MIME does to it instead.
    pub smime: Option<Mode>,
    pub priority: Priority,
    pub delivery: DeliveryReport,
}

#[derive(Debug, Args)]
#[command(group(clap::ArgGroup::new("protection").args(["sign", "encrypt"]).multiple(true)))]
struct ComposeWords {
    /// Who it goes to: a@b[,c@d], or a contact group's name
    // A draft with nobody to send it to is one no command can finish.
    #[arg(long, required = true, value_name = "ADDRESSES")]
    to: Vec<Recipients>,
    /// Who gets a copy
    #[arg(long, value_name = "ADDRESSES")]
    cc: Vec<Recipients>,
    /// Who gets a copy the others are not told of
    #[arg(long, value_name = "ADDRESSES")]
    bcc: Vec<Recipients>,
    #[arg(long, default_value_t, hide_default_value = true)]
    subject: String,
    /// The address to send from, when there is a choice
    #[arg(long, value_name = "ADDRESS")]
    from: Option<String>,
    /// Ask the recipients to confirm they displayed it
    // Both word orders: a flag refused for its word order is a flag nobody finds.
    #[arg(long = "request-receipt", visible_alias = "receipt-request", action = ArgAction::SetTrue,
          value_parser = flag(ReceiptRequest::Unrequested, ReceiptRequest::Requested))]
    receipt: ReceiptRequest,
    /// How urgent it says it is
    #[arg(long, value_enum, value_name = "HOW", default_value_t = Urgency::Normal,
          hide_default_value = true)]
    priority: Urgency,
    /// Ask the servers to report its delivery
    #[arg(long = "delivery-report", action = ArgAction::SetTrue,
          value_parser = flag(DeliveryReport::Unrequested, DeliveryReport::Requested))]
    delivery: DeliveryReport,
    /// Sign it, with OpenPGP unless --smime
    #[arg(long)]
    sign: bool,
    /// Encrypt it, with OpenPGP unless --smime
    #[arg(long)]
    encrypt: bool,
    /// Sign or encrypt with S/MIME
    #[arg(long, requires = "protection")]
    smime: bool,
}

impl From<ComposeWords> for Compose {
    fn from(words: ComposeWords) -> Self {
        let mode = match (words.sign, words.encrypt) {
            (false, false) => None,
            (true, false) => Some(Mode::Sign),
            (false, true) => Some(Mode::Encrypt),
            (true, true) => Some(Mode::SignAndEncrypt),
        };
        let (openpgp, smime) = if words.smime {
            (None, mode)
        } else {
            (mode, None)
        };
        Compose {
            from: words.from,
            to: words.to,
            cc: words.cc,
            bcc: words.bcc,
            subject: words.subject,
            body: String::new(),
            receipt: words.receipt,
            openpgp,
            smime,
            priority: words.priority.into(),
            delivery: words.delivery,
        }
    }
}

read_as!(ComposeWords => Compose, |words| Ok(words.into()));

/// Messages chosen as `search` chooses them, written to files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub query: String,
    pub target: mail_core::export::Target,
}

#[derive(Debug, Args)]
struct ExportWords {
    /// What to export: a search, a mailbox's name, or all
    #[arg(required = true, value_name = "SEARCH", value_parser = word)]
    query: Vec<String>,
    #[command(flatten)]
    format: ExportFormat,
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
struct ExportFormat {
    /// Write one mbox file
    #[arg(long, value_name = "FILE")]
    mbox: Option<PathBuf>,
    /// Write a Maildir
    #[arg(long, value_name = "DIR")]
    maildir: Option<PathBuf>,
    /// Write one .eml file for each message
    #[arg(long, value_name = "DIR")]
    eml: Option<PathBuf>,
}

read_as!(ExportWords => Export, |words| {
    use mail_core::export::{EmlWriter, MaildirWriter, MboxWriter, Target};
    let ExportFormat { mbox, maildir, eml } = words.format;
    let target = mbox
        .map(|path| Target::new(&MboxWriter, path))
        .or_else(|| maildir.map(|path| Target::new(&MaildirWriter, path)))
        .or_else(|| eml.map(|path| Target::new(&EmlWriter, path)))
        // clap requires one of the three before it gets here.
        .ok_or_else(|| clap::Error::new(clap::error::ErrorKind::MissingRequiredArgument))?;
    Ok(Export {
        query: words.query.join(" "),
        target,
    })
});

/// An account to configure from its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountAdd {
    pub address: String,
    /// `Some` when the user named the servers themselves, which is the only way to reach a host
    /// the preset table has never heard of.
    pub manual: Option<Setup>,
    /// The address belongs to a managed Microsoft 365 tenant on its own domain, which is the one
    /// thing the preset table cannot work out for itself.
    pub microsoft: bool,
    /// `--send graph`: send through Microsoft Graph, for a tenant with SMTP AUTH off.
    pub graph: bool,
    /// How a Microsoft account reads: `Usual` (through Graph, or as an account already here does)
    /// unless `--receive` or `--send` names it; IMAP for every other account.
    pub receive: Receive,
    /// `--yes`: servers found by discovery may be used without asking. Without it they are shown
    /// and asked about on a terminal, and refused anywhere else.
    pub consent: Consent,
}

/// Naming only the incoming server would leave the account unable to send, and silently
/// defaulting the other half to a guessed hostname is how mail goes to a server the user never
/// chose: so each half requires the other.
#[derive(Debug, Args)]
struct AccountAddWords {
    address: String,
    /// Accept the servers the lookup finds
    #[arg(long = "yes", action = ArgAction::SetTrue,
          value_parser = flag(Consent::Ask, Consent::Given))]
    consent: Consent,
    /// The IMAP server, for a domain mailo does not know
    #[arg(long, value_name = "HOST[:PORT]", value_parser = server(993),
          groups = ["incoming", "server"], requires = "smtp")]
    imap: Option<Endpoint>,
    /// The POP3 server, where there is no IMAP
    #[arg(long, value_name = "HOST[:PORT]", value_parser = server(995),
          groups = ["incoming", "server"], requires = "smtp")]
    pop3: Option<Endpoint>,
    /// The SMTP server mail is sent through
    #[arg(long, value_name = "HOST[:PORT]", value_parser = server(465), requires = "incoming")]
    smtp: Option<Endpoint>,
    /// A JMAP server, at this session URL or found from the domain; MAILO_JMAP_TOKEN may hold a
    /// bearer token
    // One JMAP server both receives and sends.
    #[arg(long, value_name = "URL", num_args = 0..=1, value_parser = session_url,
          group = "server", conflicts_with = "smtp")]
    jmap: Option<Option<String>>,
    /// The login, when it is not the whole address
    #[arg(long, value_name = "NAME", requires = "server")]
    login: Option<String>,
    /// A Microsoft mailbox, such as a Microsoft 365 one on its own domain
    #[arg(long, conflicts_with_all = ["server", "smtp"])]
    microsoft: bool,
    /// How a Microsoft 365 mailbox is read; through Graph unless this or --send says otherwise
    #[arg(long, value_enum, value_name = "HOW", requires = "microsoft")]
    receive: Option<ReceiveBy>,
    /// How a Microsoft 365 mailbox read over IMAP sends
    #[arg(long, value_enum, value_name = "HOW", requires = "microsoft")]
    send: Option<SendBy>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ReceiveBy {
    Imap,
    Graph,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum SendBy {
    Smtp,
    Graph,
}

read_as!(AccountAddWords => AccountAdd, |words| {
    // A Microsoft account reads through Graph unless it is told otherwise, as Thunderbird
    // and Evolution set Microsoft 365 up: `--receive imap` keeps IMAP, and so does naming how it
    // sends, which is a choice only an IMAP account has.
    let receive = match (words.receive, words.send) {
        // Reading through Graph leaves no IMAP sign-in for SMTP to borrow: the one token is
        // Graph's, so the account sends through Graph as well.
        (Some(ReceiveBy::Graph), Some(SendBy::Smtp)) => {
            return Err(clap::Error::raw(
                clap::error::ErrorKind::ArgumentConflict,
                "--receive graph sends through Graph too; drop --send smtp\n",
            ));
        }
        (Some(ReceiveBy::Graph), _) => Receive::Graph,
        (Some(ReceiveBy::Imap), _) | (None, Some(_)) => Receive::Imap,
        (None, None) if words.microsoft => Receive::Usual,
        (None, None) => Receive::Imap,
    };
    let login = words.login;
    let manual = match (words.imap, words.pop3, words.smtp, words.jmap) {
        (Some(imap), _, Some(smtp), _) => Some(Setup::Imap(Manual { imap, smtp, login })),
        (_, Some(pop3), Some(smtp), _) => Some(Setup::Pop3(ManualPop3 { pop3, smtp, login })),
        (_, _, _, Some(session)) => Some(Setup::Jmap {
            session,
            login,
            auth: HttpAuth::Basic,
        }),
        _ => None,
    };
    Ok(AccountAdd {
        address: words.address,
        manual,
        microsoft: words.microsoft,
        graph: receive == Receive::Graph || words.send == Some(SendBy::Graph),
        receive,
        consent: words.consent,
    })
});

/// Reads `HOST` or `HOST:PORT`, with `port` when none is given. Implicit TLS always: it is the
/// one that cannot be downgraded.
fn server(port: u16) -> impl Fn(&str) -> Result<Endpoint, String> + Clone + Send + Sync {
    move |typed| {
        let (host, port) = match typed.rsplit_once(':') {
            Some((host, named)) => (
                host,
                named
                    .parse()
                    .map_err(|_| format!("{named:?} is not a port number"))?,
            ),
            None => (typed, port),
        };
        if host.is_empty() {
            return Err("there is no hostname in it".to_owned());
        }
        Ok(Endpoint {
            host: host.to_owned(),
            port,
            tls: Tls::Implicit,
        })
    }
}

fn session_url(typed: &str) -> Result<String, &'static str> {
    if typed.starts_with("https://") || typed.starts_with("http://") {
        Ok(typed.to_owned())
    } else {
        Err("it takes the session URL, e.g. https://jmap.example.com/.well-known/jmap")
    }
}

fn lowercase(typed: &str) -> Result<String, Infallible> {
    Ok(typed.to_lowercase())
}

/// Put before a search's `-word` for clap to read it as a word. No argument of a process can
/// hold it.
const MARK: char = '\0';

/// A search's word, without the [`MARK`] that [`read`] may have put before it.
pub(super) fn word(typed: &str) -> Result<String, Infallible> {
    Ok(typed.strip_prefix(MARK).unwrap_or(typed).to_owned())
}

/// Read the arguments that follow the program's name. The error is clap's, which knows whether it
/// is a mistake or the help that was asked for, and how to print either (`clap::Error::exit`).
///
/// Two things are settled before clap reads them. A search leaves words out with a dash
/// (`-from:newsletter`), which is also how one-letter options begin: mailo has none of those but
/// `-h` and `-V`, so in a command that takes a search every longer one is a word. And a desktop
/// runs `mailo mailto:…`, with no command, which is `mailo open mailto:…`.
pub fn read(args: &[String]) -> Result<Cli, clap::Error> {
    let mut verb = 0;
    loop {
        verb += match &args[verb..] {
            [flag, _, ..] if flag == "--profile" => 2,
            [flag, ..] if flag.starts_with("--profile=") => 1,
            _ => break,
        };
    }
    let (before, rest) = args.split_at(verb);
    let takes_a_search = matches!(
        rest.first().map(String::as_str),
        Some("search" | "rules" | "export" | "view")
    );
    let open = rest
        .first()
        .filter(|first| mail_ui_model::ask::Mailto::parse(first).is_some())
        .map(|_| "open".to_owned());
    let rest = rest.iter().map(|arg| {
        if takes_a_search && arg.len() > 2 && arg.starts_with('-') && !arg.starts_with("--") {
            format!("{MARK}{arg}")
        } else {
            arg.clone()
        }
    });
    Cli::try_parse_from(
        std::iter::once("mailo".to_owned())
            .chain(before.iter().cloned())
            .chain(open)
            .chain(rest),
    )
}

/// The script that completes mailo's commands in `shell`.
pub(super) fn completions(shell: clap_complete::Shell) -> String {
    let mut script = Vec::new();
    clap_complete::generate(
        shell,
        &mut <Cli as clap::CommandFactory>::command(),
        "mailo",
        &mut script,
    );
    String::from_utf8_lossy(&script).into_owned()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use clap::CommandFactory as _;

    fn read_words(words: &[&str]) -> Result<Cli, clap::Error> {
        read(&words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>())
    }

    /// The command `line` types, its words split at spaces, or what clap says is wrong with it.
    pub(in crate::cli) fn typed(line: &str) -> Result<Command, String> {
        let words: Vec<&str> = line.split_whitespace().collect();
        read_words(&words)
            .map(|cli| cli.command.expect("a command was typed"))
            .map_err(|e| e.to_string())
    }

    #[test]
    fn the_grammar_holds_together() {
        Cli::command().debug_assert();
    }

    #[test]
    fn help_the_version_and_the_completions_say_what_there_is() {
        let help = read_words(&["--help"]).unwrap_err();
        assert_eq!(help.exit_code(), 0);
        let help = help.to_string();
        assert!(
            help.contains("snooze") && help.contains("--profile"),
            "{help}"
        );
        assert!(!help.contains("--write-schema"), "{help}");
        let version = read_words(&["--version"]).unwrap_err().to_string();
        assert_eq!(version, format!("mailo {}\n", env!("CARGO_PKG_VERSION")));
        // Each command has help of its own.
        for command in Cli::command().get_subcommands() {
            let help = read_words(&[command.get_name(), "--help"]).unwrap_err();
            assert_eq!(help.exit_code(), 0, "{}", command.get_name());
            assert!(command.get_about().is_some(), "{}", command.get_name());
        }
        for shell in <clap_complete::Shell as ValueEnum>::value_variants() {
            assert!(completions(*shell).contains("unsubscribe"), "{shell}");
        }
    }

    #[test]
    fn packagings_entry_point_is_read() {
        let cli = read_words(&["--write-schema", "out"]).unwrap();
        assert_eq!(cli.write_schema, Some("out".into()));
        assert_eq!(cli.command, None);
    }

    #[test]
    fn the_profile_goes_ahead_of_the_command() {
        let id = "00000000-0000-4000-8000-000000000001";
        let open = |what: &str| {
            Some(Command::Open {
                what: vec![what.to_owned()],
            })
        };
        let link = "mailto:a@example.test";
        type Case<'a> = (&'a [&'a str], Option<&'a str>, Option<Command>);
        let cases: &[Case] = &[
            (&[], None, None),
            (&["--profile", "work"], Some("work"), None),
            (&["--profile=work"], Some("work"), None),
            (
                &["--profile", "work", "drafts"],
                Some("work"),
                Some(Command::Drafts { draft: None }),
            ),
            (&["--profile=work", "open", id], Some("work"), open(id)),
            (&["--profile", "work", link], Some("work"), open(link)),
            (&[link], None, open(link)),
            (
                &["MAILTO:a@example.test"],
                None,
                open("MAILTO:a@example.test"),
            ),
            (
                &["--profile", "a", "--profile=b", "drafts"],
                Some("b"),
                Some(Command::Drafts { draft: None }),
            ),
        ];
        for (words, profile, command) in cases {
            let cli = read_words(words).unwrap_or_else(|e| panic!("{words:?}: {e}"));
            assert_eq!(cli.profile.as_deref(), *profile, "{words:?}");
            assert_eq!(&cli.command, command, "{words:?}");
        }
        for wrong in [
            &["--profile"][..],
            &["--profile="],
            &["--profile", ""],
            &["list", "--profile", "work"],
        ] {
            assert_eq!(read_words(wrong).unwrap_err().exit_code(), 2, "{wrong:?}");
        }
    }

    #[test]
    fn the_simple_verbs_parse_to_their_command() {
        let search = |words: &[&str]| Command::Search {
            words: words.iter().map(|w| (*w).to_owned()).collect(),
            limit: 20,
        };
        let sync = |folder: Option<[&str; 2]>| Command::Sync {
            folder: folder.map(|words| words.map(str::to_owned).to_vec()),
        };
        let list = |place, limit| Command::List { place, limit };
        let cases: Vec<(&str, Command)> = vec![
            ("list", list(Place::Inbox, 20)),
            ("list snoozed 5", list(Place::Snoozed, 5)),
            // One phrase, and a word left out with a dash is no option, whatever it begins with.
            ("search lunch on friday", search(&["lunch", "on", "friday"])),
            (
                "search -has:attachment ada",
                search(&["-has:attachment", "ada"]),
            ),
            ("search ada -from:news", search(&["ada", "-from:news"])),
            ("icons refresh", Command::Icons(IconsCommand::Refresh)),
            ("sync", sync(None)),
            (
                "sync --folder me@example.test Projects/2026",
                sync(Some(["me@example.test", "Projects/2026"])),
            ),
        ];
        for (line, want) in cases {
            assert_eq!(typed(line), Ok(want), "{line}");
        }
    }

    #[test]
    fn a_command_that_is_missing_a_part_is_refused() {
        for line in [
            "wat",
            "list nowhere",
            "list inbox many",
            "show",
            "show not-a-uuid",
            "search",
            "icons",
            "icons refresh now",
            "sync --folder",
            "sync --folder me@example.test",
            "sync Projects/2026",
            // Every change names its account; a name without one means nothing.
            "folder new Receipts",
            "folder rename me@example.test Work",
            "folder delete me@example.test",
            // Deleting mail is said in full or not at all.
            "folder delete me@example.test Old --force",
            "folder subscribe",
            "folder list a@example.test b@example.test",
            "folder move me@example.test Old",
            "account remove",
            "account remove a@example.test b@example.test",
            "account remove --yes",
            "profile add",
            "profile add a b",
            "profile rename a",
            "profile remove",
            "profile remove --yes",
            "profile delete a",
        ] {
            assert!(typed(line).is_err(), "{line}");
        }
        // A mistyped command is told which one is near.
        assert!(typed("serch lunch").unwrap_err().contains("'search'"));
    }

    #[test]
    fn removing_asks_unless_told_yes() {
        let account = |consent| Command::Account {
            verb: Some(AccountCommand::Remove {
                address: "me@example.test".to_owned(),
                consent,
            }),
        };
        let profile = |consent| Command::Profile {
            verb: Some(profile::ProfileCommand::Remove {
                profile: "Work".to_owned(),
                consent,
            }),
        };
        let cases = [
            ("account remove me@example.test", account(Consent::Ask)),
            (
                "account remove me@example.test --yes",
                account(Consent::Given),
            ),
            (
                "account remove --yes me@example.test",
                account(Consent::Given),
            ),
            ("profile remove Work", profile(Consent::Ask)),
            ("profile remove --yes Work", profile(Consent::Given)),
        ];
        for (line, want) in cases {
            assert_eq!(typed(line), Ok(want), "{line}");
        }
    }

    #[test]
    fn a_group_named_alone_lists_what_it_holds() {
        assert_eq!(typed("account"), Ok(Command::Account { verb: None }));
        assert_eq!(typed("folder"), Ok(Command::Folder { verb: None }));
        assert_eq!(typed("profile"), Ok(Command::Profile { verb: None }));
        assert_eq!(typed("template"), Ok(Command::Template { verb: None }));
    }

    #[test]
    fn every_format_that_can_be_written_has_its_option() {
        for writer in mail_core::formats::writers() {
            let line = format!("export from:ada -is:unread --{} out", writer.slug());
            let Ok(Command::Export(export)) = typed(&line) else {
                panic!("{line}: {:?}", typed(&line));
            };
            assert_eq!(export.query, "from:ada -is:unread", "{line}");
            assert_eq!(export.target.writer.slug(), writer.slug(), "{line}");
        }
    }
}
