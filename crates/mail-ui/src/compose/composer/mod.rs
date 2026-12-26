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
use mail_ui_kit::banner::BannerButton;
use mail_ui_kit::kept::KeepingMark;
use mail_ui_kit::style as shared;
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::{Change, ChangeId, Draft, DraftId, Patch, SendState, ThreadId};

use attach::Attach;
use foot::{MoreButton, SendButton};
use life::{Anyway, Claim, Sent};
use page::{Fold, Guard, Lacking, Notice, Phase, Saved};
use props::{Attached, Props};
use seal::{BarAct, SealBar, SealWarn, Sealed, seal_and_queue};

/// The body, on its own: Settings writes a signature in it.
pub use body::Body;
pub use desk::{Desk, park_current, reopen, use_desk};
pub use later::{cancel_scheduled, scheduled, scheduled_in, send_again};
pub use page::Page;
pub use page::PageKind;
pub use page::When;
pub use pill::SendPill;
pub use spell::Dictionaries;
pub use spell::use_test_dictionaries;
pub use templates::{every as every_template, template_rows};

use mail_logic::password::Password;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// Where a page stands in the reader's column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Standing {
    /// As its draft is: a reply in a reply's layout.
    #[default]
    AsDrafted,
    /// A reply under its own conversation, which is the one open.
    Under(ThreadId),
    /// A page of its own, opened while `opened_on` was the open conversation: a new message, a
    /// forward, or a reply away from the conversation it answers, as from Drafts.
    Alone { opened_on: Option<ThreadId> },
}

/// The composer's page for the reader's column to set: drawn here, and whether it answers the open
/// conversation, or `None` when nothing is being composed.
///
/// A page belongs to the conversation it was opened on. Moving to another puts it aside; a reply
/// left that way opens again when its conversation does.
///
/// Called as the column is drawn, every time: it keeps the standing of the draft read, which is
/// nothing until that read is in.
pub fn beside(mut shell: Signal<Shell>) -> Option<mail_ui_kit::composing::Composing> {
    let desk = use_context::<Desk>();
    let draft = use_memo(move || shell.read().composing);
    let read = use_resource(move || {
        let draft = draft();
        let open = shell.peek().opened();
        async move {
            let draft = draft?;
            let standing = match answered(draft).await {
                Some(thread) if open == Some(thread) => Standing::Under(thread),
                _ => Standing::Alone { opened_on: open },
            };
            Some((draft, standing))
        }
    });
    use_effect(move || {
        let (open, on_screen) = {
            let shell = shell.read();
            (shell.opened(), shell.composing)
        };
        let stands = (*read.read()).flatten();
        match on_screen {
            Some(draft) => {
                let Some((_, standing)) = stands.filter(|(of, _)| *of == draft) else {
                    return;
                };
                if holds(standing, open) {
                    return;
                }
                let writing = desk
                    .page(draft)
                    .is_some_and(|page| page.peek().phase == Phase::Writing);
                let mut shell = shell.write();
                if let Standing::Under(thread) = standing
                    && writing
                {
                    shell.leave_reply(thread, draft);
                }
                shell.close_composer();
            }
            None => {
                let left = open.and_then(|thread| shell.peek().reply_left(thread));
                if let Some(draft) = left {
                    spawn(async move {
                        if Shell::compose_id(shell, &mail_ui_kit::live::client(), draft)
                            .await
                            .is_err()
                        {
                            shell.write().forget_reply(draft);
                        }
                    });
                }
            }
        }
    });
    use_moves(shell);
    let draft = shell.read().composing?;
    // The answer of the last draft is not this draft's.
    let (_, standing) = (*read.read()).flatten().filter(|(of, _)| *of == draft)?;
    // Never drawn under, or in place of, a conversation it does not belong to.
    if !holds(standing, shell.read().opened()) {
        return None;
    }
    Some(mail_ui_kit::composing::Composing {
        reply: matches!(standing, Standing::Under(_)),
        page: rsx! { ComposerPage { key: "{draft}", draft, shell, standing } },
    })
}

/// Take the composer along when its page's draft was gone, and the page went to another or closed
/// ([`Desk::moves`]). For whatever draws the page.
pub(crate) fn use_moves(mut shell: Signal<Shell>) {
    let desk = use_context::<Desk>();
    use_effect(move || {
        if desk.moves.read().is_empty() {
            return;
        }
        let mut moves = desk.moves;
        let moved = std::mem::take(&mut *moves.write());
        let mut shell = shell.write();
        for (old, new) in moved {
            shell.forget_reply(old);
            if shell.draft_cursor == Some(old) {
                shell.draft_cursor = new;
            }
            if shell.composing == Some(old) {
                match new {
                    Some(new) => shell.compose(new),
                    None => shell.close_composer(),
                }
            }
        }
    });
}

/// Whether a page standing so is still in its place while `open` is the open conversation.
fn holds(standing: Standing, open: Option<ThreadId>) -> bool {
    match standing {
        Standing::AsDrafted => true,
        Standing::Under(thread) => open == Some(thread),
        Standing::Alone { opened_on } => open == opened_on,
    }
}

/// The conversation `draft` answers, when it is a reply.
async fn answered(draft: DraftId) -> Option<ThreadId> {
    let client = mail_ui_kit::live::client();
    // A draft or a message that cannot be read answers nothing the reader shows.
    let stored = client.stored().draft(draft).await.ok()?;
    let message = client.stored().message(stored.in_reply_to?).await.ok()?;
    Some(message.thread)
}

/// What a draft is when its page is opened.
#[derive(Clone)]
enum Stands {
    /// Written on the page: a draft being edited, or one the client has no word on.
    Writable,
    /// In the outbox or on its way, and read, not written: what leaves is what was queued.
    Held(Box<Draft>),
    Sent,
}

/// The page for `draft`: held in the outbox, or being written.
#[component]
pub fn ComposerPage(
    draft: DraftId,
    shell: Signal<Shell>,
    #[props(default)] standing: Standing,
) -> Element {
    // A draft in the outbox when it is opened is read, not written: it was sealed as it stood.
    // While it is, the read follows the store, so Cancel Sending from anywhere (here, the pill,
    // another window) turns this into the page being written. A page queued while it is open was
    // never held, and folds away.
    let mut follow = use_signal(|| false);
    let read = use_resource(move || async move {
        if follow() {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::DRAFTS);
        }
        let client = mail_ui_kit::live::client();
        let stands = match client.stored().draft(draft).await {
            Ok(stored) => match stored.state {
                SendState::Queued | SendState::Scheduled { .. } | SendState::Sending => {
                    Stands::Held(Box::new(stored))
                }
                SendState::Sent { .. } => Stands::Sent,
                SendState::Editing | SendState::Failed { .. } => Stands::Writable,
            },
            // The page then says it is gone.
            Err(_) => Stands::Writable,
        };
        let held = matches!(stands, Stands::Held(_));
        if *follow.peek() != held {
            follow.set(held);
        }
        stands
    });
    // Nothing until the first read is in: neither the held page nor the writing one.
    let Some(stands) = read.read().clone() else {
        return rsx! {};
    };
    match stands {
        Stands::Held(stored) => rsx! { held::HeldPage { draft: *stored, shell } },
        Stands::Sent => rsx! {
            div { class: shared::reader_empty,
                EmptyState { title: copy::empty::DRAFT_SENT }
            }
        },
        Stands::Writable => rsx! { Writing { draft, shell, standing } },
    }
}

/// What opening a draft to write on it comes to.
#[derive(Clone)]
enum Opened {
    Page(Signal<Page>, Claim),
    Elsewhere,
    Gone,
}

/// The composer on `draft`: the page the desk has in hand, else one loaded from the client.
#[component]
fn Writing(draft: DraftId, shell: Signal<Shell>, standing: Standing) -> Element {
    let desk = use_context::<Desk>();
    let read = use_resource(move || async move {
        let client = mail_ui_kit::live::client();
        let window = desk.window.peek().clone();
        let Some(claim) = life::claim(&client, draft, &window) else {
            return Opened::Elsewhere;
        };
        let held = match desk.page(draft) {
            Some(page) if still_stands(&client, page).await => Some(page),
            _ => life::load(&client, draft, &mail_ui_kit::prefs::current().compose)
                .await
                .map(|loaded| desk.hold(loaded)),
        };
        desk::unpark(desk, draft);
        let Some(mut page) = held else {
            return Opened::Gone;
        };
        {
            let mut write = page.write();
            life::resume(&mut write);
            match standing {
                Standing::AsDrafted => {}
                Standing::Under(_) => write.kind = PageKind::Reply,
                Standing::Alone { .. } => write.kind = PageKind::New,
            }
        }
        Opened::Page(page, claim)
    });
    // Nothing until the read is in.
    let Some(opened) = read.read().clone() else {
        return rsx! {};
    };
    let gone = |title: &'static str| {
        rsx! {
            div { class: shared::reader_empty,
                EmptyState { title }
            }
        }
    };
    match opened {
        Opened::Page(page, claim) => {
            let under = match standing {
                Standing::Under(thread) => Some(thread),
                _ => None,
            };
            rsx! { PageView { page, shell, under, claim } }
        }
        Opened::Elsewhere => gone(copy::empty::DRAFT_ELSEWHERE),
        Opened::Gone => gone(copy::empty::DRAFT_GONE),
    }
}

/// Whether the page in hand is still the draft: it holds words not yet written, or says what
/// the stored draft says. One the draft was changed under, from another window or the command
/// line, is loaded again, and so is one whose send failed: it says why.
async fn still_stands(client: &Client, page: Signal<Page>) -> bool {
    let (draft, saved) = {
        let page = page.peek();
        (page.draft, page.saved)
    };
    match saved {
        Saved::Dirty => true,
        Saved::Opened(_) => false,
        Saved::Clean(_) => client.stored().draft(draft).await.is_ok_and(|stored| {
            !matches!(stored.state, SendState::Failed { .. })
                && page.peek().apply_to(&stored, stored.updated) == stored
        }),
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

/// A view of the desk's `page`. `under` is the conversation a reply is drawn under; `_claim`
/// keeps the draft this window's while the view is drawn.
#[component]
fn PageView(
    page: Signal<Page>,
    shell: Signal<Shell>,
    under: Option<ThreadId>,
    claim: Claim,
) -> Element {
    // Held by being a prop: the claim lasts as long as the view is drawn.
    let _held = &claim;
    let mut desk = use_context::<Desk>();
    let keys = use_keys();
    let client = mail_ui_kit::live::use_client();
    // A sent page folds away on the UI kit's motion clock, and goes once the fold has settled.
    // Watched from the page, so whichever view draws it when the send is queued folds it.
    let fold = use_motion_timer(Anim::Fade);
    let folded = use_callback(move |()| close(page, shell));
    let folding = use_memo(move || page.read().phase == Phase::Folding);
    use_effect(move || {
        if folding() {
            fold.start(folded);
        }
    });
    use_hook(|| desk.current.set(Some(page)));
    // Whatever takes this view, the words are the desk's and are written at once.
    use_drop(move || desk::leave(desk, &client, page, shell, under));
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
    let warn = match read.guard {
        Guard::Warn(lacking) => Some(lacking),
        _ => None,
    };
    let over = sizing::over(&read).is_some();
    let seal_bar = read.seal_bar.clone();
    let anyway_label = copy::controls::SEND_ANYWAY;
    // The plain text is written out only while it is shown: not on every key.
    let flowed = match read.plain {
        Fold::Open => Some(mail_logic::editor::to_flowed(&read.session.doc)),
        Fold::Folded => None,
    };
    drop(read);

    // A send is the desk's task, as the autosave is: leaving the page does not cancel it half
    // way, with nothing queued, or queued with no pill to take it back from.
    let send = move |anyway: Anyway| desk.spawn(send_page(page, desk, anyway, None));
    // A page a cancelled send has just opened takes no press on Send at first: the bar whose
    // button was pressed is gone, and Send may stand where it did.
    let quiet = use_hook(move || {
        let mut taken_back = desk.taken_back;
        let cancelled = *taken_back.peek() == Some(page.peek().draft);
        if cancelled {
            taken_back.set(None);
        }
        cancelled.then(std::time::Instant::now)
    });
    let press_send = move || {
        if quiet.is_none_or(|opened| opened.elapsed() >= desk::PRESS_QUIET) {
            send(Anyway::No);
        }
    };
    // Made here, so a send or a lookup the bar starts belongs to the page and not to the bar,
    // which goes away as it starts.
    let on_seal = use_callback(move |act: BarAct| seal_act(page, desk, act));

    rsx! {
        div {
            class: root,
            "data-drop": target.drop_attr(),
            onmounted: move |event| target.mounted(event),
            onkeydown: move |event: KeyboardEvent| {
                // A key pressed while an input method composes is the input method's.
                if event.is_composing() {
                    return;
                }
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
                    escape(page, shell);
                }
            },
            div { class: css::c_scroll,
                // The head is a message's in the reader (`reader.css`): the reader's bar, holding
                // what a message can do (Attach, ⋯, Send ▾ at its end), the subject where its title
                // is, at its size, and the header lines under it, one hairline under them all. A
                // reply, under its thread, has the thread's bar above it and keeps its own foot.
                if !reply {
                    div { class: css::c_head,
                        div { class: shared::head_row,
                            div { class: shared::bar_tools,
                                PageKept { page }
                                Attach { page }
                                MoreButton {
                                    page,
                                    on_keep: move |()| desk::park(page, shell),
                                    on_delete: move |()| {
                                        spawn(async move { delete_draft(page, shell, desk).await });
                                    },
                                }
                                SendButton { page, on_send: move |()| press_send() }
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
                Props { page }
                div { class: css::c_main,
                    if let Some(notice) = notice {
                        InlineBanner {
                            severity: match notice {
                                Notice::Failed(_) => Severity::Danger,
                                Notice::Told(_) => Severity::Info,
                            },
                            text: match notice {
                                Notice::Failed(why) => why,
                                Notice::Told(said) => said,
                            },
                            onclose: move |()| page.write().notice = None,
                            common: mail_ui_kit::common::classed(css::c_notice),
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
            if reply || warn.is_some() || over || seal_bar != SealBar::Clear {
            div { class: css::c_foot,
                if let Some(lacking) = warn {
                    InlineBanner {
                        severity: Severity::Warn,
                        icon: Some(match lacking {
                            Lacking::File | Lacking::Both => Icon::Paperclip,
                            Lacking::Subject => Icon::TriangleAlert,
                        }),
                        text: match lacking {
                            Lacking::File => copy::status::NO_FILE_ATTACHED,
                            Lacking::Subject => copy::status::NO_SUBJECT_WRITTEN,
                            Lacking::Both => copy::status::NO_SUBJECT_NO_FILE,
                        }
                        .to_owned(),
                        actions: rsx! {
                            if lacking != Lacking::Subject {
                                BannerButton {
                                    label: copy::controls::ATTACH_FILE,
                                    icon: Some(Icon::Paperclip),
                                    onpress: move |()| attach::choose(page),
                                }
                            }
                            BannerButton {
                                label: anyway_label,
                                onpress: move |()| send(Anyway::Yes),
                            }
                        },
                    }
                }
                sizing::TooLarge { page, on_anyway: move |()| send(Anyway::Yes) }
                SealWarn { bar: seal_bar, on_act: on_seal }
                if reply {
                    Attach { page }
                    MoreButton {
                        page,
                        on_keep: move |()| desk::park(page, shell),
                        on_delete: move |()| {
                                        spawn(async move { delete_draft(page, shell, desk).await });
                                    },
                    }
                    span { class: css::grow }
                    PageKept { page }
                    SendButton { page, on_send: move |()| press_send() }
                }
            }
            }
        }
    }
}

/// Whether what is on `page` is kept, as one small mark beside its Send.
#[component]
fn PageKept(page: Signal<Page>) -> Element {
    let draft = use_memo(move || page.read().draft);
    let saved = use_memo(move || page.read().standing());
    let kept = mail_ui_kit::live::use_live(move || mail_core::client::query::DraftKept(draft()));
    let kept = kept.read().value().and_then(|kept| **kept);
    rsx! { KeepingMark { keeping: page::keeping(saved(), kept) } }
}

/// Send, through the guards. Queued, the page folds away and the pill takes over. A draft to be
/// signed or encrypted is sealed, awaited off the frame, with `passphrase` for its key when one
/// was typed; it is dropped once the send is done. Run as a task of the desk's.
async fn send_page(
    mut page: Signal<Page>,
    desk: Desk,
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
                    queued(page, desk, sent);
                }
                Err(Sealed::Locked { key, tried }) => {
                    let mut page = page;
                    page.write().seal_bar = SealBar::Locked { key, tried };
                }
                Err(Sealed::Refused(why)) => {
                    let mut page = page;
                    let mut write = page.write();
                    write.seal_bar = SealBar::Clear;
                    write.notice = Some(Notice::Failed(why.clone()));
                    drop(write);
                    say_if_left(page, desk, why);
                }
            }
        }
        Ok(sent) => queued(page, desk, sent),
        Err(why) => {
            let mut page = page;
            page.write().notice = Some(Notice::Failed(why.clone()));
            say_if_left(page, desk, why);
        }
    }
}

/// A send that failed after its page was left is said in the toast as well: the notice on the
/// page is not on screen.
fn say_if_left(page: Signal<Page>, desk: Desk, why: String) {
    if *desk.current.peek() != Some(page) {
        mail_ui_kit::motion::tell(why, mail_ui_kit::motion::Follow::Nothing);
    }
}

/// What the signing and encrypting bar's buttons do.
fn seal_act(mut page: Signal<Page>, desk: Desk, act: BarAct) {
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
            desk.spawn(send_page(page, desk, Anyway::Yes, None));
        }
        BarAct::Unlock(passphrase) => {
            desk.spawn(send_page(page, desk, Anyway::Yes, Some(passphrase)));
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
                        write.notice = Some(Notice::Told(said));
                    }
                    Err(why) => {
                        write.seal_bar = SealBar::Clear;
                        write.notice = Some(Notice::Failed(why));
                    }
                }
            });
        }
    }
}

/// A press of Send's outcome: queued, the page folds away and the pill takes over.
fn queued(page: Signal<Page>, mut desk: Desk, sent: Sent) {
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
            // Left while it was being sent: there is no view to fold it, and nothing of it is
            // written again. A view on it folds it ([`PageView`]).
            if *desk.current.peek() != Some(page) {
                desk.release(draft);
            }
        }
        // Sealing is answered by the send that started it; a stop has already said why.
        Sent::Stopped | Sent::Sealing { .. } => {}
    }
}

/// Esc: a menu first, then the draft is parked.
fn escape(mut page: Signal<Page>, shell: Signal<Shell>) {
    if page.peek().float != page::Float::Closed {
        page.write().float = page::Float::Closed;
    } else {
        desk::park(page, shell);
    }
}

/// The fold has run: the page goes, the pill stays.
fn close(mut page: Signal<Page>, mut shell: Signal<Shell>) {
    if page.peek().phase != Phase::Folding {
        return;
    }
    page.write().phase = Phase::Closed;
    let draft = page.peek().draft;
    if shell.peek().composing == Some(draft) {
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
            page.write().notice = Some(Notice::Failed(why));
            return;
        }
    };
    match deleted(&client, stored).await {
        Ok(undo) => {
            page.write().phase = Phase::Closed;
            forget(shell, desk, draft, undo);
        }
        Err(why) => page.write().notice = Some(Notice::Failed(mail_ui_kit::remedy::told(why))),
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
    desk.release(draft);
    desk::unpark(desk, draft);
    shell.write().forget_reply(draft);
    if shell.peek().composing == Some(draft) {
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
