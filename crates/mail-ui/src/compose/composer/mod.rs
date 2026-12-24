//! The composer: a page in the reader column, on the Rust editor core.
//!
//! A new message is a page: the subject as its title, To, and the body at 66ch, over a foot of
//! Attach, ⋯ and Send ▾. Every other header row is drawn only while it says something that is not
//! the default (`props.rs`), and the choices that set them are in the foot's menus (`foot.rs`). A
//! reply is the same grid and foot under the thread it answers, with no bar and no subject. The body is one
//! root, the UI kit's `EditSurface`, whose every edit goes through `mail_logic::editor`; the page never edits
//! text itself. `adapt` turns what the surface hands over into editor events, and [`wire`] applies
//! them to the page.
//!
//! Esc parks the draft in Today; Send folds the page away and hands it to the outbox pill,
//! whose Undo brings back exactly what was sent.

// The adapter from the UI kit's `EditSurface` to the editor core, and the surface: the body.
pub mod adapt;
pub mod attach;
pub mod body;
pub mod desk;
pub mod emoji;
pub mod float;
pub mod foot;
pub mod held;
pub mod items;
pub mod later;
pub mod life;
pub mod page;
pub mod pill;
pub mod props;
pub mod protection;
pub mod receipt;
pub mod recipients;
pub mod remind;
pub mod render;
pub mod seal;
pub mod signoff;
pub mod sizing;
pub mod spell;
pub mod styling;
pub mod surface;
pub mod templates;
pub mod wire;

use crate::compose::css;
use mail_ui_kit::actions::{self, Heard, Own};
use mail_ui_kit::style as shared;
use ui_components::components::controls::button_model::Bezel;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::{Change, ChangeId, Draft, DraftId, Patch, SendState};

use attach::Attach;
use foot::{MoreButton, SendButton};
use life::{Anyway, Sent};
use page::{Fold, Guard, Phase, Saved};
use props::{Attached, Props};
use seal::{BarAct, SealBar, SealWarn, Sealed, seal_and_queue};

/// The body, on its own: Settings writes a signature in it.
pub use body::Body;
pub use desk::{Desk, park_current, reopen, use_desk};
pub use later::{cancel_scheduled, scheduled, scheduled_in, send_again, sending_in};
pub use page::Page;
pub use page::PageKind;
pub use page::When;
pub use pill::SendPill;
pub use spell::Dictionaries;
pub use spell::use_test_dictionaries;
pub use templates::{every as every_template, template_rows};

use mail_logic::password::Password;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// The fold after Send: the UI kit's timer for the fade, and what happens once it has
/// settled, which is that the page is taken away. Made by the page, so it belongs to it.
#[derive(Clone, Copy)]
struct Folding {
    timer: ui_components::motion::timer::MotionTimer,
    then: EventHandler<()>,
}

impl Folding {
    fn start(self) {
        self.timer.start(self.then);
    }
}

/// The draft being composed and where its page goes, or `None` when nothing is. A new message
/// is written in the reader column, as a reply is under its thread.
pub fn composing(shell: &Shell) -> Option<DraftId> {
    shell.composing.as_ref().map(|open| open.draft)
}

/// The composer's page for the reader's column to set: drawn here, and whether it answers the open
/// conversation, or `None` when nothing is being composed.
///
/// Called as the column is drawn, every time: it keeps the kind of the draft read, which is
/// nothing until that read is in.
pub fn beside(shell: Signal<Shell>) -> Option<mail_ui_kit::composing::Composing> {
    let kind = use_resource(move || {
        let draft = composing(&shell.read());
        async move {
            let draft = draft?;
            Some((draft, kind_of(draft).await))
        }
    });
    let draft = composing(&shell.read())?;
    // The answer of the last draft is not this draft's.
    let (_, kind) = (*kind.read())
        .flatten()
        .filter(|(read, _)| *read == draft)?;
    Some(mail_ui_kit::composing::Composing {
        reply: kind == PageKind::Reply,
        page: rsx! { ComposerPage { key: "{draft}", draft, shell } },
    })
}

/// Whether `draft` answers a message (a reply, under its thread) or stands alone.
async fn kind_of(draft: DraftId) -> PageKind {
    let client = mail_ui_kit::live::client();
    match client.stored().draft(draft).await {
        Ok(stored) if stored.in_reply_to.is_some() => PageKind::Reply,
        _ => PageKind::New,
    }
}

/// The page for `draft`: held for its time, or being written.
#[component]
pub fn ComposerPage(draft: DraftId, shell: Signal<Shell>) -> Element {
    // One held to leave at a time when it is opened is read, not written: the outbox has it as
    // it was sealed. Cancel Sending makes it a draft again, and the page then writes it here.
    // Asked once: a page scheduled while it is open folds away as it did.
    let mut cancelled = use_signal(|| false);
    let read = use_resource(move || async move {
        let client = mail_ui_kit::live::client();
        client
            .stored()
            .draft(draft)
            .await
            // A draft the client cannot read is not held: the page then says it is gone.
            .ok()
            .and_then(|stored| match stored.state {
                SendState::Scheduled { at } => Some((stored, at)),
                _ => None,
            })
    });
    // Nothing until the first read is in: neither the held page nor the writing one.
    let Some(held) = read.read().clone() else {
        return rsx! {};
    };
    if let Some((stored, at)) = held.filter(|_| !cancelled()) {
        return rsx! {
            held::HeldPage {
                draft: stored,
                at,
                shell,
                on_cancelled: move |()| cancelled.set(true),
            }
        };
    }
    rsx! { Writing { draft, shell } }
}

/// The composer on `draft`, loaded from where it was parked, else from the client.
#[component]
fn Writing(draft: DraftId, shell: Signal<Shell>) -> Element {
    let desk = use_context::<Desk>();
    // Asked once: the page is the parked copy, else built from the stored draft.
    let read = use_resource(move || async move {
        let client = mail_ui_kit::live::client();
        let mut parked = desk.parked;
        let copy = life::parked_copy(draft, &mut parked.write());
        let page = match copy {
            Some(page) => Some(page),
            None => life::load(&client, draft, &mail_ui_kit::prefs::current().compose).await,
        };
        desk::unpark(desk, draft);
        page
    });
    // Nothing until the read is in.
    let Some(loaded) = read.read().clone() else {
        return rsx! {};
    };
    match loaded {
        Some(initial) => rsx! { PageView { initial, shell } },
        None => rsx! {
            div { class: shared::reader_empty,
                EmptyState { title: "That draft is gone." }
            }
        },
    }
}

/// Where the keyboard is when a page opens, so what is typed next is written: r, a, f, c and
/// every other way in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Opening {
    /// A new message nobody is in yet: its To.
    To,
    /// A reply, or a message already addressed: its body.
    Body,
}

/// Where `page` takes the keyboard as it opens.
pub(super) fn opening(page: &Page) -> Opening {
    match (page.kind, page.to.as_slice()) {
        (PageKind::New, []) => Opening::To,
        (PageKind::Reply, _) | (PageKind::New, [_, ..]) => Opening::Body,
    }
}

#[component]
fn PageView(initial: Page, shell: Signal<Shell>) -> Element {
    let mut desk = use_context::<Desk>();
    let keys = use_keys();
    let mut page = use_signal(|| initial.clone());
    let folding = Folding {
        timer: use_motion_timer(Anim::Fade),
        then: use_callback(move |()| close(page, shell, desk)),
    };
    let opened_on = use_hook(|| shell.peek().open);
    use_hook(|| desk.current.set(Some(page)));
    // Leaving without Esc, say for another draft, still keeps this one.
    use_drop(move || {
        let writing = page.try_peek().map(|page| page.phase == Phase::Writing);
        if writing == Ok(true) {
            spawn(async move { desk::keep(desk, page).await });
        }
        if let Ok(mut current) = desk.current.try_write()
            && *current == Some(page)
        {
            *current = None;
        }
    });
    // Autosave: once the page has been still for a moment, through the draft save path, with a
    // copy kept on the server now and then.
    use_future(move || async move {
        let mut last = u64::MAX;
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            let (edits, dirty) = {
                let read = page.peek();
                (
                    read.edits,
                    read.saved == Saved::Dirty && read.phase == Phase::Writing,
                )
            };
            if dirty && edits == last {
                // Taken here and written as a task, so a slow disk never holds a frame. The next save is not asked for until this one is done, and a save on
                // close or Send meanwhile is a later page, which this one does not overwrite.
                let client = mail_ui_kit::live::client();
                let (taken, stamp) = (page.peek().clone(), life::stamp(&client));
                let now = jiff::Timestamp::now();
                let saved = async {
                    let saved = life::save_stamped(&client, &taken, stamp, now).await?;
                    // And a copy for the server's Drafts, at most every `KEEP_EVERY`. The save
                    // stands whatever becomes of it.
                    if saved.is_some()
                        && let Err(why) =
                            life::keep_on_server(&client, taken.draft, now, life::Keeping::WhenDue)
                                .await
                    {
                        log::warn!("the draft's copy on the server was not queued: {why}");
                    }
                    Ok(saved)
                }
                .await;
                match saved {
                    // Clean only when nothing was typed while it was written.
                    Ok(Some(_)) if page.peek().edits == edits => page.write().saved = Saved::Clean,
                    Ok(_) => {}
                    Err(why) => page.write().notice = Some(why),
                }
            }
            last = edits;
        }
    });
    // A reply opens under the thread, which may run past the pane: brought into view, so its
    // bar and Send are not left under the window's edge.
    use_hook(|| {
        if page.peek().kind == PageKind::Reply {
            mail_ui_kit::host::Host::scroll_into_view(".inline-reply .c-foot");
        }
    });
    // Files dropped on the page from a file manager are attached as picked ones are.
    let target = attach::use_drop_target(page);
    // What the files come to, against what the account sends.
    sizing::use_weight(page);
    // Opening another conversation would redraw the reader: park first.
    if shell.read().open != opened_on && page.peek().phase == Phase::Writing {
        spawn(async move { desk::park(desk, page, shell).await });
        return rsx! {};
    }

    let read = page.read();
    let reply = read.kind == PageKind::Reply;
    let root = match (reply, read.phase) {
        (true, Phase::Folding) => format!("{} {}", css::inline_reply, css::parking),
        (true, _) => css::inline_reply.to_owned(),
        (false, Phase::Folding) => format!("{} {}", css::cpage, css::sending),
        (false, _) => css::cpage.to_owned(),
    };
    let subject = read.subject.clone();
    let notice = read.notice.clone();
    let warn = read.guard == Guard::Warn;
    let over = sizing::over(&read).is_some();
    let seal_bar = read.seal_bar.clone();
    let anyway_label = "Send anyway";
    // The plain text is written out only while it is shown: not on every key.
    let flowed = match read.plain {
        Fold::Open => Some(mail_logic::editor::to_flowed(&read.session.doc)),
        Fold::Folded => None,
    };
    drop(read);

    let send = move |anyway: Anyway| {
        spawn(async move { send_page(page, desk, folding, anyway, None).await });
    };
    // Made here, so a send or a lookup the bar starts belongs to the page and not to the bar,
    // which goes away as it starts.
    let on_seal = use_callback(move |act: BarAct| seal_act(page, desk, folding, act));

    rsx! {
        div {
            class: root,
            "data-drop": target.drop_attr(),
            onmounted: move |event| target.mounted(event),
            onkeydown: move |event: KeyboardEvent| {
                let key = event.key().to_string();
                // The page is a text surface: the chords that reach it are the ones a field leaves.
                let heard = actions::heard(keys, &event, true);
                if heard == Some(Heard::Own(Own::Send)) {
                    event.prevent_default();
                    event.stop_propagation();
                    send(Anyway::No);
                } else if heard == Some(Heard::Own(Own::AddCc)) {
                    event.prevent_default();
                    event.stop_propagation();
                    props::reveal(page, mail_ui_kit::lines::List::Cc);
                } else if heard == Some(Heard::Own(Own::AddBcc)) {
                    event.prevent_default();
                    event.stop_propagation();
                    props::reveal(page, mail_ui_kit::lines::List::Bcc);
                } else if key == "Escape" {
                    event.prevent_default();
                    event.stop_propagation();
                    escape(page, shell, desk);
                }
            },
            div { class: css::c_scroll,
                // The head is a message's in the reader (`reader.css`): the reader's bar, holding
                // what a message can do (Attach, ⋯, Send ▾ at its end), the subject where its title
                // is, at its size, and the header lines under it, one hairline under them all. A
                // reply, under its thread, has the thread's bar above it and keeps its own foot.
                if !reply {
                    div { class: css::c_head,
                        div { class: css::head_row,
                            div { class: css::bar_tools,
                                Attach { page, label: mail_ui_model::copy::controls::ATTACH, bezel: Bezel::Toolbar }
                                MoreButton {
                                    page,
                                    on_keep: move |()| {
                                        spawn(async move { desk::park(desk, page, shell).await });
                                    },
                                    on_delete: move |()| {
                                        spawn(async move { delete_draft(page, shell, desk).await });
                                    },
                                }
                                SendButton { page, on_send: move |()| send(Anyway::No) }
                            }
                        }
                        TextField {
                            label: copy::fields::SUBJECT.to_owned(),
                            bezeled: false,
                            placeholder: copy::fields::SUBJECT.to_owned(),
                            value: subject,
                            oninput: move |value: String| {
                                let mut write = page.write();
                                write.subject = value;
                                write.touch();
                            },
                            common: Common { extra_class: ExtraClass::parse(css::c_title).ok(), ..Common::default() },
                        }
                    }
                }
                Props { page, shell }
                div { class: css::c_main,
                    if let Some(notice) = notice {
                        InlineBanner {
                            severity: Severity::Info,
                            text: notice,
                            onclose: move |()| page.write().notice = None,
                        }
                    }
                    // `/` › Attachment opens the picker the foot's Attach does.
                    Body { page, shell, on_attach: move |_| attach::choose(page) }
                    if let Some(flowed) = flowed {
                        div { class: css::plain, "{flowed}" }
                    }
                    Attached { page }
                }
            }
            // What stands between the page and its sending, said under it; a reply's foot is its
            // bar as well.
            if reply || warn || over || seal_bar != SealBar::Clear {
            div { class: css::c_foot,
                if warn {
                    InlineBanner {
                        severity: Severity::Warn,
                        icon: Some(Icon::Paperclip),
                        text: "No file attached",
                        actions: rsx! {
                            Attach { page, label: "Attach a file", bezel: Bezel::Push }
                            Button {
                                label: "Send anyway",
                                onclick: on_primary(move || send(Anyway::Yes)),
                                common: Common { aria_label: Some(anyway_label.to_owned()), ..Common::default() },
                            }
                        },
                    }
                }
                sizing::TooLarge { page, on_anyway: move |()| send(Anyway::Yes) }
                SealWarn { bar: seal_bar, on_act: on_seal }
                if reply {
                    Attach { page, label: mail_ui_model::copy::controls::ATTACH, bezel: Bezel::Toolbar }
                    MoreButton {
                        page,
                        on_keep: move |()| {
                                        spawn(async move { desk::park(desk, page, shell).await });
                                    },
                        on_delete: move |()| {
                                        spawn(async move { delete_draft(page, shell, desk).await });
                                    },
                    }
                    span { class: css::grow }
                    SendButton { page, on_send: move |()| send(Anyway::No) }
                }
            }
            }
        }
    }
}

/// Send, through the guards. Queued, the page folds away and the pill takes over. A draft to be
/// signed or encrypted is sealed, awaited off the frame, with `passphrase` for its key when one
/// was typed; it is dropped once the send is done. Called from a press, in a task.
async fn send_page(
    mut page: Signal<Page>,
    desk: Desk,
    folding: Folding,
    anyway: Anyway,
    passphrase: Option<Password>,
) {
    let client = mail_ui_kit::live::client();
    let secrets = mail_ui_kit::pgp::seams().secrets;
    let sent = life::send(
        &client,
        &secrets,
        page,
        anyway,
        *desk.grace.peek(),
        life::Dated {
            // The window's clock, which a reminder asked for here is later measured against.
            now: mail_ui_kit::clock::now(),
            zone: &jiff::tz::TimeZone::system(),
            clock: mail_ui_kit::clock::hours(),
        },
    )
    .await;
    match sent {
        Ok(Sent::Sealing { going, remind }) => {
            let draft = page.peek().draft;
            match seal_and_queue(client, draft, going, remind, passphrase).await {
                Ok(due) => {
                    let sent = life::folded(&mut page.write(), due, going.grace);
                    queued(page, desk, folding, sent);
                }
                Err(Sealed::Locked { key, tried }) => {
                    let mut page = page;
                    page.write().seal_bar = SealBar::Locked { key, tried };
                }
                Err(Sealed::Refused(why)) => {
                    let mut page = page;
                    let mut write = page.write();
                    write.seal_bar = SealBar::Clear;
                    write.notice = Some(why);
                }
            }
        }
        Ok(sent) => queued(page, desk, folding, sent),
        Err(why) => {
            let mut page = page;
            page.write().notice = Some(why);
        }
    }
}

/// What the signing and encrypting bar's buttons do.
fn seal_act(mut page: Signal<Page>, desk: Desk, folding: Folding, act: BarAct) {
    // The bar is only ever reached past the other guards, so its sends go as "anyway".
    match act {
        BarAct::WithoutEncryption | BarAct::Plain => {
            let mut write = page.write();
            write.protection = match act {
                BarAct::Plain => protection::Protection::None,
                _ => write.protection.without_encryption(),
            };
            write.seal_bar = SealBar::Clear;
            write.touch();
            drop(write);
            spawn(async move { send_page(page, desk, folding, Anyway::Yes, None).await });
        }
        BarAct::Unlock(passphrase) => {
            spawn(async move {
                send_page(page, desk, folding, Anyway::Yes, Some(passphrase)).await;
            });
        }
        // Making a key or importing a certificate is the sending account's page's, in Settings.
        BarAct::OpenKeys => {
            let draft = page.peek().draft;
            spawn(async move {
                let client = mail_ui_kit::live::client();
                match client.stored().draft(draft).await {
                    Ok(stored) => mail_ui_kit::settings_at::open_account(stored.account),
                    Err(_) => {
                        mail_ui_kit::settings_at::open_at(mail_ui_kit::view::PageId::ACCOUNTS);
                    }
                }
            });
        }
        BarAct::LookUp(addresses) => {
            page.write().seal_bar = SealBar::Looking(addresses.clone());
            let client = mail_ui_kit::live::client();
            let lookup = mail_ui_kit::pgp::seams().lookup;
            let draft = page.peek().draft;
            spawn(async move {
                let done = async {
                    let stored = client
                        .stored()
                        .draft(draft)
                        .await
                        .map_err(|e| e.to_string())?;
                    seal::look_up(&client, lookup, &stored, &addresses, jiff::Timestamp::now())
                        .await
                }
                .await;
                let mut write = page.write();
                match done {
                    Ok((bar, said)) => {
                        write.seal_bar = bar;
                        write.notice = Some(said);
                    }
                    Err(why) => {
                        write.seal_bar = SealBar::Clear;
                        write.notice = Some(why);
                    }
                }
            });
        }
    }
}

/// A press of Send's outcome: queued, the page folds away and the pill takes over.
fn queued(page: Signal<Page>, mut desk: Desk, folding: Folding, sent: Sent) {
    match sent {
        Sent::Queued {
            draft,
            due,
            when,
            grace,
        } => {
            let mut back = page.peek().clone();
            back.phase = Phase::Writing;
            back.guard = Guard::Clear;
            let outgoing = desk::Outgoing {
                draft,
                due,
                when,
                grace,
                page: back,
                refused: None,
            };
            desk.outbox.set(Some(outgoing));
            desk::unpark(desk, draft);
            // The page folds away on the UI kit's clock, and goes once the fold has settled.
            folding.start();
        }
        // Sealing is answered by the send that started it; a stop has already said why.
        Sent::Stopped | Sent::Sealing { .. } => {}
    }
}

/// Esc: a menu first, then the draft is parked.
fn escape(mut page: Signal<Page>, shell: Signal<Shell>, desk: Desk) {
    if page.peek().float != page::Float::Closed {
        page.write().float = page::Float::Closed;
    } else {
        spawn(async move { desk::park(desk, page, shell).await });
    }
}

/// The fold has run: the page goes, the pill stays.
fn close(mut page: Signal<Page>, mut shell: Signal<Shell>, _desk: Desk) {
    if page.peek().phase != Phase::Folding {
        return;
    }
    page.write().phase = Phase::Closed;
    let draft = page.peek().draft;
    if shell.peek().composing.as_ref().map(|open| open.draft) == Some(draft) {
        shell.write().close_composer();
    }
}

/// Delete the draft, as ⋯ › Delete Draft does, and offer it back. Saved first, so the undo
/// brings back what was on the page; the undo is the window's (the toast's tab and ⌘Z), and puts
/// the draft back in Drafts. A draft already on its way is refused, as before (334b758).
pub async fn delete_draft(mut page: Signal<Page>, shell: Signal<Shell>, desk: Desk) {
    let client = mail_ui_kit::live::client();
    let draft = page.peek().draft;
    let kept = life::save_shown(&client, page, jiff::Timestamp::now()).await;
    let stored = match kept {
        Ok(stored) => stored,
        Err(why) => {
            page.write().notice = Some(why);
            return;
        }
    };
    match deleted(&client, stored).await {
        Ok(undo) => {
            page.write().phase = Phase::Closed;
            forget(shell, desk, draft, undo);
        }
        Err(why) => page.write().notice = Some(mail_ui_kit::remedy::told(why)),
    }
}

/// Discard `stored` and the undo that puts it back in Drafts.
async fn deleted(
    client: &Client,
    stored: Draft,
) -> Result<mail_logic::undo::Undo, mail_core::client::CallError> {
    life::discard(client, stored.id).await?;
    Ok(mail_logic::undo::Undo {
        thread: None,
        account: stored.account.clone(),
        forward: Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftDelete(stored.id)],
        },
        inverse: Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(stored))],
        },
        remote: None,
        resend: None,
    })
}

/// The one teardown of a deleted draft, from the foot's ⋯, the row menu or anywhere else: it
/// leaves Today and the parked pages, its composer closes if it is the one open, the lists are
/// read again, and its undo is kept and offered.
fn forget(mut shell: Signal<Shell>, desk: Desk, draft: DraftId, undo: mail_logic::undo::Undo) {
    desk.parked
        .clone()
        .write()
        .retain(|page| page.draft != draft);
    desk::unpark(desk, draft);
    if shell.peek().composing.as_ref().map(|open| open.draft) == Some(draft) {
        shell.write().close_composer();
    }
    mail_ui_kit::motion::record(
        shell,
        vec![undo],
        mail_ui_model::copy::toasts::DRAFT_DELETED.to_owned(),
    );
}

/// Delete the stored draft `draft`, as Drafts' row menu does, and offer it back. Its composer
/// closes if it is the one open, and Today lists it no more.
pub async fn delete_stored_draft(shell: Signal<Shell>, draft: DraftId) {
    let client = mail_ui_kit::live::client();
    let desk = consume_context::<Desk>();
    let outcome = match client.stored().draft(draft).await {
        Ok(stored) => deleted(&client, stored).await,
        Err(why) => Err(why),
    };
    match outcome {
        Ok(undo) => forget(shell, desk, draft, undo),
        Err(why) => mail_ui_kit::motion::tell(
            mail_ui_kit::remedy::told(why),
            mail_ui_kit::motion::Follow::Nothing,
        ),
    }
}
