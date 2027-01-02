use crate::motion::{Follow, tell};
use crate::view::Shell;
use dioxus::prelude::{ReadableExt, Signal, WritableExt};
use mail_core::client::Client;
use mail_core::client::compose::{Answer, Quote};
use mail_core::client::conversation::{mute_op, op_for, reply_target};
use mail_domain::AccountId;
use mail_domain::*;
use mail_ui_model::copy::toasts;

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
    let writing = crate::prefs::current().compose.writing();
    let account = match account {
        Some(id) => id,
        None => client.compose().account_for(None, &writing).await?,
    };
    // No subject, and no recipients but the ones asked for: there is no original to take either
    // from, and a guess is something the sender has to notice and undo. Saved anyway, so closing
    // the window keeps it.
    client
        .compose()
        .draft_new(account, to, "", "", jiff::Timestamp::now(), &writing)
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
    // Every address an account sends from can be the one chosen. The accounts' own come first, so
    // what is looked at and the Space's order decide as they did.
    let mut addresses = accounts.clone();
    addresses.extend(
        client
            .compose()
            .sending_identities()
            .await
            .into_iter()
            .map(|identity| (identity.from.email.to_string(), identity.account))
            .filter(|(_, id)| accounts.iter().any(|(_, known)| known == id)),
    );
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
    shell.peek().writes_from(&addresses, &chosen, labelled)
}

/// What to open the composer on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// A message that answers nothing: the pencil, ⌘N and ⌘K's New Message.
    New,
    /// A reply or forward of a conversation: the row's buttons, `r`, `a`, `f` and ⌘K's forward.
    /// On a conversation it is of the newest message; on one message, of that one.
    On(On, Composes),
    /// A draft already stored: its row in Drafts, ⌘K's Recent, a `mailto:` link.
    Draft(DraftId),
}

/// Open the composer on `what`, or say why not: with no account to send from, a new message offers
/// Add Account (`no_account`), and anything else that stops it is a toast. Said here, so no press
/// that opens a composer can end in nothing at all.
pub async fn open_composer(client: &Client, mut shell: Signal<Shell>, what: Writes) {
    let opened = match what {
        Writes::New => return write_to(client, shell, &[]).await,
        Writes::On(on, composes) => {
            // Read here, as the press is heard: the selection is the window's, in its frames.
            let selected = match composes.answers() {
                // A conversation that cannot be read has no selection to quote.
                true => client.stored().thread(on.thread()).await.ok(),
                false => None,
            }
            .and_then(|loaded| crate::frame_selection::selected(&loaded.messages));
            match start_composing_on(client, on, composes, selected).await {
                Ok(draft) => {
                    shell.write().compose(draft.id);
                    Ok(())
                }
                Err(why) => Err(why),
            }
        }
        Writes::Draft(id) => Shell::compose_id(shell, client, id).await,
    };
    if let Err(why) = opened {
        log::warn!("compose: {why}");
        let said = match what {
            Writes::On(_, Composes::ForwardAttached) => toasts::not_forwarded_as_attachment(&why),
            Writes::New | Writes::On(..) | Writes::Draft(_) => toasts::not_opened(&why),
        };
        tell(said, Follow::Nothing);
    }
}

/// Open the composer on a new message to `to`: a person's New Message, or none for the pencil.
/// Said when it cannot, as [`open_composer`] does.
pub async fn write_to(client: &Client, mut shell: Signal<Shell>, to: &[Address]) {
    let from = writes_from(client, shell).await;
    let unknown = from.is_none();
    match start_new(client, from, to).await {
        Ok(draft) => shell.write().compose(draft.id),
        Err(why) => {
            log::warn!("compose: {why}");
            if unknown && client.compose().sending_accounts().await.is_empty() {
                shell.write().no_account = true;
            } else {
                tell(toasts::not_opened(&why), Follow::Nothing);
            }
        }
    }
}

/// Create the draft `what` opens on `thread`. `selected` is the text selected in one of its
/// messages, and that message: an answer answers it and quotes only that. `only` is the one
/// message to answer, forward or write again, when the reader shows one alone; the
/// conversation's newest otherwise.
pub(crate) async fn start_composing_on(
    client: &Client,
    on: On,
    what: Composes,
    selected: Option<(MessageId, String)>,
) -> Result<Draft, String> {
    let (thread, only) = (on.thread(), on.message());
    let writing = crate::prefs::current().compose.writing();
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
                .draft_again(target, jiff::Timestamp::now(), &writing)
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
                        .draft_forward_attached(target, &[], "", jiff::Timestamp::now(), &writing)
                        .await
                }
                _ => {
                    // The body, and the files still on the server: a forward passes them on.
                    client
                        .net()
                        .ensure_to_forward(target)
                        .await
                        .map_err(|(_, why)| why)?;
                    let drafted = client
                        .compose()
                        .draft_forward(target, &[], "", jiff::Timestamp::now(), &writing)
                        .await;
                    if let Ok(draft) = &drafted {
                        tell_left_behind(client, draft).await;
                    }
                    drafted
                }
            };
            forwarded.map_err(String::from)
        }
    }
}

/// Say which files of its original the forward `draft` goes without, if any.
async fn tell_left_behind(client: &Client, draft: &Draft) {
    match client.compose().left_behind(draft).await {
        Ok(names) if names.is_empty() => {}
        Ok(names) => tell(toasts::forwarded_without(&names), Follow::Nothing),
        // The draft is made and shows what it does carry.
        Err(why) => log::warn!("what the forward left behind could not be read: {why}"),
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
        (Some((message, text)), only) if only.is_none_or(|only| only == *message) => {
            (*message, Quote::Selection(text))
        }
        (_, Some(message)) => (message, Quote::Whole),
        (_, None) => (newest(client, thread).await?, Quote::Whole),
    };
    // Only its body says whether it was encrypted, which the reply then is too.
    client
        .net()
        .ensure_body(target)
        .await
        .map_err(|(_, why)| why)?;
    let writing = crate::prefs::current().compose.writing();
    client
        .compose()
        .draft_answer(target, to, quote, jiff::Timestamp::now(), &writing)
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

/// The conversation `on` is, or its one message summed up as a conversation of one, as that
/// message's own row has it. `None` for one that cannot be read, which every caller leaves alone.
pub async fn summary_of(client: &Client, on: On) -> Option<ThreadSummary> {
    // What cannot be read is left alone.
    let loaded = client.stored().thread(on.thread()).await.ok()?;
    let Some(message) = on.message() else {
        return Some(loaded.summary);
    };
    // As above.
    let message = client.stored().message(message).await.ok()?;
    Some(mail_core::client::conversation::alone(
        &message,
        &loaded.summary,
    ))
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
    client
        .act(mail_core::client::Perform {
            ops: vec![(On::Conversation(thread), op)],
            delete: mail_core::client::erase::Delete::ToTrash,
        })
        .await
        .is_some_and(|acted| !acted.done.done.is_empty())
}
