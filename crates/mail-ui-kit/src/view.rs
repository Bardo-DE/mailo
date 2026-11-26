//! What the shell shows, as data.
//!
//! Deliberately free of Dioxus. Which view is selected, what query that means, which thread is
//! open and what the reader should do with a body are all decisions that can be wrong, and none
//! of them needs a window to be wrong in. The rendering layer reads this and draws it.

use account_core::AccountId;
use mail_client::compose::addresses::{join_addresses, parse_addresses};
use mail_client::conversation::{mute_for_all, offers};
use mail_domain::*;
use mail_logic::mailbox_filter::for_role;
use mail_reader::{RemoteImages, SanitizePolicy};
use mail_ui_model::copy;
use mail_ui_model::selection::{Click, Picked, Toward};
use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use ui_components::prelude::*;
use ui_components::style::appearance::peek::PeekMode;

pub use mail_client::conversation::{
    Place, Source, default_places, find_place, folder_filter, folder_of, is_label_place, is_vips,
    own_places, place_key, places_with, saved_of, saved_place, scoped_unread_filter, unread_filter,
};

/// The place to have chosen once the places are `next`, the window having had `was` with `selected`
/// chosen: the same place, found again by its source. A place that has gone leaves the choice at
/// its index, kept in range. The VIPs place is drawn only while somebody is a VIP, so with the
/// last one removed it goes from the sidebar and the choice goes to the Inbox, not to a list the
/// sidebar no longer shows.
pub fn selected_after(
    was: &[Place],
    selected: usize,
    next: &[Place],
    vips: &mail_client::vip::Vips,
) -> usize {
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
            return at;
        }
    }
    current
        .and_then(|was| next.iter().position(|place| place.source == was.source))
        .unwrap_or_else(|| selected.min(next.len().saturating_sub(1)))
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

/// Whether a provider chip draws the cached icon or the letter.
///
/// Icons are the first-run choice. A chip whose file has not been fetched yet still
/// draws the letter, so the window never waits on the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum Marks {
    /// The provider's own icon, once it is cached.
    #[default]
    Icons,
    /// The letter, even when an icon is cached.
    Letters,
}

impl From<mail_ui_model::settings::ProviderMarks> for Marks {
    fn from(marks: mail_ui_model::settings::ProviderMarks) -> Self {
        match marks {
            mail_ui_model::settings::ProviderMarks::Icons => Marks::Icons,
            mail_ui_model::settings::ProviderMarks::Letters => Marks::Letters,
        }
    }
}

impl PageParts {
    /// The parts `window` keeps shown.
    pub fn of(window: &mail_ui_model::settings::WindowSettings) -> Self {
        let part = |on: bool| if on { RowPart::Shown } else { RowPart::Hidden };
        Self {
            snippet: part(window.snippets == mail_ui_model::settings::Snippets::On),
            chips: part(window.label_chips == mail_ui_model::settings::LabelChips::On),
        }
    }

    /// These parts kept in `window`.
    pub fn keep(self, window: &mut mail_ui_model::settings::WindowSettings) {
        use mail_ui_model::settings::{LabelChips, Snippets};
        window.snippets = if self.snippet.shown() {
            Snippets::On
        } else {
            Snippets::Off
        };
        window.label_chips = if self.chips.shown() {
            LabelChips::On
        } else {
            LabelChips::Off
        };
    }
}

impl From<mail_ui_model::settings::GroupByDate> for PageGroup {
    fn from(group: mail_ui_model::settings::GroupByDate) -> Self {
        match group {
            mail_ui_model::settings::GroupByDate::On => PageGroup::Date,
            mail_ui_model::settings::GroupByDate::Off => PageGroup::None,
        }
    }
}

impl From<PageGroup> for mail_ui_model::settings::GroupByDate {
    fn from(group: PageGroup) -> Self {
        match group {
            PageGroup::Date => mail_ui_model::settings::GroupByDate::On,
            PageGroup::None => mail_ui_model::settings::GroupByDate::Off,
        }
    }
}

impl From<Marks> for mail_ui_model::settings::ProviderMarks {
    fn from(marks: Marks) -> Self {
        match marks {
            Marks::Icons => mail_ui_model::settings::ProviderMarks::Icons,
            Marks::Letters => mail_ui_model::settings::ProviderMarks::Letters,
        }
    }
}

impl Marks {
    /// The order a picker offers them: their icons, then letters.
    pub const ALL: [Marks; 2] = [Marks::Icons, Marks::Letters];

    /// What the picker calls it.
    pub fn label(self) -> &'static str {
        match self {
            Marks::Icons => "Their icons",
            Marks::Letters => "Letters",
        }
    }

    /// The choice a stored word names, or [`None`] when it is not one of the two.
    pub fn parse(word: &str) -> Option<Marks> {
        match word {
            "icons" => Some(Marks::Icons),
            "letters" => Some(Marks::Letters),
            _ => None,
        }
    }
}

/// The window's own preferences: what is mailo's rather than the design system's.
///
/// Theme, accent and motion are the UI kit's [`ui_components::Appearance`], in `appearance.toml`
/// (`crate::appearance`); a Space's theme and motion are the Space's. What is left here is
/// mail policy with no place in any the UI kit type: whether a provider chip shows its icon.
///
/// A missing field is the first-run value, and an unknown word is that field's default, not a
/// failure of the whole value. An unknown field is ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Copy, Hash, Default)]
#[serde(default)]
pub struct Appearance {
    /// Provider marks: their icons, or the letter.
    #[serde(deserialize_with = "de_marks")]
    pub marks: Marks,
}

/// A stored provider-mark choice. Anything that is not `icons` or `letters` is [`Marks::default`].
fn de_marks<'de, D>(deserializer: D) -> Result<Marks, D::Error>
where
    D: Deserializer<'de>,
{
    let word = String::deserialize(deserializer)?;
    Ok(Marks::parse(&word).unwrap_or_default())
}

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

/// How the loaded page is grouped.
///
/// Client-side, and only the rows already on this page. The client's own grouping is a
/// different feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageGroup {
    #[default]
    None,
    /// Today, Yesterday, This week, Older.
    Date,
}

/// Whether a row draws one of its parts.
///
/// A closed pair, so a call site cannot pass a bare `true` and leave the reader guessing
/// which way round it went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowPart {
    Shown,
    Hidden,
}

/// Which parts of a row the loaded page draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageParts {
    pub snippet: RowPart,
    /// The label chips.
    pub chips: RowPart,
}

impl Default for PageParts {
    fn default() -> Self {
        Self {
            snippet: RowPart::Shown,
            chips: RowPart::Shown,
        }
    }
}

impl PageParts {
    /// The part named by a properties-menu key, if it is one.
    pub fn part_mut(&mut self, key: &str) -> Option<&mut RowPart> {
        match key {
            "snippet" => Some(&mut self.snippet),
            "chips" => Some(&mut self.chips),
            _ => None,
        }
    }
}

impl RowPart {
    /// The other way of showing a part.
    pub fn toggle(self) -> Self {
        match self {
            RowPart::Shown => RowPart::Hidden,
            RowPart::Hidden => RowPart::Shown,
        }
    }

    /// Whether the row should draw this part.
    pub fn shown(self) -> bool {
        matches!(self, RowPart::Shown)
    }
}

/// How the list is grouped: by the page's Group menu, or by the saved view being shown.
///
/// Two vocabularies because they are two features. The menu's [`PageGroup`] is a quick look at
/// the loaded page; a view's [`GroupKey`] is part of what the view was saved as, and says things
/// the menu cannot, such as "tagged Travel, and not".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grouping {
    Page(PageGroup),
    Saved(GroupKey),
}

/// The order a place's list is in until one is chosen.
pub const NEWEST_FIRST: Sort = Sort {
    property: Property::Date,
    dir: SortDir::Desc,
};

/// What keeps a sort chosen from the list's ⋯ ([`Shell::sort_by`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SortKept {
    /// A saved view, with its new order, to be kept again in the client.
    View(View),
    /// One of mailo's places, a label or a folder, by its key, for `window.sorts`.
    Place(String, Sort),
}

/// Whether the list toolbar's ⋯ menu is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageMenu {
    #[default]
    Closed,
    More,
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
        }
    }
}

/// What the bar's panel lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarListing {
    /// Recent, places, people and commands for the field's text, which is the list's search.
    Search,
    /// The templates, after "New from template", narrowed by the text held here: while it
    /// lists them the field narrows the templates and leaves the list's search alone.
    Templates(String),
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
    Export { query: String },
}

/// A page of Settings' Rules pane: the accounts, one account's rules pushed over them, and a
/// rule's own page (`None` is a new rule) pushed over those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RulesAt {
    List,
    Account(AccountId),
    Rule(AccountId, Option<RuleId>),
}

/// A page of Settings' Vacation Reply pane: the accounts, or one account's reply pushed over them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VacationAt {
    List,
    Account(AccountId),
}

/// A page of Settings' Signatures pane: the accounts, one account's signatures pushed over them,
/// and a signature's own page pushed over those.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignaturesAt {
    List,
    Account(AccountId),
    Signature(AccountId, SignatureId),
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
    Person(mail_client::contacts::CardId),
    /// A new card, before there is one: it is added by its page's Add Contact.
    NewPerson,
    Group(mail_client::contacts::GroupId),
}

/// A page of Settings' Accounts pane: the list of accounts, one account's own page pushed over
/// it, or the keys and certificates no account here owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountsPage {
    List,
    Account(AccountId),
    OtherKeys,
}

/// Settings' Accounts pane: the pages shown (the UI kit's `PanePath`, the list at its root), and how
/// far a removal on an account's page has got. It keeps nothing of the account itself, which the
/// page reads from the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountsPane {
    pub path: PanePath<AccountsPage>,
    pub step: AccountStep,
}

impl Default for AccountsPane {
    fn default() -> Self {
        AccountsPane {
            path: PanePath::new(AccountsPage::List),
            step: AccountStep::Showing,
        }
    }
}

/// A page of Settings: the id its `settings_window::Page` goes by. The sidebar lists them in
/// the order of `settings_window::PAGES`; a test holds each of these to being in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageId(pub &'static str);

impl PageId {
    pub const GENERAL: PageId = PageId("general");
    /// Every account, each with its own page: its mail, its encryption keys and its removal.
    /// Nothing about a key is kept in the shell: the page reads the client, and a passphrase, a
    /// password or a secret key never passes through it.
    pub const ACCOUNTS: PageId = PageId("accounts");
    /// The address book: every person's card and every group, each with its own page.
    pub const CONTACTS: PageId = PageId("contacts");
    /// Every account that sends, each with its addresses' signatures, each with its own page: its
    /// name, its words and its defaults. Read from the client, as the composer reads them.
    pub const SIGNATURES: PageId = PageId("signatures");
    /// Every Space, each with its own page: its name, colour, theme and accounts, and Delete.
    pub const SPACES: PageId = PageId("spaces");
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

/// Where an account's page is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccountStep {
    /// The account's settings, and Remove Account.
    Showing,
    /// Asking whether to remove it.
    Asking,
    /// Removing it: the keyring and the database are being written.
    Removing,
    /// It was not removed, and this is why.
    Refused(String),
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

/// A link's destination, as Peek's card draws it: what its anchor said, and where it goes,
/// already checked as a click on it would be (`mail_reader::SafeUrl::link`).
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
    pub thread: ThreadId,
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

/// Everything the shell is currently showing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shell {
    pub places: Vec<Place>,
    pub selected: usize,
    /// What the user typed in the search box.
    pub search: String,
    /// Whether the quick filter's row of toggles is drawn. The toggles themselves are in
    /// [`Self::search`]; this is only whether their row is up, and is never written anywhere.
    pub filter_row: crate::quick::Row,
    pub open: Option<ThreadId>,
    /// The one message of the open conversation the reader shows, when it was opened from a list
    /// of single messages ([`Self::threading`]). `None` shows the conversation whole. Belongs to
    /// the open conversation: [`Self::open`], [`Self::select`] and [`Self::close`] drop it.
    pub focus: Option<MessageId>,
    /// The places listed a message to a row, by [`mail_core::conversation::place_key`]: the window's
    /// `window.single_messages`, which the window keeps in step with the file. A saved view keeps
    /// its own choice in the view ([`mail_core::conversation::threading_of`]).
    pub single: Vec<String>,
    /// The sidebar list the open thread was opened from, if one was. The sidebar has one
    /// selected row: that list's row for the thread while this holds, the place otherwise.
    pub from_side: Option<SideList>,
    /// The conversations picked for an action on several at once. Empty: actions mean `open`.
    ///
    /// Dropped with the place ([`Self::select`]), and replaced by a plain click
    /// ([`Self::open`]). Always read through the list's ids, so a pick that has left the list
    /// is never acted on.
    pub picked: Picked,
    /// Whether "Show images" was pressed for the thread currently open: the reader may fetch
    /// every one of its messages' remote images.
    ///
    /// Per thread and not persisted. Under `reading.remote_images = "ask"` (the default),
    /// consenting to load one sender's images is not consent for the next message, and a remote
    /// image is a read receipt the sender never asked for. `trusted` and `always` are the
    /// person's standing consent, given in the settings rather than here; the reader adds what
    /// they allow message by message (`reading::images`), and this press covers the rest.
    pub show_remote_images: bool,
    /// Where the reader sits. Per session, not persisted.
    pub peek: Peek,
    /// The further menu one of a conversation's actions opened (Snooze's times, Label's labels,
    /// Move To's folders), if any. One at a time, and by thread rather than by row index: a sync
    /// can land between the click and the choice, and a menu pinned to "the fourth row" would
    /// then act on something else. Every opener sets it and every way out clears it, so the
    /// window knows a menu has the keyboard whichever opened it.
    pub further: Option<FurtherMenu>,
    /// The composer, when one is open.
    ///
    /// `Option` rather than a `mode` enum on `Shell`: composing does not replace reading, it
    /// sits beside it. A user who opens a reply and then clicks another thread should still
    /// have their half-written reply when they come back, which a mode would have thrown away.
    pub composing: Option<Composing>,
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
    pub vips: mail_client::vip::Vips,
    /// How the window looks.
    ///
    /// A choice, held like every other one: the window reads it rather than deciding.
    /// Remembered in the config directory, not in the mail database; a shell built with no
    /// stored choice is [`Appearance::default`].
    pub appearance: Appearance,
    /// Accounts the current Space shows.
    pub scope: crate::space::Scope,
    /// The account tile that is pressed: the list shows that account's mail alone. `None` is
    /// every account in [`Self::scope`].
    pub account: Option<AccountId>,
    /// How this page's rows are grouped. Not a client query.
    pub group: PageGroup,
    /// The order chosen for each place's list, by [`place_key`]: `window.sorts` in
    /// `settings.toml`, held here so [`Self::query`] stays a function of the shell. A saved view
    /// keeps its own on the view.
    pub sorts: std::collections::BTreeMap<String, Sort>,
    /// Which parts of a row this page draws.
    pub parts: PageParts,
    /// The list-bar menu that is open.
    pub page_menu: PageMenu,
    /// The search bar's panel of suggestions.
    pub bar: Bar,
    /// The Import or Export sheet while it is open, with the text its field holds. `None` is
    /// closed.
    pub files: Option<FileSheet>,
    /// Settings' Rules pane: the accounts, an account's rules over them, a rule over those.
    pub rules_pane: PanePath<RulesAt>,
    /// Settings' Accounts pane: the list, or an account's page over it.
    pub accounts_pane: AccountsPane,
    /// Settings' Spaces pane: the list, or a Space's page over it.
    pub spaces_pane: PanePath<SpacesPage>,
    /// Settings' Contacts pane: the people and groups, or a card or group over them.
    pub contacts_pane: PanePath<ContactsPage>,
    /// Settings' Signatures pane: the accounts, an account's signatures over them, a signature
    /// over those.
    pub signatures_pane: PanePath<SignaturesAt>,
    /// Settings' Vacation Reply pane: the accounts, or one account's reply over them.
    pub vacation_pane: PanePath<VacationAt>,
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
    /// The conversations Apply Rules is asking about, while its alert is open: a rule of theirs
    /// replies or forwards, and the person says whether it may. `None` is closed.
    pub applying_rules: Option<Vec<ThreadId>>,
    /// The Tidy Up sheet while it is open, at the age chosen. `None` is closed.
    pub tidying: Option<Age>,
    /// A new message was asked for with no account to send it from: the alert that says so,
    /// and offers Add Account, is up.
    pub no_account: bool,
    /// What the undo toast and ⌘Z can take back, newest last.
    pub undo: mail_logic::undo::UndoStack,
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

/// A find in the open message, while the reader marks it: what is typed and the match it is on,
/// and how many matches the reader counted for what is typed, which Enter and ⌘G step through.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Finding {
    pub find: mail_client::search::Find,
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
            find: mail_client::search::Find {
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
    pub fn step(&mut self, step: mail_client::search::Step) {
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
            self.find = mail_client::search::Find { query, current: 0 };
            self.total = 0;
            self.counted = false;
            self.seeded = false;
        }
    }
}

/// A message being edited, as the widgets hold it.
///
/// Recipients are `String`s, not `Vec<Address>`, because that is what a text box contains. The
/// user is mid-typing for most of this struct's life, and a half-typed address is not an
/// `Address` — forcing it to be one means either rejecting every keystroke or inventing a
/// parse that silently discards what was typed. Parsing happens once, on save, in
/// [`parse_addresses`].
///
/// No `Default`: a composer with no draft behind it is not a state this can be in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composing {
    /// The draft this edits. It already exists in the client before the composer opens.
    pub draft: DraftId,
    /// The account this leaves from.
    ///
    /// Held here so the From row can show it and change it. A reply takes it from the message
    /// it answers and it is never in doubt; a new message is the one case where the sender
    /// chooses, and the choice has to be visible or it is not a choice.
    pub from: AccountId,
    pub to: String,
    pub cc: String,
    pub subject: String,
    pub body: String,
    /// What the draft carries, as `(name, size)` ready to show.
    ///
    /// Filled by the composer rather than by [`Composing::of`], because the sizes live in the
    /// blob table and this module is deliberately free of the client — every decision in it is
    /// tested without one. A list that is merely stale shows the wrong size for a moment; a
    /// `view` that could read the database would be a `view` nothing could test cheaply.
    pub attachments: Vec<(String, String)>,
    /// What went wrong with the last save or send, shown inline.
    pub notice: Option<String>,
    /// Discard has been asked for once and is waiting to be meant.
    ///
    /// The button sits beside Close, and it now deletes the draft rather than merely closing
    /// the pane, so a mis-aimed click would destroy something that no longer exists anywhere
    /// else. One extra click is the whole of the protection, which is what every client that
    /// cannot offer undo does.
    pub confirming_discard: bool,
}

impl Composing {
    /// Open the composer on an existing draft.
    pub fn of(draft: &Draft) -> Self {
        Self {
            draft: draft.id,
            from: draft.account.clone(),
            to: join_addresses(&draft.to),
            cc: join_addresses(&draft.cc),
            subject: draft.subject.clone(),
            body: draft.text.clone(),
            attachments: Vec::new(),
            notice: None,
            confirming_discard: false,
        }
    }

    /// The edited draft, or what is wrong with it.
    ///
    /// Takes the stored draft rather than building one, so everything the composer does not
    /// show — the identity, the message being replied to, the attachments — survives an edit
    /// instead of being reset to a default the user never chose.
    pub fn apply_to(&self, base: &Draft, now: jiff::Timestamp) -> Result<Draft, String> {
        let to = parse_addresses(&self.to).map_err(|e| format!("To: {e}"))?;
        let cc = parse_addresses(&self.cc).map_err(|e| format!("Cc: {e}"))?;
        Ok(Draft {
            to,
            cc,
            subject: self.subject.clone(),
            // Flowed text, as every draft's text is.
            text: mail_editor::plain_to_flowed(&self.body),
            updated: now,
            ..base.clone()
        })
    }
}

impl Default for Shell {
    fn default() -> Self {
        Self {
            places: default_places(),
            selected: 0,
            search: String::new(),
            filter_row: crate::quick::Row::default(),
            open: None,
            focus: None,
            single: Vec::new(),
            from_side: None,
            picked: Picked::none(),
            show_remote_images: false,
            peek: Peek::Side,
            composing: None,
            further: None,
            accounts: Vec::new(),
            labels: Vec::new(),
            vips: mail_client::vip::Vips::default(),
            appearance: Appearance::default(),
            scope: crate::space::Scope::All,
            account: None,
            group: PageGroup::None,
            sorts: std::collections::BTreeMap::new(),
            parts: PageParts::default(),
            page_menu: PageMenu::Closed,
            bar: Bar::Closed,
            files: None,
            rules_pane: PanePath::new(RulesAt::List),
            view_editor: None,
            keymap: crate::keymap::Keymap::default(),
            keyboard: KeyboardPage::default(),
            accounts_pane: AccountsPane::default(),
            spaces_pane: PanePath::new(SpacesPage::List),
            contacts_pane: PanePath::new(ContactsPage::List),
            signatures_pane: PanePath::new(SignaturesAt::List),
            vacation_pane: PanePath::new(VacationAt::List),
            settings: None,
            destroying: None,
            applying_rules: None,
            tidying: None,
            no_account: false,
            undo: mail_logic::undo::UndoStack::default(),
            preview: None,
            raw: None,
            save: None,
            find: None,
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

    /// The query the list pane should run: [`Self::whole_query`] narrowed by the quick filter's
    /// toggles when the search line is made of them alone ([`Self::narrowing`]).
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

    /// The toggles of the quick filter the search line is made of, when it is made of nothing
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
    /// not the quick filter's toggles narrowing the place.
    pub fn replaces_place(&self) -> bool {
        !self.search.trim().is_empty() && self.narrowing().is_none()
    }

    /// The query for everything the place (or the search) holds, the quick filter aside: what
    /// Empty Trash empties, whatever the list is narrowed to.
    ///
    /// A non-empty search box replaces the place rather than narrowing it, which is what every
    /// mail client does and what users expect: searching while in Archive should not hide
    /// results that live in the Inbox. The quick filter's toggles are the exception, being a
    /// narrowing of the place and not a search ([`Self::narrowing`]).
    pub fn whole_query(&self, limit: u32) -> Query {
        let needle = self.search.trim();
        let mut sort = NEWEST_FIRST;
        let filter = if !self.replaces_place() {
            match self.places.get(self.selected).map(|place| &place.source) {
                Some(Source::Mail(filter)) => {
                    sort = self.sort();
                    filter.clone()
                }
                Some(Source::Saved(view)) => {
                    sort = view.sort;
                    view.filter.clone()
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
        let filter = self.with_account(filter);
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
            None => self
                .sorts
                .get(&place_key(place))
                .copied()
                .unwrap_or(NEWEST_FIRST),
        }
    }

    /// Whether the list can be sorted: a place of mail with no search typed. A search's matches
    /// are its own list, and drafts, Waiting, History and Scheduled each keep the one order that
    /// makes them what they are.
    pub fn sortable(&self) -> bool {
        !self.replaces_place()
            && matches!(
                self.places.get(self.selected).map(|place| &place.source),
                Some(Source::Mail(_) | Source::Saved(_))
            )
    }

    /// Sort the place's list by `sort`, and say what keeps the choice: the saved view, changed,
    /// for the client; or the place's key, for `settings.toml`. `None` when the list cannot be
    /// sorted ([`Self::sortable`]).
    pub fn sort_by(&mut self, sort: Sort) -> Option<SortKept> {
        if !self.sortable() {
            return None;
        }
        let place = self.places.get_mut(self.selected)?;
        if let Source::Saved(view) = &mut place.source {
            view.sort = sort;
            return Some(SortKept::View(view.as_ref().clone()));
        }
        let key = place_key(place);
        self.sorts.insert(key.clone(), sort);
        Some(SortKept::Place(key, sort))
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
            SortKept::Place(key, _) if previous == NEWEST_FIRST => {
                self.sorts.remove(key);
            }
            SortKept::Place(key, _) => {
                self.sorts.insert(key.clone(), previous);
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

    /// The page menu's grouping as it applies: bands of dates are bands of the date order, so a
    /// list sorted by anything else is not banded, whatever the menu says.
    pub fn page_group(&self) -> PageGroup {
        if self.group == PageGroup::Date
            && self.sortable()
            && self.sort().property != Property::Date
        {
            PageGroup::None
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
            (PageGroup::None, Some(key)) => Grouping::Saved(key),
            (page, _) => Grouping::Page(page),
        }
    }

    /// Whether the list shows conversations or a message to a row: the place's own choice
    /// ([`mail_core::conversation::threading_of`]). A search lists conversations whatever the place
    /// says, since it replaces the place ([`Self::query`]).
    pub fn threading(&self) -> Threading {
        match self.places.get(self.selected) {
            Some(place) if !self.replaces_place() => {
                mail_client::conversation::threading_of(place, &self.single)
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
                .is_some_and(mail_client::conversation::organises)
    }

    /// What the list pane should show.
    ///
    /// A search box with anything in it always means threads, even while Drafts is selected:
    /// searching is global here, and a user who types into it is looking for a message, not
    /// filtering the drafts they can already see.
    pub fn listing(&self, limit: u32) -> Listing {
        if self.replaces_place() {
            return Listing::Threads(self.query(limit));
        }
        // A place kept a message to a row lists its messages, the inbox too: the follow-ups
        // that came back are conversations, and sit on top of the conversations' list only.
        if self.threading() == Threading::Single {
            return Listing::Messages(self.query(limit));
        }
        match self.places.get(self.selected).map(|p| &p.source) {
            Some(Source::Drafts) => Listing::Drafts,
            Some(Source::Scheduled) => Listing::Scheduled,
            Some(Source::Waiting) => Listing::Waiting {
                scope: self.account_filter(),
            },
            Some(Source::History) => Listing::History {
                scope: self.account_filter(),
            },
            // The conversations put on top are narrowed as the rows under them are.
            Some(Source::Mail(filter)) if *filter == for_role(MailboxRole::Inbox) => {
                Listing::Inbox {
                    query: self.query(limit),
                    scope: self.list_scope(),
                }
            }
            _ => Listing::Threads(self.query(limit)),
        }
    }

    /// Narrow `filter` to the accounts listed: the pressed tile's, else the Space's.
    fn with_account(&self, filter: Filter) -> Filter {
        mail_client::conversation::scoped(self.account_filter(), filter)
    }

    /// The accounts the list shows: the pressed tile's alone, else the Space's. A tile wins over
    /// the Space, so pressing one account inside a Space of three shows that account; a tile for
    /// an account the Space no longer shows is not pressed.
    pub fn listed_scope(&self) -> crate::space::Scope {
        match &self.account {
            Some(id) if self.scope.shows(id.clone()) => {
                crate::space::Scope::Accounts(vec![id.clone()])
            }
            _ => self.scope.clone(),
        }
    }

    /// The accounts listed, as a filter. `None` is every account.
    ///
    /// The search pipeline narrows its candidates with this, so a search inside a Space finds
    /// what [`Self::query`] would, and nothing from an account the Space (or the pressed tile)
    /// leaves out.
    pub fn account_filter(&self) -> Option<Filter> {
        self.listed_scope().filter()
    }

    /// The accounts listed, narrowed by the quick filter's toggles when the search line is made
    /// of them ([`Self::narrowing`]): what a search's candidates and the Inbox's returned
    /// reminders are held to. `None` is every conversation.
    pub fn list_scope(&self) -> Option<Filter> {
        match (self.account_filter(), self.narrowing()) {
            (Some(accounts), Some(quick)) => Some(Filter::And(vec![accounts, quick])),
            (accounts, quick) => accounts.or(quick),
        }
    }

    /// Whether the quick filter can narrow what the list shows: conversations, from a place, a
    /// saved view or a search. Drafts, Scheduled, Waiting and History list something else.
    pub fn filterable(&self) -> bool {
        matches!(self.listing(0), Listing::Threads(_) | Listing::Inbox { .. })
    }

    /// Select a place, and drop any open thread that no longer belongs to the new list.
    ///
    /// The search line stays, as it does for any search, and so do the quick filter's toggles in
    /// it: they narrow the new place as they narrowed the old.
    pub fn select(&mut self, index: usize) {
        if index < self.places.len() {
            self.selected = index;
            self.open = None;
            self.focus = None;
            self.from_side = None;
            // What was picked was picked in the old list.
            self.picked = Picked::none();
            // Consent is per thread, so changing what is shown revokes it.
            self.show_remote_images = false;
            self.preview = None;
            self.raw = None;
            self.save = None;
            self.find = None;
        }
    }

    /// Open a thread. What was picked is replaced by it, as a plain click on a row replaces a
    /// selection in any list, and a Shift range measures from it next.
    pub fn open(&mut self, thread: ThreadId) {
        self.open = Some(thread);
        self.focus = None;
        self.from_side = None;
        self.picked = Picked::clicked(thread);
        self.show_remote_images = false;
        self.preview = None;
        self.raw = None;
        self.save = None;
        self.find = None;
    }

    /// Open `message` alone, from its row `at` in a list of single messages: its conversation is
    /// the one open, picked as [`Self::open`] picks it from that row, and the reader shows that
    /// message.
    pub fn open_message(&mut self, thread: ThreadId, message: MessageId, at: usize) {
        self.open(thread);
        self.picked = Picked::clicked_row(thread, at);
        self.focus = Some(message);
    }

    /// Open a thread from its row in one of the sidebar's lists: that row is then the sidebar's
    /// selected row.
    pub fn open_from(&mut self, thread: ThreadId, list: SideList) {
        self.open(thread);
        self.from_side = Some(list);
    }

    /// Whether place `index` is the sidebar's selected row: the list's place, unless a row of
    /// Favourites took the selection by opening its thread.
    pub fn place_selected(&self, index: usize) -> bool {
        self.selected == index && self.from_side.is_none()
    }

    /// The thread whose row in `list` is the sidebar's selected row, if one took it.
    pub fn selected_in(&self, list: SideList) -> Option<ThreadId> {
        self.open.filter(|_| self.from_side == Some(list))
    }

    /// Close the reader.
    ///
    /// Consent is per thread, so closing revokes it the way [`Self::open`] and
    /// [`Self::select`] do. A remote image is a read receipt.
    pub fn close(&mut self) {
        self.open = None;
        self.focus = None;
        self.from_side = None;
        self.show_remote_images = false;
        self.preview = None;
        self.raw = None;
        self.save = None;
        self.find = None;
    }

    /// A click on a conversation's row, among the listed `ids`: a plain one opens it, Ctrl
    /// picks it or puts it back, Shift picks the range from the anchor to it.
    pub fn click(&mut self, thread: ThreadId, click: Click, ids: &[ThreadId]) {
        match click {
            Click::Plain => self.open(thread),
            Click::Toggle => self.picked = self.picked.toggle(thread, self.open, ids),
            Click::Range => self.picked = self.picked.range(thread, self.open, ids),
        }
    }

    /// A Shift-click on the row `at` of a list of single messages, whose `ids` name a
    /// conversation once for each of its messages: the range is of rows.
    pub fn click_row(&mut self, at: usize, ids: &[ThreadId]) {
        self.picked = self.picked.range_rows(at, self.open, ids);
    }

    /// Shift+j or Shift+k among the rows of a list of single messages.
    pub fn extend_rows(&mut self, toward: Toward, ids: &[ThreadId]) {
        self.picked = self.picked.extend_rows(toward, self.open, ids);
    }

    /// Shift+j or Shift+k among the listed `ids`.
    pub fn extend(&mut self, toward: Toward, ids: &[ThreadId]) {
        self.picked = self.picked.extend(toward, self.open, ids);
    }

    /// Select all: every listed conversation.
    pub fn pick_all(&mut self, ids: &[ThreadId]) {
        self.picked = Picked::all(ids);
    }

    /// Drop the selection, leaving the reader as it is. Returns whether anything listed was
    /// picked, so Esc can mean this before it means closing the reader.
    pub fn unpick(&mut self, ids: &[ThreadId]) -> bool {
        let had = self.picked.any(ids);
        self.picked = Picked::none();
        had
    }

    /// Whether `thread`'s row is drawn selected: picked, or, with nothing picked, open.
    pub fn is_selected(&self, thread: ThreadId, ids: &[ThreadId]) -> bool {
        if self.picked.any(ids) {
            self.picked.holds(thread, ids)
        } else {
            self.open == Some(thread)
        }
    }

    /// The conversations an action from the keyboard means, in list order: the picked ones,
    /// or, with nothing picked, the open one if it is still listed.
    pub fn acted_on(&self, ids: &[ThreadId]) -> Vec<ThreadId> {
        let chosen = self.picked.chosen(ids);
        if chosen.is_empty() {
            self.open
                .filter(|id| ids.contains(id))
                .into_iter()
                .collect()
        } else {
            chosen
        }
    }

    /// The conversations an action on `thread`'s own row means: the whole selection when the
    /// row is part of it, and the row alone when it is not. A press on a row outside the
    /// selection is about that row, as a right-click outside a selection is anywhere else.
    pub fn with_selection(&self, thread: ThreadId, ids: &[ThreadId]) -> Vec<ThreadId> {
        if self.picked.holds(thread, ids) {
            self.picked.chosen(ids)
        } else {
            vec![thread]
        }
    }

    /// Open the composer on `draft`.
    pub fn compose(&mut self, draft: &Draft) {
        self.composing = Some(Composing::of(draft));
    }

    /// Open the composer on the stored draft `id`, read now. A draft that is gone is the error.
    pub fn compose_id(&mut self, client: &mail_client::Client, id: DraftId) -> Result<(), String> {
        let draft = client.stored().draft(id).map_err(|why| why.to_string())?;
        self.compose(&draft);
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
        if self.open.is_none() {
            return Vec::new();
        }
        mail_client::search::text_words(
            &self.search,
            &jiff::tz::TimeZone::UTC,
            &mail_logic::query::unnamed,
        )
    }

    /// What the reader marks in the open conversation: the text of a find that was typed, as one
    /// phrase; the words of the search, each on its own, while the find holds them or there is
    /// no find; nothing for a find typed empty.
    pub fn marking(&self) -> Vec<String> {
        match &self.find {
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
        if self.open.is_none() || self.composing.is_some() {
            return false;
        }
        if self.find.is_none() {
            let words = self.search_words();
            self.find = Some(if words.is_empty() {
                Finding::default()
            } else {
                Finding::seeded(&words)
            });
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
    pub fn open_bar(&mut self) {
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
            .find
            .as_ref()
            .is_some_and(|finding| finding.find.query.trim().is_empty())
        {
            self.find = None;
        }
        let changed = self.search != before;
        self.search = before;
        changed
    }

    /// Enter or ⌘G, Shift+Enter or ⇧⌘G: the next or previous match of the find there is.
    pub fn step_find(&mut self, step: mail_client::search::Step) {
        if let Some(finding) = self.find.as_mut() {
            finding.step(step);
        }
    }

    /// Whether a find's marks are showing in the reader with the card away and no message being
    /// written, so Escape clears them before it closes anything behind.
    pub fn marks_showing(&self) -> bool {
        self.find.is_some() && self.bar == Bar::Closed && self.composing.is_none()
    }

    /// The marks go: the find is over. Whether there was one.
    pub fn clear_find(&mut self) -> bool {
        self.find.take().is_some()
    }

    /// Drop the composer's widgets without writing them anywhere.
    ///
    /// This **loses** whatever has not been saved, so the only caller that may reach it without
    /// saving first is an explicit Discard. Closing saves and then calls this; an earlier
    /// version closed straight into it and quietly threw away everything typed since the last
    /// Save, behind a comment claiming that could not happen.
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
            remote_images: if self.show_remote_images || allowed {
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

/// The operation a shortcut performs on this conversation, if it is one the conversation allows.
///
/// Resolved through [`mail_client::conversation::allowed_actions`] rather than by a second table, so the keyboard can reach
/// exactly what the row's own buttons offer and nothing else — no un-archiving something that
/// was never in the inbox, and no starring something that is already starred.
///
/// `None` for [`Shortcut::Reply`] and [`Shortcut::ReplyAll`], which open a composer rather than
/// performing an operation, and for the movement keys.
pub fn op_for_shortcut(shortcut: Shortcut, summary: &ThreadSummary) -> Option<OpKind> {
    op_for_selection(shortcut, std::slice::from_ref(summary))
}

/// The operation a shortcut performs on several picked conversations at once, if any of them
/// allows it. [`op_for_shortcut`] is this for one.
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
        | Shortcut::Back => &[],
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

/// What the list pane should render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Listing {
    Threads(Query),
    /// The place's messages, a message to a row ([`mail_core::single`]): Organise by
    /// Conversation turned off for it.
    Messages(Query),
    /// The inbox: its query, under the conversations whose follow-up reminder came back with no
    /// reply, on the accounts `scope` narrows to ([`mail_logic::follow_up::returned`]).
    Inbox {
        query: Query,
        scope: Option<Filter>,
    },
    /// The drafts table, which no `Query` can express.
    Drafts,
    /// The drafts held to leave at a time, soonest first, on the Space's accounts.
    Scheduled,
    /// The conversations waiting on a reply, on the accounts `scope` narrows to.
    Waiting {
        scope: Option<Filter>,
    },
    /// Every conversation opened, newest first, on the accounts `scope` narrows to.
    History {
        scope: Option<Filter>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::mailbox_filter::pending_snooze;

    #[test]
    fn inbox_is_just_a_filter() {
        // The plan claims a place is a saved filter rather than anything special. Assert it —
        // including the clause that makes snoozing mean something, which is still a filter and
        // not a special case in the list.
        let shell = Shell::default();
        assert_eq!(
            shell.query(20).filter,
            Filter::And(vec![
                Filter::InMailbox(MailboxRole::Inbox),
                Filter::Not(Box::new(pending_snooze())),
            ])
        );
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
        let mut shell = Shell {
            show_remote_images: true,
            ..Shell::default()
        };
        shell.open(ThreadId::generate());
        assert!(!shell.show_remote_images);

        shell.show_remote_images = true;
        shell.select(1);
        assert!(!shell.show_remote_images);
        assert_eq!(shell.policy().remote_images, RemoteImages::Blocked);
        // What a conversation opens under is what the cache warms under.
        assert_eq!(shell.policy(), SanitizePolicy::FRAME);

        shell.open(ThreadId::generate());
        shell.show_remote_images = true;
        shell.close();
        assert!(shell.open.is_none(), "close left the reader open");
        assert!(!shell.show_remote_images, "close kept image consent");
    }
}

#[cfg(test)]
mod composer_tests {
    use super::*;

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.to_owned(),
        }
    }

    fn draft_of(to: Vec<Address>) -> Draft {
        Draft {
            to,
            bcc: vec![addr(None, "blind@example.test")],
            subject: "Re: lunch".to_owned(),
            in_reply_to: Some(MessageId::generate()),
            text: "body".to_owned(),
            ..Draft::blank(&mail_domain::testing::identity(), jiff::Timestamp::now())
        }
    }

    #[test]
    fn editing_changes_only_what_the_composer_shows() {
        // The composer has no Bcc box, no identity picker and no attachment list. If it built a
        // Draft from scratch it would silently drop all three — and the blind recipient would
        // stop receiving the message because the user fixed a typo in the subject.
        let base = draft_of(vec![addr(None, "ada@example.test")]);
        let mut editing = Composing::of(&base);
        editing.subject = "Re: lunch, moved".to_owned();
        let now = jiff::Timestamp::now();

        let edited = editing.apply_to(&base, now).unwrap();
        assert_eq!(edited.subject, "Re: lunch, moved");
        assert_eq!(edited.bcc, base.bcc, "the blind recipient was dropped");
        assert_eq!(edited.identity, base.identity);
        assert_eq!(edited.in_reply_to, base.in_reply_to, "threading was lost");
        assert_eq!(edited.id, base.id, "editing must not mint a second draft");
        assert_eq!(edited.updated, now);
    }

    #[test]
    fn a_bad_recipient_names_which_box_it_is_in() {
        let base = draft_of(Vec::new());
        let mut editing = Composing::of(&base);
        editing.to = "fine@example.test".to_owned();
        editing.cc = "not-an-address".to_owned();

        let err = editing
            .apply_to(&base, jiff::Timestamp::now())
            .expect_err("the Cc box is wrong");
        assert!(err.starts_with("Cc:"), "{err}");
    }

    #[test]
    fn opening_the_composer_shows_what_the_draft_holds() {
        let base = draft_of(vec![addr(Some("Ada"), "ada@example.test")]);
        let editing = Composing::of(&base);
        assert_eq!(editing.to, "Ada <ada@example.test>");
        assert_eq!(editing.subject, "Re: lunch");
        assert_eq!(editing.body, "body");
        assert_eq!(editing.draft, base.id);
        assert_eq!(editing.notice, None);
    }

    #[test]
    fn a_half_written_reply_survives_reading_another_thread() {
        // Composing sits beside reading rather than replacing it. A mode enum here would throw
        // the draft's widgets away the moment the user clicked another conversation.
        let base = draft_of(vec![addr(None, "ada@example.test")]);
        let mut shell = Shell::default();
        shell.compose(&base);
        shell.composing.as_mut().unwrap().body = "half a sentence".to_owned();

        shell.open(ThreadId::generate());
        assert_eq!(
            shell.composing.as_ref().map(|c| c.body.as_str()),
            Some("half a sentence"),
            "opening a thread discarded the composer"
        );

        shell.close_composer();
        assert!(shell.composing.is_none());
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
                .position(|p| p.name == place)
                .unwrap_or_else(|| panic!("{name}: there is no {place} place"));
            shell.select(index);
            shell.search = search.to_owned();
            match (want, shell.listing(50)) {
                (Want::Drafts, Listing::Drafts) => {}
                (Want::Threads(filter), Listing::Threads(query)) => {
                    assert_eq!(query.filter, filter, "{name}")
                }
                (_, other) => panic!("{name}: listed {other:?}"),
            }
        }
    }

    #[test]
    fn every_other_place_still_lists_threads() {
        let shell = Shell::default();
        for (index, place) in shell.places.iter().enumerate() {
            if place.source == Source::Drafts {
                continue;
            }
            let mut shell = Shell::default();
            shell.select(index);
            assert!(
                !matches!(shell.listing(50), Listing::Drafts),
                "{} stopped listing threads",
                place.name
            );
        }
    }

    #[test]
    fn the_inbox_and_the_waiting_place_list_follow_ups_and_a_search_does_not() {
        let mut shell = Shell::default();
        assert!(
            matches!(shell.listing(50), Listing::Inbox { .. }),
            "the inbox lists returned reminders on top"
        );
        let waiting = shell
            .places
            .iter()
            .position(|p| p.source == Source::Waiting)
            .expect("there is a Waiting place");
        shell.select(waiting);
        assert_eq!(shell.listing(50), Listing::Waiting { scope: None });
        shell.search = "invoice".to_owned();
        assert!(matches!(shell.listing(50), Listing::Threads(_)));
    }

    /// A place kept a message to a row lists its messages, the inbox without its returned
    /// reminders; a search lists conversations whatever the place says, and a place that is not
    /// mail by a filter keeps its own list. A message opened alone is let go with the place.
    #[test]
    fn a_place_kept_a_message_to_a_row_lists_messages() {
        let mut shell = Shell {
            single: vec!["place:Inbox".to_owned(), "place:Waiting".to_owned()],
            ..Shell::default()
        };
        let inbox = shell.query(50);
        assert_eq!(shell.threading(), Threading::Single);
        assert_eq!(shell.listing(50), Listing::Messages(inbox));
        shell.search = "invoice".to_owned();
        assert_eq!(shell.threading(), Threading::Threaded);
        assert!(matches!(shell.listing(50), Listing::Threads(_)));
        assert!(!shell.organises(), "a search offers no choice");
        shell.search.clear();

        let thread = ThreadId::generate();
        let message = MessageId::generate();
        shell.open_message(thread, message, 0);
        assert_eq!((shell.open, shell.focus), (Some(thread), Some(message)));
        shell.open(thread);
        assert_eq!(shell.focus, None, "opened whole");
        shell.open_message(thread, message, 0);

        let waiting = shell
            .places
            .iter()
            .position(|p| p.source == Source::Waiting)
            .expect("there is a Waiting place");
        shell.select(waiting);
        assert_eq!(shell.focus, None, "let go with the place");
        assert!(!shell.organises());
        assert_eq!(shell.listing(50), Listing::Waiting { scope: None });
    }

    #[test]
    fn the_history_place_lists_history_and_a_search_does_not() {
        let mut shell = Shell::default();
        let history = shell
            .places
            .iter()
            .position(|p| p.source == Source::History)
            .expect("there is a History place");
        shell.select(history);
        assert_eq!(shell.listing(50), Listing::History { scope: None });
        shell.search = "invoice".to_owned();
        assert!(matches!(shell.listing(50), Listing::Threads(_)));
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
                .position(|p| p.name == name)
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
        assert_eq!(shell.query(50).filter, shell.with_account(asked));
        assert!(matches!(shell.listing(50), Listing::Threads(_)));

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
        match shell.listing(50) {
            Listing::Inbox { scope, .. } => assert_eq!(scope, Some(unread)),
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
    fn the_page_limit_reaches_the_query() {
        // "Show more" works by asking for a bigger page, so a limit that did not travel would
        // make the button do nothing at all.
        let shell = Shell::default();
        match shell.listing(250) {
            Listing::Inbox { query, .. } => assert_eq!(query.page.limit, 250),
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
    /// The quick filter's toggles in the search left nothing: the way out is to clear them.
    Filtered,
}

/// Why the list is empty.
pub fn nothing_to_show(accounts: usize, search: &str) -> Nothing {
    let needle = search.trim();
    if accounts == 0 {
        // Checked first: with no account there is nothing to search, and "nothing matches" would
        // send the user looking for a typo instead of for the setup step they have not done.
        Nothing::NoAccount
    } else if crate::quick::is_active(needle) {
        // Before a search's words: what the toggles hide may be what was searched for.
        Nothing::Filtered
    } else if !needle.is_empty() {
        Nothing::NoMatch(needle.to_owned())
    } else {
        Nothing::EmptyFolder
    }
}

impl Nothing {
    /// What to say.
    pub fn message(&self) -> String {
        match self {
            Nothing::NoAccount => "No account".to_owned(),
            Nothing::NoMatch(needle) => format!("No results for \u{201c}{needle}\u{201d}"),
            Nothing::EmptyFolder => "Empty".to_owned(),
            Nothing::Filtered => mail_ui_model::copy::empty::NOTHING_MATCHES_FILTER.to_owned(),
        }
    }
}

/// What a click on Discard means, given what the composer is currently showing.
///
/// A value rather than a branch inside the button, for the same reason `op_for` and
/// `allowed_actions` are: the decision is the part that can be wrong, and a decision that only
/// exists inside a closure attached to a DOM node cannot be tested without a DOM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Discarding {
    /// Ask first. Discard deletes the draft now, and the button sits beside Close.
    Confirm,
    /// Asked and meant.
    Delete(DraftId),
}

/// Decide what a click on Discard should do.
///
/// `None` when there is no composer open, which the button cannot reach but the caller should
/// not have to assume.
pub fn discard_click(composing: Option<&Composing>) -> Option<Discarding> {
    let composing = composing?;
    Some(if composing.confirming_discard {
        Discarding::Delete(composing.draft)
    } else {
        Discarding::Confirm
    })
}

/// The keyboard, which the shell did not have.
#[cfg(test)]
mod keyboard {
    use super::*;
    use mail_client::conversation::{allowed_actions, op_for, step};
    use mail_logic::mailbox_filter::pin_op;

    fn summary(read: ReadState, star: Star, mailbox: MailboxRole) -> ThreadSummary {
        ThreadSummary {
            subject: "lunch".to_owned(),
            from: Address {
                name: None,
                email: "ada@example.test".to_owned(),
            },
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
    fn a_key_and_typing_give_the_shortcut() {
        // A letter is a shortcut while reading and a letter while writing. The bug this exists
        // to prevent: typing "e" into a reply archiving the conversation behind it. Escape is
        // the one exception, and it has to be: closing what you are typing in is not something
        // you can be asked to reach for the mouse to do.
        const CASES: &[(&str, &str, bool, Option<Shortcut>)] = &[
            ("e while reading", "e", false, Some(Shortcut::Archive)),
            ("e while writing", "e", true, None),
            ("j while reading", "j", false, Some(Shortcut::Next)),
            ("j while writing", "j", true, None),
            ("k while reading", "k", false, Some(Shortcut::Previous)),
            ("k while writing", "k", true, None),
            ("s while reading", "s", false, Some(Shortcut::ToggleStar)),
            ("s while writing", "s", true, None),
            ("u while reading", "u", false, Some(Shortcut::ToggleRead)),
            ("u while writing", "u", true, None),
            ("r while reading", "r", false, Some(Shortcut::Reply)),
            ("r while writing", "r", true, None),
            ("a while reading", "a", false, Some(Shortcut::ReplyAll)),
            ("a while writing", "a", true, None),
            ("# while reading", "#", false, Some(Shortcut::Trash)),
            ("# while writing", "#", true, None),
            (
                "down while reading",
                "ArrowDown",
                false,
                Some(Shortcut::Next),
            ),
            ("down while writing", "ArrowDown", true, None),
            (
                "up while reading",
                "ArrowUp",
                false,
                Some(Shortcut::Previous),
            ),
            ("up while writing", "ArrowUp", true, None),
            ("escape while writing", "Escape", true, Some(Shortcut::Back)),
            (
                "escape while reading",
                "Escape",
                false,
                Some(Shortcut::Back),
            ),
            // A key that is not a shortcut is left alone.
            ("z", "z", false, None),
            ("F5", "F5", false, None),
            ("Tab", "Tab", false, None),
            ("Shift", "Shift", false, None),
            ("space", " ", false, None),
            ("a digit", "1", false, None),
        ];
        for (name, key, typing, want) in CASES {
            assert_eq!(shortcut(key, *typing), *want, "{name}");
        }
    }

    #[test]
    fn star_and_read_resolve_against_what_the_thread_already_is() {
        // Toggles, and resolved through `allowed_actions` so the keyboard and the row's buttons
        // cannot disagree about what is possible.
        let unstarred = summary(ReadState::Unread, Star::Unstarred, MailboxRole::Inbox);
        assert_eq!(
            op_for_shortcut(Shortcut::ToggleStar, &unstarred),
            Some(OpKind::Star)
        );
        assert_eq!(
            op_for_shortcut(Shortcut::ToggleRead, &unstarred),
            Some(OpKind::MarkRead)
        );
        let starred = summary(ReadState::Read, Star::Starred, MailboxRole::Inbox);
        assert_eq!(
            op_for_shortcut(Shortcut::ToggleStar, &starred),
            Some(OpKind::Unstar)
        );
        assert_eq!(
            op_for_shortcut(Shortcut::ToggleRead, &starred),
            Some(OpKind::MarkUnread)
        );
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
    fn f_forwards_and_is_not_an_operation() {
        assert_eq!(shortcut("f", false), Some(Shortcut::Forward));
        assert_eq!(shortcut("f", true), None, "fired while typing");
        let inbox = summary(ReadState::Read, Star::Unstarred, MailboxRole::Inbox);
        assert_eq!(
            op_for_shortcut(Shortcut::Forward, &inbox),
            None,
            "a forward opens a composer rather than performing an operation"
        );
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
        assert_eq!(op_for_shortcut(Shortcut::TogglePin, &unpinned), None);
    }

    #[test]
    fn m_mutes_and_unmutes_by_what_the_conversations_are() {
        assert_eq!(shortcut("m", false), Some(Shortcut::ToggleMute));
        assert_eq!(shortcut("m", true), None, "fired while typing");

        let unmuted = summary(ReadState::Read, Star::Unstarred, MailboxRole::Inbox);
        // Which way a mute turns is core's `view::mute_op`. Not an operation `op_for` can produce: the direction comes from the state.
        assert_eq!(op_for(OpKind::Mute), None);
        assert_eq!(op_for_shortcut(Shortcut::ToggleMute, &unmuted), None);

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
    fn a_shortcut_cannot_reach_what_the_row_would_not_offer() {
        // Archiving something that is not in the inbox. The buttons do not offer it, so neither
        // does the key — one table, not two.
        let archived = summary(ReadState::Read, Star::Unstarred, MailboxRole::Archive);
        assert_eq!(op_for_shortcut(Shortcut::Archive, &archived), None);
        let inbox = summary(ReadState::Read, Star::Unstarred, MailboxRole::Inbox);
        assert_eq!(
            op_for_shortcut(Shortcut::Archive, &inbox),
            Some(OpKind::Archive)
        );
        // And the ones that are not operations at all.
        for shortcut in [Shortcut::Next, Shortcut::Back, Shortcut::Reply] {
            assert_eq!(op_for_shortcut(shortcut, &inbox), None);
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
    fn shift_with_j_k_or_an_arrow_extends_and_other_keys_are_themselves() {
        const CASES: &[(&str, Option<Shortcut>)] = &[
            ("j", Some(Shortcut::ExtendNext)),
            ("J", Some(Shortcut::ExtendNext)),
            ("ArrowDown", Some(Shortcut::ExtendNext)),
            ("k", Some(Shortcut::ExtendPrevious)),
            ("ArrowUp", Some(Shortcut::ExtendPrevious)),
            ("#", Some(Shortcut::Trash)),
            ("!", Some(Shortcut::Spam)),
        ];
        for (key, want) in CASES {
            assert_eq!(shortcut(shifted(key), false), *want, "Shift+{key}");
        }
        // Unshifted, j still moves and opens.
        assert_eq!(shortcut("j", false), Some(Shortcut::Next));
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

    #[test]
    fn a_selection_is_the_place_s_and_a_plain_click_replaces_it() {
        let ids: Vec<ThreadId> = (0..4).map(|_| ThreadId::generate()).collect();
        let mut shell = Shell::default();
        shell.click(ids[1], Click::Plain, &ids);
        assert_eq!(shell.acted_on(&ids), vec![ids[1]], "the open one alone");
        shell.click(ids[3], Click::Range, &ids);
        assert_eq!(shell.acted_on(&ids), ids[1..].to_vec());
        assert!(shell.is_selected(ids[2], &ids));
        assert!(!shell.is_selected(ids[0], &ids));
        // A press on a picked row means the selection; on another row, that row.
        assert_eq!(shell.with_selection(ids[2], &ids), ids[1..].to_vec());
        assert_eq!(shell.with_selection(ids[0], &ids), vec![ids[0]]);
        // Another place: nothing picked, whatever the new list holds.
        shell.select(1);
        assert!(!shell.picked.any(&ids));
        assert_eq!(shell.acted_on(&ids), Vec::<ThreadId>::new());
        // Picked again, then a plain click: that row, open, and nothing picked.
        shell.pick_all(&ids);
        assert_eq!(shell.acted_on(&ids), ids);
        shell.click(ids[0], Click::Plain, &ids);
        assert_eq!(shell.acted_on(&ids), vec![ids[0]]);
        assert!(!shell.picked.any(&ids));
        // Esc: the picks go, the reader stays.
        shell.extend(Toward::Next, &ids);
        assert!(shell.unpick(&ids));
        assert!(!shell.unpick(&ids), "nothing left to let go");
        assert_eq!(shell.open, Some(ids[0]));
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
            ("an empty folder", 2, "", Nothing::EmptyFolder, "Empty"),
            (
                "a blank search box",
                2,
                "   ",
                Nothing::EmptyFolder,
                "Empty",
            ),
        ];
        for (name, accounts, search, want, says) in cases {
            let got = nothing_to_show(accounts, search);
            assert_eq!(got, want, "{name}");
            assert_eq!(got.message(), says, "{name}");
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
            assert_eq!(nothing_to_show(accounts, search), want, "{name}");
        }
        assert_eq!(
            Nothing::Filtered.message(),
            mail_ui_model::copy::empty::NOTHING_MATCHES_FILTER
        );
    }
}

#[cfg(test)]
mod discarding {
    use super::*;
    use mail_domain::id::new_account_id;

    fn composing() -> Composing {
        Composing {
            draft: DraftId::generate(),
            from: new_account_id(),
            to: "ada@example.test".to_owned(),
            cc: String::new(),
            subject: "Re: lunch".to_owned(),
            body: "never mind".to_owned(),
            attachments: Vec::new(),
            notice: None,
            confirming_discard: false,
        }
    }

    #[test]
    fn discard_click_asks_first_then_deletes() {
        // Discard now removes the draft rather than closing the pane, and it sits beside Close.
        // One click must not be enough. A closed composer has nothing to discard.
        let open = composing();
        let asked = Composing {
            confirming_discard: true,
            ..open.clone()
        };
        let cases = [
            ("the first click", Some(&open), Some(Discarding::Confirm)),
            (
                "the second click",
                Some(&asked),
                Some(Discarding::Delete(open.draft)),
            ),
            ("no composer", None, None),
        ];
        for (name, composing, want) in cases {
            assert_eq!(discard_click(composing), want, "{name}");
        }
    }

    #[test]
    fn reopening_the_composer_asks_again() {
        // The flag lives on the composer, so closing and reopening resets it. A confirmation
        // that survives the pane being closed is a trap set for the next draft.
        let draft = Draft {
            subject: "Re: lunch".to_owned(),
            ..Draft::blank(
                &mail_domain::testing::identity(),
                jiff::civil::date(2026, 9, 22)
                    .at(0, 0, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .unwrap()
                    .timestamp(),
            )
        };
        let mut shell = Shell::default();
        shell.compose(&draft);
        if let Some(c) = shell.composing.as_mut() {
            c.confirming_discard = true;
        }
        shell.close_composer();
        shell.compose(&draft);
        assert_eq!(
            discard_click(shell.composing.as_ref()),
            Some(Discarding::Confirm)
        );
    }
}

/// Which palette.
#[cfg(test)]
mod appearance {
    use super::*;

    #[test]
    fn system_follows_the_desktop_and_light_or_dark_do_not() {
        // mailo used to leave `data-theme` off for System so a media query could decide.
        // the UI kit resolves the scheme in Rust and always writes one, so the guarantee is now
        // about the resolution: System is the desktop's, Light and Dark are themselves.
        const CASES: &[(Theme, Scheme, Scheme)] = &[
            (Theme::System, Scheme::Dark, Scheme::Dark),
            (Theme::System, Scheme::Light, Scheme::Light),
            (Theme::Light, Scheme::Dark, Scheme::Light),
            (Theme::Dark, Scheme::Light, Scheme::Dark),
        ];
        for &(theme, desktop, expect) in CASES {
            let system = SystemSettings::default().with_scheme(desktop);
            let resolved = resolve(ui_components::prelude::Appearance::default(), theme, system);
            assert_eq!(
                resolved.scheme, expect,
                "{theme:?} on a {desktop:?} desktop"
            );
        }
    }

    #[test]
    fn a_stored_theme_word_parses_or_does_not() {
        const CASES: &[(&str, Option<Theme>)] = &[
            ("system", Some(Theme::System)),
            ("light", Some(Theme::Light)),
            ("dark", Some(Theme::Dark)),
            ("", None),
            ("sepia", None),
            ("Dark", None),
        ];
        for &(word, expect) in CASES {
            assert_eq!(Theme::parse(word), expect, "{word:?}");
        }
    }
}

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
            let mut shell = Shell {
                preview: Some(preview.clone()),
                ..Shell::default()
            };
            shell.open(ThreadId::generate());
            assert_eq!(shell.preview, None, "open: {preview:?}");
            shell.preview = Some(preview.clone());
            shell.close();
            assert_eq!(shell.preview, None, "close: {preview:?}");
            shell.preview = Some(preview.clone());
            shell.select(1);
            assert_eq!(shell.preview, None, "select: {preview:?}");
        }
    }
}

#[cfg(test)]
mod finding_tests {
    use super::{Finding, Shell};
    use mail_client::search::Step;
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
        shell.find = found();
        shell.open(ThreadId::generate());
        assert_eq!(shell.find, None, "open");
        shell.find = found();
        shell.close();
        assert_eq!(shell.find, None, "close");
        shell.open(thread);
        shell.find = found();
        shell.select(1);
        assert_eq!(shell.find, None, "select");
    }
}

#[cfg(test)]
mod card_find_tests {
    use super::{Bar, BarListing, BarOpen, Finding, Further, FurtherMenu, Opened, Shell};
    use mail_domain::ThreadId;

    fn reading() -> Shell {
        let mut shell = Shell::default();
        shell.open(ThreadId::generate());
        shell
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
            shell.find,
            Some(Finding::default()),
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
        assert_eq!(shell.find, None);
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
        let finding = shell.find.clone().expect("a find");
        assert_eq!(finding.find.query, "invoice march");
        assert!(finding.seeded);
        assert_eq!(
            shell.marking(),
            ["invoice", "march"],
            "each word on its own"
        );
        // Typed over, the text is one phrase and the words are no longer marked.
        shell
            .find
            .as_mut()
            .expect("a find")
            .retype("invoice m".to_owned());
        assert_eq!(shell.marking(), ["invoice m"]);
        // Typed empty marks nothing, and clearing the search clears the words.
        shell.find.as_mut().expect("a find").retype(String::new());
        assert!(shell.marking().is_empty());
        shell.find = None;
        shell.search = String::new();
        assert!(shell.marking().is_empty());
    }

    #[test]
    fn no_conversation_marks_no_words() {
        let shell = Shell {
            search: "invoice".to_owned(),
            ..Shell::default()
        };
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
        assert_eq!(shell.find, None, "a find typed empty is over");
        assert!(!shell.message_to_search(), "already the search");
    }

    #[test]
    fn a_find_with_words_keeps_its_marks_when_the_card_is_the_search_again() {
        let mut shell = reading();
        assert!(shell.find_in_message());
        shell
            .find
            .as_mut()
            .expect("a find")
            .retype("report".to_owned());
        shell.open_bar();
        assert_eq!(listing(&shell), Some(BarListing::Search));
        assert_eq!(shell.marking(), ["report"]);
    }

    #[test]
    fn escape_clears_marks_only_with_the_card_away() {
        let mut shell = reading();
        assert!(shell.find_in_message());
        shell
            .find
            .as_mut()
            .expect("a find")
            .retype("report".to_owned());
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
            thread,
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
}
