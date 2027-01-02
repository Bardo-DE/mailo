//! The commands ⌘K offers: one type each, with its row's key, words and glyph, the standard
//! action whose chord is drawn beside it, and what it does.
//!
//! A command is found again by its key, never by its words: renaming one changes no behaviour.
//! The panel, the sidebar's foot menu and the menu bar read the same `&dyn Command`, so one
//! command is one place. Only verbs are here. A place is found by its own name
//! ([`super::sections::places_for`]), and a page of Settings, the theme or the state of the
//! connections are Settings' own, one row away.
//!
//! Whether a command applies now is decided here, from what it [`Needs`]: one that does not is
//! not listed, so none has to refuse once picked.

use super::close;
use dioxus::prelude::*;
use keymap::StandardAction;
use mail_domain::ThreadId;
use mail_logic::mailbox_filter::for_role;
use mail_ui_kit::bin::Bin;
use mail_ui_kit::ops::{Composes, Writes, open_composer};
use mail_ui_kit::view::{Bar, BarListing, Shell, Source};
use mail_ui_model::copy::menus;
use ui_components::prelude::Icon;

/// What a command acts on: the window's shell, the list's pages and whether the sidebar is
/// hidden.
#[derive(Clone, Copy)]
pub(in crate::ui) struct Acts {
    pub shell: Signal<Shell>,
    pub pages: Signal<u32>,
    pub side: mail_ui_kit::side::Side,
}

/// What there has to be for a command to be offered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum Needs {
    /// Nothing: it is always offered.
    Nothing,
    /// A conversation open in the reader.
    Open,
    /// A conversation picked in the list, or open.
    Chosen,
    /// An open conversation whose newest message names its list's address.
    ListAddress,
    /// An open conversation with no reminder, to set one.
    Unreminded,
    /// An open conversation with a reminder set or come back, to stop it.
    Reminded,
    /// An open conversation with a message reported as phishing, to take that back.
    Reported,
    /// A place that offers Organise by Conversation.
    Organised,
    /// Mail in the bin.
    Mail(Bin),
}

/// What was read from the client about what commands need.
#[derive(Debug, Clone, Default)]
pub(in crate::ui) struct Found {
    /// The open conversation, when its newest message names its list's address.
    pub list_address: Option<ThreadId>,
    /// The open conversation, when it has a reminder set or come back.
    pub reminded: Option<ThreadId>,
    /// The open conversation, when a message in it is reported as phishing.
    pub reported: Option<ThreadId>,
    /// The bins with mail in them.
    pub filled: Vec<Bin>,
}

/// Whether `command` applies to the window as `shell` has it, `found` having been read from it.
pub(in crate::ui) fn applies(command: &dyn Command, shell: &Shell, found: &Found) -> bool {
    match command.needs() {
        Needs::Nothing => true,
        Needs::Open => shell.opened().is_some(),
        Needs::Chosen => !chosen(shell).is_empty(),
        Needs::ListAddress => shell.opened().is_some() && found.list_address == shell.opened(),
        Needs::Unreminded => shell.opened().is_some() && found.reminded != shell.opened(),
        Needs::Reminded => shell.opened().is_some() && found.reminded == shell.opened(),
        Needs::Reported => shell.opened().is_some() && found.reported == shell.opened(),
        Needs::Organised => organised(shell),
        Needs::Mail(bin) => found.filled.contains(&bin),
    }
}

/// The conversations a command from the card acts on: those picked in the list when the card
/// came up, else the open one. Not asked of the list as it is now, which shows what is typed.
fn chosen(shell: &Shell) -> Vec<ThreadId> {
    match &shell.bar {
        Bar::Open(open) if !open.picked.is_empty() => open.picked.clone(),
        Bar::Open(_) | Bar::Closed => shell.opened().into_iter().collect(),
    }
}

/// Whether the place offers Organise by Conversation once the card's command has run, which is
/// over the search there was before the command's name was typed.
fn organised(shell: &Shell) -> bool {
    match &shell.bar {
        Bar::Open(open) => {
            let mut under = shell.clone();
            under.search = open.before.clone();
            under.organises()
        }
        Bar::Closed => shell.organises(),
    }
}

/// A command the window offers.
pub(in crate::ui) trait Command: Sync + std::fmt::Debug {
    /// The row's key after `action:`. Stable, and never shown.
    fn key(&self) -> &'static str;

    /// Its words, which the matcher compares and the row shows.
    fn label(&self) -> &'static str;

    /// Its glyph.
    fn icon(&self) -> Icon;

    /// The standard action whose chord is drawn beside it.
    fn standard(&self) -> Option<StandardAction> {
        None
    }

    /// What there has to be for it to be offered.
    fn needs(&self) -> Needs {
        Needs::Nothing
    }

    /// Whether the panel is closed before [`Command::run`]. A command that closes it itself, at
    /// a moment of its own, or that keeps it open, says no.
    fn closes_first(&self) -> bool {
        true
    }

    /// Do it.
    fn run(&self, acts: Acts);
}

/// Two commands are one when they have one key.
impl PartialEq for dyn Command {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for dyn Command {}

/// The commands the window can run today, in the order the panel offers them.
pub(in crate::ui) const COMMANDS: &[&dyn Command] = &[
    &Compose,
    &WriteTo,
    &FromTemplate,
    &EditTemplate,
    &ForwardAttached,
    &ReplyList,
    &Redirect,
    &EditAsNew,
    &ReportPhishing,
    &NotPhishing,
    &RemindMe,
    &StopReminding,
    &ApplyRules,
    &Print,
    &SyncNow,
    &EmptyTrash,
    &EmptySpam,
    &ClearHistory,
    &TidyUp,
    &Sidebar,
    &Conversations,
    &AddAccount,
    &Import,
    &Export,
    &OpenContacts,
    &ImportContacts,
    &ExportContacts,
    &NewView,
    &Settings,
    &KeyboardShortcuts,
    &ReportProblem,
];

/// Run the conversation open behind the menu through `then`, as Reply's `r` takes it.
fn on_open(shell: Signal<Shell>, then: impl FnOnce(ThreadId)) {
    let open = shell.peek().opened();
    if let Some(open) = open {
        then(open);
    }
}

/// Empty the bin: go to it first, so what is being emptied is what the window shows behind the
/// sheet that asks.
fn empty(acts: Acts, bin: Bin) {
    let Acts { shell, pages, .. } = acts;
    let source = Source::Mail(for_role(bin.role()));
    let index = shell
        .read()
        .places
        .iter()
        .position(|one| one.source == source);
    if let Some(index) = index {
        crate::ui::sidebar::go_to(shell, pages, index);
        let client = mail_ui_kit::live::client();
        mail_ui_kit::destroy::ask_everything(&client, shell, bin);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Compose;

impl Command for Compose {
    fn key(&self) -> &'static str {
        "compose"
    }

    fn label(&self) -> &'static str {
        menus::NEW_MESSAGE
    }

    fn icon(&self) -> Icon {
        Icon::Pen
    }

    fn standard(&self) -> Option<StandardAction> {
        Some(StandardAction::New)
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        let shell = acts.shell;
        spawn(async move {
            let client = mail_ui_kit::live::client();
            open_composer(&client, shell, Writes::New).await;
        });
        close(acts.shell);
    }
}

/// Lists the book's people in the same panel; picking one writes to them.
#[derive(Debug)]
pub(in crate::ui) struct WriteTo;

impl Command for WriteTo {
    fn key(&self) -> &'static str {
        "write-to"
    }

    fn label(&self) -> &'static str {
        menus::NEW_MESSAGE_TO
    }

    fn icon(&self) -> Icon {
        Icon::Pen
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        let mut shell = acts.shell;
        if let Bar::Open(open) = &mut shell.write().bar {
            open.listing = BarListing::Recipient(String::new());
            open.active = 0;
            open.moved = false;
        }
    }
}

/// Lists the templates in the same panel rather than running anything.
#[derive(Debug)]
pub(in crate::ui) struct FromTemplate;

impl Command for FromTemplate {
    fn key(&self) -> &'static str {
        "from-template"
    }

    fn label(&self) -> &'static str {
        menus::NEW_FROM_TEMPLATE
    }

    fn icon(&self) -> Icon {
        Icon::FilePen
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        let mut shell = acts.shell;
        if let Bar::Open(open) = &mut shell.write().bar {
            open.listing = BarListing::Templates(String::new());
            open.active = 0;
        }
    }
}

/// Lists the templates as [`FromTemplate`] does, to change the one picked.
#[derive(Debug)]
pub(in crate::ui) struct EditTemplate;

impl Command for EditTemplate {
    fn key(&self) -> &'static str {
        "edit-template"
    }

    fn label(&self) -> &'static str {
        menus::EDIT_TEMPLATE
    }

    fn icon(&self) -> Icon {
        Icon::Pen
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        let mut shell = acts.shell;
        if let Bar::Open(open) = &mut shell.write().bar {
            open.listing = BarListing::EditTemplates(String::new());
            open.active = 0;
        }
    }
}

#[derive(Debug)]
pub(in crate::ui) struct ForwardAttached;

impl Command for ForwardAttached {
    fn key(&self) -> &'static str {
        "forward-attached"
    }

    fn label(&self) -> &'static str {
        menus::FORWARD_AS_ATTACHMENT
    }

    fn icon(&self) -> Icon {
        Icon::Forward
    }

    fn needs(&self) -> Needs {
        Needs::Open
    }

    /// The conversation open behind the menu, as Forward's `f` takes it. A refusal (no body yet,
    /// or a message rebuilt from its parts) is said where every other outcome of a command is.
    fn run(&self, acts: Acts) {
        let shell = acts.shell;
        let Some(open) = shell.peek().opened() else {
            return;
        };
        let writes = Writes::On(shell.peek().shown_of(open), Composes::ForwardAttached);
        spawn(async move {
            let client = mail_ui_kit::live::client();
            open_composer(&client, shell, writes).await;
        });
    }
}

/// The open conversation's newest message: answered at its list's address.
#[derive(Debug)]
pub(in crate::ui) struct ReplyList;

impl Command for ReplyList {
    fn key(&self) -> &'static str {
        "reply-list"
    }

    fn label(&self) -> &'static str {
        menus::REPLY_TO_LIST
    }

    fn icon(&self) -> Icon {
        Icon::Group
    }

    fn needs(&self) -> Needs {
        Needs::ListAddress
    }

    fn run(&self, acts: Acts) {
        on_open(acts.shell, |open| {
            crate::reader::reading::compose_on(acts.shell, open, Composes::ReplyList);
        });
    }
}

/// The open conversation's newest message, passed on unchanged.
#[derive(Debug)]
pub(in crate::ui) struct Redirect;

impl Command for Redirect {
    fn key(&self) -> &'static str {
        "redirect"
    }

    fn label(&self) -> &'static str {
        menus::REDIRECT
    }

    fn icon(&self) -> Icon {
        Icon::ArrowUpRight
    }

    fn needs(&self) -> Needs {
        Needs::Open
    }

    /// Its field hangs from the reader's ⋯, as the ⋯'s own Redirect… does.
    fn run(&self, acts: Acts) {
        let mut shell = acts.shell;
        on_open(acts.shell, |open| {
            let on = shell.peek().shown_of(open);
            shell
                .write()
                .toggle_further(mail_ui_kit::view::FurtherMenu {
                    on,
                    further: mail_ui_kit::view::Further::Redirect,
                    opened: mail_ui_kit::view::Opened::Reader,
                });
        });
    }
}

/// The open conversation's newest message, copied into a new message.
#[derive(Debug)]
pub(in crate::ui) struct EditAsNew;

impl Command for EditAsNew {
    fn key(&self) -> &'static str {
        "edit-as-new"
    }

    fn label(&self) -> &'static str {
        menus::EDIT_AS_NEW
    }

    fn icon(&self) -> Icon {
        Icon::FilePen
    }

    fn needs(&self) -> Needs {
        Needs::Open
    }

    fn run(&self, acts: Acts) {
        on_open(acts.shell, |open| {
            crate::reader::reading::compose_on(acts.shell, open, Composes::Again);
        });
    }
}

/// Report the open conversation as phishing, asked about first.
#[derive(Debug)]
pub(in crate::ui) struct ReportPhishing;

impl Command for ReportPhishing {
    fn key(&self) -> &'static str {
        "report-phishing"
    }

    fn label(&self) -> &'static str {
        menus::REPORT_PHISHING
    }

    fn icon(&self) -> Icon {
        Icon::TriangleAlert
    }

    fn needs(&self) -> Needs {
        Needs::Open
    }

    fn run(&self, acts: Acts) {
        let mut shell = acts.shell;
        on_open(acts.shell, |open| shell.write().reporting = Some(open));
        close(acts.shell);
    }
}

/// Take back that the open conversation was reported as phishing.
#[derive(Debug)]
pub(in crate::ui) struct NotPhishing;

impl Command for NotPhishing {
    fn key(&self) -> &'static str {
        "not-phishing"
    }

    fn label(&self) -> &'static str {
        menus::NOT_PHISHING
    }

    fn icon(&self) -> Icon {
        Icon::Check
    }

    fn needs(&self) -> Needs {
        Needs::Reported
    }

    fn run(&self, acts: Acts) {
        on_open(acts.shell, |open| {
            mail_ui_kit::motion::withdraw_phishing(acts.shell, open);
        });
        close(acts.shell);
    }
}

/// Be reminded of the open conversation if nobody answers: its times, under the reader's ⋯.
#[derive(Debug)]
pub(in crate::ui) struct RemindMe;

impl Command for RemindMe {
    fn key(&self) -> &'static str {
        "remind"
    }

    fn label(&self) -> &'static str {
        menus::REMIND
    }

    fn icon(&self) -> Icon {
        Icon::Bell
    }

    fn needs(&self) -> Needs {
        Needs::Unreminded
    }

    fn run(&self, acts: Acts) {
        press_reminder(acts.shell);
    }
}

/// Let the open conversation's reminder go.
#[derive(Debug)]
pub(in crate::ui) struct StopReminding;

impl Command for StopReminding {
    fn key(&self) -> &'static str {
        "stop-reminding"
    }

    fn label(&self) -> &'static str {
        menus::STOP_REMINDING
    }

    fn icon(&self) -> Icon {
        Icon::Bell
    }

    fn needs(&self) -> Needs {
        Needs::Reminded
    }

    fn run(&self, acts: Acts) {
        press_reminder(acts.shell);
    }
}

/// The reader's reminder item pressed on the open conversation: it stops one, or opens the times.
fn press_reminder(shell: Signal<Shell>) {
    on_open(shell, |open| {
        let on = shell.peek().shown_of(open);
        mail_ui_kit::row_act::press(
            shell,
            on,
            mail_ui_kit::row_act::Pressed::Op(mail_domain::OpKind::FollowUp),
            mail_ui_kit::view::Opened::Reader,
        );
    });
}

/// Run the rules over the conversations picked, or the open one.
#[derive(Debug)]
pub(in crate::ui) struct ApplyRules;

impl Command for ApplyRules {
    fn key(&self) -> &'static str {
        "apply-rules"
    }

    fn label(&self) -> &'static str {
        menus::APPLY_RULES
    }

    fn icon(&self) -> Icon {
        Icon::Check
    }

    fn needs(&self) -> Needs {
        Needs::Chosen
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        let shell = acts.shell;
        // Read while the card is up, which holds what was picked.
        let targets = chosen(&shell.peek());
        spawn(async move {
            let client = mail_ui_kit::live::client();
            crate::ui::rules::apply::apply_or_ask(&client, shell, targets).await;
        });
        close(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Print;

impl Command for Print {
    fn key(&self) -> &'static str {
        "print"
    }

    fn label(&self) -> &'static str {
        menus::PRINT_CONVERSATION
    }

    fn icon(&self) -> Icon {
        Icon::Printer
    }

    fn needs(&self) -> Needs {
        Needs::Open
    }

    fn standard(&self) -> Option<StandardAction> {
        Some(StandardAction::Print)
    }

    fn run(&self, acts: Acts) {
        let open = acts.shell.read().opened();
        if let Some(job) = crate::reader::print::job_for(open) {
            crate::reader::print::print(job);
        }
    }
}

#[derive(Debug)]
pub(in crate::ui) struct SyncNow;

impl Command for SyncNow {
    fn key(&self) -> &'static str {
        "sync"
    }

    fn label(&self) -> &'static str {
        menus::SYNC_NOW
    }

    fn icon(&self) -> Icon {
        Icon::Refresh
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        mail_ui_kit::fetching::sync_now(&acts.shell.read());
        close(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct EmptyTrash;

impl Command for EmptyTrash {
    fn key(&self) -> &'static str {
        "empty-trash"
    }

    fn label(&self) -> &'static str {
        menus::EMPTY_TRASH
    }

    fn icon(&self) -> Icon {
        Icon::Command
    }

    fn needs(&self) -> Needs {
        Needs::Mail(Bin::Trash)
    }

    fn run(&self, acts: Acts) {
        empty(acts, Bin::Trash);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct EmptySpam;

impl Command for EmptySpam {
    fn key(&self) -> &'static str {
        "empty-spam"
    }

    fn label(&self) -> &'static str {
        menus::EMPTY_SPAM
    }

    fn icon(&self) -> Icon {
        Icon::Command
    }

    fn needs(&self) -> Needs {
        Needs::Mail(Bin::Spam)
    }

    fn run(&self, acts: Acts) {
        empty(acts, Bin::Spam);
    }
}

/// Forget all of History, once asked.
#[derive(Debug)]
pub(in crate::ui) struct ClearHistory;

impl Command for ClearHistory {
    fn key(&self) -> &'static str {
        "clear-history"
    }

    fn label(&self) -> &'static str {
        menus::CLEAR_HISTORY
    }

    fn icon(&self) -> Icon {
        Icon::RotateLeft
    }

    fn run(&self, acts: Acts) {
        mail_ui_kit::history::ask_clear(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct TidyUp;

impl Command for TidyUp {
    fn key(&self) -> &'static str {
        "tidy-up"
    }

    fn label(&self) -> &'static str {
        menus::TIDY_UP
    }

    fn icon(&self) -> Icon {
        Icon::Archive
    }

    fn run(&self, acts: Acts) {
        crate::ui::tidy::open(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Sidebar;

impl Command for Sidebar {
    fn key(&self) -> &'static str {
        "sidebar"
    }

    fn label(&self) -> &'static str {
        menus::HIDE_SIDEBAR
    }

    fn icon(&self) -> Icon {
        Icon::PanelLeft
    }

    fn standard(&self) -> Option<StandardAction> {
        Some(StandardAction::ToggleSidebar)
    }

    fn closes_first(&self) -> bool {
        false
    }

    fn run(&self, acts: Acts) {
        acts.side.toggle();
        close(acts.shell);
    }
}

/// Organise by Conversation, turned for the place shown: a menu bar's View menu has it.
#[derive(Debug)]
pub(in crate::ui) struct Conversations;

impl Command for Conversations {
    fn key(&self) -> &'static str {
        "conversations"
    }

    fn label(&self) -> &'static str {
        menus::ORGANISE_BY_CONVERSATION
    }

    fn icon(&self) -> Icon {
        Icon::ListTree
    }

    fn needs(&self) -> Needs {
        Needs::Organised
    }

    fn run(&self, acts: Acts) {
        crate::ui::organise::turn(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct AddAccount;

impl Command for AddAccount {
    fn key(&self) -> &'static str {
        "add-account"
    }

    fn label(&self) -> &'static str {
        menus::ADD_ACCOUNT
    }

    fn icon(&self) -> Icon {
        Icon::Plus
    }

    fn run(&self, _acts: Acts) {
        crate::ui::add_account::open_here();
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Import;

impl Command for Import {
    fn key(&self) -> &'static str {
        "import"
    }

    fn label(&self) -> &'static str {
        menus::IMPORT_MAIL
    }

    fn icon(&self) -> Icon {
        Icon::Plus
    }

    fn run(&self, acts: Acts) {
        mail_ui_kit::files::open_import(acts.shell);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Export;

impl Command for Export {
    fn key(&self) -> &'static str {
        "export"
    }

    fn label(&self) -> &'static str {
        menus::EXPORT_MAIL
    }

    fn icon(&self) -> Icon {
        Icon::Forward
    }

    /// The panel is closed first: the sheet opens on the search the window is showing, not on
    /// what was typed into this menu.
    fn run(&self, acts: Acts) {
        mail_ui_kit::files::open_export(acts.shell);
    }
}

/// Settings › Contacts, the book itself: it has no page of its own.
#[derive(Debug)]
pub(in crate::ui) struct OpenContacts;

impl Command for OpenContacts {
    fn key(&self) -> &'static str {
        "contacts"
    }

    fn label(&self) -> &'static str {
        menus::OPEN_CONTACTS
    }

    fn icon(&self) -> Icon {
        Icon::Group
    }

    fn run(&self, _acts: Acts) {
        mail_ui_kit::settings_at::open_at(mail_ui_kit::view::PageId::CONTACTS);
    }
}

/// Contacts in as vCard.
#[derive(Debug)]
pub(in crate::ui) struct ImportContacts;

impl Command for ImportContacts {
    fn key(&self) -> &'static str {
        "import-contacts"
    }

    fn label(&self) -> &'static str {
        menus::IMPORT_CONTACTS
    }

    fn icon(&self) -> Icon {
        Icon::Download
    }

    fn run(&self, _acts: Acts) {
        crate::ui::contacts::import_cards();
    }
}

/// Contacts out as vCard.
#[derive(Debug)]
pub(in crate::ui) struct ExportContacts;

impl Command for ExportContacts {
    fn key(&self) -> &'static str {
        "export-contacts"
    }

    fn label(&self) -> &'static str {
        menus::EXPORT_CONTACTS
    }

    fn icon(&self) -> Icon {
        Icon::Upload
    }

    fn run(&self, _acts: Acts) {
        crate::ui::contacts::export_cards();
    }
}

#[derive(Debug)]
pub(in crate::ui) struct NewView;

impl Command for NewView {
    fn key(&self) -> &'static str {
        "new-view"
    }

    fn label(&self) -> &'static str {
        menus::NEW_VIEW
    }

    fn icon(&self) -> Icon {
        Icon::Search
    }

    /// The panel is closed first, like Export's: the view starts from the search the window
    /// shows.
    fn run(&self, acts: Acts) {
        let search = acts.shell.peek().search.clone();
        crate::ui::views::open_new(acts.shell, &search);
    }
}

/// Settings on its Profiles page. The sidebar's menu offers it where there are several.
#[derive(Debug)]
pub(in crate::ui) struct Profiles;

impl Command for Profiles {
    fn key(&self) -> &'static str {
        "profiles"
    }

    fn label(&self) -> &'static str {
        menus::PROFILES
    }

    fn icon(&self) -> Icon {
        Icon::Window
    }

    fn run(&self, _acts: Acts) {
        mail_ui_kit::settings_at::open_at(mail_ui_kit::view::PageId::PROFILES);
    }
}

#[derive(Debug)]
pub(in crate::ui) struct Settings;

impl Command for Settings {
    fn key(&self) -> &'static str {
        "settings"
    }

    fn label(&self) -> &'static str {
        menus::SETTINGS
    }

    fn icon(&self) -> Icon {
        Icon::Settings
    }

    fn run(&self, _acts: Acts) {
        mail_ui_kit::settings_at::open();
    }
}

/// The sheet of every keyboard shortcut.
#[derive(Debug)]
pub(in crate::ui) struct KeyboardShortcuts;

impl Command for KeyboardShortcuts {
    fn key(&self) -> &'static str {
        "keyboard-shortcuts"
    }

    fn label(&self) -> &'static str {
        menus::KEYBOARD_SHORTCUTS
    }

    fn icon(&self) -> Icon {
        Icon::Keyboard
    }

    fn run(&self, acts: Acts) {
        crate::ui::help::open_shortcuts(acts.shell);
    }
}

/// What a problem report would share, shown before anything is done with it.
#[derive(Debug)]
pub(in crate::ui) struct ReportProblem;

impl Command for ReportProblem {
    fn key(&self) -> &'static str {
        "report-problem"
    }

    fn label(&self) -> &'static str {
        menus::REPORT_PROBLEM
    }

    fn icon(&self) -> Icon {
        Icon::Info
    }

    fn run(&self, acts: Acts) {
        crate::ui::help::open_report(acts.shell);
    }
}
