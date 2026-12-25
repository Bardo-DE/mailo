//! Templates in the window: "Start from a template" in the `/` menu, "Save as Template…" in the
//! foot's ⋯ (`foot.rs`), and the rows every list of templates draws, here and in ⌘K.
//!
//! Every write goes through `mail_core::client::template`, the module `mailo template` uses. Templates are
//! local only; see `mail_domain::template`.

use crate::compose::css;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::content::avatar::AvatarSize;
use ui_components::components::content::label::LabelRole;
use ui_components::host::measure::Anchor;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_domain::{Draft, TemplateId};

use super::desk::{self, Desk};
use super::float::{commit, query, slash_items};
use super::life;
use super::page::{Float, Page, PageKind, Phase, address};
use mail_logic::editor::{Caret, Node, Op, Range, runs_text};
use mail_ui_kit::escape::{Escape, escape};
use mail_ui_kit::menu::{MenuItem, MenuKey, menu_key, narrowed, palette_groups};
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// The ⋯ item that keeps the message as a template.
pub const SAVE_KEY: &str = "template:save";
/// The `/` row that opens the emoji picker at the caret.
pub const EMOJI_KEY: &str = "emoji:pick";
/// The `/` row that starts the message from one, offered while the body is empty.
pub const START_KEY: &str = "template:start";

/// The `/` menu on this page: the editor's rows, then what can be done with the whole message.
pub fn page_slash_items(page: &Page) -> Vec<MenuItem> {
    let typed = query(page).unwrap_or_default();
    let wanted = typed.trim().to_lowercase();
    let mut items = slash_items(&typed);
    if !page.signable {
        items.retain(|item| item.key != "Signature");
    }
    // Narrowed as every picker's rows are (`narrowed`: fuzzy, best match first, the matched
    // letters marked); a row also answers to the words it is known by.
    let mut offer = |key: &str, icon: Icon, name: &str, help: &str, words: &[&str]| {
        let row = MenuItem {
            help: Some(help.to_owned()),
            group: wanted
                .is_empty()
                .then(|| copy::menus::THIS_MESSAGE.to_owned()),
            ..MenuItem::icon(key, icon, name)
        };
        let known_by = words.iter().any(|word| word.starts_with(&wanted));
        if let Some(hit) = narrowed(std::slice::from_ref(&row), &typed)
            .into_iter()
            .next()
        {
            items.push(hit);
        } else if known_by {
            items.push(row);
        }
    };
    // The picker the foot's emoji button used to open: one step from the caret, as `:` is.
    offer(
        EMOJI_KEY,
        Icon::Smile,
        "Emoji…",
        "Pick one to put at the caret",
        &["emoji", "smile"],
    );
    if page.kind == PageKind::New && body_is_empty(page, &typed) {
        offer(
            START_KEY,
            Icon::FilePen,
            "Start from a Template",
            "A saved message",
            &["template", "start"],
        );
    }
    items
}

/// Whether the body holds nothing but the `/` being typed.
fn body_is_empty(page: &Page, typed: &str) -> bool {
    let mut text = String::new();
    for node in &page.session.doc.nodes {
        match node {
            Node::Para { runs, .. } => text.push_str(&runs_text(runs)),
            Node::Object(_) => return false,
        }
    }
    text.trim() == format!("/{typed}").trim()
}

/// A template row was picked from `/`: the typed `/…` goes, and the name field or the list
/// opens in its place. `false` for any other row, which is the editor's.
pub fn pick(page: &mut Page, key: &str) -> bool {
    let next = match key {
        SAVE_KEY => Float::SaveTemplate(String::new()),
        START_KEY => Float::Templates { active: 0 },
        EMOJI_KEY => Float::EmojiPicker,
        _ => return false,
    };
    if let Float::Slash { anchor, .. } = page.float {
        let range = Range {
            start: anchor,
            end: page.session.caret.pos,
        };
        commit(
            page,
            vec![Op::Delete { range }],
            Caret::at(anchor.node, anchor.offset),
        );
    }
    page.float = next;
    true
}

// The list of templates is the kit's, one list for ⌘K and for this one.
pub use mail_ui_kit::template_list::{every, named, template_rows};

/// Delete the template `key` names, returning what the toast says.
pub async fn forget(client: &Client, key: &str) -> Result<String, String> {
    let id = named(&every(client).await, key).ok_or_else(|| "that template is gone".to_owned())?;
    let name = client
        .template()
        .delete(id)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    Ok(format!("Deleted template “{name}”"))
}

/// Keep the page's message as a template under the name typed, returning what the toast says.
/// A blank name is the subject's, as `mailo template save` has it.
pub async fn save_named(
    client: &Client,
    page: &mut Page,
    now: Timestamp,
) -> Result<String, String> {
    let Float::SaveTemplate(name) = page.float.clone() else {
        return Err("there is no name to save it under".to_owned());
    };
    let draft = life::save(client, page, now).await?;
    let kept = client
        .template()
        .save(draft.id, &name, now)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    page.float = Float::Closed;
    Ok(format!("Saved as template “{}”", kept.name))
}

/// Start a message from `template` in place of this empty page: the new draft goes to whoever
/// the page is addressed to, or the template's own `To` when it is addressed to nobody, and the
/// empty draft it replaces is discarded so Today keeps no blank one.
pub(crate) async fn start_from(
    client: &Client,
    page: &Page,
    template: TemplateId,
    now: Timestamp,
) -> Result<Draft, String> {
    let to: Vec<_> = page.to.iter().filter_map(address).collect();
    let started = client
        .template()
        .start(template, &to, now)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    super::life::discard(client, page.draft)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    Ok(started)
}

/// Picked from the page's list: the new draft opens as the page.
fn start_here(mut page: Signal<Page>, mut shell: Signal<Shell>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let Some(id) = named(&every(&client).await, &key) else {
            return;
        };
        let taken = page.peek().clone();
        let started = start_from(&client, &taken, id, Timestamp::now()).await;
        match started {
            Ok(draft) => {
                let old = page.peek().draft;
                page.write().phase = Phase::Closed;
                if let Some(desk) = try_consume_context::<Desk>() {
                    desk.release(old);
                    desk::unpark(desk, old);
                }
                shell.write().compose(draft.id);
            }
            Err(why) => page.write().notice = Some(why),
        }
    });
}

/// Delete from the page's list, and say so.
fn forget_here(mut page: Signal<Page>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        match forget(&client, &key).await {
            Ok(said) => tell(said, Follow::Nothing),
            Err(why) => page.write().notice = Some(why),
        }
        // The list is read again as the store moves; this puts the highlight back on the first.
        let mut write = page.write();
        if let Float::Templates { active } = &mut write.float {
            *active = 0;
        }
    });
}

/// Enter or Save in the name field.
fn save_here(mut page: Signal<Page>) {
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let mut taken = page.peek().clone();
        let saved = save_named(&client, &mut taken, Timestamp::now()).await;
        {
            let mut write = page.write();
            write.float = taken.float;
            write.saved = taken.saved;
        }
        // The name field goes with the float: the body takes the keys back.
        mail_ui_kit::host::Host::focus_next_frame(".c-body");
        match saved {
            Ok(said) => tell(said, Follow::Nothing),
            Err(why) => page.write().notice = Some(why),
        }
    });
}

/// Keys the page's list takes while it is open: the arrows, Enter and Esc. `true` when taken;
/// what a key does waits for the list, which is read in a task.
pub fn key(page: Signal<Page>, shell: Signal<Shell>, name: &str) -> bool {
    let Float::Templates { .. } = page.peek().float else {
        return false;
    };
    let Some(pressed @ (MenuKey::Down | MenuKey::Up | MenuKey::Enter | MenuKey::Escape)) =
        menu_key(name)
    else {
        return false;
    };
    let mut page = page;
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let rows = template_rows(&every(&client).await, "");
        let count = rows.len().max(1);
        // The highlight as it is now, not as it was when the key was pressed.
        let Float::Templates { active } = page.peek().float else {
            return;
        };
        match pressed {
            MenuKey::Down => {
                page.write().float = Float::Templates {
                    active: (active + 1) % count,
                }
            }
            MenuKey::Up => {
                page.write().float = Float::Templates {
                    active: (active + count - 1) % count,
                }
            }
            MenuKey::Enter => {
                if let Some(row) = rows.get(active) {
                    start_here(page, shell, &row.key);
                }
            }
            _ => page.write().float = Float::Closed,
        }
    });
    true
}

/// At the caret: the name field for "Save as template…", or the list to start from, which
/// floats against `at`, the caret's box.
#[component]
pub(crate) fn TemplateFloat(page: Signal<Page>, shell: Signal<Shell>, at: Anchor) -> Element {
    let float = page.read().float.clone();
    match float {
        Float::SaveTemplate(name) => {
            let placeholder = match page.read().subject.trim() {
                "" => "Template name".to_owned(),
                subject => subject.to_owned(),
            };
            rsx! {
                Popover {
                    anchor: at,
                    placement: Placement::new(Side::Bottom, Align::Start),
                    gap: Px(4.0),
                    arrow: false,
                    onclose: move |()| {
                        page.write().float = Float::Closed;
                        mail_ui_kit::host::Host::focus_next_frame(".c-body");
                    },
                    div {
                        class: mail_ui_kit::style::popover_form,
            "data-ask": "template",
                        onkeydown: move |event: KeyboardEvent| match menu_key(&event.key().to_string()) {
                            Some(MenuKey::Enter) => {
                                event.prevent_default();
                                save_here(page);
                            }
                            Some(MenuKey::Escape) => {
                                event.stop_propagation();
                                page.write().float = Float::Closed;
                                mail_ui_kit::host::Host::focus_next_frame(".c-body");
                            }
                            _ => {}
                        },
                        Label { text: "Save as template".to_owned(), role: LabelRole::Secondary }
                        TextField {
                            label: placeholder.clone(),
                            placeholder: placeholder,
                            value: name,
                            help: None,
                            focus: FieldFocus::OnMount,
                            oninput: move |value: String| page.write().float = Float::SaveTemplate(value),
                            common: Common { extra_class: ExtraClass::parse(css::tpl_name).ok(), ..Common::default() },
                        }
                    }
                }
            }
        }
        Float::Templates { active } => rsx! { TemplateList { page, shell, active } },
        _ => rsx! {},
    }
}

/// The templates to start from: the UI kit's palette over the window, narrowed as the person types,
/// each row's x deleting it and picking nothing. The few templates a person keeps are in memory,
/// so the list narrows on every keystroke with no pause.
#[component]
fn TemplateList(page: Signal<Page>, shell: Signal<Shell>, active: usize) -> Element {
    let mut query = use_signal(String::new);
    // Read again as templates are kept, deleted or started from.
    let all = use_resource(|| {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::DRAFTS);
        let client = mail_ui_kit::live::client();
        async move { every(&client).await }
    });
    // Not read yet is no template to list.
    let rows = template_rows(all.read().as_deref().unwrap_or(&[]), &query());
    let remove = EventHandler::new(move |key: String| forget_here(page, &key));
    rsx! {
        CommandPalette::<String> {
            label: copy::menus::START_FROM_A_TEMPLATE.to_owned(),
            placeholder: copy::menus::FIND_A_TEMPLATE.to_owned(),
            query: query(),
            tokens: Vec::new(),
            groups: palette_groups(&rows, AvatarSize::Size22, Some(remove)),
            empty: copy::empty::NO_TEMPLATES.to_owned(),
            selected: Some(active.min(rows.len().saturating_sub(1))),
            on_select: move |to: usize| page.write().float = Float::Templates { active: to },
            oninput: move |text: String| query.set(text),
            onpick: move |key: String| start_here(page, shell, &key),
            onclose: move |why: PaletteClose| {
                // Escape empties the field first, and closes the list once it is empty.
                if why == PaletteClose::Escape && escape(&query.peek()) == Escape::Clear {
                    query.set(String::new());
                    return;
                }
                if matches!(page.peek().float, Float::Templates { .. }) {
                    page.write().float = Float::Closed;
                }
            },
        }
    }
}
