//! What the shell shows, as data.
//!
//! Deliberately free of Dioxus. Which view is selected, what query that means, which thread is
//! open and what the reader should do with a body are all decisions that can be wrong, and none
//! of them needs a window to be wrong in. The rendering layer reads this and draws it.

use email_sanitize::RemoteImages;
use mail_core::client::conversation::{mute_for_all, offers};
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::mailbox_filter::{for_role, without_bins};
use mail_logic::query::Names;
use mail_logic::reader::SanitizePolicy;
use mail_logic::search::Order;
use mail_ui_model::copy;
use mail_ui_model::selection::{Click, Picked, Toward};
use mail_ui_model::settings::{GroupByDate, LabelChips, Snippets};
use std::sync::Arc;
use ui_components::prelude::*;
use ui_components::style::appearance::peek::PeekMode;

pub use mail_core::client::conversation::{
    OwnPlace, Place, PlaceId, Source, default_places, find_place, folder_filter, folder_of,
    is_label_place, is_vips, own_places, places_with, saved_of, saved_place, unread_filter,
};

/// What a place is called in the window: mailo's own places by the window's copy, a label, folder
/// or saved view by the name the person gave it.
pub fn place_name(place: &Place) -> &str {
    match &place.id {
        PlaceId::Own(own) => match own {
            OwnPlace::Inbox => copy::titles::INBOX,
            OwnPlace::Starred => copy::titles::STARRED,
            OwnPlace::Snoozed => copy::titles::SNOOZED,
            OwnPlace::Archive => copy::titles::ARCHIVE,
            OwnPlace::Sent => copy::titles::SENT,
            OwnPlace::Drafts => copy::titles::DRAFTS,
            OwnPlace::Scheduled => copy::titles::SCHEDULED,
            OwnPlace::Spam => copy::titles::SPAM,
            OwnPlace::Trash => copy::titles::TRASH,
            OwnPlace::Pinned => copy::titles::PINNED,
            OwnPlace::Waiting => copy::titles::WAITING,
            OwnPlace::History => copy::titles::HISTORY,
            OwnPlace::Vips => copy::titles::VIPS,
        },
        PlaceId::Label(_) | PlaceId::Folder(_) | PlaceId::View(_) => &place.name,
    }
}

/// The place to have chosen once the places are `next`, the window having had `was` with `selected`
/// chosen: the same place, found again by what it is, whatever a rename or an edited
/// view has it list now, and none when it has gone. The VIPs place is drawn only while somebody is a VIP, so with the
/// last one removed it goes from the sidebar and the choice goes to the Inbox, not to a list the
/// sidebar no longer shows.
pub fn selected_after(
    was: &[Place],
    selected: usize,
    next: &[Place],
    vips: &mail_core::client::vip::Vips,
) -> Option<usize> {
    let current = was.get(selected);
    if vips.is_empty() && current.is_some_and(is_vips) {
        let inbox = default_places()
            .into_iter()
            .next()
            .map(|place| place.source);
        if let Some(at) = next
            .iter()
            .position(|place| Some(&place.source) == inbox.as_ref())
        {
            return Some(at);
        }
    }
    current.and_then(|was| next.iter().position(|place| place.id == was.id))
}

/// What a Mute button or menu item says for these conversations: what pressing it would do.
pub fn mute_label(summaries: &[ThreadSummary]) -> &'static str {
    match mute_for_all(summaries) {
        Mute::Muted => mail_ui_model::copy::menus::MUTE,
        Mute::Unmuted => mail_ui_model::copy::menus::UNMUTE,
    }
}

/// Which palette a Space resolves to: the UI kit's, with its three states.
pub use ui_components::prelude::Theme;

/// Where the open reader sits. Per session, and not persisted.
///
/// Side is the grid's third column, and mailo's own: the UI kit's [`PeekMode`] is only the two
/// that float. Floating is a stylesheet change on `div.app` — the reader component stays where
/// it is in the tree, because moving it would reload the sandboxed frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Peek {
    /// The grid's third column.
    #[default]
    Side,
    /// Over the window: a centred panel, or the whole of it.
    Float(PeekMode),
}

impl Peek {
    /// A panel over the middle of the window.
    pub const CENTER: Peek = Peek::Float(PeekMode::Center);
    /// The whole window.
    pub const FULL: Peek = Peek::Float(PeekMode::Full);

    /// `side`, `center` or `full`, written as `data-peek`.
    pub fn slug(self) -> &'static str {
        match self {
            Peek::Side => "side",
            Peek::Float(mode) => mode.slug(),
        }
    }

    /// What the peek button names itself: "Side peek", "Centre peek", "Full page".
    pub fn label(self) -> &'static str {
        match self {
            Peek::Side => "Side peek",
            Peek::Float(mode) => mode.label(),
        }
    }

    /// Centre and full float over the window. Side stays in the grid.
    pub fn floats(self) -> bool {
        !matches!(self, Peek::Side)
    }
}

/// How the list is grouped: by the page's Group menu, or by the saved view being shown.
///
/// Two vocabularies because they are two features. The menu's [`GroupByDate`] is a quick look at
/// the loaded page; a view's [`GroupKey`] is part of what the view was saved as, and says things
/// the menu cannot, such as "tagged Travel, and not".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grouping {
    Page(GroupByDate),
    Saved(GroupKey),
}

/// The order a place's list is in until one is chosen.
pub use mail_logic::search::NEWEST_FIRST;

/// What keeps a sort chosen from the list's Filter menu ([`Shell::sort_by`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SortKept {
    /// A saved view, with its new order, to be kept again in the client.
    View(View),
    /// One of mailo's places, a label or a folder, by its id, for `window.sorts`.
    Place(PlaceId, Sort),
}

/// Which of the list toolbar's menus is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageMenu {
    #[default]
    Closed,
    /// The ⋯.
    More,
    /// The Filter button's.
    Filter,
}

/// The search bar's panel of suggestions, under its field in the list's toolbar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Bar {
    /// No panel: the field is a search box and nothing more.
    #[default]
    Closed,
    /// The panel is up.
    Open(BarOpen),
}

/// The panel while it is up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarOpen {
    /// The highlighted suggestion, counted over the rows (the section titles not counted).
    pub active: usize,
    /// Whether a key or the pointer has moved the highlight since the text last changed. Until
    /// one has, typed text lights its first row only when it names it (⌘K's `lights`); otherwise
    /// Return is the search's, and leaves the panel for the list that shows it.
    pub moved: bool,
    /// What the panel lists.
    pub listing: BarListing,
    /// The search the window showed before the field took the keyboard. What is typed into the
    /// bar is a search and a command's name at once; a command runs on the search there was
    /// before its name was typed, so "Export mail…" exports what the list showed, not "export".
    pub before: String,
    /// The conversations picked in the list when the card came up, as it listed them then. What
    /// a command acts on: the list meanwhile shows what is typed.
    pub picked: Vec<ThreadId>,
}

impl BarOpen {
    /// The panel as it opens over the search `before`: the search's suggestions, the first
    /// highlighted.
    pub fn over(before: String) -> Self {
        Self {
            active: 0,
            moved: false,
            listing: BarListing::Search,
            before,
            picked: Vec::new(),
        }
    }
}

/// A sheet of the Help kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpSheet {
    /// Every keyboard shortcut, narrowed by what is typed.
    Shortcuts(String),
    /// Report a Problem: the text that would be shared.
    Report,
}

/// What the bar's panel lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarListing {
    /// Recent, places, people and commands for the field's text, which is the list's search.
    Search,
    /// The templates, after "New from template", narrowed by the text held here: while it
    /// lists them the field narrows the templates and leaves the list's search alone.
    Templates(String),
    /// The same templates after "Edit a Template…": picking one opens it to be changed.
    EditTemplates(String),
    /// Find in the open message (⌘F): the field's text is [`Shell::find`]'s, and the list's search
    /// is left alone, as it is for the templates. It lists no rows; the count of matches is
    /// said beside the field and the reader marks them.
    Message,
    /// A person, opened from their row: what can be done with them ([`crate::person`]) and the
    /// conversations they are in, narrowed by `typed`. The list's search is left alone, as it is
    /// for the templates.
    Person {
        person: crate::person::Person,
        typed: String,
    },
    /// The words the search understands, from the help button beside the field, narrowed by the
    /// text held here; picking one puts it in the search. The list's search is left alone until
    /// then.
    Tips(String),
    /// New Message to…: the book's people for the text held here; picking one writes to them.
    /// The list's search is left alone.
    Recipient(String),
}

/// Which of the two mail-file sheets is open, and what its field holds.
///
/// The field's text lives here because the debounce that reads it takes a function of the
/// shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSheet {
    /// "Import mail…": the path typed so far.
    Import { path: String },
    /// "Export mail…": which messages, as a search or a place's name.
    /// `place` is what the sheet was opened over, where no words mean it exactly, until the
    /// field is typed in.
    Export {
        query: String,
        place: Option<Filter>,
    },
}

/// A page of Settings' Rules pane, of the account Settings is on ([`Shell::settings_account`]):
/// its rules, and a rule's own page, or a new one's, pushed over them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesAt {
    List,
    Rule(RuleId),
    New(RuleStart),
}

/// What a new rule's page holds as it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleStart {
    Blank,
    /// About mail from this address: a conversation's Make a Rule….
    From(String),
    Suggested(Suggestion),
}

/// The rules the page suggests while an account has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggestion {
    /// Mailing lists' mail under a label, out of the inbox.
    Newsletters,
    /// One person's mail starred.
    Person,
    /// Receipts and invoices under a label.
    Receipts,
    /// Mail from addresses that take no answer marked as read.
    Notices,
}

/// A page of Settings' Account pane, of the account Settings is on ([`Shell::settings_account`]):
/// what is changed now and then, or what is seldom looked at, pushed over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountAt {
    Everyday,
    /// The servers, the storage, the folders' roles and the rest a person seldom needs, of the
    /// account it names: it is never drawn for another.
    Advanced(AccountId),
}

/// A page of Settings' Signatures pane, of the account Settings is on
/// ([`Shell::settings_account`]): its signatures, and one's own page pushed over them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignaturesAt {
    List,
    Signature(SignatureId),
}

/// A page of Settings' Spaces pane: the list of Spaces, or one Space's own page pushed over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpacesPage {
    List,
    Space(crate::space::SpaceId),
    /// A new Space, before there is one: it is added by its page's Create Space.
    New,
}

/// A page of Settings' Contacts pane: the people and groups, or one card or group pushed over
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContactsPage {
    List,
    Person(mail_core::client::contacts::CardId),
    /// A new card, before there is one: it is added by its page's Add Contact. The page starts
    /// filled in with these: nothing from New Contact, a sender's name and address from Edit
    /// Contact….
    NewPerson(mail_core::client::contacts::people::Details),
    Group(mail_core::client::contacts::GroupId),
    /// The address books added on their own.
    Books,
}

/// A page of Settings' Profiles pane: the list of profiles, or one profile's own page pushed over
/// it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfilesPage {
    List,
    Profile(mail_core::client::profile::ProfileId),
    /// A new profile, before there is one: it is added by its page's Create Profile.
    New,
}

/// Settings' Profiles pane: the pages shown, and how far a removal or an opening has got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilesPane {
    pub path: PanePath<ProfilesPage>,
    pub step: ProfileStep,
}

impl Default for ProfilesPane {
    fn default() -> Self {
        ProfilesPane {
            path: PanePath::new(ProfilesPage::List),
            step: ProfileStep::Showing,
        }
    }
}

/// What the Profiles pane is doing about a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileStep {
    Showing,
    /// Looking at what removing it would delete, or why it may not be.
    Looking,
    /// Asking whether to remove it, with what that deletes.
    Asking(mail_core::client::profile::Leaving),
    Removing,
    /// Something was not done: what, and why.
    Refused {
        title: &'static str,
        why: String,
    },
}

/// A page of Settings: the id its `settings_window::Page` goes by. The sidebar lists them in
/// the order of `settings_window::PAGES`; a test holds each of these to being in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageId(pub &'static str);

impl PageId {
    pub const GENERAL: PageId = PageId("general");
    /// An account's own page: its mail, its encryption keys and its removal. Nothing about a key is kept in the shell: the page reads the client, and a passphrase, a
    /// password or a secret key never passes through it.
    pub const ACCOUNT: PageId = PageId("account");
    /// The address book: every person's card and every group, each with its own page.
    pub const CONTACTS: PageId = PageId("contacts");
    /// The signatures of an account's addresses, each with its own page: its name, its words and its defaults. Read from the client, as the composer reads them.
    pub const SIGNATURES: PageId = PageId("signatures");
    /// Every Space, each with its own page: its name, colour, theme and accounts, and Delete.
    pub const SPACES: PageId = PageId("spaces");
    /// Every profile, each with its own page: its name, opening it and removing it.
    pub const PROFILES: PageId = PageId("profiles");
    /// What a message is written with: spelling.
    pub const COMPOSING: PageId = PageId("composing");
    /// How a message looks when it is read.
    pub const VIEWING: PageId = PageId("viewing");
    /// Whether and how new mail is announced.
    pub const NOTIFICATIONS: PageId = PageId("notifications");
    /// What a message may fetch or tell the sender when it is read: remote images, the relay and
    /// the proxy they go through, and read receipts.
    pub const PRIVACY: PageId = PageId("privacy");
    /// How mail the junk filter calls junk is treated, and what the filter never calls junk.
    pub const JUNK_MAIL: PageId = PageId("junk-mail");
    pub const RULES: PageId = PageId("rules");
    /// An account's vacation reply, which its server sends.
    pub const VACATION: PageId = PageId("vacation");
    pub const KEYBOARD: PageId = PageId("keyboard");
}

impl Default for PageId {
    fn default() -> Self {
        PageId::GENERAL
    }
}

/// How far a removal on Settings' Account page has got. It names the account it is of, so it is
/// never taken for the removal of another one the page has since turned to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AccountStep {
    /// The account's settings, and Remove Account.
    #[default]
    Showing,
    /// Asking whether to remove it.
    Asking(AccountId),
    /// Removing it: the keyring and the database are being written.
    Removing(AccountId),
    /// It was not removed, and this is why.
    Refused(AccountId, String),
}

/// The Keyboard page of Settings: what the last change came to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeyboardPage {
    /// Why the last key was not taken, or the keymap not kept, said in a dialog until it is
    /// closed.
    pub said: Option<KeySaid>,
}

/// Why a change on the Keyboard page did not happen: the dialog's title and its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySaid {
    pub title: &'static str,
    pub text: String,
}

/// What Peek shows while it is open: one stored attachment, or where a link goes. One preview,
/// so opening one replaces the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// A stored part of a message, and for a PDF which page.
    Part(Viewing),
    /// A link's destination card.
    Link(LinkCard),
}

/// A link whose text names one site and goes to another, as the question before following it
/// says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkQuestion {
    /// Where it goes, already checked (`mail_logic::reader::SafeUrl::link`).
    pub href: String,
    /// The registered domain it goes to.
    pub goes_to: String,
    /// The registered domain its text names.
    pub claims: String,
}

/// A link's destination, as Peek's card draws it: what its anchor said, and where it goes,
/// already checked as a click on it would be (`mail_logic::reader::SafeUrl::link`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkCard {
    pub text: String,
    pub href: String,
}

/// An attachment in Peek: which stored part of which message, and for a PDF which page, from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Viewing {
    pub message: MessageId,
    pub index: usize,
    pub page: u32,
    /// How many pages the part has, once one has been drawn; `None` before, and for a picture.
    pub pages: Option<u32>,
}

impl Viewing {
    /// The first page of attachment `index` of `message`.
    pub fn of(message: MessageId, index: usize) -> Self {
        Self {
            message,
            index,
            page: 0,
            pages: None,
        }
    }

    /// `by` pages on, held to the pages there are. Until a page has been drawn the count is not
    /// known and nothing turns forward, so a held key cannot run ahead into pages that do not
    /// exist; a picture never has pages.
    pub fn turned(self, by: i32) -> Self {
        let last = match self.pages {
            Some(pages) => pages.saturating_sub(1),
            None => self.page,
        };
        let page = self.page.saturating_add_signed(by).min(last);
        Self { page, ..self }
    }
}

/// A list in the sidebar that opens conversations by their rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SideList {
    Favourites,
}

/// A menu one of a conversation's actions opens before it acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Further {
    /// Snooze's times.
    Snooze,
    /// The times to be reminded at if nobody answers.
    Remind,
    /// Label's labels.
    Label,
    /// Move To's folders.
    Move,
    /// Redirect…'s field: whom the newest message goes to, unchanged.
    Redirect,
    /// Copy To's folders.
    Copy,
}

impl Further {
    /// Whether this is a picker of folders or labels, which the search card does not share the
    /// window with.
    pub fn is_picker(self) -> bool {
        matches!(self, Further::Label | Further::Move | Further::Copy)
    }
}

/// Where a further menu was asked for, which is where it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opened {
    /// The conversation's row, from its menu.
    Row,
    /// The reader, from its ⋯.
    Reader,
}

/// A further menu, open over one conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FurtherMenu {
    pub on: On,
    pub further: Further,
    pub opened: Opened,
}

/// How long a read conversation sits in the Inbox before Tidy Up offers to archive it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Age {
    OneWeek,
    #[default]
    TwoWeeks,
    OneMonth,
    ThreeMonths,
}

impl Age {
    pub const ALL: [Age; 4] = [Age::OneWeek, Age::TwoWeeks, Age::OneMonth, Age::ThreeMonths];

    pub fn span(self) -> jiff::SignedDuration {
        jiff::SignedDuration::from_hours(
            24 * match self {
                Age::OneWeek => 7,
                Age::TwoWeeks => 14,
                Age::OneMonth => 30,
                Age::ThreeMonths => 91,
            },
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Age::OneWeek => copy::controls::ONE_WEEK,
            Age::TwoWeeks => copy::controls::TWO_WEEKS,
            Age::OneMonth => copy::controls::ONE_MONTH,
            Age::ThreeMonths => copy::controls::THREE_MONTHS,
        }
    }
}

/// Which of a message's raw text a sheet shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Raw {
    /// The header lines: everything before the first empty line.
    Headers,
    /// The whole message, headers and body.
    Source,
}

/// A sheet asked for: which message, and which of its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawAsked {
    pub message: MessageId,
    pub raw: Raw,
}

/// What waits for the whole list to be read before it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whole {
    /// Pick every conversation the list holds.
    SelectAll,
    /// Open the last one.
    OpenLast,
}

/// A [`Whole`] asked for, with what was listed when it was: asked of one list, it is not done
/// to another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    what: Whole,
    of: ListedNow,
}

/// Everything that says which rows a list holds and in what order.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ListedNow {
    place: Option<PlaceId>,
    /// The line as typed: two patterns can ask the same of the store.
    search: String,
    /// The query, its accounts and quick filter, its order, and conversations or messages.
    listing: Listing,
}

/// The conversation the reader shows, and everything that lasts only as long as it is shown.
///
/// One value, so opening another conversation, closing this one or going to another Space cannot
/// leave a part of it behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    thread: ThreadId,
    /// The one message of the open conversation the reader shows, when it was opened from a list
    /// of single messages ([`Self::threading`]). `None` shows the conversation whole. Belongs to
    /// the open conversation: [`Self::open`], [`Self::select`] and [`Self::close`] drop it.
    pub focus: Option<MessageId>,
    /// The sidebar list the open thread was opened from, if one was. The sidebar has one
    /// selected row: that list's row for the thread while this holds, the place otherwise.
    pub from_side: Option<SideList>,
    /// Whether "Show images" was pressed for the thread currently open: the reader may fetch
    /// every one of its messages' remote images.
    ///
    /// Per thread and not persisted. Under `reading.remote_images = "ask"` (the default),
    /// consenting to load one sender's images is not consent for the next message, and a remote
    /// image is a read receipt the sender never asked for. `trusted` and `always` are the
    /// person's standing consent, given in the settings rather than here; the reader adds what
    /// they allow message by message (`reading::images`), and this press covers the rest.
    pub show_remote_images: bool,
    /// Peek, over the window: an attachment or a link's card. `None` is closed. Belongs to the
    /// open thread: [`Self::open`], [`Self::close`] and [`Self::select`] drop it.
    pub preview: Option<Preview>,
    /// A message's header lines or its whole source, in a sheet over the window. `None` is
    /// closed. Belongs to the open thread, as [`Self::preview`] does.
    pub raw: Option<RawAsked>,
    /// The message whose files the reader's ⋯ › Save Attachments… asked to save into a folder:
    /// its strip (`reading::attachments`) takes the ask and clears it. Belongs to the open thread.
    pub save: Option<MessageId>,
    /// ⌘F's find in the open conversation, marked in the reader. `None` marks nothing. Belongs
    /// to the open thread, as Peek does.
    pub find: Option<Finding>,
}

impl Reading {
    /// `thread` opened whole: nothing consented to, nothing found, nothing over it.
    pub fn of(thread: ThreadId) -> Self {
        Self {
            thread,
            focus: None,
            from_side: None,
            show_remote_images: false,
            preview: None,
            raw: None,
            save: None,
            find: None,
        }
    }

    pub fn thread(&self) -> ThreadId {
        self.thread
    }
}

/// Everything the shell is currently showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shell {
    pub places: Vec<Place>,
    pub selected: usize,
    /// The History listing as it was when History was entered, newest open first: the order the
    /// place keeps while it is listed. `None` until the first reading of it, and dropped with
    /// the list ([`Self::select`], [`Self::choose_account`], [`Self::show_space`]), so entering
    /// again takes a new one.
    pub history: Option<Arc<[mail_logic::history::Opened]>>,
    /// What the user typed in the search box.
    pub search: String,
    /// The order the search's matches are listed in, for as long as there is a search
    /// ([`Self::open_bar`]). Never written anywhere.
    pub found_in: Order,
    /// What the reader shows. `None` is nothing open. Changed by [`Self::open`],
    /// [`Self::open_message`] and [`Self::close`]; what belongs to it goes with it.
    pub reading: Option<Reading>,
    /// The one conversation a window of its own is on, which stays open in it: closing starts its
    /// reading over.
    pub only: Option<ThreadId>,
    /// The place mail is filed to that [`Self::only`] was opened from.
    pub only_from: Option<MailboxRole>,
    /// Whether the window has room for the list or the reader, not both.
    pub one_pane: bool,
    /// The conversation left by going back to the list from the reader where the two are not
    /// shown together ([`Self::back`]), and the message of it that was read alone: its row stays
    /// selected, the keyboard is on it and the keys act on it, until another is opened or
    /// another place is chosen.
    pub rested: Option<On>,
    /// The places listed a message to a row, by [`PlaceId`]: the window's
    /// `window.single_messages`, which the window keeps in step with the file. A saved view keeps
    /// its own choice in the view ([`mail_logic::conversation::threading_of`]).
    pub single: Vec<PlaceId>,
    /// The conversations picked for an action on several at once. Empty: actions mean `open`.
    ///
    /// Dropped with the place ([`Self::select`]), and replaced by a plain click
    /// ([`Self::open`]). Always read through the list's ids, so a pick that has left the list
    /// is never acted on.
    pub picked: Picked,
    /// What waits for the whole list ([`Self::want_whole`]). Opening, picking or choosing a
    /// place drops it.
    pub wanted: Option<Wanted>,
    /// Where the reader sits. Per session, not persisted.
    pub peek: Peek,
    /// The further menu one of a conversation's actions opened (Snooze's times, Label's labels,
    /// Move To's folders), if any. One at a time, and by thread rather than by row index: a sync
    /// can land between the click and the choice, and a menu pinned to "the fourth row" would
    /// then act on something else. Every opener sets it and every way out clears it, so the
    /// window knows a menu has the keyboard whichever opened it.
    pub further: Option<FurtherMenu>,
    /// The draft the composer is open on, if it is.
    ///
    /// `Option` rather than a `mode` enum on `Shell`: composing does not replace reading, it
    /// sits beside it. The words are the composer's, by this id: opening another thread leaves
    /// them where they are.
    pub composing: Option<DraftId>,
    /// The replies left under a conversation the reader moved away from, each to open there
    /// again, and marked on its conversation's row.
    pub left_replies: Vec<(ThreadId, DraftId)>,
    /// The draft the keyboard rests on in a list of drafts, before it is opened.
    pub draft_cursor: Option<DraftId>,
    /// Every account that can send, as `(address, id)`, for the composer's From row.
    ///
    /// Beside `labels` and filled the same way, because it answers the same kind of question:
    /// something the shell needs to know about the world that is a list of values rather than a
    /// connection, so `query` and `apply_to` stay pure functions of what is on screen.
    pub accounts: Vec<(String, AccountId)>,
    /// Every label name the client knows, and which label bears it.
    ///
    /// Data rather than a connection, so `query` stays a pure function of the shell: `label:` is
    /// the one search term that needs the world, and the world arrives as a list. A name can
    /// appear more than once — `UNIQUE (account, name)` is per account, so "travel" on two
    /// accounts is two labels and someone typing the word means both.
    pub labels: Vec<(String, LabelId)>,
    /// The VIPs, read from the client as `labels` is: whom `is:vip` and the VIPs place mean, and
    /// whose name a row and the reader mark.
    pub vips: mail_core::client::vip::Vips,
    /// The account of each of [`Self::labels`].
    pub label_accounts: std::collections::BTreeMap<LabelId, AccountId>,
    /// The accounts the window shows.
    pub shown: Shown,
    /// How this page's rows are grouped. Not a client query.
    pub group: GroupByDate,
    /// The order chosen for each place's list, by [`PlaceId`]: `window.sorts` in
    /// `settings.toml`, held here so [`Self::query`] stays a function of the shell. A saved view
    /// keeps its own on the view.
    pub sorts: std::collections::BTreeMap<PlaceId, Sort>,
    /// Whether a row draws a line of its latest message.
    pub snippets: Snippets,
    /// Whether a row draws its labels.
    pub label_chips: LabelChips,
    /// The list-bar menu that is open.
    pub page_menu: PageMenu,
    /// The search bar's panel of suggestions.
    pub bar: Bar,
    /// The Import or Export sheet while it is open, with the text its field holds. `None` is
    /// closed.
    pub files: Option<FileSheet>,
    /// Settings' Rules pane: the account's rules, or a rule over them.
    pub rules_pane: PanePath<RulesAt>,
    /// The account Settings' per-account pages are of, by the tile pressed. `None`, or an account
    /// that has gone, is the first.
    pub settings_account: Option<AccountId>,
    /// Settings' Account pane: the account's settings, or Advanced over them.
    pub account_pane: PanePath<AccountAt>,
    /// How far a removal on Settings' Account page has got.
    pub account_step: AccountStep,
    /// Settings' Spaces pane: the list, or a Space's page over it.
    pub spaces_pane: PanePath<SpacesPage>,
    /// Settings' Contacts pane: the people and groups, or a card or group over them.
    pub contacts_pane: PanePath<ContactsPage>,
    /// Settings' Profiles pane.
    pub profiles_pane: ProfilesPane,
    /// Settings' Signatures pane: the account's signatures, or a signature over them.
    pub signatures_pane: PanePath<SignaturesAt>,
    /// Settings while it is open, on the page shown. `None` is closed.
    pub settings: Option<PageId>,
    /// The saved-view editor while it is open, with what its fields hold. `None` is closed.
    pub view_editor: Option<crate::saved::ViewDraft>,
    /// Which key does what: the shipped keys with the user's own over them, read from
    /// `keyboard.json` when the window opens.
    pub keymap: crate::keymap::Keymap,
    /// The Keyboard page of Settings: the action waiting for its key, and what was said.
    pub keyboard: KeyboardPage,
    /// The Delete forever / Empty Trash confirmation while it is open. `None` is closed.
    pub destroying: Option<crate::bin::Destroying>,
    /// Whether the question before clearing History is open.
    pub clearing: crate::history::Clearing,
    /// The link whose text names another site, while the person is asked whether to follow it.
    pub link_question: Option<LinkQuestion>,
    /// The conversation Report Phishing is asking about, while its alert is open.
    pub reporting: Option<ThreadId>,
    /// The conversations Apply Rules is asking about, while its alert is open: a rule of theirs
    /// replies or forwards, and the person says whether it may. `None` is closed.
    pub applying_rules: Option<Vec<ThreadId>>,
    /// The Tidy Up sheet while it is open, at the age chosen. `None` is closed.
    pub tidying: Option<Age>,
    /// The template whose sheet is open, to be changed.
    pub editing_template: Option<mail_domain::TemplateId>,
    /// The help sheet over the window, if one is up.
    pub help: Option<HelpSheet>,
    /// A new message was asked for with no account to send it from: the alert that says so,
    /// and offers Add Account, is up.
    pub no_account: bool,
    /// What the undo toast and ⌘Z can take back, newest last.
    pub undo: mail_logic::undo::UndoStack,
}

/// A find in the open message, while the reader marks it: what is typed and the match it is on,
/// and how many matches the reader counted for what is typed, which Enter and ⌘G step through.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Finding {
    pub find: mail_core::client::search::Find,
    pub total: usize,
    /// Whether [`Self::total`] was counted for what is typed now, and not before the last key.
    pub counted: bool,
    /// Whether the text is the words of the search the conversation was opened from, put in the
    /// field as it opened, and not yet typed over. Such a find marks each word on its own; text
    /// that was typed is one phrase.
    pub seeded: bool,
}

impl Finding {
    /// A find that opens on the words of the search, each marked on its own.
    pub fn seeded(words: &[String]) -> Self {
        Self {
            find: mail_core::client::search::Find {
                query: words.join(" "),
                current: 0,
            },
            seeded: true,
            ..Self::default()
        }
    }

    /// The match it is on, below [`Self::total`]; `None` when there is none.
    pub fn at(&self) -> Option<usize> {
        self.find.at(self.total)
    }

    /// The next or previous match, wrapping at either end.
    pub fn step(&mut self, step: mail_core::client::search::Step) {
        self.find.step(step, self.total);
    }

    /// The reader counted `total` matches of `query`; nothing changes when something else has
    /// been typed since. Whether anything changed.
    pub fn found(&mut self, query: &str, total: usize) -> bool {
        if self.find.query != query || (self.counted && self.total == total) {
            return false;
        }
        self.total = total;
        self.counted = true;
        true
    }

    /// What was typed is now `query`: counted again from the first match.
    pub fn retype(&mut self, query: String) {
        if self.find.query != query {
            self.find = mail_core::client::search::Find { query, current: 0 };
            self.total = 0;
            self.counted = false;
            self.seeded = false;
        }
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            places: default_places(),
            selected: 0,
            history: None,
            search: String::new(),
            found_in: Order::default(),
            reading: None,
            only: None,
            only_from: None,
            single: Vec::new(),
            picked: Picked::none(),
            wanted: None,
            peek: Peek::Side,
            composing: None,
            left_replies: Vec::new(),
            one_pane: false,
            rested: None,
            draft_cursor: None,
            further: None,
            accounts: Vec::new(),
            labels: Vec::new(),
            vips: mail_core::client::vip::Vips::default(),
            label_accounts: std::collections::BTreeMap::new(),
            shown: Shown::default(),
            group: GroupByDate::Off,
            sorts: std::collections::BTreeMap::new(),
            snippets: Snippets::default(),
            label_chips: LabelChips::default(),
            page_menu: PageMenu::Closed,
            bar: Bar::Closed,
            files: None,
            rules_pane: PanePath::new(RulesAt::List),
            view_editor: None,
            keymap: crate::keymap::Keymap::default(),
            keyboard: KeyboardPage::default(),
            settings_account: None,
            account_pane: PanePath::new(AccountAt::Everyday),
            account_step: AccountStep::Showing,
            spaces_pane: PanePath::new(SpacesPage::List),
            contacts_pane: PanePath::new(ContactsPage::List),
            profiles_pane: ProfilesPane::default(),
            signatures_pane: PanePath::new(SignaturesAt::List),
            settings: None,
            destroying: None,
            clearing: crate::history::Clearing::NotAsked,
            link_question: None,
            reporting: None,
            applying_rules: None,
            tidying: None,
            editing_template: None,
            help: None,
            no_account: false,
            undo: mail_logic::undo::UndoStack::default(),
        }
    }
}

impl Shell {
    /// The names a search typed here resolves `label:` and `account:` against.
    pub fn known(&self) -> mail_logic::query::Known<'_> {
        mail_logic::query::Known {
            labels: &self.labels,
            accounts: &self.accounts,
        }
    }

    /// The query the list pane should run: [`Self::whole_query`] narrowed by the
    /// toggles and dates when the search line is made of them alone ([`Self::narrowing`]).
    pub fn query(&self, limit: u32) -> Query {
        let whole = self.whole_query(limit);
        match self.narrowing() {
            Some(toggles) => Query {
                filter: Filter::And(vec![whole.filter, toggles]),
                ..whole
            },
            None => whole,
        }
    }

    /// The toggles and dates the search line is made of, when it is made of nothing
    /// else and a place of conversations is shown for them to narrow. The place is then listed
    /// as it is, held to these, and the line does not search ([`Self::replaces_place`]).
    pub fn narrowing(&self) -> Option<Filter> {
        let line = self.search.trim();
        let narrows = matches!(
            self.places.get(self.selected).map(|place| &place.source),
            Some(Source::Mail(_) | Source::Saved(_))
        ) && crate::quick::narrows(line);
        if narrows {
            crate::quick::filter(line)
        } else {
            None
        }
    }

    /// Whether the search line, being typed, replaces the place: it has something in it, and is
    /// not toggles and dates narrowing the place.
    pub fn replaces_place(&self) -> bool {
        !self.search.trim().is_empty() && self.narrowing().is_none()
    }

    /// The query for everything the place (or the search) holds, the quick filter aside: what
    /// Empty Trash empties, whatever the list is narrowed to. It names no accounts: those it is
    /// asked of are [`Self::listed_scope`].
    ///
    /// A non-empty search box replaces the place rather than narrowing it, which is what every
    /// mail client does and what users expect: searching while in Archive should not hide
    /// results that live in the Inbox. Toggles and dates are the exception, being a
    /// narrowing of the place and not a search ([`Self::narrowing`]).
    pub fn whole_query(&self, limit: u32) -> Query {
        let needle = self.search.trim();
        let mut sort = match self.found_in {
            Order::By(sort) if self.replaces_place() => sort,
            Order::By(_) | Order::Best => NEWEST_FIRST,
        };
        let filter = if !self.replaces_place() {
            match self.places.get(self.selected).map(|place| &place.source) {
                Some(Source::Mail(filter)) => {
                    sort = self.sort();
                    without_bins(filter.clone())
                }
                Some(Source::Saved(view)) => {
                    sort = view.sort;
                    without_bins(view.filter.clone())
                }
                // Reachable only if a caller asks for a query while Drafts is selected.
                // `listing` is the method that knows the difference; this stays total rather
                // than panicking, and `All` is the least surprising thing to show.
                Some(Source::Drafts)
                | Some(Source::Waiting)
                | Some(Source::History)
                | Some(Source::Scheduled)
                | None => Filter::All,
            }
        } else {
            mail_logic::query::parse_with(needle, &jiff::tz::TimeZone::system(), &self.known())
        };
        Query {
            filter,
            sort,
            page: PageReq { after: None, limit },
        }
    }

    /// The order the place's list is in: a saved view's own, else the one chosen for the place,
    /// else newest first.
    pub fn sort(&self) -> Sort {
        let Some(place) = self.places.get(self.selected) else {
            return NEWEST_FIRST;
        };
        match saved_of(place) {
            Some(view) => view.sort,
            None => self.sorts.get(&place.id).copied().unwrap_or(NEWEST_FIRST),
        }
    }

    /// The order the list is in: the search's own while one replaces the place, else the
    /// place's. Best Match without a word to match is newest first.
    pub fn order(&self) -> Order {
        if !self.replaces_place() {
            return Order::By(self.sort());
        }
        match self.found_in {
            Order::Best if !mail_logic::search::has_words(&self.search, &self.known()) => {
                Order::default()
            }
            order => order,
        }
    }

    /// Search for `line`: a search of its own, so newest first whatever order the last was in.
    /// An empty line is no search.
    pub fn search_for(&mut self, line: String) {
        self.search = line;
        self.found_in = Order::default();
    }

    /// Narrow or widen the search there is to `line`, its order kept for as long as it searches.
    pub fn narrow_to(&mut self, line: String) {
        self.search = line;
        if !self.replaces_place() {
            self.found_in = Order::default();
        }
    }

    /// Which end of the list its newest mail is at, for grouping it by date: the end the sort by
    /// date says, and the top where the list is in some other order.
    pub fn date_order(&self) -> SortDir {
        match self.order() {
            Order::By(Sort {
                property: Property::Date,
                dir,
            }) if self.sortable() => dir,
            Order::By(_) | Order::Best => SortDir::Desc,
        }
    }

    /// Whether the list can be sorted: a search, or a place of mail. Drafts, Waiting, History and
    /// Scheduled each keep the one order that makes them what they are.
    pub fn sortable(&self) -> bool {
        self.replaces_place()
            || matches!(
                self.places.get(self.selected).map(|place| &place.source),
                Some(Source::Mail(_) | Source::Saved(_))
            )
    }

    /// Put the list in `order`, and say what keeps the choice: the saved view, changed, for the
    /// client; or the place's key, for `settings.toml`. `None` when there is nothing to keep: a
    /// search's order goes with the search ([`Self::open_bar`]), and some lists cannot be sorted
    /// ([`Self::sortable`]).
    pub fn sort_by(&mut self, order: Order) -> Option<SortKept> {
        if self.replaces_place() {
            self.found_in = order;
            return None;
        }
        let Order::By(sort) = order else {
            return None;
        };
        if !self.sortable() {
            return None;
        }
        let place = self.places.get_mut(self.selected)?;
        if let Source::Saved(view) = &mut place.source {
            view.sort = sort;
            return Some(SortKept::View(view.as_ref().clone()));
        }
        let id = place.id.clone();
        self.sorts.insert(id.clone(), sort);
        Some(SortKept::Place(id, sort))
    }

    /// Put back the order `kept` changed, `previous` being the one the list had, when the choice
    /// could not be kept: the list goes back to what the store and `settings.toml` still hold.
    pub fn unsort(&mut self, kept: &SortKept, previous: Sort) {
        match kept {
            SortKept::View(view) => {
                for place in &mut self.places {
                    if let Source::Saved(saved) = &mut place.source
                        && saved.id == view.id
                    {
                        saved.sort = previous;
                    }
                }
            }
            SortKept::Place(id, _) if previous == NEWEST_FIRST => {
                self.sorts.remove(id);
            }
            SortKept::Place(id, _) => {
                self.sorts.insert(id.clone(), previous);
            }
        }
    }

    /// The saved view the list is showing, if it is showing one.
    ///
    /// Not while a search is typed: a search replaces the place (see [`Self::query`]), so the
    /// rows are the search's and the view's grouping and row actions are not theirs.
    pub fn saved_view(&self) -> Option<&View> {
        if self.replaces_place() {
            return None;
        }
        self.places.get(self.selected).and_then(saved_of)
    }

    /// Whether the list is History's: the place, with no search replacing it.
    pub fn lists_history(&self) -> bool {
        !self.replaces_place()
            && matches!(
                self.places.get(self.selected).map(|place| &place.source),
                Some(Source::History)
            )
    }

    /// Whether the list is in the order of its dates, either way round.
    pub fn dated(&self) -> bool {
        matches!(self.order(), Order::By(sort) if sort.property == Property::Date)
    }

    /// The page menu's grouping as it applies: History is always banded, by the day each was
    /// opened, and offers no choice. Bands of dates are otherwise bands of the date order, so a
    /// list sorted by anything else is not banded, whatever the menu says.
    pub fn page_group(&self) -> GroupByDate {
        if self.lists_history() {
            GroupByDate::On
        } else if self.group == GroupByDate::On && self.sortable() && !self.dated() {
            GroupByDate::Off
        } else {
            self.group
        }
    }

    /// How the list is grouped now. The Group menu wins when it has been set to something; left
    /// at None, a saved view's own grouping applies.
    pub fn grouping(&self) -> Grouping {
        match (
            self.page_group(),
            self.saved_view().and_then(|v| v.group_by.clone()),
        ) {
            (GroupByDate::Off, Some(key)) => Grouping::Saved(key),
            (page, _) => Grouping::Page(page),
        }
    }

    /// Whether the list shows conversations or a message to a row: the place's own choice
    /// ([`mail_logic::conversation::threading_of`]). A search lists conversations whatever the place
    /// says, since it replaces the place ([`Self::query`]).
    pub fn threading(&self) -> Threading {
        match self.places.get(self.selected) {
            Some(place) if !self.replaces_place() => {
                mail_core::client::conversation::threading_of(place, &self.single)
            }
            _ => Threading::Threaded,
        }
    }

    /// Whether the place shown offers Organise by Conversation: it lists mail by a filter, and
    /// no search has replaced it.
    pub fn organises(&self) -> bool {
        !self.replaces_place()
            && self
                .places
                .get(self.selected)
                .is_some_and(mail_core::client::conversation::organises)
    }

    /// What the list pane should show.
    ///
    /// A search box with anything in it always means threads, even while Drafts is selected:
    /// searching is global here, and a user who types into it is looking for a message, not
    /// filtering the drafts they can already see.
    pub fn listing(&self, limit: u32) -> Listing {
        Listing {
            scope: self.listed_scope(),
            rows: self.rows(limit),
        }
    }

    fn rows(&self, limit: u32) -> Rows {
        if self.replaces_place() {
            return Rows::Threads(self.query(limit));
        }
        // A place kept a message to a row lists its messages, the inbox too: the follow-ups
        // that came back are conversations, and sit on top of the conversations' list only.
        if self.threading() == Threading::Single {
            return match self.places.get(self.selected).map(|p| &p.source) {
                Some(Source::Mail(filter)) if *filter == for_role(MailboxRole::Inbox) => {
                    Rows::InboxMessages(self.query(limit))
                }
                _ => Rows::Messages(self.query(limit)),
            };
        }
        match self.places.get(self.selected).map(|p| &p.source) {
            Some(Source::Drafts) => Rows::Drafts,
            Some(Source::Scheduled) => Rows::Scheduled,
            Some(Source::Waiting) => Rows::Waiting,
            Some(Source::History) => Rows::History(self.history.clone()),
            // The conversations put on top are narrowed as the rows under them are.
            Some(Source::Mail(filter)) if *filter == for_role(MailboxRole::Inbox) => Rows::Inbox {
                query: self.query(limit),
                returned: self.narrowing().unwrap_or(Filter::All),
            },
            _ => Rows::Threads(self.query(limit)),
        }
    }

    /// The accounts the list shows: the pressed tile's alone, else the Space's. A tile wins over
    /// the Space, so pressing one account inside a Space of three shows that account; a tile for
    /// an account the Space no longer shows is not pressed.
    pub fn listed_scope(&self) -> crate::space::Scope {
        self.shown.scope()
    }

    /// Whether the Filter menu can narrow what the list shows: conversations or messages, from a
    /// place, a saved view or a search. Drafts, Scheduled, Waiting and History list something else.
    pub fn filterable(&self) -> bool {
        matches!(
            self.rows(0),
            Rows::Threads(_) | Rows::Messages(_) | Rows::InboxMessages(_) | Rows::Inbox { .. }
        )
    }

    /// Select a place, and drop any open thread that no longer belongs to the new list.
    ///
    /// The search line stays, as it does for any search, and so do the quick filter's toggles in
    /// it: they narrow the new place as they narrowed the old.
    ///
    /// One of an account the Space shows and another's pressed tile hides lets that tile go.
    pub fn select(&mut self, index: usize) {
        let Some(place) = self.places.get(index) else {
            return;
        };
        if self.place_shown(place, &self.listed_scope()) == PlaceShown::No {
            self.shown.pressed = None;
        }
        self.selected = index;
        self.leave_list();
    }

    /// List `account` alone, or every account the Space shows (`None`): another list, as another
    /// place is.
    pub fn choose_account(&mut self, account: Option<AccountId>) {
        if self.shown.pressed != account {
            self.shown.pressed = account;
            self.leave_list();
            self.leave_hidden_place();
        }
    }

    /// Show the Space whose accounts are `space`. The pressed account stays pressed while the
    /// Space holds it, unless the Space is `another` one.
    pub fn show_space(&mut self, space: crate::space::Scope, another: bool) {
        // Another Space, or other accounts, is another list: History is taken again for it.
        if another || *self.shown.space() != space {
            self.history = None;
        }
        let stays = |id: &AccountId| !another && space.shows(id.clone());
        self.shown = Shown {
            pressed: self.shown.pressed.take().filter(stays),
            space,
        };
        self.leave_hidden_place();
    }

    /// Show `account`'s mail: every account of the Space, when another one is pressed.
    pub fn reveal(&mut self, account: &AccountId) {
        if !self.listed_scope().shows(account.clone()) {
            self.choose_account(None);
        }
    }

    /// A folder or label of an account no longer shown gives way to the first place, the Inbox.
    fn leave_hidden_place(&mut self) {
        let hidden = |place| self.place_shown(place, &self.listed_scope()) == PlaceShown::No;
        if self.places.get(self.selected).is_some_and(hidden) {
            self.select(0);
        }
    }

    /// Whether `place` has mail to list among the accounts of `scope`: a folder or label is one
    /// account's, and any other place is every account's.
    pub fn place_shown(&self, place: &Place, scope: &crate::space::Scope) -> PlaceShown {
        let of = match &place.id {
            PlaceId::Folder(folder) => Some(&folder.account),
            PlaceId::Label(label) => self.label_accounts.get(label),
            _ => None,
        };
        match of {
            Some(account) if !scope.shows(account.clone()) => PlaceShown::No,
            _ => PlaceShown::Yes,
        }
    }

    /// Show `next` as the places, with the one selected still selected. A place gone, or one of an
    /// account not shown, gives way to the Inbox.
    pub fn replace_places(&mut self, next: Vec<Place>) {
        let stays = selected_after(&self.places, self.selected, &next, &self.vips);
        self.places = next;
        match stays {
            Some(at) => {
                self.selected = at;
                self.leave_hidden_place();
            }
            None => self.select(0),
        }
    }

    /// Drop what belonged to the list left.
    fn leave_list(&mut self) {
        self.history = None;
        self.reading = None;
        self.rested = None;
        // What was picked was picked in the old list.
        self.picked = Picked::none();
        self.wanted = None;
    }

    /// Open a thread. What was picked is replaced by it, as a plain click on a row replaces a
    /// selection in any list, and a Shift range measures from it next.
    pub fn open(&mut self, thread: ThreadId) {
        self.reading = Some(Reading::of(thread));
        self.rested = None;
        self.picked = Picked::clicked(thread);
        self.wanted = None;
    }

    /// Open `message` alone, from its row `at` in a list of single messages: its conversation is
    /// the one open, picked as [`Self::open`] picks it from that row, and the reader shows that
    /// message.
    pub fn open_message(&mut self, thread: ThreadId, message: MessageId, at: usize) {
        self.open(thread);
        self.picked = Picked::clicked_row(thread, at);
        if let Some(reading) = &mut self.reading {
            reading.focus = Some(message);
        }
    }

    /// Open a thread from its row in one of the sidebar's lists: that row is then the sidebar's
    /// selected row.
    pub fn open_from(&mut self, thread: ThreadId, list: SideList) {
        self.open(thread);
        if let Some(reading) = &mut self.reading {
            reading.from_side = Some(list);
        }
    }

    /// Whether place `index` is the sidebar's selected row: the list's place, unless a row of
    /// Favourites took the selection by opening its thread.
    pub fn place_selected(&self, index: usize) -> bool {
        self.selected == index && self.from_side().is_none()
    }

    /// The thread whose row in `list` is the sidebar's selected row, if one took it.
    pub fn selected_in(&self, list: SideList) -> Option<ThreadId> {
        self.opened().filter(|_| self.from_side() == Some(list))
    }

    /// A window on `thread` and nothing else, as a conversation's own window starts: nothing
    /// consented to, nothing found.
    pub fn on(thread: ThreadId) -> Self {
        Self {
            reading: Some(Reading::of(thread)),
            only: Some(thread),
            ..Self::default()
        }
    }

    /// The conversation open.
    pub fn opened(&self) -> Option<ThreadId> {
        self.reading.as_ref().map(Reading::thread)
    }

    /// The one message of the open conversation shown alone, when it was opened from its own row.
    pub fn focus(&self) -> Option<MessageId> {
        self.reading.as_ref().and_then(|reading| reading.focus)
    }

    /// The sidebar's list the open conversation was opened from.
    pub fn from_side(&self) -> Option<SideList> {
        self.reading.as_ref().and_then(|reading| reading.from_side)
    }

    /// Whether "Show images" was pressed for the open conversation.
    pub fn shows_images(&self) -> bool {
        self.reading
            .as_ref()
            .is_some_and(|reading| reading.show_remote_images)
    }

    /// Peek, over the open conversation.
    pub fn preview(&self) -> Option<&Preview> {
        self.reading
            .as_ref()
            .and_then(|reading| reading.preview.as_ref())
    }

    /// The header lines or source shown over the open conversation.
    pub fn raw(&self) -> Option<RawAsked> {
        self.reading.as_ref().and_then(|reading| reading.raw)
    }

    /// The message whose files are asked for ([`Reading::save`]).
    pub fn save(&self) -> Option<MessageId> {
        self.reading.as_ref().and_then(|reading| reading.save)
    }

    /// The find in the open conversation.
    pub fn finding(&self) -> Option<&Finding> {
        self.reading
            .as_ref()
            .and_then(|reading| reading.find.as_ref())
    }

    /// Change what is shown of the open conversation; nothing when none is open.
    pub fn read_on(&mut self, change: impl FnOnce(&mut Reading)) {
        if let Some(reading) = &mut self.reading {
            change(reading);
        }
    }

    /// What the reader shows of `thread`: the one message opened from its own row, else the
    /// conversation whole. What an action of the reader's is on.
    pub fn shown_of(&self, thread: ThreadId) -> On {
        On::of(
            thread,
            self.focus().filter(|_| self.opened() == Some(thread)),
        )
    }

    /// What the row the keyboard is on stands for: the open one, else the one gone back from.
    pub fn on_row(&self) -> Option<On> {
        self.reading
            .as_ref()
            .map(|reading| On::of(reading.thread, reading.focus))
            .or(self.rested)
    }

    /// Stand on the row of `on` from the keyboard, without opening it: what moving does where the list and the reader are not shown together.
    pub fn rest_on(&mut self, on: On) {
        self.rested = Some(on);
        self.picked = Picked::none();
        self.wanted = None;
    }

    /// Whether a key that moves through the list only stands on the row it reaches: the list
    /// and the reader are not shown together, and the list is what is shown.
    pub fn walks(&self) -> bool {
        self.one_pane && self.opened().is_none()
    }

    /// Close the reader and go back to the list, staying on the row that was open.
    pub fn back(&mut self) {
        let left = self.on_row();
        self.close();
        self.rested = left;
    }

    /// Open again what was gone back from, when nothing is open. Whether it did.
    pub fn reopen(&mut self) -> bool {
        let (None, Some(on)) = (self.opened(), self.rested) else {
            return false;
        };
        self.open(on.thread());
        self.read_on(|reading| reading.focus = on.message());
        true
    }

    /// The list lists the other of conversations and single messages now: what was one message's
    /// row, open or gone back from, is its conversation's.
    pub fn regrouped(&mut self) {
        self.read_on(|reading| reading.focus = None);
        self.rested = self.rested.map(|on| On::Conversation(on.thread()));
    }

    /// Close the reader.
    ///
    /// Consent is per thread, so closing revokes it the way [`Self::open`] and
    /// [`Self::select`] do. A remote image is a read receipt.
    pub fn close(&mut self) {
        self.reading = self.only.map(Reading::of);
    }

    /// A click on a conversation's row, among the listed `ids`: a plain one opens it, Ctrl
    /// picks it or puts it back, Shift picks the range from the anchor to it.
    pub fn click(&mut self, thread: ThreadId, click: Click, ids: &[ThreadId]) {
        self.wanted = None;
        match click {
            Click::Plain => self.open(thread),
            Click::Toggle => self.picked = self.picked.toggle(thread, self.opened(), ids),
            Click::Range => self.picked = self.picked.range(thread, self.opened(), ids),
        }
    }

    /// A Shift-click on the row `at` of a list of single messages, whose `ids` name a
    /// conversation once for each of its messages: the range is of rows.
    pub fn click_row(&mut self, at: usize, ids: &[ThreadId]) {
        self.wanted = None;
        self.picked = self.picked.range_rows(at, self.opened(), ids);
    }

    /// Shift+j or Shift+k among the rows of a list of single messages.
    pub fn extend_rows(&mut self, toward: Toward, ids: &[ThreadId]) {
        self.wanted = None;
        let on = self.on_row().map(On::thread);
        self.picked = self.picked.extend_rows(toward, on, ids);
    }

    /// Shift+j or Shift+k among the listed `ids`.
    pub fn extend(&mut self, toward: Toward, ids: &[ThreadId]) {
        self.wanted = None;
        let on = self.on_row().map(On::thread);
        self.picked = self.picked.extend(toward, on, ids);
    }

    /// Select all: every listed conversation.
    pub fn pick_all(&mut self, ids: &[ThreadId]) {
        self.wanted = None;
        self.picked = Picked::all(ids);
    }

    /// Do `what` once the whole list is read, unless what is listed changes first.
    pub fn want_whole(&mut self, what: Whole) {
        self.wanted = Some(Wanted {
            what,
            of: self.listed_now(),
        });
    }

    fn listed_now(&self) -> ListedNow {
        ListedNow {
            place: self.places.get(self.selected).map(|place| place.id.clone()),
            search: self.search.clone(),
            listing: self.listing(0),
        }
    }

    /// What waited for the whole list, taken: `None` when nothing did, or the list asked for is
    /// no longer the one listed.
    pub fn take_wanted(&mut self) -> Option<Whole> {
        let wanted = self.wanted.take()?;
        (wanted.of == self.listed_now()).then_some(wanted.what)
    }

    /// Drop the selection, leaving the reader as it is. Returns whether anything listed was
    /// picked, so Esc can mean this before it means closing the reader.
    pub fn unpick(&mut self, ids: &[ThreadId]) -> bool {
        self.wanted = None;
        let had = self.picked.any(ids);
        self.picked = Picked::none();
        had
    }

    /// Whether `thread`'s row is drawn selected: picked, or, with nothing picked, open.
    pub fn is_selected(&self, thread: ThreadId, ids: &[ThreadId]) -> bool {
        if self.picked.any(ids) {
            self.picked.holds(thread, ids)
        } else {
            self.on_row().is_some_and(|on| on.thread() == thread)
        }
    }

    /// The labels of `account`: the only ones its conversations can have.
    pub fn labels_of(&self, account: &AccountId) -> Vec<(String, LabelId)> {
        self.labels
            .iter()
            .filter(|(_, label)| self.label_accounts.get(label) == Some(account))
            .cloned()
            .collect()
    }

    /// The names of the labels `ids`, as the sidebar orders them: by name, for a label's id says
    /// nothing of where it goes. One the window does not know is left out.
    pub fn label_names(&self, ids: &[LabelId]) -> Vec<String> {
        let mut names: Vec<String> = self
            .labels
            .iter()
            .filter(|(_, label)| ids.contains(label))
            .map(|(name, _)| name.clone())
            .collect();
        names.sort();
        names
    }

    /// The label whose mail is listed, when the place shown is one.
    pub fn label_shown(&self) -> Option<LabelId> {
        match self.places.get(self.selected).map(|place| &place.id) {
            Some(PlaceId::Label(label)) => Some(*label),
            _ => None,
        }
    }

    /// The account a new message leaves from: the one at the address `chosen`, a setting that is
    /// empty for Automatic, where the Space shows it; else the account being looked at: the tile pressed, the one the folder
    /// shown is in, or the label shown (`label`: whose [`Self::label_shown`] is), then the
    /// Space's first. `accounts` are those that send, each under every address it sends from, its
    /// own before its aliases; `None` when there are none.
    pub fn writes_from(
        &self,
        accounts: &[(String, AccountId)],
        chosen: &str,
        label: Option<AccountId>,
    ) -> Option<AccountId> {
        let sends = |id: &AccountId| accounts.iter().any(|(_, known)| known == id);
        let named = accounts
            .iter()
            .filter(|(_, id)| self.shown.space().shows(id.clone()))
            .find(|(address, _)| address.eq_ignore_ascii_case(chosen.trim()))
            .map(|(_, id)| id.clone());
        let folder = match self.places.get(self.selected).map(|place| &place.id) {
            Some(PlaceId::Folder(folder)) => Some(folder.account.clone()),
            _ => None,
        };
        let space = match self.shown.space() {
            crate::space::Scope::All => Vec::new(),
            crate::space::Scope::Accounts(accounts) => accounts.clone(),
        };
        named
            .or_else(|| {
                self.shown
                    .pressed()
                    .cloned()
                    .into_iter()
                    .chain(folder)
                    .chain(label)
                    .chain(space)
                    .find(sends)
            })
            .or_else(|| accounts.first().map(|(_, id)| id.clone()))
    }

    /// What an action from the keyboard is on, in list order: the picked conversations, or, with
    /// nothing picked, the row the keyboard is on ([`Shell::row_acted_on`]).
    pub fn acted_on(&self, ids: &[ThreadId], messages: &[MessageId]) -> Vec<On> {
        if self.picked.any(ids) {
            return self.chosen(ids);
        }
        self.row_acted_on(ids, messages).into_iter().collect()
    }

    /// What a key means by the row it is on: what is open, which the reader shows whether or not
    /// it is still listed. One gone back from is only its row, and nothing once that is gone from
    /// the listed `ids`, or, for one message's own row, from the `messages` listed. A list of
    /// conversations gives no `messages`, and there the row is the message's conversation.
    pub fn row_acted_on(&self, ids: &[ThreadId], messages: &[MessageId]) -> Option<On> {
        let on = self.on_row()?;
        if self.opened().is_some() {
            return Some(on);
        }
        match on.message() {
            Some(message) if !messages.is_empty() => messages.contains(&message).then_some(on),
            _ => ids
                .contains(&on.thread())
                .then_some(On::Conversation(on.thread())),
        }
    }

    /// The picked conversations among `ids`, each whole.
    pub fn chosen(&self, ids: &[ThreadId]) -> Vec<On> {
        self.picked
            .chosen(ids)
            .into_iter()
            .map(On::Conversation)
            .collect()
    }

    /// What an action on the row of `on` means: the whole selection when the row is part of it,
    /// and what the row stands for when it is not. A press on a row outside the
    /// selection is about that row, as a right-click outside a selection is anywhere else.
    pub fn with_selection(&self, on: On, ids: &[ThreadId]) -> Vec<On> {
        if self.picked.holds(on.thread(), ids) {
            self.chosen(ids)
        } else {
            vec![on]
        }
    }

    /// Open the composer on `draft`.
    pub fn compose(&mut self, draft: DraftId) {
        self.forget_reply(draft);
        self.draft_cursor = None;
        self.composing = Some(draft);
    }

    /// The reply `draft` was left under `thread`: one conversation holds one.
    pub fn leave_reply(&mut self, thread: ThreadId, draft: DraftId) {
        self.left_replies
            .retain(|(under, left)| *under != thread && *left != draft);
        self.left_replies.push((thread, draft));
    }

    /// The reply left under `thread`.
    pub fn reply_left(&self, thread: ThreadId) -> Option<DraftId> {
        self.left_replies
            .iter()
            .find(|(under, _)| *under == thread)
            .map(|(_, draft)| *draft)
    }

    /// `draft` is open, put aside by choice, sent or gone: it no longer waits under its
    /// conversation.
    pub fn forget_reply(&mut self, draft: DraftId) {
        self.left_replies.retain(|(_, left)| *left != draft);
    }

    /// Open the composer on the stored draft `id`, read now. A draft that is gone is the error.
    ///
    /// Takes the shell's signal, not a borrow of it: the read waits, and the shell is written
    /// only once the draft is in hand.
    pub async fn compose_id(
        mut shell: dioxus::prelude::Signal<Shell>,
        client: &mail_core::client::Client,
        id: DraftId,
    ) -> Result<(), String> {
        use dioxus::prelude::WritableExt as _;
        let draft = client
            .stored()
            .draft(id)
            .await
            .map_err(|why| why.to_string())?;
        shell.write().compose(draft.id);
        Ok(())
    }

    /// Open `menu`, or close it when that one is already open: a second press on what opened
    /// it puts it away.
    pub fn toggle_further(&mut self, menu: FurtherMenu) {
        self.further = if self.further == Some(menu) {
            None
        } else {
            Some(menu)
        };
        // A folder or label picker and the search card are never up together.
        if self.further.is_some_and(|open| open.further.is_picker()) {
            self.bar = Bar::Closed;
        }
    }

    /// The words of the search, as text to mark in the open conversation: nothing while no
    /// conversation is open.
    pub fn search_words(&self) -> Vec<String> {
        if self.opened().is_none() {
            return Vec::new();
        }
        mail_core::client::search::text_words(
            &self.search,
            &jiff::tz::TimeZone::UTC,
            &mail_logic::query::unnamed,
        )
    }

    /// What the reader marks in the open conversation: the text of a find that was typed, as one
    /// phrase; the words of the search, each on its own, while the find holds them or there is
    /// no find; nothing for a find typed empty.
    pub fn marking(&self) -> Vec<String> {
        match self.finding() {
            Some(finding) if !finding.seeded => {
                if finding.find.query.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![finding.find.query.clone()]
                }
            }
            _ => self.search_words(),
        }
    }

    /// ⌘F: the search card, over the open conversation, in its message mode. The card's search
    /// is not touched, so Backspace on its empty field returns to it. Not while no conversation
    /// is open or a message is being written: `false`, and nothing changed. A find already
    /// there is kept; otherwise it opens on the words of the search the conversation was opened
    /// from, if there are any.
    pub fn find_in_message(&mut self) -> bool {
        if self.opened().is_none() || self.composing.is_some() {
            return false;
        }
        if self.finding().is_none() {
            let words = self.search_words();
            let find = if words.is_empty() {
                Finding::default()
            } else {
                Finding::seeded(&words)
            };
            self.read_on(|reading| reading.find = Some(find));
        }
        let before = match &self.bar {
            Bar::Open(open) => open.before.clone(),
            Bar::Closed => self.search.clone(),
        };
        self.bar = Bar::Open(BarOpen {
            listing: BarListing::Message,
            ..BarOpen::over(before)
        });
        self.further = None;
        true
    }

    /// The search card, over the search there is, for ⌘K or a press on the list's search. A
    /// folder or label picker is put away. A card already up in the message's find becomes the ordinary search.
    /// Over no search it starts a new one, which is newest first whatever the last one was.
    pub fn open_bar(&mut self) {
        if self.search.trim().is_empty() {
            self.found_in = Order::default();
        }
        if self.bar == Bar::Closed {
            self.bar = Bar::Open(BarOpen::over(self.search.clone()));
        }
        self.message_to_search();
        if self.further.is_some_and(|open| open.further.is_picker()) {
            self.further = None;
        }
    }

    /// The card, listing the message's find, lists the ordinary search instead: the list's
    /// search is what it was before the card came up, and a find typed empty is over. A find
    /// with words keeps its marks. Whether the list's search changed.
    pub fn message_to_search(&mut self) -> bool {
        let Bar::Open(open) = &mut self.bar else {
            return false;
        };
        if open.listing != BarListing::Message {
            return false;
        }
        open.listing = BarListing::Search;
        open.active = 0;
        open.moved = false;
        let before = open.before.clone();
        if self
            .finding()
            .is_some_and(|finding| finding.find.query.trim().is_empty())
        {
            self.clear_find();
        }
        let changed = self.search != before;
        self.search = before;
        changed
    }

    /// Enter or ⌘G, Shift+Enter or ⇧⌘G: the next or previous match of the find there is.
    pub fn step_find(&mut self, step: mail_core::client::search::Step) {
        self.read_on(|reading| {
            if let Some(finding) = &mut reading.find {
                finding.step(step);
            }
        });
    }

    /// Whether a find's marks are showing in the reader with the card away and no message being
    /// written, so Escape clears them before it closes anything behind.
    pub fn marks_showing(&self) -> bool {
        self.finding().is_some() && self.bar == Bar::Closed && self.composing.is_none()
    }

    /// The marks go: the find is over. Whether there was one.
    pub fn clear_find(&mut self) -> bool {
        self.reading
            .as_mut()
            .is_some_and(|reading| reading.find.take().is_some())
    }

    /// Take the composer off the screen. It writes nothing: the composer keeps its page's words
    /// before it asks for this, and only Discard does not.
    pub fn close_composer(&mut self) {
        self.composing = None;
    }

    /// The sanitizer policy for the thread currently open, by the press alone.
    pub fn policy(&self) -> SanitizePolicy {
        self.policy_with(false)
    }

    /// The sanitizer policy when nothing remote may load, however it is asked
    /// (`reading.remote_images = "never"`).
    pub fn policy_blocked() -> SanitizePolicy {
        SanitizePolicy {
            remote_images: RemoteImages::Blocked,
            ..SanitizePolicy::FRAME
        }
    }

    /// The sanitizer policy for one message of the thread currently open: remote images allowed
    /// when "Show images" was pressed, or when the settings allow them for this message
    /// (`allowed`, from `reading::images::auto_allow`).
    pub fn policy_with(&self, allowed: bool) -> SanitizePolicy {
        SanitizePolicy {
            remote_images: if self.shows_images() || allowed {
                RemoteImages::Allowed
            } else {
                RemoteImages::Blocked
            },
            ..SanitizePolicy::FRAME
        }
    }
}

/// What a keystroke means.
///
/// The shell had no keyboard at all: not a key handler anywhere in it, so moving between
/// conversations, opening one, archiving, starring, replying and closing a half-written reply
/// were each a mouse click and nothing else. A mail client is a thing people spend hours a day
/// in, and this is the part of "daily driver" that does not depend on anyone's taste.
///
/// Which key means which is [`crate::keymap`]'s: a table, with the user's own keys over it. The
/// serde form names an action in `keyboard.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shortcut {
    /// Move to the next conversation and open it.
    Next,
    /// Move to the previous one.
    Previous,
    /// Shift+j: pick down the list from the anchor, one more row each press, opening nothing.
    ExtendNext,
    /// Shift+k: the same, up the list.
    ExtendPrevious,
    /// Close the composer if one is open, otherwise close the reader.
    Back,
    /// Archive the open conversation.
    Archive,
    /// Move it to the trash.
    Trash,
    /// Mark it as spam.
    Spam,
    /// Star it, or unstar it if it is already starred.
    ToggleStar,
    /// Mark it read, or unread if it is already read.
    ToggleRead,
    /// Reply to its newest message.
    Reply,
    /// Reply to everyone on it.
    ReplyAll,
    /// Forward it, with no recipients chosen yet.
    Forward,
    /// Pin it, or unpin it if it is already pinned.
    TogglePin,
    /// Mute it, or unmute it if it is muted: every picked conversation, or the open one.
    ToggleMute,
    /// Start a message that answers nothing.
    ///
    /// The one shortcut here that does not act on the conversation under the cursor, which is
    /// why it is also the one that works with an empty mailbox.
    Compose,
    /// Show the sheet of every keyboard shortcut.
    Help,
}

/// The shortcut a key press means with the keys the window ships with, or `None` for a key that
/// is not one: the table alone, as the settings read it. The window asks keymap instead
/// (`ui::actions::heard`), with the user's own keys over these.
///
/// Keys are named as the DOM names them, so the caller does not have to invent a second
/// vocabulary for the same events.
pub fn shortcut(key: &str, typing: bool) -> Option<Shortcut> {
    crate::keymap::Keymap::default().action(key, typing)
}

/// The key a press means with Shift held: "J" and "K" whether the keyboard reported the
/// shifted letter or, as a synthesised press may, the plain one beside a Shift; and Shift with
/// an arrow is the same as Shift with its letter. Every other key is itself.
pub fn shifted(key: &str) -> &str {
    match key {
        "j" | "ArrowDown" => "J",
        "k" | "ArrowUp" => "K",
        other => other,
    }
}

/// The operation a shortcut performs on several picked conversations at once, if any of them
/// allows it.
///
/// One operation for all of them, never a toggle each: star with a selection that is half
/// starred stars the rest, as unread-first and unstarred-first is what every mail list does, and
/// a second press then unstars them all. Which conversations it then reaches is [`offers`]' to
/// say, per conversation.
pub fn op_for_selection(shortcut: Shortcut, summaries: &[ThreadSummary]) -> Option<OpKind> {
    let wanted: &[OpKind] = match shortcut {
        Shortcut::Archive => &[OpKind::Archive],
        Shortcut::Trash => &[OpKind::Trash],
        Shortcut::Spam => &[OpKind::Spam],
        Shortcut::ToggleStar => &[OpKind::Star, OpKind::Unstar],
        Shortcut::ToggleRead => &[OpKind::MarkRead, OpKind::MarkUnread],
        Shortcut::Next
        | Shortcut::Previous
        | Shortcut::ExtendNext
        | Shortcut::ExtendPrevious
        | Shortcut::Back
        | Shortcut::Help => &[],
        // Both open or carry rather than performing a payload-free operation. `TogglePin` needs
        // the clock as well as the state, so it goes through `pin_op` instead, and `ToggleMute`
        // the state of every picked conversation at once (`mute_for_all`). `Compose` is not
        // about this conversation at all — it is the one shortcut with no `summary` to consult.
        Shortcut::Reply
        | Shortcut::ReplyAll
        | Shortcut::Forward
        | Shortcut::TogglePin
        | Shortcut::ToggleMute
        | Shortcut::Compose => &[],
    };
    wanted
        .iter()
        .copied()
        .find(|kind| summaries.iter().any(|summary| offers(summary, *kind)))
}

/// Whether a place lists mail of the accounts asked about ([`Shell::place_shown`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceShown {
    Yes,
    No,
}

/// The accounts the window shows: a Space's, or one of them alone while its tile is pressed.
///
/// Set only through the shell ([`Shell::show_space`], [`Shell::choose_account`]), which leaves
/// what belonged to an account no longer shown.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    space: crate::space::Scope,
    pressed: Option<AccountId>,
}

impl Shown {
    /// Every account of a Space, none pressed.
    pub fn of(space: crate::space::Scope) -> Self {
        Self {
            space,
            pressed: None,
        }
    }

    /// The Space's accounts, whichever is pressed.
    pub fn space(&self) -> &crate::space::Scope {
        &self.space
    }

    /// The account whose tile is pressed.
    pub fn pressed(&self) -> Option<&AccountId> {
        self.pressed.as_ref()
    }

    fn scope(&self) -> crate::space::Scope {
        match &self.pressed {
            Some(id) if self.space.shows(id.clone()) => {
                crate::space::Scope::Accounts(vec![id.clone()])
            }
            _ => self.space.clone(),
        }
    }
}

/// What the list pane should render: rows of the accounts in `scope`, and of no other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub scope: crate::space::Scope,
    pub rows: Rows,
}

/// Which rows a [`Listing`] is of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rows {
    Threads(Query),
    /// The place's messages, a message to a row ([`mail_core::client::testing::core::single`]): Organise by
    /// Conversation turned off for it.
    Messages(Query),
    /// [`Rows::Messages`] of the inbox: under the newest message of each conversation back from
    /// its snooze.
    InboxMessages(Query),
    /// The inbox: its query, under what came back: the conversations `returned` fits whose
    /// follow-up reminder did with no reply, and those whose snooze ended
    /// ([`mail_logic::follow_up::came_back`]).
    Inbox {
        query: Query,
        returned: Filter,
    },
    /// The drafts, which no `Query` can express.
    Drafts,
    /// The drafts held to leave at a time, soonest first.
    Scheduled,
    /// The conversations waiting on a reply.
    Waiting,
    /// Every conversation opened, newest first.
    History(Option<Arc<[mail_logic::history::Opened]>>),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search keeps its order while it is narrowed, and the next one starts newest first. Best
    /// Match orders nothing without a word to match.
    #[test]
    fn a_search_s_order_goes_with_the_search() {
        let oldest = Order::By(Sort {
            dir: SortDir::Asc,
            ..NEWEST_FIRST
        });
        let mut shell = Shell::default();
        shell.search_for("lunch".to_owned());
        assert_eq!(shell.sort_by(oldest), None);
        shell.narrow_to("lunch in:sent".to_owned());
        assert_eq!(shell.order(), oldest);
        shell.narrow_to(String::new());
        shell.narrow_to("in:sent".to_owned());
        assert_eq!(shell.order(), Order::default());

        shell.search_for("lunch".to_owned());
        assert_eq!(shell.sort_by(Order::Best), None);
        assert_eq!(shell.order(), Order::Best);
        for wordless in ["in:sent", "re:/lunch/"] {
            shell.narrow_to(wordless.to_owned());
            assert_eq!(shell.order(), Order::default(), "{wordless}");
        }
        shell.search_for("dinner".to_owned());
        assert_eq!(shell.order(), Order::default());
    }

    /// A place listed a message to a row is narrowed and sorted as one of conversations is.
    #[test]
    fn a_place_of_messages_can_be_filtered() {
        let mut shell = Shell::default();
        shell.single = shell.places.iter().map(|place| place.id.clone()).collect();
        assert_eq!(shell.threading(), Threading::Single);
        assert!(shell.filterable());
    }

    #[test]
    fn the_sidebar_has_one_selected_row() {
        // The place the list shows, or the Favourite the open thread came from: never both.
        let mut shell = Shell::default();
        let thread = ThreadId::generate();
        let favourites = SideList::Favourites;
        assert!(shell.place_selected(0));
        assert_eq!(shell.selected_in(favourites), None);

        shell.open(thread);
        assert!(
            shell.place_selected(0),
            "a thread from the list keeps the place"
        );
        assert_eq!(shell.selected_in(favourites), None);

        shell.open_from(thread, favourites);
        assert!(
            !shell.place_selected(0),
            "a Favourite and a place are both selected"
        );
        assert_eq!(shell.selected_in(favourites), Some(thread));

        shell.select(1);
        assert!(shell.place_selected(1), "choosing a place takes it back");
        assert_eq!(shell.selected_in(favourites), None);

        shell.open_from(thread, favourites);
        shell.close();
        assert!(shell.place_selected(1));
        assert_eq!(shell.selected_in(favourites), None);
    }

    #[test]
    fn consent_to_remote_images_does_not_survive_changing_what_is_shown() {
        // A remote image is a read receipt. Agreeing to load one sender's is not agreeing to
        // the next message's, so consent is revoked by opening anything else.
        let mut shell = Shell::default();
        shell.open(ThreadId::generate());
        shell.read_on(|reading| reading.show_remote_images = true);
        shell.open(ThreadId::generate());
        assert!(!shell.shows_images());

        shell.read_on(|reading| reading.show_remote_images = true);
        shell.select(1);
        assert!(!shell.shows_images());
        assert_eq!(shell.policy().remote_images, RemoteImages::Blocked);
        // What a conversation opens under is what the cache warms under.
        assert_eq!(shell.policy(), SanitizePolicy::FRAME);

        shell.open(ThreadId::generate());
        shell.read_on(|reading| reading.show_remote_images = true);
        shell.close();
        assert!(shell.opened().is_none(), "close left the reader open");
        assert!(!shell.shows_images(), "close kept image consent");
    }
}

#[cfg(test)]
mod listing_tests {
    use super::*;

    /// What the list shows for a place and the words in the search box. A search is global and
    /// trimmed, and a box holding only whitespace is no search at all.
    #[test]
    fn the_search_box_over_each_place_lists() {
        enum Want {
            Drafts,
            Threads(Filter),
        }
        let text = |words: &str| Filter::Text(TextMatch::Contains(words.to_owned()));
        let cases = [
            // Searching while in Archive must not hide a result that lives in the Inbox.
            (
                "a search replaces the place",
                "Archive",
                "  lunch  ",
                Want::Threads(text("lunch")),
            ),
            (
                "a blank box falls back to the place",
                "Sent",
                "   ",
                Want::Threads(Filter::InMailbox(MailboxRole::Sent)),
            ),
            // The bug this replaces: Drafts was `Filter::InMailbox(MailboxRole::Drafts)`, and a
            // draft has no thread and no mailbox, so the pane showed nothing for ever and said
            // nothing about why.
            ("drafts lists drafts", "Drafts", "", Want::Drafts),
            // Someone typing in the box is looking for a message, not filtering the handful of
            // drafts already on screen.
            (
                "a search in drafts searches mail",
                "Drafts",
                "invoice",
                Want::Threads(text("invoice")),
            ),
            (
                "a blank box in drafts lists drafts",
                "Drafts",
                "   ",
                Want::Drafts,
            ),
        ];
        for (name, place, search, want) in cases {
            let mut shell = Shell::default();
            let index = shell
                .places
                .iter()
                .position(|p| place_name(p) == place)
                .unwrap_or_else(|| panic!("{name}: there is no {place} place"));
            shell.select(index);
            shell.search = search.to_owned();
            match (want, shell.listing(50).rows) {
                (Want::Drafts, Rows::Drafts) => {}
                (Want::Threads(filter), Rows::Threads(query)) => {
                    assert_eq!(query.filter, filter, "{name}")
                }
                (_, other) => panic!("{name}: listed {other:?}"),
            }
        }
    }

    #[test]
    fn the_inbox_the_waiting_and_the_history_place_keep_their_lists_until_a_search() {
        let mut shell = Shell::default();
        assert!(
            matches!(shell.listing(50).rows, Rows::Inbox { .. }),
            "the inbox lists returned reminders on top"
        );
        let waiting = shell
            .places
            .iter()
            .position(|p| p.source == Source::Waiting)
            .expect("there is a Waiting place");
        shell.select(waiting);
        assert_eq!(shell.listing(50).rows, Rows::Waiting);
        shell.search = "invoice".to_owned();
        assert!(matches!(shell.listing(50).rows, Rows::Threads(_)));

        shell.search.clear();
        let history = shell
            .places
            .iter()
            .position(|p| p.source == Source::History)
            .expect("there is a History place");
        shell.select(history);
        assert_eq!(shell.listing(50).rows, Rows::History(None));
        shell.search = "invoice".to_owned();
        assert!(matches!(shell.listing(50).rows, Rows::Threads(_)));
    }

    /// The History listing held stays while the place does, through opening rows and a search,
    /// and goes with the list: the place again or another, another account, another Space.
    #[test]
    fn the_history_listing_held_goes_with_the_list() {
        use crate::space::Scope;
        let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(1));
        let held: Arc<[mail_logic::history::Opened]> = Arc::from([mail_logic::history::Opened {
            thread: ThreadId::generate(),
            at: jiff::Timestamp::UNIX_EPOCH,
        }]);
        let mut shell = Shell::default();
        let history = shell
            .places
            .iter()
            .position(|p| p.source == Source::History)
            .expect("there is a History place");
        let entered = || {
            let mut shell = Shell::default();
            shell.select(history);
            assert_eq!(shell.listing(50).rows, Rows::History(None));
            shell.history = Some(held.clone());
            shell
        };

        shell = entered();
        shell.open(held[0].thread);
        shell.close();
        shell.search = "invoice".to_owned();
        assert!(!shell.lists_history());
        shell.search.clear();
        shell.show_space(Scope::All, false);
        assert_eq!(shell.listing(50).rows, Rows::History(Some(held.clone())));
        assert_eq!(shell.page_group(), GroupByDate::On, "History is banded");
        assert!(!shell.sortable());

        type Leave<'a> = (&'a str, &'a dyn Fn(&mut Shell));
        let leaves: [Leave; 4] = [
            ("the place again", &|shell| shell.select(history)),
            ("another place", &|shell| shell.select(0)),
            ("another account", &|shell| {
                shell.choose_account(Some(account.clone()))
            }),
            ("another Space", &|shell| shell.show_space(Scope::All, true)),
        ];
        for (name, leave) in leaves {
            let mut shell = entered();
            leave(&mut shell);
            assert_eq!(shell.history, None, "{name}");
        }
        let mut shell = entered();
        shell.show_space(Scope::Accounts(vec![account.clone()]), false);
        assert_eq!(shell.history, None, "the Space's accounts changed");
    }

    /// A place kept a message to a row lists its messages, the inbox without its returned
    /// reminders; a search lists conversations whatever the place says, and a place that is not
    /// mail by a filter keeps its own list. A message opened alone is let go with the place.
    #[test]
    fn a_place_kept_a_message_to_a_row_lists_messages() {
        let mut shell = Shell {
            single: vec![PlaceId::INBOX, PlaceId::Own(OwnPlace::Waiting)],
            ..Shell::default()
        };
        let inbox = shell.query(50);
        assert_eq!(shell.threading(), Threading::Single);
        assert_eq!(shell.listing(50).rows, Rows::InboxMessages(inbox));
        shell.search = "invoice".to_owned();
        assert_eq!(shell.threading(), Threading::Threaded);
        assert!(matches!(shell.listing(50).rows, Rows::Threads(_)));
        assert!(!shell.organises(), "a search offers no choice");
        shell.search.clear();

        let thread = ThreadId::generate();
        let message = MessageId::generate();
        shell.open_message(thread, message, 0);
        assert_eq!(
            (shell.opened(), shell.focus()),
            (Some(thread), Some(message))
        );
        shell.open(thread);
        assert_eq!(shell.focus(), None, "opened whole");
        shell.open_message(thread, message, 0);

        let waiting = shell
            .places
            .iter()
            .position(|p| p.source == Source::Waiting)
            .expect("there is a Waiting place");
        shell.select(waiting);
        assert_eq!(shell.focus(), None, "let go with the place");
        assert!(!shell.organises());
        assert_eq!(shell.listing(50).rows, Rows::Waiting);
    }

    /// The quick filter's toggles in the search narrow a place or a saved view rather than
    /// replace it, hold a search that has words, are not offered where the list holds no
    /// conversations, and stay in the line when the place changes.
    #[test]
    fn the_quick_filter_narrows_what_is_listed_and_stays_with_the_line() {
        let place = |shell: &Shell, name: &str| {
            shell
                .places
                .iter()
                .position(|p| place_name(p) == name)
                .unwrap_or_else(|| panic!("there is no {name} place"))
        };
        let unread = Filter::Read(ReadState::Unread);
        let mut shell = Shell::default();
        let archive = place(&shell, "Archive");
        shell.select(archive);
        shell.search = "is:unread".to_owned();
        // The line does not search: Archive is still the place, held to unread.
        assert!(!shell.replaces_place());
        let whole = shell.whole_query(50).filter;
        shell.search.clear();
        assert_eq!(shell.whole_query(50).filter, whole);
        shell.search = "is:unread".to_owned();
        assert_eq!(
            shell.query(50).filter,
            Filter::And(vec![whole, unread.clone()])
        );
        assert!(shell.filterable());

        // Words make it a search of all mail, which the toggle holds as part of the line.
        shell.search = "lunch is:unread".to_owned();
        assert!(shell.replaces_place());
        let asked = mail_logic::query::parse_with(
            &shell.search,
            &jiff::tz::TimeZone::system(),
            &shell.known(),
        );
        assert_eq!(shell.query(50).filter, asked);
        assert!(matches!(shell.listing(50).rows, Rows::Threads(_)));

        // Another place: the line stays, and narrows the new place.
        shell.search = "is:unread".to_owned();
        let sent = place(&shell, "Sent");
        shell.select(sent);
        assert_eq!(shell.search, "is:unread");
        let sent_whole = shell.whole_query(50).filter;
        assert_eq!(
            shell.query(50).filter,
            Filter::And(vec![sent_whole, unread.clone()])
        );
        // The Inbox keeps its own listing, its returned reminders held to the toggle too.
        shell.select(0);
        match shell.listing(50).rows {
            Rows::Inbox { returned, .. } => assert_eq!(returned, unread),
            other => panic!("the first place is not the Inbox: {other:?}"),
        }

        // Drafts lists drafts: nothing for the toggles to narrow, so the line is a search.
        shell.search.clear();
        let drafts = place(&shell, "Drafts");
        shell.select(drafts);
        assert!(!shell.filterable());
        shell.search = "is:unread".to_owned();
        assert!(shell.replaces_place());
        assert!(shell.filterable(), "a search in Drafts lists mail");
    }

    #[test]
    fn labels_are_named_in_order_and_one_unknown_is_left_out() {
        let [work, bills, gone] = [(); 3].map(|()| LabelId::generate());
        let shell = Shell {
            labels: vec![("Work".to_owned(), work), ("Bills".to_owned(), bills)],
            ..Shell::default()
        };
        assert_eq!(shell.label_names(&[work, gone, bills]), ["Bills", "Work"]);
        assert!(shell.label_names(&[gone]).is_empty());
    }

    /// A folder or a label is left for the Inbox once its account is no longer shown, by a tile or
    /// another Space, and stays while it is; asking for an account's mail lets another's tile go.
    #[test]
    fn the_place_of_an_account_no_longer_shown_is_left() {
        use crate::space::Scope;
        let account = |n: u128| mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(n));
        let label = LabelId::generate();
        let mut shell = Shell::default();
        shell.show_space(Scope::Accounts(vec![account(1), account(2)]), true);
        shell.labels = vec![("Work".to_owned(), label)];
        shell.label_accounts = std::iter::once((label, account(2))).collect();
        shell.places.push(Place {
            id: PlaceId::Label(label),
            name: "Work".to_owned(),
            source: Source::Mail(Filter::HasLabel(label)),
            unread: None,
        });
        let work = shell.places.len() - 1;
        assert_eq!(shell.labels_of(&account(2)).len(), 1);
        assert!(shell.labels_of(&account(1)).is_empty());

        shell.select(work);
        shell.choose_account(Some(account(2)));
        assert_eq!(shell.selected, work, "its own account's tile");
        shell.choose_account(Some(account(1)));
        assert_eq!(shell.selected, 0, "another's");

        shell.reveal(&account(2));
        assert_eq!(shell.shown.pressed(), None);
        shell.choose_account(Some(account(1)));
        shell.select(work);
        assert_eq!((shell.selected, shell.shown.pressed()), (work, None));

        // The place selected is deleted, and another account's takes its number.
        let theirs = LabelId::generate();
        shell.label_accounts.insert(theirs, account(3));
        let mut places = shell.places.clone();
        let old = std::mem::replace(
            &mut places[work],
            Place {
                id: PlaceId::Label(theirs),
                name: "Theirs".to_owned(),
                source: Source::Mail(Filter::HasLabel(theirs)),
                unread: None,
            },
        );
        shell.replace_places(places.clone());
        assert_eq!(shell.selected, 0, "not the one that took its number");
        places[work] = old;
        shell.replace_places(places);

        shell.select(work);
        shell.show_space(Scope::Accounts(vec![account(1)]), true);
        assert_eq!(shell.selected, 0, "a Space without it");
    }

    #[test]
    fn the_page_limit_reaches_the_query() {
        // "Show more" works by asking for a bigger page, so a limit that did not travel would
        // make the button do nothing at all.
        let shell = Shell::default();
        match shell.listing(250).rows {
            Rows::Inbox { query, .. } => assert_eq!(query.page.limit, 250),
            other => panic!("the Inbox lists its own query: {other:?}"),
        }
    }
}

/// Why the list pane has nothing in it, which decides what it should say.
///
/// The pane said "Nothing here." in every case, including the one every new user starts in: no
/// account configured at all. A mail client that has never been told whose mail to fetch looks
/// exactly like a mailbox that happens to be empty, and the shell has no way to add an account
/// — that is a terminal command — so "nothing here" was the end of the road rather than a state
/// with a way out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nothing {
    /// No account has been added yet.
    NoAccount,
    /// A search that matched nothing. Carries the words, because what was searched for is the
    /// thing most likely to be mistyped.
    NoMatch(String),
    /// A folder with no mail in it, which is ordinary.
    EmptyFolder,
    /// What the Filter menu put in the search left nothing: the way out is to clear them.
    Filtered,
}

/// Why the list is empty.
pub fn nothing_to_show(accounts: usize, search: &str, names: &dyn Names) -> Nothing {
    let needle = search.trim();
    if accounts == 0 {
        // Checked first: with no account there is nothing to search, and "nothing matches" would
        // send the user looking for a typo instead of for the setup step they have not done.
        Nothing::NoAccount
    } else if crate::quick::is_active(needle, names) {
        // Before a search's words: what the toggles hide may be what was searched for.
        Nothing::Filtered
    } else if !needle.is_empty() {
        Nothing::NoMatch(needle.to_owned())
    } else {
        Nothing::EmptyFolder
    }
}

impl Nothing {
    /// What to say, in the list of `place`.
    pub fn message(&self, place: &PlaceId) -> String {
        match self {
            Nothing::NoAccount => copy::empty::NO_ACCOUNT.to_owned(),
            Nothing::NoMatch(needle) => copy::empty::no_results(needle),
            Nothing::EmptyFolder => copy::empty::nothing_in(place).to_owned(),
            Nothing::Filtered => mail_ui_model::copy::empty::NOTHING_MATCHES_FILTER.to_owned(),
        }
    }
}

/// The keyboard, which the shell did not have.
#[cfg(test)]
mod keyboard {
    use super::*;
    use mail_core::client::conversation::{allowed_actions, op_for, step};
    use mail_logic::mailbox_filter::pin_op;

    fn summary(read: ReadState, star: Star, mailbox: MailboxRole) -> ThreadSummary {
        ThreadSummary {
            subject: "lunch".to_owned(),
            from: Some(Address {
                name: None,
                email: "ada@example.test".parse().unwrap(),
            }),
            last_date: jiff::civil::date(2026, 9, 22)
                .at(0, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp(),
            read,
            star,
            mailboxes: MailboxSet::only(mailbox),
            ..mail_domain::testing::summary()
        }
    }

    #[test]
    fn forward_mute_and_pin_are_offered_on_every_conversation() {
        // None of them depends on where the conversation is or what state it is in: a forward
        // carries the message, a mute is about replies still to come, and a pin is the user's
        // own ranking. Forward was reachable from nowhere before this.
        const CASES: &[(&str, OpKind)] = &[
            ("forward", OpKind::Forward),
            ("mute", OpKind::Mute),
            ("pin", OpKind::Pin),
        ];
        for (name, kind) in CASES {
            for mailbox in [
                MailboxRole::Inbox,
                MailboxRole::Archive,
                MailboxRole::Trash,
                MailboxRole::Sent,
            ] {
                let summary = summary(ReadState::Read, Star::Unstarred, mailbox);
                assert!(
                    allowed_actions(&summary).contains(kind),
                    "no {name} on a conversation in {mailbox:?}"
                );
            }
        }
    }

    #[test]
    fn p_pins_and_unpins_and_the_rank_is_the_clock() {
        let now = jiff::civil::date(2026, 9, 22)
            .at(6, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        assert_eq!(shortcut("p", false), Some(Shortcut::TogglePin));
        assert_eq!(shortcut("p", true), None, "fired while typing");

        let unpinned = summary(ReadState::Read, Star::Unstarred, MailboxRole::Inbox);
        assert_eq!(
            pin_op(&unpinned, now),
            Op::SetPin(Pin::Rank(now.as_second()))
        );
        let mut pinned = unpinned.clone();
        pinned.pin = Pin::Rank(1);
        assert_eq!(pin_op(&pinned, now), Op::SetPin(Pin::Unpinned));
        // Not an operation `op_for` can produce: the payload comes from the state and the clock.
        assert_eq!(op_for(OpKind::Pin), None);
        assert_eq!(
            op_for_selection(Shortcut::TogglePin, std::slice::from_ref(&unpinned)),
            None
        );
    }

    #[test]
    fn m_mutes_and_unmutes_by_what_the_conversations_are() {
        assert_eq!(shortcut("m", false), Some(Shortcut::ToggleMute));
        assert_eq!(shortcut("m", true), None, "fired while typing");

        let unmuted = summary(ReadState::Read, Star::Unstarred, MailboxRole::Inbox);
        // Which way a mute turns is core's `view::mute_op`. Not an operation `op_for` can produce: the direction comes from the state.
        assert_eq!(op_for(OpKind::Mute), None);
        assert_eq!(
            op_for_selection(Shortcut::ToggleMute, std::slice::from_ref(&unmuted)),
            None
        );

        // A selection is named for the one mute it takes: unmute only when every one is muted.
        use mail_ui_model::copy::menus::{MUTE, UNMUTE};
        const CASES: &[(&[Mute], &str)] = &[
            (&[Mute::Unmuted], MUTE),
            (&[Mute::Muted], UNMUTE),
            (&[Mute::Muted, Mute::Unmuted], MUTE),
            (&[Mute::Muted, Mute::Muted], UNMUTE),
            (&[], MUTE),
        ];
        for (states, said) in CASES {
            let picked: Vec<ThreadSummary> = states
                .iter()
                .map(|mute| ThreadSummary {
                    mute: *mute,
                    ..unmuted.clone()
                })
                .collect();
            assert_eq!(mute_label(&picked), *said, "{states:?}");
        }
    }

    #[test]
    fn step_moves_within_the_list() {
        // A list that jumps from the bottom back to the top loses the user's place in a way that
        // is hard to notice and easy to act on: the next keystroke archives the wrong thing. So
        // moving stops at the ends. With nothing open it starts from the end it comes from. And
        // archiving the open conversation removes it from an inbox listing while it is still
        // `Shell::open`: the next keystroke has to go somewhere rather than nowhere.
        enum Open {
            Nothing,
            Row(usize),
            Gone,
        }
        const CASES: &[(&str, Open, usize, bool, Option<usize>)] = &[
            ("forward", Open::Row(0), 3, true, Some(1)),
            ("forward from the last row", Open::Row(2), 3, true, Some(2)),
            ("back", Open::Row(1), 3, false, Some(0)),
            ("back from the first row", Open::Row(0), 3, false, Some(0)),
            ("forward with nothing open", Open::Nothing, 3, true, Some(0)),
            ("back with nothing open", Open::Nothing, 3, false, Some(2)),
            ("an empty list", Open::Nothing, 0, true, None),
            ("forward from a row that left", Open::Gone, 2, true, Some(0)),
            ("back from a row that left", Open::Gone, 2, false, Some(1)),
        ];
        for (name, from, rows, forward, want) in CASES {
            let ids: Vec<ThreadId> = (0..*rows).map(|_| ThreadId::generate()).collect();
            let open = match from {
                Open::Nothing => None,
                Open::Row(row) => Some(ids[*row]),
                Open::Gone => Some(ThreadId::generate()),
            };
            assert_eq!(
                step(open, &ids, *forward),
                want.map(|row| ids[row]),
                "{name}"
            );
        }
    }

    #[test]
    fn one_operation_for_a_whole_selection_not_a_toggle_each() {
        use MailboxRole::*;
        let starred = summary(ReadState::Read, Star::Starred, Inbox);
        let plain = summary(ReadState::Unread, Star::Unstarred, Inbox);
        let archived = summary(ReadState::Read, Star::Unstarred, Archive);
        let spam = summary(ReadState::Read, Star::Unstarred, Spam);
        type Case = (Shortcut, &'static [usize], Option<OpKind>);
        const CASES: &[Case] = &[
            // Half starred: star the rest; all starred: unstar.
            (Shortcut::ToggleStar, &[0, 1], Some(OpKind::Star)),
            (Shortcut::ToggleStar, &[0], Some(OpKind::Unstar)),
            // Any unread: mark read; none: mark unread.
            (Shortcut::ToggleRead, &[0, 1], Some(OpKind::MarkRead)),
            (Shortcut::ToggleRead, &[0, 2], Some(OpKind::MarkUnread)),
            // Archive when anything is still in the inbox; nothing when nothing is.
            (Shortcut::Archive, &[1, 2], Some(OpKind::Archive)),
            (Shortcut::Archive, &[2], None),
            (Shortcut::Spam, &[1, 3], Some(OpKind::Spam)),
            (Shortcut::Spam, &[3], None),
            (Shortcut::Trash, &[], None),
            // The keys that are not operations.
            (Shortcut::Next, &[0], None),
            (Shortcut::Back, &[0], None),
            (Shortcut::Reply, &[0], None),
            (Shortcut::Forward, &[0], None),
        ];
        let all = [starred, plain, archived, spam];
        for (action, which, want) in CASES {
            let picked: Vec<ThreadSummary> = which.iter().map(|n| all[*n].clone()).collect();
            assert_eq!(
                op_for_selection(*action, &picked),
                *want,
                "{action:?} on {which:?}"
            );
        }
        // And each conversation is reached only where it allows it.
        assert!(offers(&all[1], OpKind::Archive));
        assert!(!offers(&all[2], OpKind::Archive));
        assert!(!offers(&all[3], OpKind::Spam));
    }

    /// Each of `ids` as a conversation whole.
    fn whole(ids: &[ThreadId]) -> Vec<On> {
        ids.iter().copied().map(On::Conversation).collect()
    }

    #[test]
    fn a_message_gone_back_from_is_acted_on_only_while_its_row_is_listed() {
        let (thread, message) = (ThreadId::generate(), MessageId::generate());
        let on = On::Message(thread, message);
        let mut shell = Shell::default();
        shell.rest_on(on);
        assert_eq!(shell.acted_on(&[thread], &[message]), [on]);
        // Its conversation is still listed, by another of its messages.
        assert_eq!(shell.acted_on(&[thread], &[MessageId::generate()]), []);
        // A search lists conversations: the row there is the conversation.
        assert_eq!(shell.acted_on(&[thread], &[]), whole(&[thread]));
        assert_eq!(shell.acted_on(&[], &[]), []);
        // Open, it is the message the reader shows, listed or not.
        shell.open_message(thread, message, 0);
        assert_eq!(shell.row_acted_on(&[], &[]), Some(on));
    }

    #[test]
    fn a_window_of_one_conversation_keeps_it_open() {
        let thread = ThreadId::generate();
        let mut shell = Shell::on(thread);
        shell.read_on(|reading| reading.show_remote_images = true);
        shell.close();
        assert_eq!(shell.opened(), Some(thread));
        assert!(
            !shell.shows_images(),
            "consent goes with the reading closed"
        );
    }

    #[test]
    fn a_saved_view_edited_elsewhere_stays_the_place_chosen() {
        let view = |filter| Place {
            id: PlaceId::View(ViewId::from_uuid(uuid::Uuid::from_u128(7))),
            name: "Mine".to_owned(),
            source: Source::Mail(filter),
            unread: None,
        };
        let mut shell = Shell::default();
        let mut places = shell.places.clone();
        places.push(view(Filter::All));
        let at = places.len() - 1;
        shell.replace_places(places.clone());
        shell.select(at);
        places[at] = view(Filter::Vip);
        shell.replace_places(places);
        assert_eq!(shell.selected, at);
    }

    #[test]
    fn a_selection_is_the_place_s_and_a_plain_click_replaces_it() {
        let ids: Vec<ThreadId> = (0..4).map(|_| ThreadId::generate()).collect();
        let mut shell = Shell::default();
        shell.click(ids[1], Click::Plain, &ids);
        assert_eq!(
            shell.acted_on(&ids, &[]),
            whole(&ids[1..2]),
            "the open one alone"
        );
        assert_eq!(
            shell.acted_on(&ids[2..], &[]),
            whole(&ids[1..2]),
            "off the list, still on screen"
        );
        shell.click(ids[3], Click::Range, &ids);
        assert_eq!(shell.acted_on(&ids, &[]), whole(&ids[1..]));
        assert!(shell.is_selected(ids[2], &ids));
        assert!(!shell.is_selected(ids[0], &ids));
        // A press on a picked row means the selection; on another row, that row.
        assert_eq!(
            shell.with_selection(On::Conversation(ids[2]), &ids),
            whole(&ids[1..])
        );
        let message = On::Message(ids[0], MessageId::generate());
        assert_eq!(
            shell.with_selection(message, &ids),
            vec![message],
            "a message's own row is that message"
        );
        assert_eq!(
            shell.with_selection(On::Conversation(ids[0]), &ids),
            whole(&ids[..1])
        );
        // Another place: nothing picked, whatever the new list holds.
        shell.select(1);
        assert!(!shell.picked.any(&ids));
        assert_eq!(shell.acted_on(&ids, &[]), Vec::<On>::new());
        // Picked again, then a plain click: that row, open, and nothing picked.
        shell.pick_all(&ids);
        assert_eq!(shell.acted_on(&ids, &[]), whole(&ids));
        shell.click(ids[0], Click::Plain, &ids);
        assert_eq!(shell.acted_on(&ids, &[]), whole(&ids[..1]));
        assert!(!shell.picked.any(&ids));
        // Esc: the picks go, the reader stays.
        shell.extend(Toward::Next, &ids);
        assert!(shell.unpick(&ids));
        assert!(!shell.unpick(&ids), "nothing left to let go");
        assert_eq!(shell.opened(), Some(ids[0]));
    }
}

/// Why the list pane is empty, which it never said.
#[cfg(test)]
mod nothing_tests {
    use super::*;

    #[test]
    fn why_the_list_is_empty() {
        // No account comes first. It is the first thing anyone sees, and with no account there
        // is nothing to search, so "nothing matches" would send a new user hunting for a typo
        // instead of doing the setup step. A search that matched nothing names its words,
        // trimmed, since they are the thing most likely to be mistyped. An empty folder is
        // ordinary and says so briefly.
        let inbox = PlaceId::Own(OwnPlace::Inbox);
        let invoice = || Nothing::NoMatch("invoice".to_owned());
        let cases = [
            ("no account", 0, "", Nothing::NoAccount, "No account"),
            (
                "no account and a search",
                0,
                "invoice",
                Nothing::NoAccount,
                "No account",
            ),
            (
                "a search",
                1,
                "invoice",
                invoice(),
                "No results for \u{201c}invoice\u{201d}",
            ),
            (
                "a search with whitespace round it",
                1,
                "  invoice  ",
                invoice(),
                "No results for \u{201c}invoice\u{201d}",
            ),
            (
                "an empty folder",
                2,
                "",
                Nothing::EmptyFolder,
                "No mail in the Inbox",
            ),
            (
                "a blank search box",
                2,
                "   ",
                Nothing::EmptyFolder,
                "No mail in the Inbox",
            ),
        ];
        for (name, accounts, search, want, says) in cases {
            let got = nothing_to_show(accounts, search, &mail_logic::query::unnamed);
            assert_eq!(got, want, "{name}");
            assert_eq!(got.message(&inbox), says, "{name}");
        }
        // A toggle of the quick filter on: the list says the filter left nothing, with or
        // without a search, and no account still comes first.
        let filtered = [
            ("filtered", 1, "is:unread", Nothing::Filtered),
            (
                "filtered and searched",
                1,
                "invoice is:unread",
                Nothing::Filtered,
            ),
            (
                "filtered with no account",
                0,
                "is:unread",
                Nothing::NoAccount,
            ),
        ];
        for (name, accounts, search, want) in filtered {
            assert_eq!(
                nothing_to_show(accounts, search, &mail_logic::query::unnamed),
                want,
                "{name}"
            );
        }
        assert_eq!(
            Nothing::Filtered.message(&PlaceId::Own(OwnPlace::Inbox)),
            mail_ui_model::copy::empty::NOTHING_MATCHES_FILTER
        );
    }
}

/// Which palette.
#[cfg(test)]
mod viewing_tests {
    use super::{LinkCard, Preview, Shell, Viewing};
    use mail_domain::{MessageId, ThreadId};

    #[test]
    fn a_part_turns_only_within_the_pages_it_knows() {
        let message = MessageId::generate();
        let at = |page: u32, pages: Option<u32>| Viewing {
            page,
            pages,
            ..Viewing::of(message, 1)
        };
        let cases = [
            ("forward, count known", at(0, Some(3)), 1, 1),
            ("forward from the last", at(2, Some(3)), 1, 2),
            ("back from the first", at(0, Some(3)), -1, 0),
            ("back", at(2, Some(3)), -1, 1),
            ("forward before the count is known", at(0, None), 1, 0),
            ("back before the count is known", at(1, None), -1, 0),
            ("a count of none", at(0, Some(0)), 1, 0),
        ];
        for (case, viewing, by, page) in cases {
            assert_eq!(viewing.turned(by).page, page, "{case}");
        }
    }

    #[test]
    fn opening_or_closing_a_conversation_closes_peek() {
        let shown = [
            Preview::Part(Viewing::of(MessageId::generate(), 0)),
            Preview::Link(LinkCard {
                text: "the agenda".to_owned(),
                href: "https://example.test/agenda".to_owned(),
            }),
        ];
        for preview in shown {
            let mut shell = Shell::default();
            shell.open(ThreadId::generate());
            shell.read_on(|reading| reading.preview = Some(preview.clone()));
            shell.open(ThreadId::generate());
            assert_eq!(shell.preview(), None, "open: {preview:?}");
            shell.read_on(|reading| reading.preview = Some(preview.clone()));
            shell.close();
            assert_eq!(shell.preview(), None, "close: {preview:?}");
            shell.open(ThreadId::generate());
            shell.read_on(|reading| reading.preview = Some(preview.clone()));
            shell.select(1);
            assert_eq!(shell.preview(), None, "select: {preview:?}");
        }
    }
}

#[cfg(test)]
mod finding_tests {
    use super::{Finding, Shell};
    use mail_core::client::search::Step;
    use mail_domain::ThreadId;

    #[test]
    fn a_find_counts_what_is_typed_now_and_steps_round_it() {
        let mut finding = Finding::default();
        finding.retype("report".to_owned());
        assert!(
            !finding.found("repo", 9),
            "a count for what was typed before"
        );
        assert!(!finding.counted);
        assert!(finding.found("report", 3));
        assert!(!finding.found("report", 3), "the same count twice");
        assert_eq!(finding.at(), Some(0));
        finding.step(Step::Previous);
        assert_eq!(
            finding.at(),
            Some(2),
            "back from the first wraps to the last"
        );
        finding.step(Step::Next);
        assert_eq!(finding.at(), Some(0));
        finding.step(Step::Next);
        finding.retype("report".to_owned());
        assert_eq!(
            finding.at(),
            Some(1),
            "the same words typed again move nothing"
        );
        finding.retype("reports".to_owned());
        assert_eq!((finding.at(), finding.counted), (None, false));
    }

    #[test]
    fn the_find_belongs_to_the_open_conversation() {
        let thread = ThreadId::generate();
        let found = || Some(Finding::default());
        let mut shell = Shell::default();
        shell.open(thread);
        shell.read_on(|reading| reading.find = found());
        shell.open(ThreadId::generate());
        assert_eq!(shell.finding(), None, "open");
        shell.read_on(|reading| reading.find = found());
        shell.close();
        assert_eq!(shell.finding(), None, "close");
        shell.open(thread);
        shell.read_on(|reading| reading.find = found());
        shell.select(1);
        assert_eq!(shell.finding(), None, "select");
    }
}

#[cfg(test)]
mod card_find_tests {
    use super::{Bar, BarListing, BarOpen, Finding, Further, FurtherMenu, Opened, Shell, Whole};
    use mail_domain::{On, Property, Sort, SortDir, ThreadId};

    fn reading() -> Shell {
        let mut shell = Shell::default();
        shell.open(ThreadId::generate());
        shell
    }

    /// Type `text` over the find there is.
    fn retype(shell: &mut Shell, text: &str) {
        assert!(shell.finding().is_some(), "a find");
        shell.read_on(|reading| {
            if let Some(find) = &mut reading.find {
                find.retype(text.to_owned());
            }
        });
    }

    fn listing(shell: &Shell) -> Option<BarListing> {
        match &shell.bar {
            Bar::Open(open) => Some(open.listing.clone()),
            Bar::Closed => None,
        }
    }

    #[test]
    fn command_f_brings_up_the_card_over_the_open_message_and_leaves_the_search_alone() {
        let mut shell = reading();
        shell.search = "from:dana".to_owned();
        assert!(shell.find_in_message());
        assert_eq!(listing(&shell), Some(BarListing::Message));
        assert_eq!(shell.search, "from:dana");
        assert_eq!(
            shell.finding(),
            Some(&Finding::default()),
            "a search of operators gives no words"
        );
        let Bar::Open(BarOpen { before, .. }) = &shell.bar else {
            panic!("the card is not up");
        };
        assert_eq!(before, "from:dana");
    }

    #[test]
    fn command_f_needs_a_message_open() {
        let mut shell = Shell::default();
        assert!(!shell.find_in_message(), "nothing open");
        assert_eq!(shell.bar, Bar::Closed);
        assert_eq!(shell.finding(), None);
        // And with no conversation there are no words to mark, whatever is searched.
        shell.search = "invoice".to_owned();
        assert!(shell.marking().is_empty());
    }

    #[test]
    fn a_conversation_opened_from_a_search_opens_the_find_on_its_words() {
        let mut shell = reading();
        shell.search = "from:dana invoice march".to_owned();
        assert_eq!(
            shell.marking(),
            ["invoice", "march"],
            "marked before any find"
        );
        assert!(shell.find_in_message());
        let finding = shell.finding().cloned().expect("a find");
        assert_eq!(finding.find.query, "invoice march");
        assert!(finding.seeded);
        assert_eq!(
            shell.marking(),
            ["invoice", "march"],
            "each word on its own"
        );
        // Typed over, the text is one phrase and the words are no longer marked.
        retype(&mut shell, "invoice m");
        assert_eq!(shell.marking(), ["invoice m"]);
        // Typed empty marks nothing, and clearing the search clears the words.
        retype(&mut shell, "");
        assert!(shell.marking().is_empty());
        shell.read_on(|reading| reading.find = None);
        shell.search = String::new();
        assert!(shell.marking().is_empty());
    }

    #[test]
    fn backspace_on_the_empty_field_is_the_ordinary_search_with_the_lists_search_back() {
        let mut shell = reading();
        shell.search = "from:dana".to_owned();
        assert!(shell.find_in_message());
        // Something put the search elsewhere while the card was up.
        shell.search = "something else".to_owned();
        assert!(shell.message_to_search());
        assert_eq!(listing(&shell), Some(BarListing::Search));
        assert_eq!(shell.search, "from:dana");
        assert_eq!(shell.finding(), None, "a find typed empty is over");
        assert!(!shell.message_to_search(), "already the search");
    }

    #[test]
    fn a_find_with_words_keeps_its_marks_when_the_card_is_the_search_again() {
        let mut shell = reading();
        assert!(shell.find_in_message());
        retype(&mut shell, "report");
        shell.open_bar();
        assert_eq!(listing(&shell), Some(BarListing::Search));
        assert_eq!(shell.marking(), ["report"]);
    }

    #[test]
    fn escape_clears_marks_only_with_the_card_away() {
        let mut shell = reading();
        assert!(shell.find_in_message());
        retype(&mut shell, "report");
        assert!(!shell.marks_showing(), "the card is up");
        shell.bar = Bar::Closed;
        assert!(shell.marks_showing());
        assert!(shell.clear_find());
        assert!(!shell.marks_showing());
        assert!(!shell.clear_find());
    }

    #[test]
    fn a_picker_and_the_card_are_never_up_together() {
        let thread = ThreadId::generate();
        let menu = |further| FurtherMenu {
            on: On::Conversation(thread),
            further,
            opened: Opened::Reader,
        };
        for further in [Further::Move, Further::Copy, Further::Label] {
            // The card closes an open picker.
            let mut shell = reading();
            shell.toggle_further(menu(further));
            assert!(shell.further.is_some(), "{further:?} opens");
            shell.open_bar();
            assert_eq!(shell.further, None, "{further:?} survived the card");
            assert!(shell.bar != Bar::Closed);
            // And ⌘F's does too.
            let mut shell = reading();
            shell.toggle_further(menu(further));
            assert!(shell.find_in_message());
            assert_eq!(shell.further, None, "{further:?} survived ⌘F");
            // A picker closes the card.
            let mut shell = reading();
            shell.open_bar();
            shell.toggle_further(menu(further));
            assert_eq!(shell.bar, Bar::Closed, "{further:?} left the card up");
            assert_eq!(shell.further, Some(menu(further)));
        }
        // Menus that are not pickers share the window with the card as they did.
        let mut shell = reading();
        shell.open_bar();
        shell.toggle_further(menu(Further::Snooze));
        assert!(shell.bar != Bar::Closed);
    }

    /// A Select All waiting for its whole list is done to that list only: another Space's
    /// accounts, another order or a narrowing drops it.
    #[test]
    fn a_waiting_select_all_is_dropped_once_the_list_is_another() {
        fn wanted(change: impl FnOnce(&mut Shell)) -> Option<Whole> {
            let mut shell = Shell::default();
            shell.want_whole(Whole::SelectAll);
            change(&mut shell);
            shell.take_wanted()
        }
        assert_eq!(wanted(|_| {}), Some(Whole::SelectAll));
        assert_eq!(wanted(|shell| shell.search = "is:unread".to_owned()), None);
        assert_eq!(
            wanted(|shell| shell.show_space(crate::space::Scope::Accounts(Vec::new()), false)),
            None
        );
        assert_eq!(
            wanted(|shell| {
                let place = shell.places[shell.selected].id.clone();
                let sort = Sort {
                    property: Property::Subject,
                    dir: SortDir::Asc,
                };
                shell.sorts.insert(place, sort);
            }),
            None
        );
    }
}
