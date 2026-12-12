//! Where drafts wait: the page that is open, the ones parked in Today, and the send that can
//! still be taken back. One context, provided by the app, so the keyboard, the sidebar and the
//! outbox pill all reach the same drafts.

use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::Logged;
use mail_domain::DraftId;

use super::life;
use super::page::{Page, Phase, When};
use crate::compose::spelling;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::space::Spaces;
use mail_ui_kit::today::Today;
use mail_ui_kit::view::Shell;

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
    /// Pages put aside, exactly as they were left.
    pub parked: Signal<Vec<Page>>,
    /// The last send, while the pill is showing it.
    pub outbox: Signal<Option<Outgoing>>,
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
        parked: Signal::new(Vec::new()),
        outbox: Signal::new(None),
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

/// Put the open page aside and close it. Esc, the park button, and anything that would redraw
/// the reader all come here.
pub async fn park(desk: Desk, mut page: Signal<Page>, mut shell: Signal<Shell>) {
    keep(desk, page).await;
    page.write().phase = Phase::Closed;
    shell.write().close_composer();
}

/// Park the page on screen, if there is one. The app's Esc uses this, from an event handler.
pub fn park_current(desk: Desk, shell: Signal<Shell>) {
    let current = *desk.current.peek();
    match current {
        Some(page) => {
            spawn(async move { park(desk, page, shell).await });
        }
        None => {
            let mut shell = shell;
            shell.write().close_composer();
        }
    }
}

/// Save the page and list it in Today, without touching what is on screen.
pub async fn keep(desk: Desk, page: Signal<Page>) {
    let Ok(snapshot) = page.try_peek().map(|page| page.clone()) else {
        return;
    };
    keep_page(desk, snapshot).await;
}

/// Save `snapshot` and list it in Today, kept exactly as it was left.
pub(crate) async fn keep_page(desk: Desk, snapshot: Page) {
    let client = mail_ui_kit::live::client();
    let space = desk.spaces.peek().current().id;
    let parked = life::park(
        &client,
        snapshot,
        desk.parked,
        desk.today,
        space,
        Timestamp::now(),
    )
    .await;
    if let Err(why) = parked {
        log::warn!("park: {why}");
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
        None => {
            let parked = life::parked_copy(draft.id, &mut desk.parked.write());
            match parked {
                Some(page) => page,
                None => life::load(&client, draft.id, &mail_ui_kit::prefs::current().compose)
                    .await
                    .ok_or_else(|| "that draft is gone".to_owned())?,
            }
        }
    };
    page.phase = Phase::Writing;
    // Still folding on screen: it unfolds where it is.
    let current = *desk.current.peek();
    if let Some(mut showing) = current
        && showing.peek().draft == page.draft
    {
        showing.set(page);
        return Ok(());
    }
    desk.parked.write().retain(|kept| kept.draft != page.draft);
    desk.parked.write().push(page);
    shell.write().compose(&draft);
    Ok(())
}

/// Open a parked draft again.
pub async fn reopen(desk: Desk, shell: Signal<Shell>, draft: DraftId) {
    let client = mail_ui_kit::live::client();
    if Shell::compose_id(shell, &client, draft).await.is_err() {
        unpark(desk, draft);
    }
}
