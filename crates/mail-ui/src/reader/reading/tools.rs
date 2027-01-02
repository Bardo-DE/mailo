//! The reader toolbar: Reply, Archive and Delete, and a ⋯ for everything quieter.
//!
//! The ⋯ is the row's menu less what the toolbar beside it already holds, so the two never
//! disagree about what a conversation can do. Its View row opens the three peek modes and a
//! window of its own, as Mail's view pop-up does; Move to…, Print…, Snooze… and Label… open
//! their own menus where the ⋯ hangs.
//!
//! While the conversation's list offers a way out, the ⋯ has Unsubscribe…, which opens the
//! alert that says what leaving will do (`unsubscribe::Confirm`); while its newest message names
//! the list's address, Reply to List. Redirect… asks whom in a field where the ⋯ hangs
//! (`menus::redirect`), and Edit as New opens the composer on a copy of the newest message.
//!
//! The ⋯ ends with Download: each of the conversation's messages as the server sent it, an
//! `.eml` apiece, into the downloads directory, the way an attachment's Save writes there. What
//! is written is the stored bytes, never a rendering, so a message that draws wrongly can be
//! handed on whole.

use super::fetch;
use crate::reader::unsubscribe::{Confirm, Offer, Phase, ask};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::conversation::says;
use mail_domain::*;
use mail_logic::reader::Tone;
use mail_ui_kit::downloads::{Origin, Saving};
use mail_ui_kit::menu::{Floating, MenuItem, Right, anchor_at};
use mail_ui_kit::menus::FurtherMenus;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::ops::{Composes, Writes, open_composer};
use mail_ui_kit::row_act::{Pressed, press};
use mail_ui_kit::row_menu::{
    Blockable, Pick, reader_groups, rows_blocking, with_files, with_lightness,
};
use mail_ui_kit::toolbar::{Tool, ToolButton};
use mail_ui_kit::view::{FurtherMenu, Opened, Peek, Shell};
use mail_ui_model::copy;
use mail_ui_model::copy::menus::offered;
use std::path::{Path, PathBuf};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// The view menu's modes, in the order it lists them.
const MODES: [Peek; 3] = [Peek::Side, Peek::CENTER, Peek::FULL];

/// The glyph that stands for `peek`, on the button and beside its row.
fn mode_icon(peek: Peek) -> Icon {
    match peek {
        Peek::Side => Icon::Panel,
        Peek::Float(_) if peek == Peek::FULL => Icon::Maximize,
        Peek::Float(_) => Icon::Square,
    }
}

/// The view menu's rows: each mode, the one in use checked, then a window of its own.
pub(super) fn view_items(current: Peek, keymap: &keymap::Keymap) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = MODES
        .iter()
        .map(|peek| MenuItem {
            right: Right::Check(*peek == current),
            ..MenuItem::icon(
                peek.slug().to_owned(),
                mode_icon(*peek),
                peek.label().to_owned(),
            )
        })
        .collect();
    items.push(mail_ui_kit::window::menu_item(keymap));
    items
}

/// A ref the button's mount fills, for the menu to hang from.
fn mounted_into(mut at: Signal<Option<MountedRef>>) -> Common {
    Common {
        mounted: Some(EventHandler::new(move |event: MountedEvent| {
            at.set(Some(MountedRef(event.data())));
        })),
        ..Common::default()
    }
}

/// The view menu, a further menu off the ⋯: the modes, the one in use checked, and a window of
/// its own.
#[component]
fn ViewMenu(
    thread: ThreadId,
    peek: Peek,
    shell: Signal<Shell>,
    anchor: Option<MountedRef>,
    on_close: EventHandler<()>,
) -> Element {
    let keys = use_keys();
    rsx! {
        Floating {
            anchor,
            title: String::new(),
            items: keys.with_keymap(|keymap| view_items(peek, keymap)),
            on_pick: move |key: String| {
                on_close.call(());
                if key == mail_ui_kit::window::OPEN_KEY {
                    mail_ui_kit::window::open_in_window(thread, mail_ui_kit::bin::filed_shown(&shell.peek()));
                } else if let Some(mode) = MODES.iter().find(|mode| mode.slug() == key) {
                    shell.write().peek = *mode;
                }
            },
            on_close: move |_| on_close.call(()),
        }
    }
}

/// What the toolbar holds for `summary` beside its ⋯: Reply, then the side of Archive it is
/// offered (Move to Inbox once archived), then Move to Trash where it is not already there.
pub(super) fn toolbar_ops(offered: &[OpKind]) -> Vec<OpKind> {
    let file = [OpKind::Archive, OpKind::Restore]
        .into_iter()
        .find(|kind| offered.contains(kind));
    let trash = offered.contains(&OpKind::Trash).then_some(OpKind::Trash);
    std::iter::once(OpKind::Reply)
        .chain(file)
        .chain(trash)
        .collect()
}

/// The toolbar's buttons for `ops`, each through the row's own press, so a press lands on the
/// undo stack and asks first where the row's would.
#[component]
pub(super) fn ReaderTools(
    summary: ThreadSummary,
    ops: Vec<OpKind>,
    shell: Signal<Shell>,
) -> Element {
    let id = summary.id;
    let now = jiff::Timestamp::now();
    rsx! {
        for kind in ops {
            Tool {
                key: "{kind:?}",
                tool: ToolButton::of(kind, offered(says(kind, &summary, now))),
                aria: None,
                onclick: move |_| {
                    let on = shell.peek().shown_of(id);
                    press(shell, on, Pressed::Op(kind), Opened::Reader);
                },
            }
        }
    }
}

/// Which of the ⋯'s own further menus is up. Snooze, Label and Move are a conversation's,
/// whichever opened them ([`Shell::further`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Further {
    None,
    Print,
    View,
    Unsubscribe,
}

/// The ⋯'s menu. It comes up once everything that decides its rows is known, so none is put in
/// above another as the pointer is about to press it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum More {
    Shut,
    /// Pressed, with an answer still to come.
    Asked,
    Up,
}

/// The ⋯: the conversation's quieter actions, through the row's own press, so a pick lands on
/// the undo stack and asks first where the row's would. `peek` is the pane's mode, and `None` in
/// a window of its own, which has no View. `leave` is the conversation's way out of its list,
/// once the reader has found one; `list` is whether its newest message names the list's address,
/// once the reader has found that; `looked` is whether it has looked for both. `lightness` is the
/// message a dark window can show in the other tone, with the one it is in, and `on_tone` takes
/// the choice.
#[component]
pub(super) fn ReaderMore(
    summary: ThreadSummary,
    toolbar: Vec<OpKind>,
    peek: Option<Peek>,
    shell: Signal<Shell>,
    #[props(default)] leave: Option<Offer>,
    #[props(default)] list: bool,
    looked: bool,
    #[props(default)] files: Option<(MessageId, usize)>,
    #[props(default)] lightness: Option<(MessageId, Tone)>,
    on_tone: EventHandler<(MessageId, Tone)>,
) -> Element {
    let mut menu = use_signal(|| More::Shut);
    let mut further = use_signal(|| Further::None);
    let tool = use_signal(|| None::<MountedRef>);
    let id = summary.id;
    // Whose mail Block Sender would block: the newest sender who is not the user, and their
    // domain where that can be blocked. Nobody, and the items are left out, when every message
    // is the user's own or the client cannot say.
    let blocked = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::THREADS);
        let client = mail_ui_kit::live::client();
        async move {
            let sender = client
                .blocking()
                .who_to_block(id)
                .await
                // A conversation that cannot be read has nobody to block.
                .ok()
                .flatten()?;
            // A domain that cannot be asked about is not offered.
            let domain = client
                .blocking()
                .domain_to_block(&sender)
                .await
                .ok()
                .flatten();
            Some((sender, domain))
        }
    });
    let (blocking, domain) = match blocked.read().clone().flatten() {
        Some((sender, domain)) => (Some(sender), domain),
        None => (None, None),
    };
    let known = looked && blocked.read().is_some();
    use_effect(use_reactive!(|known| {
        if known && menu() == More::Asked {
            menu.set(More::Up);
        }
    }));
    let sender = blocking
        .clone()
        .map(|email| (summary.account.clone(), email.to_string()));
    // Asked through the alert's own phase, so Unsubscribe's sending state is the alert's.
    let mut leaving = use_signal(|| Phase::Closed);
    let groups = reader_groups(
        &summary,
        &toolbar,
        peek.is_some(),
        (
            leave.is_some(),
            list,
            match (&blocking, &domain) {
                (None, _) => Blockable::Nobody,
                (Some(_), None) => Blockable::Sender,
                (Some(_), Some(_)) => Blockable::SenderAndDomain,
            },
        ),
    );
    // Save Attachments… only while a message shown has files, named for one or several.
    let groups = if files.is_some() {
        with_files(groups)
    } else {
        groups
    };
    let groups = match lightness {
        Some((_, Tone::Dark)) => with_lightness(groups, Pick::ShowLight),
        Some((_, Tone::Light)) => with_lightness(groups, Pick::ShowDark),
        None => groups,
    };
    let mut items = with_keys(rows_blocking(
        &groups,
        &summary,
        jiff::Timestamp::now(),
        blocking.as_deref(),
        domain.as_ref().map(ToString::to_string).as_deref(),
    ));
    if let Some((_, 1)) = files {
        for row in &mut items {
            if let ui_components::components::menus::item::item::MenuItem::Item {
                value, title, ..
            } = row
                && *value == Pick::SaveFiles
            {
                *title = copy::menus::SAVE_ATTACHMENT.to_owned();
            }
        }
    }
    let (blocked_sender, blocked_domain) = (blocking.clone(), domain.clone());
    let done = move |()| further.set(Further::None);
    rsx! {
        Button {
            bezel: Bezel::Toolbar,
            size: ControlSize::Large,
            image: ImagePosition::Only,
            icon: Some(IconSource::Glyph(Icon::Ellipsis)),
            label: copy::aria::MORE.to_owned(),
            title: Some(copy::tooltips::MORE.to_owned()),
            common: mounted_into(tool),
            onclick: move |_| {
                let next = if menu() == More::Shut { More::Asked } else { More::Shut };
                menu.set(next);
            },
        }
        if menu() == More::Up {
            Menu::<Pick> {
                placement: MenuPlacement::Popup,
                anchor: anchor_at(tool()),
                items,
                common: Common {
                    aria_label: Some(mail_ui_model::copy::aria::actions_for(&summary.subject)),
                    ..Common::default()
                },
                onpick: move |pick: Pick| {
                    menu.set(More::Shut);
                    match pick {
                        // Unsnooze and Stop Reminding act at once; Snooze, Remind, Label and Move open
                        // their menus here.
                        Pick::Press(pressed) => {
                            let on = shell.peek().shown_of(id);
                            press(shell, on, pressed, Opened::Reader);
                        }
                        Pick::Print => further.set(Further::Print),
                        Pick::View => further.set(Further::View),
                        Pick::Unsubscribe => {
                            leaving.set(Phase::Asking);
                            further.set(Further::Unsubscribe);
                        }
                        Pick::Download => download(id),
                        Pick::ReportPhishing => shell.write().reporting = Some(id),
                        Pick::BlockSender => {
                            if let Some(email) = &blocked_sender {
                                block_sender(shell, id, SenderPattern::of(email));
                            }
                        }
                        Pick::BlockDomain => {
                            if let Some(domain) = blocked_domain.clone() {
                                block_sender(shell, id, domain);
                            }
                        }
                        Pick::MakeRule => {
                            if let Some((account, email)) = sender.clone() {
                                mail_ui_kit::settings_at::open_new_rule(account, email);
                            }
                        }
                        Pick::ReplyList => compose_on(shell, id, Composes::ReplyList),
                        Pick::Again => compose_on(shell, id, Composes::Again),
                        Pick::Redirect => {
                            let on = shell.peek().shown_of(id);
                            shell.write().toggle_further(FurtherMenu {
                                on,
                                further: mail_ui_kit::view::Further::Redirect,
                                opened: Opened::Reader,
                            });
                        }
                        Pick::SaveFiles => {
                            if let Some((message, _)) = files {
                                shell.write().read_on(|reading| reading.save = Some(message));
                            }
                        }
                        Pick::ShowLight => {
                            if let Some((message, _)) = lightness {
                                on_tone.call((message, Tone::Light));
                            }
                        }
                        Pick::ShowDark => {
                            if let Some((message, _)) = lightness {
                                on_tone.call((message, Tone::Dark));
                            }
                        }
                        Pick::Headers => super::source::ask(shell, id, mail_ui_kit::view::Raw::Headers),
                        Pick::Source => super::source::ask(shell, id, mail_ui_kit::view::Raw::Source),
                        // A draft's, never offered here; Flag ▸ only opens its colours.
                        Pick::DeleteDraft
                        | Pick::CancelSending
                        | Pick::Vip
                        | Pick::Forget
                        | Pick::Flags => {}
                    }
                },
                onclose: move |_| menu.set(More::Shut),
            }
        }
        FurtherMenus { on: shell.read().shown_of(id), summary: summary.clone(), opened: Opened::Reader, shell, anchor: tool() }
        match (further(), peek) {
            (Further::Print, _) => rsx! {
                crate::reader::print::PrintMenu { thread: id, anchor: tool(), on_close: done }
            },
            (Further::View, Some(peek)) => rsx! {
                ViewMenu { thread: id, peek, shell, anchor: tool(), on_close: done }
            },
            (Further::Unsubscribe, _) => match leave.clone().and_then(|offer| ask(&offer).map(|asked| (offer, asked))) {
                Some((offer, asked)) if leaving() != Phase::Closed => rsx! {
                    Confirm { offer, asked, phase: leaving }
                },
                _ => rsx! {},
            },
            (Further::View | Further::None, _) => rsx! {},
        }
    }
}

/// Block `sender`, the conversation's newest sender who is not the user or their domain
/// (`mail_core::rules::block`), on every account. This conversation goes to Spam now as Mark as
/// Spam takes it. One toast says both, and its Undo takes both back: the move and the block,
/// unless they were blocked already, when that block is not this gesture's.
fn block_sender(shell: Signal<Shell>, thread: ThreadId, sender: SenderPattern) {
    let client = mail_ui_kit::live::client();
    spawn(async move {
        let named = sender.to_string();
        match client.blocking().block(&sender).await {
            Ok(blocked) => {
                let made = match blocked {
                    mail_core::client::rules::block::Blocked::Made(made) => Some(made),
                    mail_core::client::rules::block::Blocked::Already(_) => None,
                };
                mail_ui_kit::motion::spam_and_offer_unblock(
                    &client,
                    shell,
                    thread,
                    made,
                    copy::toasts::blocked(&named),
                )
                .await;
            }
            Err(why) => tell(
                copy::toasts::not_blocked(&named, &mail_ui_kit::remedy::told(why)),
                Follow::Nothing,
            ),
        }
    });
}

/// Open the composer on `what` for `thread`, from the ⋯ or ⌘K; a refusal (no list address, no
/// body yet) is the composer's to say.
pub fn compose_on(shell: Signal<Shell>, thread: ThreadId, what: Composes) {
    let client = mail_ui_kit::live::client();
    // The peek ends before the composer opens: it writes the shell.
    let writes = Writes::On(shell.peek().shown_of(thread), what);
    spawn(async move {
        open_composer(&client, shell, writes).await;
    });
}

/// `items` with the chords of those that have one of mailo's own (Show All Headers, View Source)
/// beside them, as the window's keymap has them now.
fn with_keys(
    items: Vec<ui_components::components::menus::item::item::MenuItem<Pick>>,
) -> Vec<ui_components::components::menus::item::item::MenuItem<Pick>> {
    use mail_ui_kit::actions::{Own, tip_own};
    use ui_components::components::menus::item::item::MenuItem as Row;
    items
        .into_iter()
        .map(|item| {
            let own = match &item {
                Row::Item {
                    value: Pick::Headers,
                    ..
                } => Some(Own::ShowHeaders),
                Row::Item {
                    value: Pick::Source,
                    ..
                } => Some(Own::ViewSource),
                _ => None,
            };
            match own.and_then(tip_own) {
                Some(tip) => item.with_key(tip),
                None => item,
            }
        })
        .collect()
}

/// What saving a conversation's messages came to.
#[derive(Debug, Default)]
struct Downloaded {
    /// Each file written, and the message it came out of.
    saved: Vec<(PathBuf, Option<Origin>)>,
    /// Messages with only their headers here, so nothing to write.
    absent: usize,
    /// Why it stopped before the last message, if it did.
    failed: Option<String>,
}

/// Write each of `thread`'s messages into `dir`, in the order it holds them.
async fn save_thread(client: &Client, thread: ThreadId, dir: &Path) -> Downloaded {
    let mut done = Downloaded::default();
    let messages = match client.stored().thread(thread).await {
        Ok(loaded) => loaded.messages,
        Err(error) => {
            done.failed = Some(error.to_string());
            return done;
        }
    };
    for message in messages {
        match client.export().save_eml(message, dir).await {
            Ok(Some(path)) => done
                .saved
                .push((path, mail_ui_kit::downloads::origin(client, message).await)),
            Ok(None) => done.absent += 1,
            Err(error) => {
                done.failed = Some(String::from(error));
                break;
            }
        }
    }
    done
}

/// The toast after a Download: where the files went, and what was left out.
fn downloaded_toast(saved: &[PathBuf], absent: usize, failed: Option<&str>) -> String {
    if let Some(why) = failed {
        return format!(
            "Couldn't save this conversation. ({})",
            fetch::one_line(why)
        );
    }
    let Some(first) = saved.first() else {
        return match absent {
            1 => "Nothing saved. This message isn't downloaded yet.",
            _ => "Nothing saved. These messages aren't downloaded yet.",
        }
        .to_owned();
    };
    let folder = fetch::folder_of(first).unwrap_or("Downloads");
    match (saved.len(), absent) {
        (1, 0) => mail_ui_model::copy::toasts::saved_to(first),
        (n, 0) => format!("Saved {n} messages to {folder}"),
        (n, absent) => format!(
            "Saved {n} of {} messages to {folder}. The rest aren't downloaded yet.",
            n + absent
        ),
    }
}

/// Download: save the conversation's messages, then say where. From a press, which is where a
/// task is polled.
fn download(thread: ThreadId) {
    // The bytes are here already, so nothing shows as being saved: each file joins the list
    // when it is written.
    let saving = Saving::quick();
    let client = mail_ui_kit::live::client();
    let toasts = try_consume_context::<ui_components::stack::toast_hub::ToastHub>();
    let dir = mail_ui_kit::files::save_dir();
    spawn(async move {
        let done = save_thread(&client, thread, &dir).await;
        for (path, origin) in &done.saved {
            saving.clone().end(Some(path), origin.clone());
        }
        let paths: Vec<PathBuf> = done.saved.into_iter().map(|(path, _)| path).collect();
        let text = downloaded_toast(&paths, done.absent, done.failed.as_deref());
        if let Some(toasts) = toasts {
            toasts.push(text, None);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_download_toast_says_where_and_what_was_left_out() {
        let saved = |n: usize| -> Vec<PathBuf> {
            (0..n)
                .map(|i| PathBuf::from(format!("/home/someone/Downloads/{i}.eml")))
                .collect()
        };
        let cases: &[(Vec<PathBuf>, usize, Option<&str>, &str)] = &[
            (saved(1), 0, None, "Saved to Downloads"),
            (saved(3), 0, None, "Saved 3 messages to Downloads"),
            (
                saved(2),
                1,
                None,
                "Saved 2 of 3 messages to Downloads. The rest aren't downloaded yet.",
            ),
            (
                saved(0),
                1,
                None,
                "Nothing saved. This message isn't downloaded yet.",
            ),
            (
                saved(0),
                2,
                None,
                "Nothing saved. These messages aren't downloaded yet.",
            ),
            (
                saved(1),
                0,
                Some("disk full\nmore"),
                "Couldn't save this conversation. (disk full)",
            ),
        ];
        for (saved, absent, failed, want) in cases {
            assert_eq!(downloaded_toast(saved, *absent, *failed), *want);
        }
    }

    #[test]
    fn the_view_menu_checks_the_mode_in_use_and_ends_with_a_window() {
        for current in MODES {
            let items = view_items(
                current,
                &keymap::Keymap::conventional(keymap::Platform::MacOs),
            );
            let checked: Vec<&str> = items
                .iter()
                .filter(|item| item.right == Right::Check(true))
                .map(|item| item.name.as_str())
                .collect();
            assert_eq!(checked, [current.label()]);
            assert_eq!(
                items.last().map(|item| item.key.as_str()),
                Some(mail_ui_kit::window::OPEN_KEY)
            );
        }
    }
}
