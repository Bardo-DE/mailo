use crate::view::Shell;
use dioxus::prelude::{ReadableExt, Signal, WritableExt};
use mail_core::client::Client;
use mail_core::client::compose::{Answer, Quote};
use mail_core::client::conversation::{mute_op, op_for, reply_target};
use mail_domain::AccountId;
use mail_domain::*;

/// What opening a composer on this action means.
///
/// Three of the row's buttons open a composer rather than performing an operation. A forward is
/// not a reply with a different audience — it carries the message rather than answering it, and
/// it starts with no recipients — so it is a variant here rather than a third `ReplyScope`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Composes {
    Reply(ReplyScope),
    /// A reply to the list the message came through, at its `List-Post` address.
    ReplyList,
    Forward,
    /// A forward that carries the message itself as a `message/rfc822` attachment.
    ForwardAttached,
    /// Edit as New, and Send Again: a new message filled in from the conversation's newest.
    Again,
}

impl Composes {
    /// Whether this answers the message, so a selection in it is what it quotes.
    fn answers(self) -> bool {
        matches!(self, Composes::Reply(_) | Composes::ReplyList)
    }
}

pub fn composes(kind: OpKind) -> Option<Composes> {
    match kind {
        OpKind::Reply => Some(Composes::Reply(ReplyScope::Sender)),
        OpKind::ReplyAll => Some(Composes::Reply(ReplyScope::All)),
        OpKind::Forward => Some(Composes::Forward),
        _ => None,
    }
}

/// Create the draft a reply button opens.
///
/// Which message that answers is [`mail_core::client::conversation::reply_target`]'s decision, not this function's.
/// Open a composer on the newest message of `thread`, replying or forwarding.
/// Begin a message that answers nothing, going to `to`.
///
/// From `account`, which the user can see and change in the From row. `None` is a window that knows
/// of no account that sends yet, or has none, and the client is asked then, because a window that
/// has just been opened should still be able to write.
pub async fn start_new(
    client: &Client,
    account: Option<AccountId>,
    to: &[Address],
) -> Result<Draft, String> {
    let account = match account {
        Some(id) => id,
        None => client.compose().account_for(None).await?,
    };
    // No subject, and no recipients but the ones asked for: there is no original to take either
    // from, and a guess is something the sender has to notice and undo. Saved anyway, so closing
    // the window keeps it.
    client
        .compose()
        .draft_new(account, to, "", "", jiff::Timestamp::now())
        .await
        .map_err(String::from)
}

/// The account a new message leaves from in this window ([`Shell::writes_from`]).
pub async fn writes_from(client: &Client, shell: Signal<Shell>) -> Option<AccountId> {
    let chosen = crate::prefs::current().compose.send_from;
    let (label, known) = {
        let shell = shell.peek();
        (shell.label_shown(), shell.accounts.clone())
    };
    // A window just opened, on an email link say, has not read its accounts yet.
    let accounts = if known.is_empty() {
        client.compose().sending_accounts().await
    } else {
        known
    };
    let mut labelled = None;
    if let Some(label) = label {
        for (_, account) in &accounts {
            let labels = client.rules_manage().labels(account.clone()).await;
            if labels.iter().any(|(_, id)| *id == label) {
                labelled = Some(account.clone());
                break;
            }
        }
    }
    shell.peek().writes_from(&accounts, &chosen, labelled)
}

/// What to open the composer on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// A message that answers nothing: the pencil, ⌘N and ⌘K's New Message.
    New,
    /// A reply or forward of a conversation: the row's buttons, `r`, `a`, `f` and ⌘K's forward.
    On(ThreadId, Composes),
    /// A reply or forward of the one message of a conversation the reader shows, opened from a
    /// list of single messages: the message answered is that one, not the newest.
    OnMessage(ThreadId, MessageId, Composes),
    /// A draft already stored: its row in Drafts, ⌘K's Recent, a `mailto:` link.
    Draft(DraftId),
}

impl Writes {
    /// A reply or forward of `thread`: of the message the reader shows alone when `thread` is the
    /// open conversation and was opened from a message's own row ([`Shell::focus`]), else of the
    /// conversation.
    pub fn answering(shell: &Shell, thread: ThreadId, what: Composes) -> Self {
        match shell.focus() {
            Some(message) if shell.opened() == Some(thread) => {
                Self::OnMessage(thread, message, what)
            }
            _ => Self::On(thread, what),
        }
    }
}

/// Open the composer on `what`. With no account to send from, a new message says so and offers
/// Add Account (`no_account`); anything else that stops it goes to the log. The refusal comes
/// back for a caller that says it somewhere of its own; `Ok` when the composer opened.
pub async fn open_composer(
    client: &Client,
    mut shell: Signal<Shell>,
    what: Writes,
) -> Result<(), String> {
    let opened = match what {
        Writes::New => return write_to(client, shell, &[]).await,
        Writes::On(thread, composes) | Writes::OnMessage(thread, _, composes) => {
            let only = match what {
                Writes::OnMessage(_, message, _) => Some(message),
                _ => None,
            };
            // Read here, as the press is heard: the selection is the window's, in its frames.
            let selected = match composes.answers() {
                // A conversation that cannot be read has no selection to quote.
                true => client.stored().thread(thread).await.ok(),
                false => None,
            }
            .and_then(|loaded| crate::frame_selection::selected(&loaded.messages));
            match start_composing_on(client, thread, only, composes, selected).await {
                Ok(draft) => {
                    let draft = copied(client, draft).await;
                    shell.write().compose(draft.id);
                    Ok(())
                }
                Err(why) => Err(why),
            }
        }
        Writes::Draft(id) => Shell::compose_id(shell, client, id).await,
    };
    if let Err(why) = &opened {
        log::warn!("compose: {why}");
    }
    opened
}

/// Open the composer on a new message to `to`: a person's New Message, or none for the pencil.
/// With no account to send from it says so and offers Add Account (`no_account`), as
/// [`open_composer`] does.
pub async fn write_to(
    client: &Client,
    mut shell: Signal<Shell>,
    to: &[Address],
) -> Result<(), String> {
    let from = writes_from(client, shell).await;
    let unknown = from.is_none();
    let started = start_new(client, from, to).await;
    if let Err(why) = &started
        && unknown
        && client.compose().sending_accounts().await.is_empty()
    {
        shell.write().no_account = true;
        return Err(why.clone());
    }
    let opened = match started {
        Ok(draft) => {
            let draft = copied(client, draft).await;
            shell.write().compose(draft.id);
            Ok(())
        }
        Err(why) => Err(why),
    };
    if let Err(why) = &opened {
        log::warn!("compose: {why}");
    }
    opened
}

/// `draft` with the person's own address on its Cc or Bcc, as `compose.copy_myself` asks; as it
/// was when the setting is off, or when the copy could not be written (the message is still
/// worth writing without it, and the composer shows its Cc and Bcc).
async fn copied(client: &Client, draft: Draft) -> Draft {
    use mail_ui_model::settings::CopyMyself;
    let to = match crate::prefs::current().compose.copy_myself {
        CopyMyself::Off => return draft,
        CopyMyself::Cc => mail_core::client::compose::Myself::Cc,
        CopyMyself::Bcc => mail_core::client::compose::Myself::Bcc,
    };
    match client.compose().copy_myself(draft.id, to).await {
        Ok(copied) => copied,
        Err(why) => {
            log::warn!("compose: the copy to myself was not added: {why}");
            draft
        }
    }
}

/// Create the draft `what` opens on `thread`. `selected` is the text selected in one of its
/// messages, and that message: an answer answers it and quotes only that. `only` is the one
/// message to answer, forward or write again, when the reader shows one alone; the
/// conversation's newest otherwise.
pub(crate) async fn start_composing_on(
    client: &Client,
    thread: ThreadId,
    only: Option<MessageId>,
    what: Composes,
    selected: Option<(MessageId, String)>,
) -> Result<Draft, String> {
    match what {
        Composes::Reply(scope) => {
            start_reply(client, thread, only, Answer::Scope(scope), selected).await
        }
        Composes::ReplyList => start_reply(client, thread, only, Answer::List, selected).await,
        Composes::Again => {
            let target = match only {
                Some(message) => message,
                None => newest(client, thread).await?,
            };
            client
                .compose()
                .draft_again(target, jiff::Timestamp::now())
                .await
                .map_err(String::from)
        }
        Composes::Forward | Composes::ForwardAttached => {
            let target = match only {
                Some(message) => message,
                None => {
                    let loaded = client
                        .stored()
                        .thread(thread)
                        .await
                        .map_err(|e| e.to_string())?;
                    let messages = messages_of(client, &loaded.messages).await;
                    reply_target(&messages)
                        .ok_or_else(|| "that conversation has no message to forward".to_owned())?
                        .id
                }
            };
            // No recipients: a forward has none of its own and the composer is where the user
            // names them. The draft is saved regardless, so closing the window does not lose it.
            let forwarded = match what {
                Composes::ForwardAttached => {
                    client
                        .compose()
                        .draft_forward_attached(target, &[], "", jiff::Timestamp::now())
                        .await
                }
                _ => {
                    client
                        .compose()
                        .draft_forward(target, &[], "", jiff::Timestamp::now())
                        .await
                }
            };
            forwarded.map_err(String::from)
        }
    }
}

/// The messages `ids` name, in order, leaving out any that cannot be read.
pub(crate) async fn messages_of(client: &Client, ids: &[MessageId]) -> Vec<Message> {
    let mut messages = Vec::with_capacity(ids.len());
    for id in ids {
        // A message that cannot be read is left out, as the callers want the ones there are.
        if let Ok(message) = client.stored().message(*id).await {
            messages.push(message);
        }
    }
    messages
}

/// The message of `thread` Reply answers ([`reply_target`]).
pub async fn newest(client: &Client, thread: ThreadId) -> Result<MessageId, String> {
    let loaded = client
        .stored()
        .thread(thread)
        .await
        .map_err(|e| e.to_string())?;
    let messages = messages_of(client, &loaded.messages).await;
    reply_target(&messages)
        .map(|target| target.id)
        .ok_or_else(|| "that conversation has no messages".to_owned())
}

async fn start_reply(
    client: &Client,
    thread: ThreadId,
    only: Option<MessageId>,
    to: Answer,
    selected: Option<(MessageId, String)>,
) -> Result<Draft, String> {
    let (target, quote) = match (&selected, only) {
        (Some((message, text)), _) => (*message, Quote::Selection(text)),
        (None, Some(message)) => (message, Quote::Whole),
        (None, None) => (newest(client, thread).await?, Quote::Whole),
    };
    // Where the signature goes is the person's setting: under the quoted original unless asked.
    let placement = crate::prefs::current()
        .compose
        .signature_above_quote
        .placement();
    client
        .compose()
        .draft_answer(target, to, quote, jiff::Timestamp::now(), placement)
        .await
        .map_err(String::from)
}

/// Put a label on a conversation, or take it off, as a test does to set one up.
///
/// Separate from `apply_op` because `Op::Label` carries a payload no `OpKind` can supply — which
/// is exactly why the row's "Label" button opened nothing for as long as it existed.
#[cfg(any(test, feature = "testing"))]
pub async fn apply_label(
    client: &Client,
    thread: ThreadId,
    label: LabelId,
    membership: Membership,
) -> bool {
    apply(client, thread, Op::Label(label, membership)).await
}

/// Apply the op a button means for `thread`, as a test does to set one up: whether anything
/// changed.
#[cfg(any(test, feature = "testing"))]
pub async fn apply_op(client: &Client, thread: ThreadId, kind: OpKind) -> bool {
    match resolve(client, thread, kind).await {
        Some(op) => apply(client, thread, op).await,
        None => false,
    }
}

/// The operation a button means for this conversation now.
///
/// `Pin` needs a payload `op_for` cannot supply — the direction comes from the conversation's
/// current state and the rank from the clock — so it is resolved here, where both are in
/// reach, and `Mute` likewise takes its direction from the conversation. Label and snooze open
/// a menu rather than acting, and resolve to nothing.
pub async fn resolve(client: &Client, thread: ThreadId, kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::Pin => {
            // A conversation that cannot be read has nothing to pin.
            let loaded = client.stored().thread(thread).await.ok()?;
            Some(mail_logic::mailbox_filter::pin_op(
                &loaded.summary,
                jiff::Timestamp::now(),
            ))
        }
        OpKind::Mute => {
            // A conversation that cannot be read has nothing to mute.
            let loaded = client.stored().thread(thread).await.ok()?;
            Some(mute_op(&loaded.summary))
        }
        other => op_for(other),
    }
}

#[cfg(any(test, feature = "testing"))]
async fn apply(client: &Client, thread: ThreadId, op: Op) -> bool {
    client.acting().perform(thread, op).await.is_some()
}
