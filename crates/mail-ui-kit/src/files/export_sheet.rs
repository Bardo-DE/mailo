//! The Export sheet: which messages, how many, in which format, to where, and the run.

use crate::style::css;
use ui_components::components::controls::button_model::Answers;
use ui_components::components::controls::segmented::Tracking;
use ui_components::components::fields::field_row::{FieldGroup, FieldRow, RowLayout};
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;

use crate::common::in_card;
use dioxus::prelude::*;
use mail_ui_model::copy;

use super::work::{self, Counted};
use super::{Phase, Report, Sandbox, outdated, run};
use crate::common::classed;
use crate::debounce::use_debounced;
use crate::pick::{Ask, choose};
use crate::press::{SheetClose, available, on_primary};
use crate::view::{FileSheet, Shell};
use mail_core::client::export::{Target, What, usual};
use mail_core::client::formats::{Writer, writers};

/// The query the sheet's field holds.
fn typed(shell: &Shell) -> String {
    match &shell.files {
        Some(FileSheet::Export { query, .. }) => query.clone(),
        _ => String::new(),
    }
}

/// What the sheet exports: the place it was opened over, else what its field holds.
fn exported(shell: &Shell) -> What {
    match &shell.files {
        Some(FileSheet::Export {
            place: Some(listed),
            ..
        }) => What::Listed(listed.clone()),
        _ => What::Words(typed(shell)),
    }
}

/// Where the export goes: the suggestion, until a path is typed or chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Suggested,
    Typed(String),
}

/// The sheet. Mounted while `shell.files` is an export.
#[component]
pub(super) fn ExportSheet(shell: Signal<Shell>) -> Element {
    let query = typed(&shell.read());
    let debounced = use_debounced(shell, typed);
    // `None` while the count for the settled text is being worked out.
    let mut counted = use_signal(|| None::<Counted>);
    let _count = use_resource(move || {
        let settled = debounced.settled.read().clone();
        let (scope, what) = {
            let shell = shell.peek();
            (shell.listed_scope(), exported(&shell))
        };
        let client = crate::live::client();
        async move {
            counted.set(None);
            let done = work::counted(&client, &scope, &what, jiff::Timestamp::now()).await;
            if debounced.is_latest(settled.generation) {
                counted.set(Some(done));
            }
        }
    });
    let mut format = use_signal(usual);
    let mut place = use_signal(|| Place::Suggested);
    let sandbox = use_hook(|| try_consume_context::<Sandbox>().or_else(Sandbox::here));
    let phase = use_signal(|| Phase::Ready);
    let settled = debounced.settled.read().text.clone();
    let target_path = match place() {
        Place::Typed(path) => path,
        Place::Suggested => work::suggested(&super::save_dir(), &settled, format())
            .display()
            .to_string(),
    };
    let (validity, count_words, count) = match counted() {
        None => (Validity::Valid, String::new(), None),
        Some(Counted::Blank) => (Validity::Valid, String::new(), None),
        Some(Counted::Some(0)) => (refusal("Nothing matches."), String::new(), None),
        Some(Counted::Some(n)) => (Validity::Valid, work::messages(n), Some(n)),
        Some(Counted::Refused(why)) => (refusal(&why), String::new(), None),
    };
    let counting = counted().is_none();
    let busy = phase.read().running();
    // Said of a path to a folder the sandbox does not share: it would be written and then lost.
    let lost = !target_path.trim().is_empty()
        && sandbox
            .as_ref()
            .is_some_and(|sandbox| !sandbox.keeps(&work::expand_here(&target_path)));
    let can_run = count.is_some() && !busy && !lost && !target_path.trim().is_empty();
    let formats: Vec<Choice<Writer>> = writers().map(|one| Choice::new(one, one.label())).collect();
    let start = {
        let target_path = target_path.clone();
        move |(): ()| {
            let (scope, what) = {
                let shell = shell.peek();
                (shell.listed_scope(), exported(&shell))
            };
            let target = Target::new(format(), work::expand_here(&target_path));
            let of = count.unwrap_or(0);
            let client = crate::live::client();
            run(
                phase,
                of,
                move |report| async move {
                    work::export_now(
                        &client,
                        &scope,
                        &what,
                        &target,
                        jiff::Timestamp::now(),
                        move |done| report(done.written),
                    )
                    .await
                    .map(|(_, said)| said)
                },
                // The name just used is taken now; the next suggestion is a fresh one.
                move || place.set(Place::Suggested),
            );
        }
    };
    // Return anywhere no control took it is Export, while the button is.
    let on_return = (can_run && !busy).then(|| {
        let start = start.clone();
        EventHandler::new(move |()| start(()))
    });
    rsx! {
        Sheet {
            on_return,
            common: in_card(),
            label: "Export mail".to_owned(),
            onclose: move |()| super::close(shell),
            div { class: css::sheet_form,
                FieldGroup {
                    FieldRow {
                        label: "Which",
                        help: (!count_words.is_empty()).then(|| count_words.into()),
                        layout: RowLayout::Form,
                        TextField {
                            label: "Which messages".to_owned(),
                            value: query,
                            placeholder: "inbox, all, from:dana".to_owned(),
                            validity,
                            focus: FieldFocus::OnMount,
                            oninput: move |value: String| {
                                outdated(phase);
                                shell.write().files = Some(FileSheet::Export {
                                    query: value,
                                    place: None,
                                });
                            },
                        }
                        if counting {
                            crate::pending::Pending { label: "Counting…".to_owned() }
                        }
                    }
                    FieldRow {
                        label: "As",
                        layout: RowLayout::Form,
                        SegmentedControl::<Writer> {
                            label: "Format".to_owned(),
                            choices: formats,
                            tracking: Tracking::SelectOne(format()),
                            onchange: move |one: Writer| {
                                outdated(phase);
                                format.set(one);
                            },
                        }
                    }
                    FieldRow {
                        label: "To",
                        layout: RowLayout::Form,
                        div { class: css::sheet_path,
                            TextField {
                                label: "Where to write it".to_owned(),
                                value: target_path.clone(),
                                placeholder: "Where to write it".to_owned(),
                                validity: if lost {
                                    refusal(copy::errors::NOT_SHARED_BY_SANDBOX)
                                } else {
                                    Validity::Valid
                                },
                                common: classed(css::sheet_path_field),
                                oninput: move |value: String| {
                                    outdated(phase);
                                    place.set(Place::Typed(value));
                                },
                            }
                            Button {
                                label: "Folder…".to_owned(),
                                title: "Choose the directory it goes in".to_owned(),
                                onclick: on_primary(move || {
                                    choose(Ask::Folder, Some(super::save_dir()), move |mut dirs| {
                                        let dir = dirs.swap_remove(0);
                                        let settled = debounced.settled.peek().text.clone();
                                        let path = work::suggested(&dir, &settled, format());
                                        outdated(phase);
                                        place.set(Place::Typed(path.display().to_string()));
                                    });
                                }),
                            }
                        }
                    }
                }
                Report { phase: phase(), verb: "Exporting" }
                div { class: css::sheet_actions,
                    SheetClose { label: "Cancel".to_owned(), on_close: move |()| super::close(shell) }
                    Button {
                        answers: Answers::Return,
                        label: "Export",
                        availability: if busy { Availability::Busy } else { available(can_run) },
                        onclick: on_primary(move || start(())),
                    }
                }
            }
        }
    }
}

/// A refusal the UI kit's field draws under itself: the words, and one stamp for each phrasing.
fn refusal(why: &str) -> Validity {
    Validity::Invalid(Invalid {
        message: why.to_owned().into(),
        stamp: EventStamp(u32::try_from(why.len()).unwrap_or(0)),
    })
}
