//! Where drafts wait: a page for each draft the window has in hand, and the send that can still
//! be taken back. One context, provided by the app, so the keyboard, the sidebar and the outbox
//! pill all reach the same drafts.
//!
//! The pages are the desk's, not a view's. A view draws one; when the view goes, for another
//! conversation, another draft or a closed window, the words are still here and are written by a
//! task no view can cancel ([`life::flush`]).

use std::sync::Arc;

use dioxus::core::{Runtime, ScopeId, current_scope_id};
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::Logged;
use mail_domain::{DraftId, ThreadId};

use super::life;
use super::page::{Page, Phase, Saved, When};
use super::recipients::commit_typed;
use crate::compose::spelling;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::lines::List;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::space::Spaces;
use mail_ui_kit::today::Today;
use mail_ui_kit::view::Shell;

/// How long the Send of a page that a cancelled send opened takes no press. The bar that held
/// Cancel Sending goes as the page comes, and Send may then stand under the pointer: a second
/// press of a double click must not send. About a double click's time.
pub(super) const PRESS_QUIET: std::time::Duration = std::time::Duration::from_millis(600);

/// A send that is queued and may still be taken back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub draft: DraftId,
    /// When it may leave the outbox.
    pub due: Timestamp,
    pub when: When,
    /// How long Undo was given when it was sent: what the pill's ring counts down from.
    pub grace: jiff::SignedDuration,
    /// The page as it was sent, so Undo brings back exactly this.
    pub page: Page,
    /// Why the last Undo or Cancel was refused, said on the pill.
    pub refused: Option<String>,
}

/// The drafts the window is holding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Desk {
    /// The page on screen, when one is.
    pub current: Signal<Option<Signal<Page>>>,
    /// The page of each draft in hand, on screen or put aside, exactly as it was left.
    pages: Signal<Vec<(DraftId, Signal<Page>)>>,
    /// The scope the pages and their saves live in: the window's, which outlives every view.
    scope: ScopeId,
    /// This window's token, by which its views claim the drafts they draw ([`life::claim`]).
    pub(super) window: CopyValue<Arc<()>>,
    /// The last send, while the pill is showing it.
    pub outbox: Signal<Option<Outgoing>>,
    /// The draft Cancel Sending just took back, until its page is drawn: that page's Send
    /// takes no press at first ([`PRESS_QUIET`]).
    pub(super) taken_back: CopyValue<Option<DraftId>>,
    pub today: Signal<Today>,
    pub spaces: Signal<Spaces>,
    pub dirs: Signal<Option<WindowDirs>>,
    /// Whether the body's spelling is checked: `compose.spelling`, followed as it changes.
    pub spelling: Memo<spelling::Setting>,
    /// How long a send waits in the outbox before it may leave, which is how long Undo has: the
    /// person's `compose.undo_send`, read when Send is pressed, so a change in Settings counts
    /// from the next send and never moves one already counting down. `Off` is no wait at all.
    pub grace: Memo<jiff::SignedDuration>,
    /// The emoji picked last, newest first: `emoji.json` in the state directory.
    pub emoji: Signal<Vec<&'static crate::compose::emoji::Emoji>>,
}

/// Provide the desk to everything under the app.
pub fn use_desk(today: Signal<Today>, spaces: Signal<Spaces>, dirs: Option<WindowDirs>) -> Desk {
    let settings = mail_ui_kit::prefs::use_settings();
    let spelling = use_memo(move || settings.read().compose.spelling);
    let grace = use_memo(move || settings.read().compose.undo_send.grace());
    let desk = use_context_provider(|| Desk {
        spelling,
        grace,
        emoji: Signal::new(
            dirs.as_ref()
                .map(|dirs| crate::compose::emoji::recent::load(&dirs.state))
                .unwrap_or_default(),
        ),
        current: Signal::new(None),
        pages: Signal::new(Vec::new()),
        scope: current_scope_id(),
        window: CopyValue::new(Arc::new(())),
        outbox: Signal::new(None),
        taken_back: CopyValue::new(None),
        today,
        spaces,
        dirs: Signal::new(dirs),
    });
    // What a send queued from elsewhere asks through, to be shown on the pill.
    let queued = use_callback(move |draft| {
        spawn(async move {
            show_queued(
                desk,
                &mail_ui_kit::live::client(),
                draft,
                jiff::Timestamp::now(),
            )
            .await;
        });
    });
    use_context_provider(|| mail_ui_kit::queued::ShowQueued(queued));
    // What the list's row menu asks of a stored draft.
    let delete = use_callback(|(shell, draft)| {
        spawn(async move { super::delete_stored_draft(shell, draft).await });
    });
    let cancel_sending = use_callback(|(shell, draft)| {
        spawn(async move {
            // A refusal is said in the toast; the draft stays as it was.
            #[expect(
                clippy::let_underscore_must_use,
                reason = "`cancel_scheduled` says a refusal in the toast itself"
            )]
            let _ = super::cancel_scheduled(shell, draft).await;
        });
    });
    use_context_provider(|| mail_ui_kit::queued::DraftActs {
        delete,
        cancel_sending,
    });
    desk
}

fn save_today(desk: Desk) {
    if let Some(dirs) = desk.dirs.peek().as_ref() {
        mail_ui_kit::today::save(&dirs.state, &desk.today.peek()).or_log("saving the today list");
    }
}

impl Desk {
    /// The page in hand for `draft`.
    pub(super) fn page(&self, draft: DraftId) -> Option<Signal<Page>> {
        self.pages
            .peek()
            .iter()
            .find(|(held, _)| *held == draft)
            .map(|(_, page)| *page)
    }

    /// Take `page` in hand, in place of the one its draft had, and save it as it is written on.
    pub(super) fn hold(mut self, page: Page) -> Signal<Page> {
        let draft = page.draft;
        if let Some(mut held) = self.page(draft) {
            held.set(page);
            return held;
        }
        let held = Signal::new_in_scope(page, self.scope);
        self.pages.write().push((draft, held));
        self.spawn(autosave(self, draft, held));
        held
    }

    /// Run `future` as a task of the desk's, which no view going away cancels.
    pub(super) fn spawn(self, future: impl Future<Output = ()> + 'static) {
        Runtime::current().in_scope(self.scope, || {
            spawn(future);
        });
    }

    /// Let go of `draft`'s page: its draft is sent or gone, so nothing of it is written again.
    pub(super) fn release(mut self, draft: DraftId) {
        if let Some(mut page) = self.page(draft)
            && page.peek().phase != Phase::Closed
        {
            page.write().phase = Phase::Closed;
        }
        self.pages.write().retain(|(held, _)| *held != draft);
    }
}

/// Once the page has been still for a moment, write it through the draft save path, with a copy
/// kept on the server now and then. It ends when the desk lets the page go.
async fn autosave(desk: Desk, draft: DraftId, mut page: Signal<Page>) {
    let mut last = u64::MAX;
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        if desk.page(draft) != Some(page) {
            return;
        }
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
            let now = Timestamp::now();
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
                Ok::<_, String>(saved)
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
}

/// Put the page on screen aside and close it, as Esc and Keep for Later do. Its view going is
/// what saves it ([`leave`]).
pub fn park(mut page: Signal<Page>, mut shell: Signal<Shell>) {
    let draft = page.peek().draft;
    {
        let mut write = page.write();
        write.float = super::page::Float::Closed;
        write.selection = None;
    }
    // Put aside by choice: it does not open again with its conversation.
    {
        let mut shell = shell.write();
        shell.forget_reply(draft);
        shell.close_composer();
        // A draft opened from Drafts is the row the keyboard comes back to.
        shell.draft_cursor = Some(draft);
    }
    // Back to the list, which the next arrow or Return is for.
    mail_ui_kit::host::Host::focus_next_frame(".list .ds-virtual-list");
}

/// Park the page on screen, if there is one. The app's Esc uses this, from an event handler.
pub fn park_current(desk: Desk, shell: Signal<Shell>) {
    let current = *desk.current.peek();
    match current {
        Some(page) => park(page, shell),
        None => {
            let mut shell = shell;
            shell.write().close_composer();
        }
    }
}

/// The view of `page` is going. Whatever takes it, the words are handed to the client at once;
/// then, unless the page is only being drawn again, the draft is set aside and listed in Today.
/// `under` is the conversation a reply was drawn under.
///
/// Called as the view is dropped, so nothing here waits and nothing is started in the view's
/// own scope.
pub(super) fn leave(
    desk: Desk,
    client: &Client,
    mut page: Signal<Page>,
    shell: Signal<Shell>,
    under: Option<ThreadId>,
) {
    let mut current = desk.current;
    if let Ok(mut current) = current.try_write()
        && *current == Some(page)
    {
        *current = None;
    }
    let Ok((draft, phase)) = page.try_peek().map(|page| (page.draft, page.phase)) else {
        return;
    };
    if phase != Phase::Writing {
        // Queued, parked or deleted: there is nothing of the page left to keep.
        desk.release(draft);
        return;
    }
    // What is typed in a recipient field becomes a chip, as leaving the field makes it. What is
    // no address stays typed, on the page.
    {
        let mut write = page.write();
        for list in [List::To, List::Cc, List::Bcc] {
            commit_typed(&mut write, list);
        }
    }
    life::flush(client, &page.peek());
    let drawn_again = shell.try_peek().is_ok_and(|shell| {
        shell.composing == Some(draft) && under.is_none_or(|thread| shell.open == Some(thread))
    });
    if !drawn_again {
        // What the page was saying has been seen: it is not said again when it is opened.
        page.write().notice = None;
        desk.spawn(set_aside(desk, draft, page));
    }
}

/// Save a page whose view has gone, and list it in Today; one nothing was put in is thrown away.
async fn set_aside(desk: Desk, draft: DraftId, mut page: Signal<Page>) {
    // Opened again before this ran, so it is being written, not put aside; or sent, and let go.
    if *desk.current.peek() == Some(page) || desk.page(draft) != Some(page) {
        return;
    }
    let client = mail_ui_kit::live::client();
    let (snapshot, stamp) = (page.peek().clone(), life::stamp(&client));
    let space = desk.spaces.peek().current().id;
    let now = Timestamp::now();
    let aside = life::set_aside(&client, &snapshot, stamp, now).await;
    if *desk.current.peek() == Some(page) || desk.page(draft) != Some(page) {
        return;
    }
    let mut today = desk.today;
    match aside {
        Ok(life::Aside::Thrown | life::Aside::Left) => {
            desk.release(draft);
            today.write().unpark(&draft);
        }
        kept => {
            match kept {
                // The page says what is stored now: opened again, it is compared with that.
                Ok(_) => page.write().saved = Saved::Clean,
                Err(why) => log::warn!("park: {why}"),
            }
            let title = if snapshot.subject.trim().is_empty() {
                "Draft".to_owned()
            } else {
                snapshot.subject.clone()
            };
            today
                .write()
                .park(space, draft, &title, mail_ui_kit::today::at(now));
        }
    }
    save_today(desk);
}

/// The draft is open, sent or gone: it leaves Today.
pub(crate) fn unpark(mut desk: Desk, draft: DraftId) {
    desk.today.write().unpark(&draft);
    save_today(desk);
}

/// A send queued from somewhere other than a page — an unsubscribe message — on the pill like
/// any other: waiting in the outbox, with Undo bringing it back as a page.
pub(crate) async fn show_queued(mut desk: Desk, client: &Client, draft: DraftId, now: Timestamp) {
    let compose = mail_ui_kit::prefs::current().compose;
    let Some(page) = life::load(client, draft, &compose).await else {
        return;
    };
    desk.outbox.set(Some(Outgoing {
        draft,
        due: now,
        when: When::Now,
        // Queued to leave at once: there is nothing to count down.
        grace: jiff::SignedDuration::ZERO,
        page,
        refused: None,
    }));
}

/// Undo or Cancel, with a refusal said in words: on the pill, when it is showing this send, and
/// in the toast. Nothing changes when it is refused.
pub(crate) async fn take_back_said(
    mut desk: Desk,
    shell: Signal<Shell>,
    draft: DraftId,
) -> Result<(), String> {
    take_back(desk, shell, draft).await.map_err(|why| {
        let said = refusal(&why);
        if let Some(out) = desk.outbox.write().as_mut()
            && out.draft == draft
        {
            out.refused = Some(said.clone());
        }
        tell(said.clone(), Follow::Nothing);
        said
    })
}

/// What a refused Undo or Cancel says.
pub fn refusal(why: &str) -> String {
    format!("Too late: {why}")
}

/// Withdraw a send that has not left, and open its page again: the page as it was sent when the
/// pill still holds it, else the draft as the client has it.
pub async fn take_back(
    mut desk: Desk,
    mut shell: Signal<Shell>,
    draft: DraftId,
) -> Result<(), String> {
    let client = mail_ui_kit::live::client();
    let draft = life::unsend(&client, draft, Timestamp::now()).await?;
    let held = desk
        .outbox
        .peek()
        .clone()
        .filter(|out| out.draft == draft.id);
    let mut page = match held {
        Some(out) => {
            desk.outbox.set(None);
            out.page
        }
        None => match desk.page(draft.id) {
            Some(page) => page.peek().clone(),
            None => life::load(&client, draft.id, &mail_ui_kit::prefs::current().compose)
                .await
                .ok_or_else(|| mail_ui_model::copy::empty::DRAFT_GONE.to_owned())?,
        },
    };
    life::resume(&mut page);
    // Still folding on screen: it unfolds where it is.
    let held = desk.hold(page);
    if *desk.current.peek() != Some(held) {
        shell.write().compose(draft.id);
    }
    Ok(())
}

/// Open a parked draft again.
pub async fn reopen(desk: Desk, shell: Signal<Shell>, draft: DraftId) {
    let client = mail_ui_kit::live::client();
    if Shell::compose_id(shell, &client, draft).await.is_err() {
        unpark(desk, draft);
    }
}
