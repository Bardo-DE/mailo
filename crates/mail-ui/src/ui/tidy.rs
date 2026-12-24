//! Tidy Up…: archive the read conversations the Inbox has kept longer than an age chosen.
//!
//! Opened from the sidebar's menu or ⌘K. The sheet lists what its button archives, in the Space shown:
//! read, in the Inbox, and last written to before the age chosen, which a pop-up picks. A
//! conversation someone marked to keep in view is left be: starred, pinned, snoozed, or waiting on
//! a reply. What the sheet lists is what its button archives ([`candidates`] is both), as one
//! gesture with one undo.

use crate::ui::style::css;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::*;
use mail_logic::when::HourCycle;
use mail_ui_kit::common::in_card;
use mail_ui_kit::press::{SheetClose, available, on_primary};
use mail_ui_kit::view::{Age, Shell};
use mail_ui_model::copy;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};
use ui_components::components::content::label::{Label, LabelStyle};
use ui_components::components::controls::button_model::Answers;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::lists::list::model::ListStyle;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::components::overlays::sheet_attach::Attach;
use ui_components::prelude::*;

/// How many conversations one page of the search reads.
const PAGE: u32 = 500;
/// How many of the conversations the sheet names; the count says the rest.
const SHOWN: usize = 5;

/// The conversations Tidy Up archives, newest first: read, in the Inbox of the accounts `scope`
/// names (`None` is every account), last written to more than `age` before `now`, and neither
/// starred, pinned, snoozed nor waiting on a reply.
pub(in crate::ui) async fn candidates(
    client: &Client,
    scope: Option<Filter>,
    age: Age,
    now: jiff::Timestamp,
) -> Vec<ThreadSummary> {
    let filter = Filter::And(vec![
        mail_logic::mailbox_filter::for_role(MailboxRole::Inbox),
        Filter::Read(ReadState::Read),
        Filter::Not(Box::new(Filter::Starred(Star::Starred))),
        Filter::Not(Box::new(Filter::Pinned)),
        Filter::Not(Box::new(Filter::Snoozed)),
        Filter::Date(DateRange {
            from: None,
            to: Some(now - age.span()),
        }),
    ]);
    let mut query = Query {
        filter: mail_core::client::conversation::scoped(scope, filter),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: PAGE,
        },
    };
    let mut found = Vec::new();
    while let Ok(page) = client.stored().threads(&query, now).await {
        let last = page.items.is_empty();
        found.extend(
            page.items
                .into_iter()
                .filter(|summary| summary.follow_up == FollowUp::Inactive),
        );
        match page.next {
            Some(next) if !last => query.page.after = Some(next),
            _ => break,
        }
    }
    found
}

/// Open the sheet, at the age it starts from.
pub(in crate::ui) fn open(mut shell: Signal<Shell>) {
    shell.write().tidying = Some(Age::default());
}

/// Close the sheet, archiving nothing, and give the keyboard back to the window.
pub(in crate::ui) fn close(mut shell: Signal<Shell>) {
    shell.write().tidying = None;
    mail_ui_kit::host::Host::focus_app();
}

/// The sheet's button: archive what it listed, as one gesture, then close.
async fn run(shell: Signal<Shell>, threads: &[ThreadId]) {
    let client = mail_ui_kit::live::client();
    close(shell);
    mail_ui_kit::motion::act_kind_all(&client, shell, threads, OpKind::Archive).await;
}

/// One conversation Tidy Up would archive, drawn as a row like the app's other lists: the
/// sender's face, the subject, who sent it, and when.
fn row(summary: &ThreadSummary, now: jiff::Timestamp, clock: HourCycle) -> ListItem<String> {
    let subject = mail_domain::subject_or_none(&summary.subject).into_owned();
    let face = AvatarFace {
        initial: summary
            .from
            .as_ref()
            .and_then(|from| from.shown().chars().next())
            .map_or('?', |c| c.to_ascii_uppercase()),
        size: AvatarSize::Size28,
        tone: summary.from.as_ref().map_or(AvatarTone::Stack, |from| {
            AvatarTone::Person(person_hue(&from.email))
        }),
        shape: AvatarShape::Round,
    };
    ListItem::row(
        summary.id.to_string(),
        subject.clone(),
        rsx! {
            Row {
                leading: RowLeading::Avatar(face),
                title: subject,
                detail: Some(TextLine::from(mail_ui_kit::text::sender(summary))),
                accessory: Accessory::Text(mail_logic::when::listed(summary.last_date, now, &jiff::tz::TimeZone::system(), clock)),
                size: RowSize::Settings,
            }
        },
    )
}

/// The sheet, over the window while it is open: the age in a form row, then what the button
/// archives as a grouped list, laid out as a Settings page is.
#[component]
pub(in crate::ui) fn TidySheet(shell: Signal<Shell>) -> Element {
    // What the sheet lists, read off the frame: it pages through every old
    // conversation. Read again when the age, the Space, an archive or a sync changes it, and the
    // last list stays until the next is in.
    let listed = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::THREADS);
        let age = shell.read().tidying;
        let scope = shell.read().account_filter();
        let client = mail_ui_kit::live::client();
        let now = mail_ui_kit::clock::now();
        async move {
            let age = age?;
            Some(candidates(&client, scope, age, now).await)
        }
    });
    let Some(age) = shell.read().tidying else {
        return rsx! {};
    };
    let now = mail_ui_kit::clock::now();
    let clock = mail_ui_kit::clock::hours();
    // Not known until the first read is in: neither "nothing to archive" nor a count to press.
    let known = listed.read().clone().flatten();
    let reading = known.is_none();
    let found = known.unwrap_or_default();
    let ids: Vec<ThreadId> = found.iter().map(|summary| summary.id).collect();
    let count = found.len();
    let ages: Vec<MenuItem<Age>> = Age::ALL
        .iter()
        .map(|one| MenuItem::new(*one, one.label()))
        .collect();
    let mut rows: Vec<ListItem<String>> = found
        .iter()
        .take(SHOWN)
        .map(|one| row(one, now, clock))
        .collect();
    if count > SHOWN {
        let more = copy::confirm::tidy_more(count - SHOWN);
        rows.push(ListItem::row(
            "more".to_owned(),
            more.clone(),
            rsx! { Row { title: more, size: RowSize::Settings } },
        ));
    }
    rsx! {
        Sheet {
            label: copy::titles::TIDY_UP,
            attach: Attach::Window,
            common: in_card(),
            onclose: move |()| close(shell),
            div { class: css::tidy_sheet,
                div { class: css::tidy_title,
                    Label { text: copy::titles::TIDY_UP, style: LabelStyle::Title }
                }
                Form {
                    FormSection {
                        FieldRow { label: copy::fields::OLDER_THAN,
                            PopUpButton::<Age> {
                                items: ages,
                                value: Some(age),
                                common: Common { aria_label: Some(copy::fields::OLDER_THAN.to_owned()), ..Common::default() },
                                onpick: move |one: Age| {
                                    let mut shell = shell;
                                    shell.write().tidying = Some(one);
                                },
                            }
                        }
                    }
                    if reading {
                    } else if count == 0 {
                        EmptyState { title: copy::confirm::TIDY_NOTHING }
                    } else {
                        FormSection {
                            title: Some(copy::headers::TO_ARCHIVE.to_owned()),
                            footer: Some(copy::confirm::TIDY_SKIPS.to_owned()),
                            List::<String> { label: copy::headers::TO_ARCHIVE, items: rows, style: ListStyle::Grouped }
                        }
                    }
                }
                div { class: css::sheet_actions,
                    SheetClose { label: copy::controls::CANCEL, on_close: move |()| close(shell) }
                    Button {
                        answers: Answers::Return,
                        label: copy::controls::archive_count(count),
                        availability: available(count > 0),
                        common: mail_ui_kit::common::tagged("answer", "archive"),
                        onclick: on_primary(move || {
                            let ids = ids.clone();
                            // The sheet closes as it starts, and a task of the sheet's would end with it.
                            dioxus::dioxus_core::spawn_forever(async move { run(shell, &ids).await });
                        }),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
