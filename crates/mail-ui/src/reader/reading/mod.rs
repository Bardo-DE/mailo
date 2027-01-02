#[cfg(feature = "anyview")]
pub mod anyview;
mod attachments;
pub mod blocks;
mod code;
mod column;
pub mod fetch;
mod fit;
mod fold;
mod follow;
mod found;
pub mod header;
mod images;
mod list_post;
mod marking;
pub mod passed_on;
pub mod peek;
mod render;
mod source;
mod subdoc;
mod thumb;
mod tone;
mod tools;
mod words;

use crate::reader::css;
use attachments::Attachments;
pub use column::reading_column;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::Snapshot;
use mail_core::client::message::Sent;
use mail_core::client::query::{Conversation, Messages};
use mail_domain::*;
use mail_logic::reader::{Drawing, FrameBody, Tone};
use mail_ui_kit::cache::{use_frames, use_looks};
use mail_ui_kit::ops::{Composes, Writes, open_composer};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::provider_chip::AccountMark;
use mail_ui_kit::style as shared;
use mail_ui_kit::text::stamp;
use mail_ui_kit::view::Raw;
use mail_ui_kit::view::Shell;
use mail_ui_kit::view::{Bar, BarListing};
use mail_ui_model::copy;
pub use peek::sweep_left_open;
pub use peek::{PeekView, peek_key};
pub use source::{RawSheet, ask as ask_raw, close as close_raw};
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
pub use tools::compose_on;
use ui_components::base::text::base::dir_of;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};
use ui_components::components::content::label::LabelStyle;
use ui_components::components::controls::chip::{Chip, ChipVariant};
use ui_components::components::overlays::empty_state::EmptyForm;
use ui_components::components::overlays::tooltip::Tooltip;
use ui_components::prelude::*;

/// Whether what is shown is unread now, as the client has the conversation read: `message` when
/// it was opened alone, else any of `thread`. A conversation not read yet, or gone, is not
/// unread: nothing here reads the store.
fn is_unread(read: &Snapshot<Option<Messages>>, thread: ThreadId, only: Option<MessageId>) -> bool {
    let Snapshot::Ready { value, .. } = read else {
        return false;
    };
    let Some(loaded) = value.as_ref().as_ref().filter(|l| l.summary.id == thread) else {
        return false;
    };
    match only {
        Some(message) => loaded
            .messages
            .iter()
            .any(|alone| alone.id == message && alone.read == ReadState::Unread),
        None => loaded.summary.read == ReadState::Unread,
    }
}

/// Mark what is shown read as showing it does: on the server too, where the server keeps flags,
/// with no toast and no undo, and the list loses its dot. A message opened alone is the only one
/// read.
fn mark_read(on: On) {
    let ticket = mail_ui_kit::live::client().act(mail_core::client::Perform {
        ops: vec![(on, Op::SetRead(ReadState::Read))],
        delete: mail_ui_kit::motion::delete_means(),
    });
    // Nothing waits on it: what it commits draws the list and the reader again.
    mail_ui_kit::motion::when_done(ticket, |_| ());
}

/// How long the text size is left alone after a press before it is written to the settings: a
/// key held down or tapped on is one write, of where it ended.
const ZOOM_SETTLES: std::time::Duration = std::time::Duration::from_millis(300);

/// Bigger, Smaller or Actual Size: the reader's text size a step along, drawn at once in this
/// window, and written to the settings once the presses stop (the other windows and the next
/// launch then draw messages at it).
pub fn zoom(step: mail_ui_model::settings::ZoomStep) {
    static PRESSES: mail_ui_kit::prefs::Latest = mail_ui_kit::prefs::Latest::new();
    let Some(mut shown) = try_consume_context::<Signal<mail_ui_model::settings::MailSettings>>()
    else {
        log::warn!("text size: the window has no settings to change");
        return;
    };
    let next = shown.peek().reading.text_zoom.stepped(step);
    shown.write().reading.text_zoom = next;
    let mine = PRESSES.press();
    let write = mail_ui_kit::prefs::change_later(move |settings| settings.reading.text_zoom = next);
    let motion = mail_ui_kit::motion::motion();
    dioxus::core::spawn_forever(async move {
        base_machine::time::clock::sleep(ZOOM_SETTLES).await;
        if !PRESSES.is_last(mine) {
            return;
        }
        if let Err(why) = write.await {
            mail_ui_kit::motion::tell_through(motion, copy::toasts::not_remembered(&why));
        }
    });
}

/// The first character of `name`, uppercased.
///
/// `chars`, not bytes: a CJK name's first byte is not a letter.
pub fn initial(name: &str) -> char {
    name.chars()
        .next()
        .and_then(|c| c.to_uppercase().next())
        .unwrap_or('?')
}

/// The sender's avatar: their first letter on the hue their address hashes to, as everywhere
/// else a person is drawn.
///
/// A message that names no sender has a letter-less, neutral one.
fn sender_face(message: &Message) -> AvatarFace {
    let (initial, tone) = match &message.from {
        Some(from) => (
            initial(from.shown()),
            AvatarTone::Person(person_hue(&from.email)),
        ),
        None => (initial(""), AvatarTone::Stack),
    };
    AvatarFace {
        initial,
        size: AvatarSize::Size34,
        tone,
        shape: AvatarShape::Round,
    }
}

/// When `message` came, as a list row writes it: the time today, a weekday this week, a date
/// beyond. The header's tooltip has the full date.
fn when_short(
    message: &Message,
    now: jiff::Timestamp,
    clock: mail_logic::when::HourCycle,
) -> String {
    mail_logic::when::listed(message.date, now, &jiff::tz::TimeZone::system(), clock)
}

/// The key [`crate::reader::unsubscribe::Lookout`] and [`crate::reader::receipt::Receipts`] are mounted under:
/// the thread and what each of its messages holds, so a body arriving asks again and another
/// thread never shows this one's answer.
fn leave_key(thread: ThreadId, bodies: &crate::reader::unsubscribe::Bodies) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bodies.hash(&mut hasher);
    format!("{thread}-{:x}", hasher.finish())
}

/// Where a reader is drawn: beside the list, or alone in a conversation's own window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReaderIn {
    /// The main window's reader pane, with its peek modes and its menu.
    #[default]
    Pane,
    /// A window of its own (`ui/window`): the window is the page, so no peek and no "Open in new
    /// window".
    Window,
}

/// The line under an open conversation's subject, starting at the side it does (`dir`): whether
/// it is muted, and its labels. Nothing
/// is drawn, and no room taken, when there is neither.
#[component]
fn ReaderTags(chips: Vec<String>, muted: bool, dir: Option<&'static str>) -> Element {
    if chips.is_empty() && !muted {
        return rsx! {};
    }
    rsx! {
        div { class: css::reader_tags, dir, role: "group", aria_label: copy::aria::LABELS_OF_THIS,
            if muted {
                mail_ui_kit::kept::MutedMark {}
            }
            for name in chips {
                span { key: "{name}", "data-chip": "{name}",
                    Chip { variant: ChipVariant::Neutral, text: name.clone() }
                }
            }
        }
    }
}

/// A conversation that is no longer there.
fn gone() -> Element {
    rsx! {
        div { class: shared::reader_empty,
            EmptyState { title: "Conversation gone" }
        }
    }
}

/// A conversation the client could not read: said, with the reason to try again, not drawn as a
/// conversation that is gone.
fn cannot_load() -> Element {
    rsx! {
        div { class: shared::reader_empty,
            EmptyState {
                form: EmptyForm::Failure,
                title: copy::status::CONVERSATION_CANNOT_LOAD,
                description: Some(copy::status::NOT_READ.to_owned().into()),
            }
        }
    }
}

/// How many outline rows stand where a conversation, or one message's body, will be.
const OUTLINE_ROWS: usize = 3;

/// Outline lines where the conversation will be, while the client reads it for the first time:
/// the pane reads as "coming", not as empty. A body that is downloading or being rendered shows
/// these same rows, so a wait is one look from opening to drawn.
pub(crate) fn loading() -> Element {
    rsx! {
        div { class: css::reader_loading, mail_ui_kit::pending::Outline { rows: OUTLINE_ROWS } }
    }
}

/// With `tools`, the reader has its toolbar, as a window's does; a reader drawn on its own has
/// none. `only` is the one message to show, when it was opened from a list of single messages
/// (`Shell::focus`); one that is not the conversation's shows the conversation whole.
#[component]
pub fn Reader(
    thread: ThreadId,
    shell: Signal<Shell>,
    #[props(default)] tools: bool,
    #[props(default)] place: ReaderIn,
    #[props(default)] only: Option<MessageId>,
    children: Element,
) -> Element {
    let client = mail_ui_kit::live::client();
    // Where the sender's name marks a VIP: this window's shell.
    use_context_provider(|| mail_ui_kit::vip::Marking { shell });
    // The read receipts the thread's messages ask about, which their headers draw a mark for.
    use_context_provider(|| crate::reader::receipt::Asks(Signal::new(Vec::new())));
    let read = mail_ui_kit::live::use_live(use_reactive!(|thread| Conversation(thread)));
    let frames = use_frames();
    let looks = use_looks();
    // The person's own addresses, as the client keeps the accounts read: no store is asked.
    let accounts = mail_ui_kit::data::use_account_rows();
    // The frames a find marks, which every message's frame below joins (`found`).
    let found = found::use_found(shell);
    // Whether ⌘F's card hangs over the top of the window, which the messages make room for.
    let finding_card = use_memo(
        move || matches!(&shell.read().bar, Bar::Open(open) if open.listing == BarListing::Message),
    );
    // Whom the person knows, which the warnings over the messages are judged against.
    let known = use_resource({
        let client = client.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(
                mail_core::client::Watch::CONTACTS | mail_core::client::Watch::ACCOUNTS,
            );
            let client = client.clone();
            async move {
                match client.phishing().known().await {
                    Ok(known) => Some(Arc::new(known)),
                    Err(why) => {
                        log::warn!("sender warnings: {why}");
                        None
                    }
                }
            }
        }
    });
    // Which of the conversation's messages are reported as phishing.
    let reported = use_resource({
        let client = client.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::THREADS);
            let ids: Vec<MessageId> = read
                .read()
                .value()
                .and_then(|value| value.as_ref().as_ref())
                .map(|loaded| loaded.messages.iter().map(|message| message.id).collect())
                // Not read yet: there is no message to ask about.
                .unwrap_or_default();
            let client = client.clone();
            async move {
                match client.phishing().reported(&ids).await {
                    Ok(reported) => reported,
                    Err(why) => {
                        log::warn!("reported messages: {why}");
                        Vec::new()
                    }
                }
            }
        }
    });
    // The client may have moved under this conversation, here or in another window.
    let _ = mail_ui_kit::live::moved_for(
        mail_core::client::Watch::THREADS
            | mail_core::client::Watch::LABELS
            | mail_core::client::Watch::ACCOUNTS
            | mail_core::client::Watch::CONTACTS
            | mail_core::client::Watch::KEYS,
    );
    // Moved when an OpenPGP or S/MIME message has been opened and has a body of its own to show,
    // so the messages are drawn again with it. The opening itself happens in `pgp::Seal`, off
    // this thread; here it is only looked up.
    let landed = use_signal(|| 0u64);
    let opened = landed();
    // The window's settings, for whose images load without asking. Not `prefs::use_settings`: a
    // reader drawn with no window around it (a test's) asks about every image rather than read
    // the person's own `settings.toml`, which is the safe way for a stray reader to be wrong.
    let settings = use_hook(try_consume_context::<Signal<mail_ui_model::settings::MailSettings>>);
    // The link a right click in a message's frame was on, which the window's frames report
    // (`original::FrameMenus`); a reader with no window around it has none. And the Copy Link
    // menu it opens.
    let frame_menus = use_signal(try_consume_context::<mail_ui_kit::original::FrameMenus>);
    let mut link_menu = use_signal(|| None::<mail_ui_kit::original::LinkAsked>);
    // The words selected in a message a right click was on (`blocks::Sandbox`), and the Copy menu
    // they open where no link was.
    let mut words_asked = use_signal(|| None::<String>);
    // A message's own menu (Show All Headers, View Source), opened by a right click on it that
    // is not on a link: which message, and where.
    let mut message_menu = use_signal(|| None::<MessageAsked>);
    // The earlier messages a press opened, and those that were unread when the conversation was
    // opened (`fold`): an earlier message is one line unless it is in either.
    let unfolded = use_signal(HashSet::<MessageId>::new);
    // The tone chosen for a message from the ⋯, and whether the window is dark at all.
    let mut chosen = use_signal(std::collections::HashMap::<MessageId, Tone>::new);
    let window_dark = tone::use_window_dark();
    let unread = use_hook(|| Rc::new(RefCell::new(HashSet::<MessageId>::new())));
    // The conversation's way out of its list, as the lookout found it, under the key it was
    // found for (`leave_key`): the ⋯ offers it only under this conversation's key.
    let way_out = use_signal(|| None::<(String, Option<crate::reader::unsubscribe::Offer>)>);
    // Whether the newest message names its list's address, under the key that was found for: the
    // ⋯ offers Reply to List only under this conversation's key.
    let list_post = use_signal(|| None::<(String, bool)>);
    // The window's consent to remote images, and this reader's claim on it; closing the reader
    // takes back what it granted.
    let consent = use_hook(|| {
        try_consume_context::<mail_ui_kit::original::Consent>().map(|consent| {
            let holder = consent.holder();
            (consent, holder)
        })
    });
    {
        let consent = consent.clone();
        let menus = frame_menus.peek().clone();
        use_drop(move || {
            if let Some((consent, holder)) = consent {
                if let Some(menus) = menus {
                    menus.shut(holder, &[]);
                }
                consent.release(holder);
            }
        });
    }
    use_link_questions(shell, consent.as_ref().map(|(_, holder)| *holder));
    // The images each shown message's frame embeds, as last drawn, for a click on one of them in
    // the frame (`original::FrameImages`) to open in Peek.
    let embedded = use_hook(|| Rc::new(RefCell::new(Embedded::new())));
    use_frame_images(
        shell,
        consent.as_ref().map(|(_, holder)| *holder),
        embedded.clone(),
        client.clone(),
    );
    // Showing a conversation reads it: an unread one is marked read once it is drawn, after
    // the wait `reading.mark_read` asks for, or never (`marking`). The messages that were unread
    // as it opened stay unfolded: the render gathered them into `unread` before this runs.
    let pending = use_hook(|| Rc::new(RefCell::new(marking::Pending::default())));
    {
        let pending = pending.clone();
        use_drop(move || pending.borrow_mut().left());
    }
    // Decided when the conversation is first shown, once the client has read it (what is unread
    // cannot be told before), and again for a message that arrives while it is on screen. A
    // reading that follows a commit (the one this effect's own mark makes, or a person marking
    // it unread) brings no new message, and decides nothing again.
    let decided = use_hook(|| Rc::new(RefCell::new(marking::Decided::default())));
    {
        use_effect(use_reactive!(|thread, only| {
            let now: Snapshot<Option<Messages>> = (*read.read()).clone();
            let Snapshot::Ready { value, .. } = &now else {
                return;
            };
            let Some(loaded) = value
                .as_ref()
                .as_ref()
                .filter(|loaded| loaded.summary.id == thread)
            else {
                return;
            };
            let messages = loaded
                .messages
                .iter()
                .filter(|message| only.is_none_or(|alone| alone == message.id))
                .map(|message| (message.id, message.read == ReadState::Unread));
            if !decided.borrow_mut().news((thread, only), messages) {
                return;
            }
            let reading = settings
                .map(|settings| settings.peek().reading.clone())
                // A reader with no window around it (a test's) marks read on open, as ever.
                .unwrap_or_default();
            let unread = is_unread(&now, thread, only);
            match marking::on_show(reading.mark_read, reading.mark_read_delay, unread) {
                marking::Mark::Now => {
                    pending.borrow_mut().left();
                    mark_read(On::of(thread, only));
                }
                marking::Mark::Leave => pending.borrow_mut().left(),
                marking::Mark::After(wait) => {
                    pending
                        .borrow_mut()
                        .shown(thread, base_machine::time::clock::now(), wait);
                    let pending = pending.clone();
                    spawn(async move {
                        base_machine::time::clock::sleep(wait).await;
                        let due = pending
                            .borrow_mut()
                            .due(thread, base_machine::time::clock::now());
                        if due && is_unread(&read.peek(), thread, only) {
                            mark_read(On::of(thread, only));
                        }
                    });
                }
            }
        }));
    }
    // The conversation as the client keeps it read. A value for another conversation (the last
    // one's, shown while this one is read) is never drawn under this one.
    let snapshot = read();
    let held = snapshot.value().cloned();
    let loaded = match held.as_deref() {
        Some(Some(loaded)) if loaded.summary.id == thread => loaded,
        Some(None) if matches!(snapshot, Snapshot::Ready { .. }) => return gone(),
        _ if matches!(snapshot, Snapshot::Failed { .. }) => return cannot_load(),
        _ => return loading(),
    };
    let only = only.filter(|message| loaded.messages.iter().any(|held| held.id == *message));
    // Read here, in the render, so adding a trusted sender or changing the mode draws the reader
    // again with the images it now allows.
    let reading = settings
        .map(|settings| settings.read().reading.clone())
        .unwrap_or_default();
    // A message with both bodies is rendered, and looked up, as the setting prefers.
    frames.prefer(reading.prefer_plain_text.into());
    // "Load remote images: Never": nothing remote loads, by press or by setting, and nothing
    // offers to load it.
    let block_all = reading.remote_images == mail_ui_model::settings::LoadRemoteImages::Never;
    // Images that cannot be fetched the way Privacy says are not fetched another way: the line
    // over the message says so, where it would offer Load Images.
    let route_problem = mail_ui_kit::prefs::route_problem();
    let pressed = shell.read().shows_images() && !block_all;
    let peek = shell.read().peek;
    // What this reader sent to be rendered off the thread, and the count that moves when some of
    // it lands (`render::render_later`).
    let sent = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(Sent::default())));
    let rendered_later = use_signal(|| 0u64);
    let _ = rendered_later();
    // The same for senders' checks, on which whether a message's images load can turn
    // (`images::look_later`).
    let looked = use_hook(|| Rc::new(RefCell::new(images::Checked::default())));
    let checked_later = use_signal(|| 0u64);
    let _ = checked_later();
    // What was rendered off the frame and is not in the cache (`render::drawn_or_later`).
    let kept = use_hook(|| Rc::new(RefCell::new(render::Kept::default())));
    let mut wanted = Vec::new();
    let mut later = Vec::new();
    // Not read yet: nothing is known to be reported.
    let reported = reported.read().clone().unwrap_or_default();
    // Newest first, so the message the conversation opens on is the one the frame's room goes
    // to; drawn oldest first as before.
    //
    // Whether images load is decided per message, not per conversation: "Show images" allows
    // every message in it, and the settings ([`images::auto_allow`]) allow each message on its
    // own sender's standing. A thread where a trusted sender's newsletter was answered by a
    // stranger loads the newsletter's images and asks about the stranger's, and a forged message
    // dropped into a trusted sender's thread gains nothing from the thread it is in. The render
    // and its cache entry are already per message and keyed by the policy (`cache`), and the
    // Original frames' consent lists each message's fetches apart (`ui/original`), so nothing
    // has to be shared between messages that would let one's allowance reach another.
    // Where the conversation is read from: a message in Trash is drawn there, and left out elsewhere.
    let from = mail_ui_kit::bin::filed_shown(&shell.read());
    let mut shown: Vec<(Message, Option<Arc<FrameBody>>, bool, bool)> = loaded
        .messages
        .iter()
        .rev()
        .filter(|message| match only {
            Some(alone) => alone == message.id,
            None => mail_logic::conversation::shown_in(message, &loaded.messages, from),
        })
        .cloned()
        .map(|message| {
            // A body decrypted without proof it is unchanged never loads remote content, and is
            // offered no button to: the seal's line says why (`Looks::opened_may_load_remote`).
            // A message reported as phishing loads nothing either.
            let may = looks.opened_may_load_remote(&message)
                && !block_all
                && !reported.contains(&message.id);
            let showing = may
                && (pressed
                    || images::auto_allow_message(
                        &reading,
                        &looks,
                        &looked.borrow(),
                        &message,
                        &mut wanted,
                    ));
            let policy = if block_all {
                Shell::policy_blocked()
            } else {
                shell.read().policy_with(showing)
            };
            let mut frame = |policy| {
                render::drawn_or_later(
                    &frames,
                    &kept.borrow(),
                    opened,
                    &message,
                    policy,
                    &sent.borrow(),
                    &mut later,
                )
            };
            // Both renderings are remembered (`cache`), under their own policies, so a message
            // whose banner needs the blocked count while the images are shown parses once, ever.
            let body = frame(policy);
            let remote = match &body {
                _ if !may => false,
                Some(body) if body.blocked_remote() => true,
                Some(body) if showing && body.frame_html().is_some() => {
                    frame(mail_logic::reader::SanitizePolicy::FRAME)
                        .is_some_and(|it| it.blocked_remote())
                }
                _ => false,
            };
            (message, body, remote, showing)
        })
        .collect();
    shown.reverse();
    found.order(shown.iter().map(|(message, ..)| message.id).collect());
    *embedded.borrow_mut() = shown
        .iter()
        .map(|(message, body, ..)| {
            let images = body.as_deref().map(FrameBody::embedded).unwrap_or_default();
            (message.id, images.to_vec())
        })
        .collect();
    if !later.is_empty() {
        render::render_later(
            frames.clone(),
            client.clone(),
            later,
            sent.clone(),
            kept.clone(),
            opened,
            rendered_later,
        );
    }

    // The consent, as the Original frames' network reads it (`ui/original`): written here, in the
    // render, so a frame that reloads with the consented markup finds it already granted, and
    // taken back by the same render that stops showing the images (open, select, close all
    // clear `show_remote_images`; a trusted sender taken off the list, or the mode set back to
    // Ask, draws the reader again without them). Only the launched window, or a harness, provides
    // one.
    if let Some((consent, holder)) = &consent {
        // Only the messages whose images are shown: one the settings left blocked in a thread
        // where another loads keeps its frame's requests refused.
        let allowed = shown.iter().any(|(.., showing)| *showing).then(|| {
            shown
                .iter()
                .filter(|(.., showing)| *showing)
                .map(|(message, body, ..)| {
                    let fetches = body.as_deref().map(FrameBody::frame_fetches);
                    (message.id, fetches.unwrap_or_default().to_vec())
                })
                .collect()
        });
        consent.hold(*holder, thread, allowed);
        // A reported message's links are dead.
        if let Some(menus) = frame_menus.peek().as_ref() {
            menus.shut(*holder, &reported);
        }
    }

    // What the list lookup is a function of. Ids and blob ids only: nothing here reads a blob.
    let bodies: crate::reader::unsubscribe::Bodies = shown
        .iter()
        .map(|(message, ..)| (message.id, message.body.raw()))
        .collect();
    let leave_key = leave_key(thread, &bodies);
    let leave = way_out
        .read()
        .as_ref()
        .filter(|(found, _)| *found == leave_key)
        .map(|(_, offer)| offer.clone());
    let list = list_post
        .read()
        .as_ref()
        .filter(|(found, _)| *found == leave_key)
        .map(|(_, named)| *named);
    let sought = leave.is_some() && list.is_some();
    // An encrypted message's subject travels inside it; the outside says `...`. A message shown
    // alone is titled with its own.
    let titled = match only {
        Some(_) => shown.first().map(|(message, ..)| message.subject.clone()),
        None => None,
    }
    .unwrap_or_else(|| loaded.summary.subject.clone());
    let subject = shown
        .iter()
        .find(|(message, ..)| message.subject == titled)
        .and_then(|(message, ..)| looks.opened_subject(message))
        .unwrap_or(titled);
    // A message with no subject is titled as its row says it.
    let subject = if subject.trim().is_empty() {
        copy::empty::NO_SUBJECT.to_owned()
    } else {
        subject
    };
    // How many messages there are, and the moment their dates are written against: the newest
    // says everything in its header, the rest who and when.
    let count = shown.len();
    unread.borrow_mut().extend(
        shown
            .iter()
            .filter(|(message, ..)| message.read == ReadState::Unread)
            .map(|(message, ..)| message.id),
    );
    let folds: Vec<fold::Fold> = shown
        .iter()
        .enumerate()
        .map(|(at, (message, ..))| {
            let held =
                unread.borrow().contains(&message.id) || unfolded.read().contains(&message.id);
            fold::fold_at(
                at,
                count,
                if held {
                    fold::Hold::Open
                } else {
                    fold::Hold::Nothing
                },
            )
        })
        .collect();
    let now = mail_ui_kit::clock::now();
    let hours = mail_ui_kit::clock::hours();
    // The images line, only while images are held back: it is drawn on the newest such message
    // and asks about its sender. Images once shown say nothing more.
    let blocked = shown
        .iter()
        .zip(&folds)
        .rev()
        .find(|((_, _, remote, showing), fold)| {
            // With no usable route even images that would load are held, and the line says why.
            !block_all
                && **fold == fold::Fold::Open
                && *remote
                && (route_problem.is_some() || !showing)
        })
        .map(|((message, ..), _)| message.clone());
    // "Always load from" the blocked sender: offered where it could ever load their images
    // (not under `Always`, which already would; not in Junk, which is always asked about), and
    // never to a sender who is not provably who the address says: trusting a forged address would
    // trust everyone who forges it next.
    // Until the sender's checks are known it is not offered; it appears when they land.
    let offer = blocked.as_ref().and_then(|message| {
        // A message with no sender has nobody to always load from.
        let from = message.from.as_ref()?;
        let worth = route_problem.is_none()
            && reading.remote_images != mail_ui_model::settings::LoadRemoteImages::Always
            && message.mailbox != MailboxRole::Spam;
        if !worth {
            return None;
        }
        let passed = images::dmarc_known(&looks, &looked.borrow(), message, &mut wanted)?;
        passed.then(|| from.email.key())
    });
    if !wanted.is_empty() {
        let messages = shown.iter().map(|(message, ..)| message.clone()).collect();
        images::look_later(
            looks.clone(),
            client.clone(),
            messages,
            wanted,
            looked.clone(),
            checked_later,
        );
    }
    // A protected message opened to a body lists what is attached inside it; its stored parts
    // are its wrapping.
    let attached: Vec<_> = shown
        .iter()
        .map(|(message, body, ..)| {
            mail_ui_kit::pgp::attachments(&looks, message).unwrap_or_else(|| {
                let drawn = body.as_deref().map(FrameBody::embedded).unwrap_or_default();
                attachments::not_in_the_text(message, drawn)
            })
        })
        .collect();

    // The message the ⋯ › Save Attachments… means, among those whose files are drawn.
    let files = attachments::files_meant(
        &shown
            .iter()
            .zip(&attached)
            .zip(&folds)
            .filter(|(_, fold)| **fold != fold::Fold::Folded)
            .map(|(((message, ..), rows), _)| (message.id, rows.len()))
            .collect::<Vec<_>>(),
        only,
    );
    // The tone each shown message is in, and the one the ⋯ offers to change.
    let tones: Vec<(MessageId, Tone, bool)> = shown
        .iter()
        .zip(&folds)
        .filter(|(_, fold)| **fold != fold::Fold::Folded)
        .filter_map(|((message, body, ..), _)| match body.as_deref() {
            Some(FrameBody::Present { plain, drawing, .. }) => Some((
                message.id,
                tone::tone_of(
                    window_dark,
                    reading.dark_messages,
                    chosen.read().get(&message.id).copied(),
                    *plain,
                    *drawing,
                ),
                *drawing != Drawing::Light,
            )),
            _ => None,
        })
        .collect();
    let lightness = window_dark.then(|| tone::meant(&tones, only)).flatten();
    // The person's own addresses, for the header to leave out a To line of only them.
    let yours: Vec<String> = accounts
        .read()
        .iter()
        .map(|row| row.address.trim().to_lowercase())
        .collect();
    // Which account it came to, said while there are several to tell apart.
    let via = {
        let accounts = accounts.read();
        (accounts.len() > 1)
            .then(|| AccountMark::of(&loaded.summary.account, &accounts))
            .flatten()
    };
    // What the toolbar acts on: the message shown alone, or the conversation.
    let meant = only
        .and_then(|only| shown.iter().find(|(message, ..)| message.id == only))
        .map_or_else(
            || loaded.summary.clone(),
            |(message, ..)| mail_core::client::conversation::alone(message, &loaded.summary),
        );
    let listed = mail_ui_kit::bin::filed_shown(&shell.read());
    let meant = mail_core::client::conversation::seen_in(listed, &meant);
    let chips = shell.read().label_names(&meant.labels);
    let toolbar = tools::toolbar_ops(&mail_core::client::conversation::allowed_actions(&meant));
    rsx! {
        div { class: css::reader_head,
            div { class: shared::head_row,
                div { class: shared::bar_tools,
                    if tools {
                        tools::ReaderTools { summary: meant.clone(), ops: toolbar.clone(), shell }
                        tools::ReaderMore {
                            summary: meant.clone(),
                            toolbar: toolbar.clone(),
                            peek: (place == ReaderIn::Pane).then_some(peek),
                            shell,
                            leave: leave.flatten(),
                            list: list == Some(true),
                            looked: sought,
                            files,
                            lightness,
                            on_tone: move |(message, tone)| {
                                chosen.write().insert(message, tone);
                            },
                        }
                    }
                }
            }
            h2 { dir: dir_of(&subject),
                if loaded.summary.star == Star::Starred {
                    Tooltip { text: mail_ui_model::copy::aria::flagged(loaded.summary.flag),
                        span { class: css::flag_mark, "data-hue": loaded.summary.flag.as_str(),
                            role: "img", aria_label: mail_ui_model::copy::aria::flagged(loaded.summary.flag),
                            ui_components::style::icon::render::Glyph { icon: Icon::Star, size: IconSize::Compact }
                        }
                    }
                }
                Label { text: subject.clone(), style: LabelStyle::Title, common: mail_ui_kit::common::classed(css::reader_subject) }
            }
            ReaderTags { chips, muted: meant.mute == Mute::Muted, dir: dir_of(&subject) }
            crate::reader::receipt::Receipts { key: "{leave_key}", bodies: bodies.clone(), settled: !is_unread(&snapshot, thread, only) }
            crate::reader::unsubscribe::Lookout { key: "{leave_key}", thread, bodies: bodies.clone(), tag: leave_key.clone(), found: way_out }
            list_post::PostLookout { key: "{leave_key}", thread, bodies: bodies.clone(), tag: leave_key.clone(), found: list_post }
        }
        div { class: css::reader_body,
            if finding_card() {
                div { class: css::find_room }
            }
            for (at, (((message, body, ..), (files, attached)), fold)) in shown.into_iter().zip(attached.into_iter().map(|rows| (!rows.is_empty(), rows))).zip(folds).enumerate() {
                article { key: "{message.id}", class: css::frame,
                    // What is in the message's box (`reader.css`): its page, then its files.
                    "data-page": !matches!(body.as_deref(), Some(FrameBody::NotFetched)),
                    "data-files": files,
                    oncontextmenu: {
                        let id = message.id;
                        move |event: MouseEvent| {
                            let asked = frame_menus.peek().as_ref().and_then(|menus| menus.take());
                            let words = words_asked.take();
                            event.prevent_default();
                            event.stop_propagation();
                            match asked {
                                Some(asked) => link_menu.set(Some(asked)),
                                None => {
                                    let at = event.client_coordinates();
                                    message_menu.set(Some(MessageAsked {
                                        message: id,
                                        text: words,
                                        at: Point { x: Px(at.x as f32), y: Px(at.y as f32) },
                                    }));
                                }
                            }
                        }
                    },
                    if fold == fold::Fold::Folded {
                        fold::FoldedLine {
                            message: message.clone(),
                            when: (when_short(&message, now, hours), stamp(&message, hours)),
                            unfolded,
                        }
                    }
                    if fold != fold::Fold::Folded {
                        header::MessageHead {
                            detail: header::detail_at(at, count),
                            when: (when_short(&message, now, hours), stamp(&message, hours)),
                            extras: (header::detail_at(at, count) == header::Detail::Full).then(|| header::Extras {
                                checked: (message.id, message.body.raw()),
                                landed,
                            }),
                            message: message.clone(),
                            yours: yours.clone(),
                            // One of the person's own came to nobody: From says which it is.
                            via: via.clone().filter(|_| !loaded.sent(&message)),
                        }
                    }
                    if fold != fold::Fold::Folded {
                        crate::reader::warning::Warning {
                            key: "{message.id}-{message.body.raw():?}-warning",
                            message: message.clone(),
                            body: body.clone(),
                            known: known.read().clone().flatten(),
                            reported: reported.contains(&message.id),
                            on_withdraw: move |()| mail_ui_kit::motion::withdraw_phishing(shell, thread),
                        }
                    }
                    if fold != fold::Fold::Folded {
                        code::CodeLine {
                            key: "{message.id}-{message.body.raw():?}-code",
                            message: message.id,
                            body: message.body.raw(),
                        }
                    }
                    if fold != fold::Fold::Folded && blocked.as_ref().is_some_and(|blocked| blocked.id == message.id) {
                            ImagesHidden { shell, offer: offer.clone(), problem: route_problem }
                    }
                    if fold != fold::Fold::Folded && body.as_deref().is_some_and(FrameBody::cut_short) {
                        p { role: "status",
                            Label { text: mail_ui_model::copy::status::CUT_SHORT, role: ui_components::components::content::label::LabelRole::Secondary, style: LabelStyle::Footnote }
                        }
                    }
                    if fold != fold::Fold::Folded {
                        mail_ui_kit::pgp::Seal {
                            key: "{message.id}-{message.body.raw():?}",
                            message: message.id,
                            account: message.account.clone(),
                            body: message.body.raw(),
                            from: message.from.as_ref().map(|from| from.email.to_string()),
                            landed,
                        }
                    }
                    if fold != fold::Fold::Folded {
                        crate::reader::invite::Invitation {
                            key: "{message.id}-{message.body.raw():?}",
                            message: message.id,
                            body: message.body.raw(),
                        }
                    }
                    if fold != fold::Fold::Folded {
                        match body.as_deref() {
                            // Being rendered off the thread: the page's box, its edges not drawn
                            // yet, holding the same outline a download shows.
                            None => rsx! {
                                div { key: "{message.id}-rendering", class: css::message_page, aria_busy: "true",
                                    {loading()}
                                }
                            },
                            Some(FrameBody::NotFetched) => rsx! {
                                fetch::BodyPane {
                                    key: "{message.id}-pane",
                                    message: message.id,
                                    account: message.account.clone(),
                                    landed,
                                }
                            },
                            Some(FrameBody::Present { html, plain, drawing, .. }) => rsx! {
                                blocks::MessageView {
                                    tone: tones
                                        .iter()
                                        .find(|(id, ..)| *id == message.id)
                                        .map(|(_, tone, _)| *tone)
                                        .unwrap_or_default(), // every frame drawn has one
                                    drawing: *drawing,
                                    holder: consent.as_ref().map(|(_, holder)| *holder),
                                    message_id: message.id,
                                    html: html.clone(),
                                    plain: *plain,
                                    fit: at + 1 < count,
                                    asked: words_asked,
                                }
                            },
                        }
                    }
                    // After the body, where Mail shows a message's files: Tab passes through the
                    // frame to them (Blitz 4ca21b12).
                    if fold != fold::Fold::Folded && !attached.is_empty() {
                            Attachments {
                                key: "{message.id}-{message.body.raw():?}",
                                message: message.id,
                                body: message.body.raw(),
                                rows: attached,
                                account: accounts
                                    .read()
                                    .iter()
                                    .find(|row| row.id == message.account)
                                    .map_or_else(|| copy::errors::THIS_ACCOUNT.to_owned(), |row| row.address.clone()),
                                shell,
                            }
                    }
                }
            }
            if let Some(asked) = link_menu() {
                LinkMenu { asked, menus: frame_menus, open: link_menu, shell }
            }
            if let Some(asked) = message_menu() {
                MessageMenu {
                    trash: trashes(&loaded.messages, thread, only, asked.message),
                    report: if reported.contains(&asked.message) {
                        Reporting::Withdraw
                    } else if loaded.messages.iter().any(|message| {
                        message.id == asked.message
                            && !matches!(message.mailbox, MailboxRole::Sent | MailboxRole::Drafts)
                    }) {
                        Reporting::Report
                    } else {
                        Reporting::Neither
                    },
                    thread,
                    asked,
                    open: message_menu,
                    shell,
                }
            }
            {children}
        }
    }
}

/// A press on a link that names another site, in a frame this reader drew (`holder`), asks in
/// this window before anything opens (`mail_ui_kit::original::LinkAlert`).
fn use_link_questions(shell: Signal<Shell>, holder: Option<mail_ui_kit::original::Holder>) {
    let questions = use_hook(|| {
        try_consume_context::<mail_ui_kit::original::FrameMenus>().map(|menus| menus.questions())
    });
    use_future(move || {
        let questions = questions.clone();
        let mut shell = shell;
        async move {
            let (Some(mut questions), Some(holder)) = (questions, holder) else {
                return;
            };
            while let Some(asking) = questions.next().await {
                let ours = asking
                    .tag
                    .as_deref()
                    .and_then(mail_ui_kit::original::Holder::of_tag)
                    .is_some_and(|(by, _)| by == holder);
                if ours {
                    shell.write().link_question = Some(asking.question);
                }
            }
        }
    });
}

/// Each shown message and the images its frame embeds (`FrameBody::embedded`).
type Embedded = Vec<(MessageId, Vec<mail_domain::mime::EmbeddedImage>)>;

/// On Blitz, a click on an image in an Original frame is reported by the UI kit outside any component
/// (`ui/original/links.rs`). One in a frame this reader drew (its tag names `holder`), drawn from
/// one of that message's own parts, opens the part in Peek, as its tile in the strip does. Any
/// other image, a remote one among them, does nothing.
fn use_frame_images(
    shell: Signal<Shell>,
    holder: Option<mail_ui_kit::original::Holder>,
    embedded: Rc<RefCell<Embedded>>,
    client: Client,
) {
    let images = use_hook(|| {
        try_consume_context::<mail_ui_kit::original::FrameImages>().map(|images| images.listen())
    });
    use_future(move || {
        let images = images.clone();
        let embedded = embedded.clone();
        let client = client.clone();
        async move {
            let (Some(mut images), Some(holder)) = (images, holder) else {
                return;
            };
            while let Some(clicked) = images.next().await {
                let Some((by, message)) = mail_ui_kit::original::Holder::of_tag(&clicked.tag)
                else {
                    continue;
                };
                if by != holder {
                    continue;
                }
                let cid = embedded
                    .borrow()
                    .iter()
                    .find(|(id, _)| *id == message)
                    .and_then(|(_, images)| mail_domain::mime::drawn_from(&clicked.src, images));
                if let Some(cid) = cid {
                    peek::open_inline(shell, &client, message, &cid).await;
                }
            }
        }
    });
}

/// One quiet line over the newest message whose remote images are held back: they are hidden,
/// and Load Images shows this conversation's. `offer` is the sender whose images could load from
/// now on, where that is safe to offer (Always Load from). Not a banner: nothing is wrong. When
/// the relay or proxy chosen in Privacy cannot be used (`problem`), the line says so instead and
/// offers nothing: the images are not fetched straight to make up for it.
#[component]
fn ImagesHidden(
    shell: Signal<Shell>,
    offer: Option<String>,
    problem: Option<mail_ui_model::settings::RouteProblem>,
) -> Element {
    use mail_ui_model::copy::{controls, status};
    use ui_components::components::controls::button_model::Bezel;
    use ui_components::root::common::Common;
    if let Some(problem) = problem {
        return rsx! {
            p { class: shared::quiet_line, "data-about": "images", role: "status",
                Label { text: status::images_not_routed(problem), role: ui_components::components::content::label::LabelRole::Secondary, style: LabelStyle::Footnote }
            }
        };
    }
    rsx! {
        p { class: shared::quiet_line, "data-about": "images", role: "status",
            Label { text: status::IMAGES_HIDDEN, role: ui_components::components::content::label::LabelRole::Secondary, style: LabelStyle::Footnote }
            Button {
                bezel: Bezel::Inline,
                label: controls::LOAD_IMAGES,
                common: Common { aria_label: Some(controls::LOAD_IMAGES.to_owned()), ..Common::default() },
                onclick: on_primary(move || {
                    shell.write().read_on(|reading| reading.show_remote_images = true);
                    mail_ui_kit::host::Host::focus_app();
                }),
            }
            if let Some(email) = offer {
                Button {
                    bezel: Bezel::Inline,
                    label: controls::always_load_from(&email),
                    common: Common { aria_label: Some(controls::always_load_from(&email)), ..Common::default() },
                    onclick: on_primary(move || {
                        // The sender joins the list, and under Ask the mode becomes Trusted
                        // (`ReadingSettings::trust_images_from`); written to settings.toml and told
                        // to the other windows.
                        let email = email.clone();
                        mail_ui_kit::prefs::remember(|settings| {
                            settings.reading.trust_images_from(&email);
                        });
                        // This conversation's images now, whatever the write did.
                        shell.write().read_on(|reading| reading.show_remote_images = true);
                        mail_ui_kit::host::Host::focus_app();
                    }),
                }
            }
        }
    }
}

/// Open Link, Preview Link and Copy Link, at the pointer, for a link a right click in a message's
/// frame was on. Preview Link shows where it goes in Peek (`peek::open_link`).
#[component]
fn LinkMenu(
    asked: mail_ui_kit::original::LinkAsked,
    menus: Signal<Option<mail_ui_kit::original::FrameMenus>>,
    open: Signal<Option<mail_ui_kit::original::LinkAsked>>,
    shell: Signal<Shell>,
) -> Element {
    let mut open = open;
    let at = Rect {
        origin: asked.at,
        size: Size {
            width: Px(0.0),
            height: Px(0.0),
        },
    };
    let href = asked.href.clone();
    let text = asked.text.clone();
    let tag = asked.tag.clone();
    rsx! {
        mail_ui_kit::menu::Floating {
            anchor: None,
            placed: Some(at),
            title: String::new(),
            items: link_items(),
            on_pick: move |key: String| {
                open.set(None);
                match key.as_str() {
                    COPY_LINK => mail_ui_kit::host::Host::copy(&href),
                    PREVIEW_LINK => peek::open_link(
                        shell,
                        mail_ui_kit::view::LinkCard { text: text.clone(), href: href.clone() },
                    ),
                    OPEN_LINK => {
                        if let Some(menus) = menus.peek().as_ref() {
                            menus.follow(tag.as_deref(), &text, &href);
                        }
                    }
                    _ => {}
                }
            },
            on_close: move |_| open.set(None),
        }
    }
}

/// A right click on a message, not on a link: which message, the words selected in it (if any),
/// and where the pointer is, in the window's coordinates.
#[derive(Debug, Clone, PartialEq)]
struct MessageAsked {
    message: MessageId,
    text: Option<String>,
    at: Point,
}

/// What Move to Trash on `message` of `messages` moves: that message, or the conversation when
/// there is nothing of it left elsewhere, so that it leaves the list as a conversation does.
/// `None` for one already there. `only` is the message the reader shows alone.
fn trashes(
    messages: &[Message],
    thread: ThreadId,
    only: Option<MessageId>,
    message: MessageId,
) -> Option<On> {
    let asked = messages.iter().find(|held| held.id == message)?;
    if asked.mailbox == MailboxRole::Trash {
        return None;
    }
    let last = messages
        .iter()
        .all(|held| held.id == message || held.mailbox == MailboxRole::Trash);
    Some(match only {
        None if last => On::Conversation(thread),
        Some(_) | None => On::Message(thread, message),
    })
}

/// Copy and Search… (for the words selected: on the clipboard as ⌘C would put them, and in the
/// search panel), Reply, Reply All, Forward, Move to Trash, Print…, Show All
/// Headers and View Source, at the pointer, for the message a right click was on. Each acts on
/// that message.
#[component]
fn MessageMenu(
    asked: MessageAsked,
    thread: ThreadId,
    /// What Move to Trash moves, when the message is not there already.
    trash: Option<On>,
    report: Reporting,
    open: Signal<Option<MessageAsked>>,
    shell: Signal<Shell>,
) -> Element {
    let mut open = open;
    let keys = use_keys();
    let placed = Rect {
        origin: asked.at,
        size: Size {
            width: Px(0.0),
            height: Px(0.0),
        },
    };
    let message = asked.message;
    let text = asked.text.clone();
    let passage = text.as_deref().and_then(mail_ui_kit::quick::passage);
    // A message that asks for a read receipt offers the two answers here as well as in its mark.
    let question = crate::reader::receipt::question_of(message);
    rsx! {
        mail_ui_kit::menu::Floating {
            anchor: None,
            placed: Some(placed),
            title: String::new(),
            items: keys.with_keymap(|keymap| {
                message_items(keymap, text.as_deref(), trash.is_some(), question.is_some(), report)
            }),
            on_pick: move |key: String| {
                open.set(None);
                if let Some(answer) = crate::reader::receipt::answer_of(&key) {
                    crate::reader::receipt::give(message, answer);
                    return;
                }
                let raw = match key.as_str() {
                    COPY => {
                        if let Some(text) = &asked.text {
                            mail_ui_kit::host::Host::copy(text);
                        }
                        return;
                    }
                    SEARCH => {
                        if let Some(passage) = &passage {
                            mail_ui_kit::summon::summon_for(shell, passage);
                        }
                        return;
                    }
                    REPLY => return compose_on_message(shell, thread, message, Composes::Reply(ReplyScope::Sender)),
                    REPLY_ALL => return compose_on_message(shell, thread, message, Composes::Reply(ReplyScope::All)),
                    FORWARD => return compose_on_message(shell, thread, message, Composes::Forward),
                    TRASH => {
                        if let Some(on) = trash {
                            mail_ui_kit::motion::act(&mail_ui_kit::live::client(), shell, on, Op::Trash);
                        }
                        return;
                    }
                    PRINT => {
                        crate::reader::print::print(crate::reader::print::Job {
                            thread,
                            pages: mail_logic::reader::Pages::Flow,
                            only: Some(message),
                        });
                        return;
                    }
                    SHOW_HEADERS => Raw::Headers,
                    VIEW_SOURCE => Raw::Source,
                    REPORT_PHISHING => {
                        let mut shell = shell;
                        shell.write().reporting = Some(thread);
                        return;
                    }
                    NOT_PHISHING => {
                        mail_ui_kit::motion::withdraw_phishing(shell, thread);
                        return;
                    }
                    _ => return,
                };
                source::ask_message(shell, message, raw);
            },
            on_close: move |_| open.set(None),
        }
    }
}

/// Open the composer on `message` of `thread`. The task is the window's: the menu that asked is
/// gone as soon as it was picked.
fn compose_on_message(shell: Signal<Shell>, thread: ThreadId, message: MessageId, what: Composes) {
    let client = mail_ui_kit::live::client();
    let writes = Writes::On(On::Message(thread, message), what);
    dioxus::core::spawn_forever(async move {
        open_composer(&client, shell, writes).await;
    });
}

const COPY: &str = "copy";
const REPLY: &str = "reply";
const REPLY_ALL: &str = "reply-all";
const FORWARD: &str = "forward";
const TRASH: &str = "trash";
const PRINT: &str = "print";
const SEARCH: &str = "search";
const SHOW_HEADERS: &str = "show-headers";
const VIEW_SOURCE: &str = "view-source";
const REPORT_PHISHING: &str = "report-phishing";
const NOT_PHISHING: &str = "not-phishing";

/// Which of Report Phishing and Not Phishing a message's menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reporting {
    /// The person's own mail, which nobody reports.
    Neither,
    Report,
    /// Reported already: the report can be taken back.
    Withdraw,
}

/// A message's own menu's rows, each with its chord as `keymap` has it, `words` being those
/// selected in it.
fn message_items(
    keymap: &keymap::Keymap,
    words: Option<&str>,
    trash: bool,
    receipt: bool,
    report: Reporting,
) -> Vec<mail_ui_kit::menu::MenuItem> {
    use mail_ui_kit::actions::{Own, hint_own};
    use mail_ui_kit::menu::{MenuItem, Right};
    let rows: Vec<MenuItem> = [
        (
            SHOW_HEADERS,
            mail_ui_model::copy::menus::SHOW_ALL_HEADERS,
            Icon::ListTree,
            Own::ShowHeaders,
        ),
        (
            VIEW_SOURCE,
            mail_ui_model::copy::menus::VIEW_SOURCE,
            Icon::FileCode,
            Own::ViewSource,
        ),
    ]
    .into_iter()
    .map(|(key, name, icon, own)| MenuItem {
        right: hint_own(keymap, own).map_or(Right::None, Right::Shortcut),
        ..MenuItem::icon(key, icon, name)
    })
    .collect();
    let copy = words.map(|_| MenuItem::icon(COPY, Icon::Copy, mail_ui_model::copy::menus::COPY));
    let search = words
        .and_then(mail_ui_kit::quick::passage)
        .map(|_| MenuItem::icon(SEARCH, Icon::Search, mail_ui_model::copy::menus::SEARCH_FOR));
    let receipt = receipt
        .then(crate::reader::receipt::items)
        .unwrap_or_default();
    let report = match report {
        Reporting::Neither => None,
        Reporting::Report => Some(MenuItem::icon(
            REPORT_PHISHING,
            Icon::TriangleAlert,
            mail_ui_model::copy::menus::REPORT_PHISHING,
        )),
        Reporting::Withdraw => Some(MenuItem::icon(
            NOT_PHISHING,
            Icon::Check,
            mail_ui_model::copy::menus::NOT_PHISHING,
        )),
    };
    use mail_ui_model::copy::menus;
    let writes = [
        (REPLY, menus::REPLY, Icon::Reply),
        (REPLY_ALL, menus::REPLY_ALL, Icon::ReplyAll),
        (FORWARD, menus::FORWARD, Icon::Forward),
    ]
    .into_iter()
    .map(|(key, name, icon)| MenuItem::icon(key, icon, name));
    let trash = trash.then(|| MenuItem::icon(TRASH, Icon::Trash, menus::MOVE_TO_TRASH));
    let print = MenuItem::icon(PRINT, Icon::Printer, menus::PRINT);
    copy.into_iter()
        .chain(search)
        .chain(writes)
        .chain(trash)
        .chain(std::iter::once(print))
        .chain(rows)
        .chain(receipt)
        .chain(report)
        .collect()
}

const OPEN_LINK: &str = "open-link";
const PREVIEW_LINK: &str = "preview-link";
const COPY_LINK: &str = "copy-link";

/// The link menu's rows, in the Mac's order.
fn link_items() -> Vec<mail_ui_kit::menu::MenuItem> {
    [
        (OPEN_LINK, mail_ui_model::copy::menus::OPEN_LINK, Icon::Link),
        (
            PREVIEW_LINK,
            mail_ui_model::copy::menus::PREVIEW_LINK,
            Icon::Globe,
        ),
        (COPY_LINK, mail_ui_model::copy::menus::COPY_LINK, Icon::Copy),
    ]
    .into_iter()
    .map(|(key, name, icon)| mail_ui_kit::menu::MenuItem::icon(key, icon, name))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::ReaderTags;
    use dioxus::prelude::*;
    use ui_components::prelude::*;

    #[test]
    fn the_line_under_the_subject_is_drawn_only_with_something_to_say() {
        #[component]
        fn Line(chips: Vec<String>, muted: bool) -> Element {
            rsx! {
                Ds { appearance: Appearance::default(), material: Material::Window,
                    ReaderTags { chips, muted, dir: "ltr" }
                }
            }
        }
        let drawn = |chips: &[&str], muted| {
            let chips = chips.iter().map(|chip| (*chip).to_owned()).collect();
            let mut dom = VirtualDom::new_with_props(Line, LineProps { chips, muted });
            dom.rebuild_in_place();
            dioxus_ssr::render(&dom)
        };
        assert!(!drawn(&[], false).contains("reader-tags"));
        assert!(drawn(&["Bills"], false).contains("data-chip=\"Bills\""));
        assert!(drawn(&[], true).contains("data-muted"));
    }
}
