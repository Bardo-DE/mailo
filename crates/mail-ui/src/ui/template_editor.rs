//! A template's sheet: its name, its subject and its words, written in the composer's own body
//! over a page with no draft under it ([`ApartBody`]). Opened from the list of templates in the
//! composer or from ⌘K.
//!
//! Save keeps it, said in a toast whose Undo puts the template back as it was. Cancel and
//! Escape leave it as it is, at once when nothing was changed and else after the question
//! every Settings editor with a Save button asks (`settings::unsaved`), as closing the window
//! does. Who it goes to, its files and how it is signed or encrypted stay: they are the draft's
//! it was saved from.

use crate::compose::composer::page::{Held, Keeps};
use crate::compose::composer::{ApartBody, Page};
use crate::settings::unsaved::{Edits, leave, use_unsaved};
use crate::ui::style::css;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::template::{Changed, Picture};
use mail_domain::mime::ParsedPart;
use mail_domain::{Inline, Template, TemplateId};
use mail_logic::editor::Doc;
use mail_ui_kit::common::in_card;
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_kit::press::{SheetClose, on_primary};
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::content::label::{Label, LabelRole, LabelStyle};
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::overlays::sheet_attach::Attach;
use ui_components::prelude::*;

/// Close the sheet, leaving the template as it is: at once when nothing on it was changed, else
/// once the person discards what was.
pub(in crate::ui) fn close(shell: Signal<Shell>) {
    leave(move || shut(shell));
}

/// Take the sheet down.
fn shut(mut shell: Signal<Shell>) {
    shell.write().editing_template = None;
}

/// What the sheet showed as it opened, which what is on it is held against.
#[derive(Debug, PartialEq, Eq)]
struct Shown {
    name: String,
    subject: String,
    /// The words and the pictures among them. The files listed under them are not changed here.
    doc: Doc,
}

impl Shown {
    fn of(name: &str, page: &Page) -> Self {
        Shown {
            name: name.to_owned(),
            subject: page.subject.clone(),
            doc: page.session.doc.clone(),
        }
    }

    /// Whether leaving the sheet with `name` and `page` on it would lose anything.
    fn edits(&self, name: &str, page: &Page) -> Edits {
        match self.name == name && self.subject == page.subject && self.doc == page.session.doc {
            true => Edits::Kept,
            false => Edits::Unsaved,
        }
    }
}

/// The sheet over the template `shell` names, once it is read.
#[component]
pub(in crate::ui) fn TemplateSheet(shell: Signal<Shell>) -> Element {
    // Read once for the sheet's life: what is typed is not replaced by a change under it.
    let read = use_resource(move || {
        let wanted = shell.peek().editing_template;
        let client = mail_ui_kit::live::client();
        async move {
            let found = crate::compose::composer::every_template(&client)
                .await
                .into_iter()
                .find(|(_, template)| Some(template.id) == wanted);
            // Deleted since it was picked: there is nothing to change.
            let Some((_, template)) = found else {
                shut(shell);
                return None;
            };
            let parts = client
                .compose()
                .inline_parts(&template.draft(Timestamp::now()))
                .await;
            Some((template, parts))
        }
    });
    let found = read.read().clone();
    match found {
        Some(Some((template, parts))) => rsx! { Editor { shell, template, parts } },
        Some(None) | None => rsx! {},
    }
}

/// The page `template`'s words are changed on, its pictures drawn from and held as `parts`.
fn editing(template: &Template, parts: &[ParsedPart]) -> Page {
    let draft = template.draft(Timestamp::now());
    let mut page = Page::opened(&draft, Vec::new(), Vec::new(), parts);
    page.keeps = Keeps::Template;
    page.held = parts
        .iter()
        .filter_map(|part| {
            let Inline::Embedded { cid } = &part.inline else {
                return None;
            };
            Some(Held {
                cid: cid.clone(),
                mime: mail_domain::embeddable(&part.mime)?,
                name: part.name.clone(),
                bytes: part.bytes.as_slice().into(),
            })
        })
        .collect();
    page
}

/// `template` as the sheet has it now: `name`, and `page`'s subject and words.
fn changed(template: &Template, name: String, page: &Page) -> Changed {
    let doc = &page.session.doc;
    // Text stays text: HTML is written for a template that had some or was given formatting.
    let rich = template.html.is_some() || !mail_logic::signature::unformatted(doc);
    Changed {
        name,
        subject: page.subject.clone(),
        text: mail_logic::editor::to_flowed(doc),
        html: rich.then(|| mail_logic::editor::to_html(doc)),
        pictures: page
            .held
            .iter()
            .map(|held| Picture {
                cid: held.cid.clone(),
                name: held.name.clone(),
                mime: held.mime,
                bytes: held.bytes.to_vec(),
            })
            .collect(),
    }
}

/// Keep the sheet's template, and close; refused, the sheet stays with why over the words.
fn save(mut shell: Signal<Shell>, mut page: Signal<Page>, id: TemplateId, changed: Changed) {
    let client = mail_ui_kit::live::client();
    spawn(async move {
        match client
            .template()
            .change(id, changed, Timestamp::now())
            .await
        {
            Ok(had) => {
                let said = copy::toasts::template_saved(&had.template.name);
                tell(said, Follow::Restore(Restore::Template(Box::new(had))));
                shell.write().editing_template = None;
            }
            Err(why) => {
                page.write().notice = Some(crate::compose::composer::page::Notice::Failed(
                    mail_ui_kit::remedy::told(why),
                ));
            }
        }
    });
}

/// The sheet of `template`, once read.
#[component]
fn Editor(shell: Signal<Shell>, template: Template, parts: Vec<ParsedPart>) -> Element {
    let mut page = use_signal(|| editing(&template, &parts));
    let mut name = use_signal(|| template.name.clone());
    let shown = use_hook(|| std::rc::Rc::new(Shown::of(&name.peek(), &page.peek())));
    use_unsaved(move || shown.edits(&name.peek(), &page.peek()));
    let subject = page.read().subject.clone();
    let files: Vec<String> = template
        .attachments
        .iter()
        .filter(|attachment| attachment.cid.is_none())
        .map(|attachment| attachment.name.clone())
        .collect();
    let id = template.id;
    rsx! {
        Sheet {
            label: copy::titles::EDIT_TEMPLATE,
            attach: Attach::Window,
            common: in_card(),
            onclose: move |()| close(shell),
            div { class: css::template_sheet,
                div { class: css::tidy_title,
                    Label { text: copy::titles::EDIT_TEMPLATE, style: LabelStyle::Title }
                }
                Form {
                    FormSection {
                        FieldRow { label: copy::fields::NAME,
                            TextField {
                                label: copy::fields::NAME,
                                value: name(),
                                focus: FieldFocus::OnMount,
                                oninput: move |typed: String| name.set(typed),
                            }
                        }
                        FieldRow { label: copy::fields::SUBJECT,
                            TextField {
                                label: copy::fields::SUBJECT,
                                value: subject,
                                oninput: move |typed: String| page.write().subject = typed,
                            }
                        }
                    }
                }
                div { class: css::template_words,
                    ApartBody { page, shell }
                }
                for file in files {
                    div { class: css::template_file,
                        Label { text: file, role: LabelRole::Secondary }
                    }
                }
                div { class: css::sheet_actions,
                    SheetClose { label: copy::controls::CANCEL, on_close: move |()| close(shell) }
                    Button {
                        label: copy::controls::SAVE,
                        common: mail_ui_kit::common::tagged("answer", "save-template"),
                        onclick: on_primary(move || {
                            let changed = changed(&template, name.peek().clone(), &page.peek());
                            save(shell, page, id, changed);
                        }),
                    }
                }
            }
        }
    }
}
