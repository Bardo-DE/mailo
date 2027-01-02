//! Templates in the window: "Start from a Template" or "Insert a Template" in the `/` menu, "Save
//! as Template…" in the Send ▾ (`foot.rs`), and the rows every list of templates draws, here and
//! in ⌘K. A template is changed in its own sheet (`ui::template_editor`).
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
use super::page::{Brought, Float, Keeps, Listing, Notice, Page, PageKind, Phase, address};
use mail_domain::Template;
use mail_logic::compose::Myself;
use mail_logic::compose::doc::doc_of;
use mail_logic::editor::{Caret, Node, Op, Range, insertion, runs_text};
use mail_ui_kit::menu::{MenuItem, MenuKey, Right, menu_key, narrowed, palette_groups};
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_kit::view::Shell;
use mail_ui_kit::widgets::pick_list::PickList;
use mail_ui_model::copy;

/// The Send ▾ item that keeps the message as a template.
pub const SAVE_KEY: &str = "template:save";
/// The `/` row that opens the emoji picker at the caret.
pub const EMOJI_KEY: &str = "emoji:pick";
/// The `/` row that starts the message from one, offered while the person has written nothing.
pub const START_KEY: &str = "template:start";
/// The `/` row that puts one in at the caret, offered on a message something was written in.
pub const INSERT_KEY: &str = "template:insert";
/// The list's last row, which turns it into the list of templates to change.
const EDIT_KEY: &str = "template:edit";

/// The `/` menu on this page: the editor's rows, then what can be done with the whole message.
pub fn page_slash_items(page: &Page) -> Vec<MenuItem> {
    let typed = query(page).unwrap_or_default();
    let wanted = typed.trim().to_lowercase();
    let mut items = slash_items(&typed);
    if !page.signable {
        items.retain(|item| item.key != "Signature");
    }
    let draft = page.keeps == Keeps::Draft;
    // A page with no draft under it carries pictures and no files.
    if !draft {
        items.retain(|item| item.key != "Attachment");
    }
    // Narrowed as every picker's rows are (`narrowed`: fuzzy, best match first, the matched
    // letters marked); a row also answers to the words it is known by.
    let mut offer = |key: &str, icon: Icon, name: &str, words: &[&str]| {
        let row = MenuItem {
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
    offer(EMOJI_KEY, Icon::Smile, "Emoji…", &["emoji", "smile"]);
    if draft && nothing_written(page, &typed) {
        offer(
            START_KEY,
            Icon::FilePen,
            copy::menus::START_FROM_TEMPLATE,
            &["template", "start"],
        );
    } else if draft {
        offer(
            INSERT_KEY,
            Icon::FilePen,
            copy::menus::INSERT_TEMPLATE,
            &["template", "insert"],
        );
    }
    items
}

/// Whether the person has written nothing of their own in this new message's body: at most who it
/// goes to and its subject, which starting from a template keeps, and what mailo put there (their signature as it is kept, their own copy), beside the `/`
/// being typed.
fn nothing_written(page: &Page, typed: &str) -> bool {
    let own = |list: Myself| usize::from(page.copied == Some(list));
    if page.kind != PageKind::New
        || page.original.is_some()
        || !page.attached.is_empty()
        || page.cc.len() > own(Myself::Cc)
        || page.bcc.len() > own(Myself::Bcc)
    {
        return false;
    }
    let nodes = &page.session.doc.nodes;
    let signature = mail_logic::signature::region(&page.session.doc).unwrap_or(0..0);
    let mut under = &nodes[signature.clone()];
    while under
        .last()
        .is_some_and(|node| matches!(node, Node::Para { runs, .. } if runs_text(runs).is_empty()))
    {
        under = &under[..under.len() - 1];
    }
    if !signature.is_empty() && under != page.signed_as {
        return false;
    }
    let mut text = String::new();
    for (index, node) in nodes.iter().enumerate() {
        if signature.contains(&index) {
            continue;
        }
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
        START_KEY => Float::Templates(Listing::Start),
        INSERT_KEY => Float::Templates(Listing::Insert),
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

/// Delete the template `key` names, returning what the toast says and what its Undo puts back.
pub async fn forget(client: &Client, key: &str) -> Result<(String, Restore), String> {
    let id = named(&every(client).await, key).ok_or_else(|| "that template is gone".to_owned())?;
    let had = client
        .template()
        .delete(id)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    let said = format!("Deleted template “{}”", had.template.name);
    Ok((said, Restore::Template(Box::new(had))))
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
/// the page is addressed to, or the template's own `To` when it is addressed to nobody, under the
/// page's subject where it has one, and the empty draft it replaces is discarded so Today keeps
/// no blank one.
pub(crate) async fn start_from(
    client: &Client,
    page: &Page,
    template: TemplateId,
    now: Timestamp,
) -> Result<Draft, String> {
    let to: Vec<_> = page.to.iter().filter_map(address).collect();
    let calls = client.template();
    // A signed page keeps being signed, when the template carries no signature of its own.
    let started = if page.signature.is_some() {
        calls.start_signed(template, &to, now).await
    } else {
        calls.start(template, &to, now).await
    }
    .map_err(mail_ui_kit::remedy::told)?;
    let started = if page.subject.trim().is_empty() {
        started
    } else {
        let subject = page.subject.clone();
        client
            .compose()
            .rewrite(started.id, None, move |base| Draft {
                subject,
                ..base.clone()
            })
            .await
            .map_err(mail_ui_kit::remedy::told)?
            .ok_or_else(|| copy::empty::DRAFT_GONE.to_owned())?
    };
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
            Err(why) => page.write().notice = Some(Notice::Failed(why)),
        }
    });
}

/// Put `template` into the page at the caret, above the signature and the quoted original, as one
/// undo step, with its files and pictures on the draft. Who the message goes to and its subject
/// stay.
async fn insert(
    client: &Client,
    mut page: Signal<Page>,
    template: &Template,
    now: Timestamp,
) -> Result<(), String> {
    let draft = page.peek().draft;
    let had = life::save_shown(client, page, now).await?;
    let with = client
        .template()
        .add_to(template.id, draft, now)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    let shown = client.compose().inline_parts(&with).await;
    let attached = client.compose().attached_to(&with).await;
    let piece = template.draft(now);
    let piece = doc_of(&piece, &client.compose().inline_parts(&piece).await);
    // What the template added to the draft: what Undo takes off again with its words.
    let parts = with
        .attachments
        .iter()
        .filter(|part| !had.attachments.contains(part))
        .cloned()
        .collect();
    let mut page = page.write();
    for part in &shown {
        if let mail_domain::Inline::Embedded { cid } = &part.inline {
            page.images.insert(cid, &part.mime, &part.bytes);
        }
    }
    let mut listed = attached;
    for file in &page.attached {
        if let Some(at) = listed.iter().position(|had| had == file) {
            listed.remove(at);
        }
    }
    let (ops, caret) = insertion(&page.session.doc, page.session.caret.pos, &piece.nodes);
    put_in(&mut page, Brought { listed, parts }, ops, caret);
    Ok(())
}

/// One undo step: `ops`, and the files `brought` with them.
pub(crate) fn put_in(page: &mut Page, brought: Brought, ops: Vec<Op>, caret: Caret) {
    let nothing = brought.listed.is_empty() && brought.parts.is_empty();
    // A template of files alone has no words to put in, and still a step to undo.
    if (ops.is_empty() && nothing) || !commit(page, ops, caret) {
        return;
    }
    if !nothing {
        page.session.log.tag_last(page.brought.len());
        page.brought.push(brought);
        page.follow_history();
    }
}

/// Picked from the page's list to insert.
fn insert_here(mut page: Signal<Page>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let all = every(&client).await;
        let Some((_, template)) = all.iter().find(|(_, t)| t.id.to_string() == key) else {
            return;
        };
        if let Err(why) = insert(&client, page, template, Timestamp::now()).await {
            page.write().notice = Some(Notice::Failed(why));
        }
        mail_ui_kit::host::Host::focus_next_frame(".c-body");
    });
}

/// Delete from the page's list, and say so.
fn forget_here(mut page: Signal<Page>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        match forget(&client, &key).await {
            Ok((said, had)) => tell(said, Follow::Restore(had)),
            Err(why) => page.write().notice = Some(Notice::Failed(why)),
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
            Err(why) => page.write().notice = Some(Notice::Failed(why)),
        }
    });
}

/// Picked from the page's list to change: its sheet opens over the window.
fn edit_here(mut shell: Signal<Shell>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        if let Some(id) = named(&every(&client).await, &key) {
            shell.write().editing_template = Some(id);
        }
    });
}

/// At the caret: the name field for "Save as template…", or the list to start from, which
/// floats against `at`, the caret's box.
#[component]
pub(crate) fn TemplateFloat(page: Signal<Page>, shell: Signal<Shell>, at: Anchor) -> Element {
    // The body's scope: a pick closes the list and this with it, and each takes its own tasks along.
    let home = use_hook(|| dioxus::core::parent_scope().unwrap_or(ScopeId::ROOT));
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
        // Keyed by what a pick does, so turning to the templates to change is a list of its own.
        Float::Templates(listing) => rsx! {
            TemplateList { key: "{listing:?}", page, shell, at, home, listing }
        },
        _ => rsx! {},
    }
}

/// The templates to start from, under the caret as Move To's folders are under their button: narrowed
/// as the person types, each row's x deleting it and picking nothing. The few templates a person
/// keeps are in memory, so the list narrows on every keystroke with no pause.
#[component]
fn TemplateList(
    page: Signal<Page>,
    shell: Signal<Shell>,
    at: Anchor,
    home: ScopeId,
    listing: Listing,
) -> Element {
    let mut query = use_signal(String::new);
    // Read again as templates are kept, deleted or started from.
    let all = use_resource(|| {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::DRAFTS);
        let client = mail_ui_kit::live::client();
        async move { every(&client).await }
    });
    // Not read yet is no template to list.
    let mut rows = template_rows(all.read().as_deref().unwrap_or(&[]), &query());
    if listing != Listing::Edit && query().is_empty() && !rows.is_empty() {
        rows.push(MenuItem {
            // Stays up, as a row with a check does: the same list, to change one from.
            right: Right::Check(false),
            ..MenuItem::icon(EDIT_KEY, Icon::Pen, copy::menus::EDIT_TEMPLATE)
        });
    }
    let label = match listing {
        Listing::Start => copy::menus::START_FROM_A_TEMPLATE,
        Listing::Insert => copy::menus::INSERT_TEMPLATE,
        Listing::Edit => copy::menus::EDIT_TEMPLATE,
    };
    let remove = EventHandler::new(move |key: String| forget_here(page, &key));
    rsx! {
        PickList {
            anchor: at,
            label,
            placeholder: copy::menus::FIND_A_TEMPLATE,
            query: query(),
            groups: palette_groups(&rows, AvatarSize::Size22, Some(remove)),
            empty: copy::empty::NO_TEMPLATES,
            oninput: move |text: String| query.set(text),
            onpick: move |key: String| {
                if key == EDIT_KEY {
                    page.write().float = Float::Templates(Listing::Edit);
                    return;
                }
                dioxus::core::Runtime::current().in_scope(home, || match listing {
                    Listing::Start => start_here(page, shell, &key),
                    Listing::Insert => insert_here(page, &key),
                    Listing::Edit => edit_here(shell, &key),
                });
            },
            onclose: move |()| {
                if matches!(page.peek().float, Float::Templates(_)) {
                    page.write().float = Float::Closed;
                }
                mail_ui_kit::host::Host::focus_next_frame(".c-body");
            },
        }
    }
}
