use crate::view::Shell;
use dioxus::prelude::{ReadableExt, Signal, WritableExt};
use mail_core::client::Client;
use mail_core::client::compose::{Answer, Quote};
use mail_core::client::conversation::{mute_op, op_for, reply_target};
use mail_domain::AccountId;
use mail_domain::*;

/// The composer pane.
///
/// Every field writes straight back into `Shell.composing`, and every button goes through
/// `mail_core::client::compose`, which is the same module the CLI calls. Two code paths for "send this
/// draft" is how a window and a command start disagreeing about what a draft is.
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
/// `known` is the shell's own list, so the common case — one account — asks the client nothing
/// and the multi-account case picks a default the user can see and change in the From row.
/// Empty only before the first `use_effect` has run or before an account exists, and the client
/// is asked then, because a window that has just been opened should still be able to write.
pub fn start_new(
    client: &Client,
    known: &[(String, AccountId)],
    to: &[Address],
) -> Result<Draft, String> {
    let account = match known.first() {
        Some((_, id)) => id.clone(),
        None => client.compose().account_for(None)?,
    };
    // No subject, and no recipients but the ones asked for: there is no original to take either
    // from, and a guess is something the sender has to notice and undo. Saved anyway, so closing
    // the window keeps it.
    client
        .compose()
        .draft_new(account, to, "", "", jiff::Timestamp::now())
        .map_err(String::from)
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
        match shell.focus {
            Some(message) if shell.open == Some(thread) => Self::OnMessage(thread, message, what),
            _ => Self::On(thread, what),
        }
    }
}

/// Open the composer on `what`. With no account to send from, a new message says so and offers
/// Add Account (`no_account`); anything else that stops it goes to the log. The refusal comes
/// back for a caller that says it somewhere of its own; `Ok` when the composer opened.
pub fn open_composer(
    client: &Client,
    mut shell: Signal<Shell>,
    what: Writes,
) -> Result<(), String> {
    let opened = match what {
        Writes::New => return write_to(client, shell, &[]),
        Writes::On(thread, composes) | Writes::OnMessage(thread, _, composes) => {
            let only = match what {
                Writes::OnMessage(_, message, _) => Some(message),
                _ => None,
            };
            // Read here, as the press is heard: the selection is the window's, in its frames.
            let selected = composes
                .answers()
                .then(|| client.stored().thread(thread).ok())
                .flatten()
                .and_then(|loaded| crate::frame_selection::selected(&loaded.messages));
            start_composing_on(client, thread, only, composes, selected)
                .map(|draft| copied(client, draft))
                .map(|draft| shell.write().compose(&draft))
        }
        Writes::Draft(id) => shell.write().compose_id(client, id),
    };
    if let Err(why) = &opened {
        log::warn!("compose: {why}");
    }
    opened
}

/// Open the composer on a new message to `to`: a person's New Message, or none for the pencil.
/// With no account to send from it says so and offers Add Account (`no_account`), as
/// [`open_composer`] does.
pub fn write_to(client: &Client, mut shell: Signal<Shell>, to: &[Address]) -> Result<(), String> {
    let known = shell.peek().accounts.clone();
    let started = start_new(client, &known, to);
    if let Err(why) = &started
        && known.is_empty()
        && client.compose().sending_accounts().is_empty()
    {
        shell.write().no_account = true;
        return Err(why.clone());
    }
    let opened = started
        .map(|draft| copied(client, draft))
        .map(|draft| shell.write().compose(&draft));
    if let Err(why) = &opened {
        log::warn!("compose: {why}");
    }
    opened
}

/// `draft` with the person's own address on its Cc or Bcc, as `compose.copy_myself` asks; as it
/// was when the setting is off, or when the copy could not be written (the message is still
/// worth writing without it, and the composer shows its Cc and Bcc).
fn copied(client: &Client, draft: Draft) -> Draft {
    use mail_ui_model::settings::CopyMyself;
    let to = match crate::prefs::current().compose.copy_myself {
        CopyMyself::Off => return draft,
        CopyMyself::Cc => mail_core::client::compose::Myself::Cc,
        CopyMyself::Bcc => mail_core::client::compose::Myself::Bcc,
    };
    match client.compose().copy_myself(draft.id, to) {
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
pub(crate) fn start_composing_on(
    client: &Client,
    thread: ThreadId,
    only: Option<MessageId>,
    what: Composes,
    selected: Option<(MessageId, String)>,
) -> Result<Draft, String> {
    match what {
        Composes::Reply(scope) => start_reply(client, thread, only, Answer::Scope(scope), selected),
        Composes::ReplyList => start_reply(client, thread, only, Answer::List, selected),
        Composes::Again => {
            let target = match only {
                Some(message) => message,
                None => newest(client, thread)?,
            };
            client
                .compose()
                .draft_again(target, jiff::Timestamp::now())
                .map_err(String::from)
        }
        Composes::Forward | Composes::ForwardAttached => {
            let target = match only {
                Some(message) => message,
                None => {
                    let loaded = client.stored().thread(thread).map_err(|e| e.to_string())?;
                    let messages: Vec<Message> = loaded
                        .messages
                        .iter()
                        .filter_map(|id| client.stored().message(*id).ok())
                        .collect();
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
                }
                _ => client
                    .compose()
                    .draft_forward(target, &[], "", jiff::Timestamp::now()),
            };
            forwarded.map_err(String::from)
        }
    }
}

/// The message of `thread` Reply answers ([`reply_target`]).
pub fn newest(client: &Client, thread: ThreadId) -> Result<MessageId, String> {
    let loaded = client.stored().thread(thread).map_err(|e| e.to_string())?;
    let messages: Vec<Message> = loaded
        .messages
        .iter()
        .filter_map(|id| client.stored().message(*id).ok())
        .collect();
    reply_target(&messages)
        .map(|target| target.id)
        .ok_or_else(|| "that conversation has no messages".to_owned())
}

fn start_reply(
    client: &Client,
    thread: ThreadId,
    only: Option<MessageId>,
    to: Answer,
    selected: Option<(MessageId, String)>,
) -> Result<Draft, String> {
    let (target, quote) = match (&selected, only) {
        (Some((message, text)), _) => (*message, Quote::Selection(text)),
        (None, Some(message)) => (message, Quote::Whole),
        (None, None) => (newest(client, thread)?, Quote::Whole),
    };
    // Where the signature goes is the person's setting: under the quoted original unless asked.
    let placement = crate::prefs::current()
        .compose
        .signature_above_quote
        .placement();
    client
        .compose()
        .draft_answer(target, to, quote, jiff::Timestamp::now(), placement)
        .map_err(String::from)
}

/// Put a label on a conversation, or take it off, as a test does to set one up.
///
/// Separate from `apply_op` because `Op::Label` carries a payload no `OpKind` can supply — which
/// is exactly why the row's "Label" button opened nothing for as long as it existed.
#[cfg(any(test, feature = "testing"))]
pub fn apply_label(
    client: &Client,
    thread: ThreadId,
    label: LabelId,
    membership: Membership,
) -> bool {
    apply(client, thread, Op::Label(label, membership))
}

/// Apply the op a button means for `thread`, as a test does to set one up: whether anything
/// changed.
#[cfg(any(test, feature = "testing"))]
pub fn apply_op(client: &Client, thread: ThreadId, kind: OpKind) -> bool {
    resolve(client, thread, kind).is_some_and(|op| apply(client, thread, op))
}

/// The operation a button means for this conversation now.
///
/// `Pin` needs a payload `op_for` cannot supply — the direction comes from the conversation's
/// current state and the rank from the clock — so it is resolved here, where both are in
/// reach, and `Mute` likewise takes its direction from the conversation. Label and snooze open
/// a menu rather than acting, and resolve to nothing.
pub fn resolve(client: &Client, thread: ThreadId, kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::Pin => {
            let loaded = client.stored().thread(thread).ok()?;
            Some(mail_logic::mailbox_filter::pin_op(
                &loaded.summary,
                jiff::Timestamp::now(),
            ))
        }
        OpKind::Mute => {
            let loaded = client.stored().thread(thread).ok()?;
            Some(mute_op(&loaded.summary))
        }
        other => op_for(other),
    }
}

#[cfg(any(test, feature = "testing"))]
fn apply(client: &Client, thread: ThreadId, op: Op) -> bool {
    client.acting().perform(thread, op).is_some()
}
