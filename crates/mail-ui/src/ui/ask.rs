//! What the window does with an ask ([`mail_ui_model::ask`]): where it arrives, what it shows
//! there, and what it does once shown.

use dioxus::prelude::*;
use mail_domain::{AccountId, DraftId, ThreadId};
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::space::{Handle, SpaceId, Spaces};
use mail_ui_kit::view::Shell;
use mail_ui_model::ask::{Ask, Kind};
use mail_ui_model::copy::errors;

/// The window an ask is run in: what it shows and the Spaces it can switch.
#[derive(Clone, Copy)]
pub struct Window {
    pub shell: Signal<Shell>,
    pub spaces: Handle,
}

impl std::fmt::Debug for Window {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Window(..)")
    }
}

impl Window {
    /// Show `ask`: first in the Space [`space_for`] chooses, switched to as ⌘1-9 would (where the
    /// window was is remembered for the Space it leaves), then what it shows there. No switch
    /// when the window is already in a Space that shows the account, when none does, or while a
    /// Space's part is open (the UI kit refuses one then); it is then shown in the Space on screen.
    pub async fn arrive(self, ask: &dyn Ask) {
        let client = mail_ui_kit::live::client();
        let account = ask.account(&client).await;
        let (chosen, current) = {
            let list = self.spaces.spaces();
            let list = list.peek();
            (space_for(&list, account.as_ref()), list.current().id)
        };
        if let Some(id) = chosen.filter(|id| *id != current) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "`None` while a Space's part is open: the ask is then shown where the window is"
            )]
            let _ = self.spaces.switch(id);
        }
        let mut shell = self.shell;
        let mut shell = shell.write();
        if let Some(account) = &account {
            shell.reveal(account);
        }
        show(ask, &mut shell);
    }
}

/// Whether a running window shows `ask` (switching Space, selecting the Inbox) before [`run`].
/// A launch always does. An ask that acts in place, wherever the window is, says no.
pub fn arrives_first(ask: &dyn Ask) -> bool {
    !matches!(ask.kind(), Kind::Reply(_) | Kind::Archive(_))
}

/// Show `ask` in `shell`: select the Inbox, open the conversation. The Space it is shown in is
/// chosen first ([`Window::arrive`]); this is only what the Space shows.
pub fn show(ask: &dyn Ask, shell: &mut Shell) {
    match ask.kind() {
        Kind::Thread(thread) | Kind::Reply(thread) => open_thread(shell, thread),
        Kind::Archive(_) | Kind::Inbox(_) => select_inbox(shell),
        Kind::Draft(_) | Kind::Mailto(_) | Kind::Raise => {}
    }
}

/// What `ask` does once shown: reply, archive, save a draft and compose.
pub async fn run(ask: &dyn Ask, window: Window) {
    match ask.kind() {
        // Logged: the one trace of what a click did to a window with no other way to ask it.
        Kind::Thread(thread) => {
            log::info!(target: mail_ui_kit::TRACE, "opened conversation {thread}");
        }
        Kind::Inbox(account) => {
            log::info!(target: mail_ui_kit::TRACE, "opened the inbox of {account}");
        }
        Kind::Reply(thread) => reply(thread, window).await,
        Kind::Archive(thread) => archive(thread, window).await,
        Kind::Draft(draft) => open_draft(draft, window).await,
        Kind::Mailto(link) => compose(link, window).await,
        Kind::Raise => {}
    }
}

/// From the account the conversation is in, with its newest message answered, as the Reply key
/// does.
async fn reply(thread: ThreadId, window: Window) {
    log::info!(target: mail_ui_kit::TRACE, "asked for a reply to {thread}");
    let client = mail_ui_kit::live::client();
    let writes = mail_ui_kit::ops::Writes::On(
        mail_domain::On::Conversation(thread),
        mail_ui_kit::ops::Composes::Reply(mail_domain::ReplyScope::Sender),
    );
    mail_ui_kit::ops::open_composer(&client, window.shell, writes).await;
}

/// As the window's own Archive does ([`mail_ui_kit::motion::act_kind`]): the row leaves, a toast
/// says so and offers Undo, and ⌘Z takes it back. A conversation the client does not have is
/// said in the same toast.
async fn archive(thread: ThreadId, window: Window) {
    log::info!(target: mail_ui_kit::TRACE, "asked to archive {thread}");
    let client = mail_ui_kit::live::client();
    if client.stored().thread(thread).await.is_err() {
        tell(errors::NOT_ARCHIVED.to_owned(), Follow::Nothing);
        return;
    }
    mail_ui_kit::motion::act_kind(
        &client,
        window.shell,
        mail_domain::On::Conversation(thread),
        mail_domain::OpKind::Archive,
    )
    .await;
}

/// The composer on a draft kept already. One gone since is said, and nothing else changes.
async fn open_draft(draft: DraftId, window: Window) {
    log::info!(target: mail_ui_kit::TRACE, "asked for draft {draft}");
    let client = mail_ui_kit::live::client();
    match client.stored().draft(draft).await {
        Ok(draft) => {
            let mut shell = window.shell;
            shell.write().compose(draft.id);
        }
        Err(why) => tell(errors::draft_not_opened(&why.to_string()), Follow::Nothing),
    }
}

/// The draft is saved first, then the composer opens on it. The draft is read before the shell is
/// written, so no write of the shell is held across the read.
async fn compose(link: &mail_ui_model::ask::Mailto, window: Window) {
    let client = mail_ui_kit::live::client();
    let from = mail_ui_kit::ops::writes_from(&client, window.shell).await;
    let writing = mail_ui_kit::prefs::current().compose.writing();
    match link
        .draft(&client, from.clone(), jiff::Timestamp::now(), &writing)
        .await
    {
        Ok(id) => match client.stored().draft(id).await {
            Ok(draft) => {
                let mut shell = window.shell;
                shell.write().compose(draft.id);
            }
            Err(why) => {
                log::warn!("compose: {why}");
                tell(errors::mailto_not_opened(&why.to_string()), Follow::Nothing);
            }
        },
        Err(why) => {
            log::warn!("{why}");
            // With no account to send from, say so and offer Add Account, as Compose does.
            if from.is_none() && client.compose().sending_accounts().await.is_empty() {
                let mut shell = window.shell;
                shell.write().no_account = true;
                return;
            }
            tell(errors::mailto_not_opened(&why), Follow::Nothing);
        }
    }
}

/// Open `thread` in the reader, from the inbox.
///
/// The inbox because that is where a notification's mail is — the watch announces nothing that
/// is anywhere else — and because the place selected is what Next and Previous step through.
/// Whatever was open is closed first, through the same method a click on a row uses, so consent
/// to remote images and an open find do not carry over.
fn open_thread(shell: &mut Shell, thread: ThreadId) {
    select_inbox(shell);
    shell.open(thread);
}

/// Show the Inbox, closing whatever was open as a click on the sidebar's Inbox does.
fn select_inbox(shell: &mut Shell) {
    if let Some(inbox) = shell.places.iter().position(|place| {
        place.source
            == mail_ui_kit::view::Source::Mail(mail_logic::mailbox_filter::for_role(
                mail_domain::MailboxRole::Inbox,
            ))
    }) {
        shell.select(inbox);
    }
}

/// The Space among `spaces` to show `ask` in: the one on screen when it shows the account, else
/// the first in order that does ([`mail_ui_kit::space::holding`]). `None` keeps the window in the
/// Space it is in, which is what happens when no Space shows the account: the conversation still
/// opens in the reader there, over that Space's Inbox, whose list does not have its row.
pub(in crate::ui) fn space_for(spaces: &Spaces, account: Option<&AccountId>) -> Option<SpaceId> {
    mail_ui_kit::space::holding(spaces, account?)
}

#[cfg(test)]
mod tests;
