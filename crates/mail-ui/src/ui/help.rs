//! Help inside the app: the Keyboard Shortcuts sheet, and Report a Problem, which shows exactly
//! the text that would be shared before anything is done with it. mailo sends nothing: the text
//! is copied, and the project's new-issue page is opened empty.

use crate::ui::launch::ReportSource;
use crate::ui::style::css;
use dioxus::prelude::*;
use mail_ui_kit::common::in_card;
use mail_ui_kit::press::{SheetClose, on_primary};
use mail_ui_kit::shortcuts::{self, Group};
use mail_ui_kit::view::{HelpSheet, Shell};
use mail_ui_model::copy;
use ui_components::components::content::label::{Label, LabelRole, LabelStyle};
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_focus::FieldFocus;
use ui_components::components::overlays::sheet_attach::Attach;
use ui_components::prelude::*;

/// Where a problem is filed: a new issue of the project's, with nothing filled in.
const NEW_ISSUE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/issues/new");

/// Open the sheet of keyboard shortcuts.
pub(in crate::ui) fn open_shortcuts(mut shell: Signal<Shell>) {
    shell.write().help = Some(HelpSheet::Shortcuts(String::new()));
}

/// Open Report a Problem.
pub(in crate::ui) fn open_report(mut shell: Signal<Shell>) {
    shell.write().help = Some(HelpSheet::Report);
}

/// Close whichever is up.
pub(in crate::ui) fn close(mut shell: Signal<Shell>) {
    shell.write().help = None;
}

/// The sheet `shell` asks for, over the window.
#[component]
pub(in crate::ui) fn HelpSheets(shell: Signal<Shell>) -> Element {
    let Some(sheet) = shell.read().help.clone() else {
        return rsx! {};
    };
    let title = match sheet {
        HelpSheet::Shortcuts(_) => copy::titles::KEYBOARD_SHORTCUTS,
        HelpSheet::Report => copy::titles::REPORT_PROBLEM,
    };
    rsx! {
        Sheet {
            label: title,
            attach: Attach::Window,
            common: in_card(),
            onclose: move |()| close(shell),
            div { class: mail_ui_kit::style::text_sheet,
                Label { text: title, style: LabelStyle::Title }
                match sheet {
                    HelpSheet::Shortcuts(typed) => rsx! { Shortcuts { shell, typed } },
                    HelpSheet::Report => rsx! { Report { shell } },
                }
            }
        }
    }
}

/// Every shortcut by group, narrowed by what is typed in the field over them.
#[component]
fn Shortcuts(shell: Signal<Shell>, typed: String) -> Element {
    let keys = use_keys();
    let platform = keys.platform();
    let map = shell.read().keymap.clone();
    let all = keys.with_keymap(|chords| shortcuts::groups(&map, chords, platform));
    let groups: Vec<Group> = shortcuts::narrowed(all, &typed);
    rsx! {
        div { class: mail_ui_kit::style::on_page,
        TextField {
            label: copy::aria::FILTER_SHORTCUTS.to_owned(),
            value: typed.clone(),
            placeholder: copy::aria::FILTER_SHORTCUTS.to_owned(),
            kind: FieldKind::Search,
            focus: FieldFocus::OnMount,
            oninput: move |typed: String| {
                let mut shell = shell;
                shell.write().help = Some(HelpSheet::Shortcuts(typed));
            },
            onkey: {
                let typed = typed.clone();
                move |event: KeyboardEvent| {
                    mail_ui_kit::escape::clear_on_escape(&event, &typed, || {
                        let mut shell = shell;
                        shell.write().help = Some(HelpSheet::Shortcuts(String::new()));
                    });
                }
            },
        }
        }
        div { class: css::help_scroll,
            if groups.is_empty() {
                EmptyState { title: copy::help::NO_SHORTCUT_MATCHES }
            }
            Form {
                for group in groups {
                    FormSection {
                        key: "{group.title}",
                        title: Some(group.title.to_owned()),
                        for row in group.rows {
                            FieldRow {
                                key: "{row.name}",
                                label: row.name,
                                Label { text: row.keys.join(", "), role: LabelRole::Secondary }
                            }
                        }
                    }
                }
            }
        }
        div { class: mail_ui_kit::style::sheet_actions,
            SheetClose { label: copy::controls::DONE, on_close: move |()| close(shell) }
        }
    }
}

/// The report's text, and what can be done with it.
#[component]
fn Report(shell: Signal<Shell>) -> Element {
    let source = use_hook(try_consume_context::<ReportSource>);
    let every = mail_ui_kit::live::use_live(|| mail_core::client::query::Accounts);
    // Written once, when the accounts are in, so what is copied is what was read on screen
    // however much is logged meanwhile.
    let mut written = use_signal(|| None::<String>);
    use_effect({
        let source = source.clone();
        move || {
            if written.peek().is_some() {
                return;
            }
            let every = every.read();
            let Some(accounts) = every.value() else {
                return;
            };
            let version = source
                .as_ref()
                .map_or(env!("CARGO_PKG_VERSION"), |source| source.version);
            let log = source.as_ref().map(ReportSource::lines).unwrap_or_default(); // a window given no log has none to show
            written.set(Some(mail_ui_model::report::text(
                version,
                &mail_os::system::described(),
                accounts.iter().map(|account| &account.plan.incoming),
                &log,
            )));
        }
    });
    let text = written.read().clone();
    rsx! {
        Label {
            text: copy::help::REPORT_EXPLAINED,
            role: LabelRole::Secondary,
            style: LabelStyle::Footnote,
        }
        match text.clone() {
            Some(text) => rsx! {
                div {
                    class: css::report_text,
                    role: "document",
                    "aria-label": copy::aria::REPORT_TEXT,
                    "{text}"
                }
            },
            None => rsx! {
                mail_ui_kit::pending::Pending { label: copy::status::LOADING.to_owned() }
            },
        }
        div { class: mail_ui_kit::style::sheet_actions,
            if let Some(text) = text {
                Button {
                    label: copy::menus::COPY,
                    onclick: on_primary(move || mail_ui_kit::host::Host::copy(&text)),
                }
                Button {
                    label: copy::controls::OPEN_ISSUE_PAGE,
                    onclick: on_primary(move || {
                        if let Some(source) = &source
                            && let Err(why) = source.browse.open(NEW_ISSUE) {
                                log::warn!("no browser opened the new issue page: {why}");
                                mail_ui_kit::motion::tell(
                                    mail_ui_model::copy::toasts::LINK_NOT_OPENED.to_owned(),
                                    mail_ui_kit::motion::Follow::Nothing,
                                );
                        }
                    }),
                }
            }
            SheetClose { label: copy::controls::DONE, on_close: move |()| close(shell) }
        }
    }
}
