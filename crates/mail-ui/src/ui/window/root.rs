//! The root of a conversation's own window: the reader, and what it needs to act.
//!
//! the UI kit gives this VirtualDom the same root contexts as the first window: the client, the look,
//! the Spaces, the directories and the frames' network. Everything a window keeps for itself is
//! made here again: its `Shell` (so its consent, its find and its undo are its own), its hover
//! and motion state, its toast host and a composer desk for a reply.

use super::note::left;
use crate::compose::composer::{self, SendPill};
use crate::reader::reading::{ReaderIn, reading_column};
use crate::ui::style::STYLE;
use crate::ui::style::css;
use crate::ui::window_core::{use_window_core, use_window_desk};
use dioxus::prelude::*;
use keymap::StandardAction;
use mail_domain::*;
use mail_ui_kit::actions::{self, Heard};
use mail_ui_kit::frame::Frame;
use mail_ui_kit::intent::{Intent, Scope, intent, on_thread};
use mail_ui_kit::space::Spaces;
use mail_ui_kit::view::{Shell, Shortcut};
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;

/// The conversation a window shows, as a root context: how a test's harness, which renders a
/// root without props, names it ([`message_root`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageOpen(pub ThreadId);

/// The window as the UI kit opens it: the settings watched as the first window's root watches them,
/// then [`MessageShell`].
#[component]
pub(super) fn MessageWindow(thread: ThreadId) -> Element {
    mail_ui_kit::prefs::use_window_settings();
    rsx! { MessageShell { thread } }
}

/// The window as a test drives it: [`MessageShell`] on the conversation its [`MessageOpen`]
/// context names, without the watch on the settings directory.
pub fn message_root() -> Element {
    let MessageOpen(thread) = consume_context::<MessageOpen>();
    rsx! { MessageShell { thread } }
}

/// One conversation's reader, in a window of its own.
#[component]
pub(in crate::ui) fn MessageShell(thread: ThreadId) -> Element {
    // The provider icons, as the first window holds them.
    let loaded =
        try_consume_context::<mail_core::client::provider::icon::Loaded>().unwrap_or_default();
    let icons = use_signal(|| loaded);
    use_context_provider(|| icons);
    mail_ui_kit::provider_chip::use_fetch_missing(icons);
    mail_ui_kit::host::use_window_host();
    // "Open in new window" from here opens through the UI kit too, unless a test gave a recorder.
    super::use_windows();
    // The settings its root watches (brand logos, spelling, server search), or, drawn by a test,
    // read from its config directory.
    let _ = mail_ui_kit::prefs::use_prefs(
        try_consume_context::<mail_ui_kit::appearance::WindowDirs>().as_ref(),
    );
    // The window's keymap, with mailo's actions in it: this window is its own root.
    let core = use_window_core();
    let keys = core.keys;
    // The conversation and the labels, as the client keeps them read: the window reads no store.
    let every = mail_ui_kit::live::use_live(|| mail_core::client::query::Accounts);
    let read = mail_ui_kit::live::use_live(move || mail_core::client::query::Conversation(thread));
    let mut shell = use_signal(|| {
        let mut shell = Shell {
            keymap: try_consume_context::<mail_ui_kit::appearance::WindowDirs>()
                .map(|dirs| mail_ui_kit::keymap::load(&dirs.config))
                .unwrap_or_default(),
            labels: every
                .peek()
                .value()
                .map(|accounts| crate::ui::sidebar::known_labels(accounts))
                .unwrap_or_default(),
            label_accounts: every
                .peek()
                .value()
                .map(|accounts| crate::ui::sidebar::label_accounts(accounts))
                .unwrap_or_default(),
            ..Shell::default()
        };
        // Opened as a click opens it: nothing consented to, nothing found.
        shell.open(thread);
        shell
    });
    // The labels, whose each is, and the VIPs, as the client reads them again.
    let vips = mail_ui_kit::live::use_live(|| mail_core::client::query::VipList);
    use_effect(move || {
        if let Some(accounts) = every.read().value() {
            let labels = crate::ui::sidebar::known_labels(accounts);
            let label_accounts = crate::ui::sidebar::label_accounts(accounts);
            if shell.peek().labels != labels || shell.peek().label_accounts != label_accounts {
                let mut write = shell.write();
                write.labels = labels;
                write.label_accounts = label_accounts;
            }
        }
        if let Some(vips) = vips.read().value()
            && shell.peek().vips != **vips
        {
            shell.write().vips = vips.as_ref().clone();
        }
    });
    // The accounts the From row can send from, read again when one comes or goes.
    let sending = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        async move { client.compose().sending_accounts().await }
    });
    use_effect(move || {
        if let Some(accounts) = sending.read().clone()
            && shell.peek().accounts != accounts
        {
            shell.write().accounts = accounts;
        }
    });
    // The Spaces, read and never written: the first window owns the file.
    let spaces = use_signal(|| {
        try_consume_context::<mail_ui_kit::appearance::WindowDirs>()
            .map(|dirs| mail_ui_kit::space::load(&dirs))
            .or_else(try_consume_context::<Spaces>)
            .unwrap_or_else(|| mail_ui_kit::space::first_run(&[]))
    });
    // A reply's desk. Handed no directories, so nothing here writes Today or the settings,
    // which are the first window's.
    let today = use_signal(mail_ui_kit::today::Today::default);
    let desk = use_window_desk(core, shell, spaces, None, today, None);
    // Drawn again whenever the client reads the conversation again, here or from another window.
    let summary = conversation_of(&read.read(), thread);
    // Where the conversation was when the window opened, for [`left`]: where it was when the
    // client first had it.
    let opened = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<MailboxSet>)));
    if opened.get().is_none() {
        opened.set(summary.as_ref().map(|summary| summary.mailboxes));
    }
    let note = summary
        .as_ref()
        .and_then(|summary| left(opened.get()?, summary.mailboxes));

    // The search card, which ⌘F brings up over this conversation to find in it. There is no list
    // here, so the card is only ever the find.
    let pages = use_signal(|| 1_u32);
    let side = mail_ui_kit::side::use_side(true);

    let on_key = move |event: Event<KeyboardData>| {
        // A key pressed while an input method composes is the input method's.
        if event.is_composing() {
            return;
        }
        let key = event.key().to_string();
        if shell.read().preview().is_some() {
            crate::reader::reading::peek_key(shell, keys, &event);
            return;
        }
        // Escape clears the marks of a find first, as in the first window.
        if key == "Escape" && shell.peek().marks_showing() {
            let mut shell = shell;
            shell.write().clear_find();
            return;
        }
        if shell.read().raw().is_some() {
            if key == "Escape" {
                crate::reader::reading::close_raw(shell);
            }
            return;
        }
        let typing = shell.read().composing.is_some();
        let heard = actions::heard(keys, &event, typing);
        let intent = intent(heard, Scope::Window);
        if mail_ui_kit::motion::key(
            &key,
            heard == Some(Heard::Standard(StandardAction::Undo)),
            typing,
            shell,
        ) {
            return;
        }
        match intent {
            Some(Intent::Print) => {
                if let Some(job) = crate::reader::print::job_for(Some(thread)) {
                    crate::reader::print::print(job);
                }
                return;
            }
            Some(Intent::Find) => {
                let _ = mail_ui_kit::summon::summon_message(shell);
                return;
            }
            Some(Intent::FindStep(step)) => {
                let mut shell = shell;
                shell.write().step_find(step);
                return;
            }
            _ => {}
        }
        match intent {
            Some(Intent::Zoom(step)) => {
                crate::reader::reading::zoom(step);
                return;
            }
            Some(Intent::Raw(raw)) => {
                crate::reader::reading::ask_raw(shell, thread, raw);
                return;
            }
            _ => {}
        }
        // The mail keys and Esc; a chord of the main window's (search, Spaces) is not this one's.
        let Some(Intent::Mail(action)) = intent else {
            return;
        };
        let client = mail_ui_kit::live::client();
        match action {
            Shortcut::Back => {
                if shell.read().composing.is_some() {
                    composer::park_current(desk, shell);
                }
            }
            Shortcut::TogglePin | Shortcut::Reply | Shortcut::ReplyAll | Shortcut::Forward => {
                on_thread(&client, shell, thread, action);
            }
            Shortcut::ToggleMute => {
                spawn(async move {
                    mail_ui_kit::picks::mute_all(&client, shell, &[thread]).await;
                });
            }
            _ => {
                // The same gesture the first window's keys make, over the one conversation
                // there is: one undo, one toast.
                let listed: Vec<ThreadSummary> =
                    conversation_of(&read.peek(), thread).into_iter().collect();
                spawn(async move {
                    mail_ui_kit::picks::act_on_picked(&client, shell, action, &listed).await;
                });
            }
        }
    };

    // While a message is written, the pill and the toast stand above its action row.
    let writing = if shell.read().composing.is_some() {
        crate::compose::css::writing
    } else {
        ""
    };
    rsx! {
        Frame { spaces,
            style { {*STYLE} }
            div { class: "{css::app} {css::message_window} {writing}",
                tabindex: "-1",
                onmounted: mail_ui_kit::host::Host::app_mounted,
                onkeydown: on_key,
                if shell.read().link_question.is_some() {
                    mail_ui_kit::original::LinkAlert { shell }
                }
                if shell.read().reporting.is_some() {
                    mail_ui_kit::phishing::ReportAlert { shell }
                }
                if shell.read().preview().is_some() {
                    crate::reader::reading::PeekView { shell }
                }
                if shell.read().raw().is_some() {
                    crate::reader::reading::RawSheet { shell }
                }
                div { class: css::card,
                    section { class: crate::reader::css::reader,
                        if let Some(note) = note {
                            InlineBanner { severity: Severity::Info, text: note }
                        }
                        {reading_column(Some(thread), shell, ReaderIn::Window, composer::beside(shell))}
                        mail_ui_kit::hover::LinkPill {}
                    }
                    SendPill { shell }
                }
                crate::ui::command::Spotlight { shell, pages, side, spaces }
                mail_ui_kit::motion::Toast { shell }
            }
        }
    }
}

/// The summary of `thread` as the client has it read, when it has it.
fn conversation_of(
    read: &mail_core::client::Snapshot<Option<mail_core::client::query::Messages>>,
    thread: ThreadId,
) -> Option<ThreadSummary> {
    match read {
        mail_core::client::Snapshot::Ready { value, .. } => value
            .as_ref()
            .as_ref()
            .filter(|loaded| loaded.summary.id == thread)
            .map(|loaded| loaded.summary.clone()),
        _ => None,
    }
}
