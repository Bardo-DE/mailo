//! The other ways to answer or pass on a message: a reply that quotes only what was selected, a
//! reply to the list a message came through, a redirect, and a new message made from an old one.
//!
//! Each is a draft (or, for a redirect, a submission) built here, where replying and forwarding
//! are built, so the window and anything else that asks get the same one. None of them is a new
//! kind of draft: a reply to the list is a reply addressed elsewhere, a selection reply is a
//! reply quoting less, and Edit as New is a blank draft filled in. Only a redirect is new, and it
//! is no draft at all: the original goes again as it is, so there is nothing to edit.

use super::enclosed::sent_bytes_of;
use super::{answering, carried, identity_addressed, identity_of, quoted, quoting, save, signed};
use crate::compose::DraftError;
use crate::error::{CoreError, Logged};
use crate::message::MessageError;
use crate::signature;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::compose::{Answer, Quote, Redirected};
use mail_logic::editor::plain_to_flowed;
use mail_logic::signature::Placement;
use mail_store::{SqliteStore, Store};

/// What an answer says: who it goes to, what it quotes of the original, and the `body` written
/// above (or below) the quote.
#[derive(Debug, Clone, Copy)]
pub struct Saying<'a> {
    pub to: Answer,
    pub quote: Quote<'a>,
    pub body: &'a str,
}

/// [`draft_answer_in`], with the attribution line written in this machine's zone.
pub fn draft_answer(
    store: &SqliteStore,
    message: MessageId,
    to: Answer,
    quote: Quote<'_>,
    now: Timestamp,
    placement: Placement,
) -> Result<Draft, CoreError> {
    let saying = Saying {
        to,
        quote,
        body: "",
    };
    draft_answer_in(
        store,
        message,
        saying,
        now,
        &jiff::tz::TimeZone::system(),
        placement,
    )
}

/// Create and persist an answer to `message`: addressed `to`, `body` above the quote, `quote` of
/// the original beneath its attribution line, and the identity's default signature for replies
/// where `placement` puts it, above the quote or at the end.
///
/// It leaves from the address the original reached ([`super::answering`]), and none of the
/// account's own addresses is copied on it.
///
/// [`super::draft_reply_in`] is this with [`Quote::Whole`]. A reply to the list is refused, with
/// [`DraftError::NoListPost`], for a message that names no list address; one whose body has not
/// been fetched cannot say, and is refused as not fetched.
pub fn draft_answer_in(
    store: &SqliteStore,
    message: MessageId,
    saying: Saying<'_>,
    now: Timestamp,
    zone: &jiff::tz::TimeZone,
    placement: Placement,
) -> Result<Draft, CoreError> {
    let Saying { to, quote, body } = saying;
    let original = store.message(message)?;
    let identity = identity_of(store, original.account.clone(), answering(store, &original))?;
    let signature = signature::default_for(store, identity.id, SignatureUse::Replies)?;

    let mut draft = match to {
        Answer::Scope(scope) => Draft::reply_to(&original, &identity, scope, now),
        Answer::List => {
            let post = list_post(store, &original)?;
            // A reply in every other respect, its subject and threading among them: only who
            // reads it changes.
            let mut draft = Draft::reply_to(&original, &identity, ReplyScope::Sender, now);
            draft.to = post;
            draft.cc.clear();
            draft.bcc.clear();
            draft
        }
    };
    // `Draft::reply_to` drops the address it answers from; the account's other addresses are the
    // person too, and a reply-all from an alias would otherwise copy their own address on it.
    let own = store
        .identities(original.account.clone())
        .or_log_default("the account's identities could not be read");
    let mine = |a: &Address| own.iter().any(|i| i.from.email == a.email);
    draft.to.retain(|a| !mine(a));
    draft.cc.retain(|a| !mine(a));
    // `Draft::reply_to` leaves the text empty on purpose — quoting is a rendering decision, not
    // a property of the draft — so the quoting happens here, where the renderer is.
    let quote_under = |above: &str| match quote {
        Quote::Selection(selected) if !selected.trim().is_empty() => {
            quoting(above, &original, Some(selected.trim_end()), zone)
        }
        Quote::Whole | Quote::Selection(_) => quoted(above, &original, zone),
    };
    draft.text = plain_to_flowed(&match placement {
        Placement::AboveQuote => quote_under(&signed(body, signature.as_ref())),
        Placement::BelowQuote => signed(&quote_under(body), signature.as_ref()),
    });
    save(store, &draft)?;
    Ok(draft)
}

/// Where a message to `message`'s list goes: its `List-Post` address, or
/// [`DraftError::NoListPost`] when it names none.
///
/// Reads the stored message's header block, which is where the field is: nothing keeps it in a
/// column, for the reason [`crate::unsubscribe`] gives for its own list headers.
pub fn list_post(store: &SqliteStore, message: &Message) -> Result<Vec<Address>, CoreError> {
    // A `List-Post` that is no address is no way to post.
    let post = Address::all_in(
        &crate::unsubscribe::list_of(store, message)?
            .post_to
            .into_iter()
            .collect::<Vec<_>>(),
    );
    if post.is_empty() {
        return Err(CoreError::from(DraftError::NoListPost));
    }
    Ok(post)
}

/// Create and persist a new message made from `message`: Edit as New, and Send Again.
///
/// Its recipients (blind ones too, where the stored copy names them, as a Sent copy does), its
/// subject as it was, its text, and the files it carried that are held here, within
/// [`super::ATTACHMENT_BUDGET`]. Not a reply and not a forward: it answers nothing and threads
/// under nothing, and its text is not signed again, because a message of the person's own already
/// ends with the signature it went with.
///
/// It leaves from the address the original was from, when that is one of the account's own (Send
/// Again of something sent), else from the one it reached, else the default.
pub fn draft_again(
    store: &SqliteStore,
    message: MessageId,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let original = store.message(message)?;
    let account = original.account.clone();
    let wanted =
        identity_addressed(store, account.clone(), original.from.as_slice()).or_else(|| {
            let reached: Vec<Address> = original.to.iter().chain(&original.cc).cloned().collect();
            identity_addressed(store, account.clone(), &reached)
        });
    let identity = identity_of(store, account, wanted)?;

    let mut draft = Draft::blank(&identity, now);
    draft.to = original.to.clone();
    draft.cc = original.cc.clone();
    draft.bcc = original.bcc.clone();
    draft.subject = original.subject.clone();
    if let Body::Present {
        text: Some(text), ..
    } = &original.body
    {
        // `Draft.text` is flowed text, however it was written.
        draft.text = plain_to_flowed(text);
    }
    draft.attachments = carried(store, &original);
    save(store, &draft)?;
    Ok(draft)
}

/// Redirect `message` to `to`: queue the original, unchanged, beneath a `Resent-` block
/// ([`mail_domain::mime::resent`]), and say whom it went to.
///
/// Sent from the address the message reached, else the account's default, through the ordinary
/// outbox, so it leaves on the first sync after `grace` and is retried like any message. Until
/// then [`withdraw_redirect`] takes it back, as Undo does a send. There is no
/// draft: nothing in it is the person's to edit. The outbox's entry is keyed by an id no draft
/// has, which the drain already treats as nothing to mark (as a read receipt's is).
///
/// Refused, each with what to do instead, where it cannot go as it came: a body not downloaded,
/// one rebuilt from its parts, and an account that sends through Microsoft Graph, which delivers
/// to the people a message's headers name rather than to the envelope.
pub fn redirect(
    store: &SqliteStore,
    message: MessageId,
    to: &[Address],
    grace: jiff::SignedDuration,
    now: Timestamp,
) -> Result<Redirected, CoreError> {
    let original = store.message(message)?;
    let account = original.account.clone();
    if crate::sync::local_accounts(store).contains(&account) {
        return Err(crate::runtime::RuntimeError::NoServer("send from").into());
    }
    // This account's plan alone: another's that will not read is no reason to refuse this.
    let graph = store.list_accounts()?.into_iter().find(|stored| {
        stored.id == account
            && matches!(
                &stored.plan,
                Ok(AccountPlan {
                    outgoing: Outgoing::Graph,
                    ..
                })
            )
    });
    if let Some(stored) = graph {
        return Err(CoreError::from(DraftError::RedirectThroughGraph {
            address: stored.address,
        }));
    }
    let bytes = sent_bytes_of(store, &original).map_err(|why| match why {
        CoreError::Message(MessageError::NotDownloaded) => {
            CoreError::from(MessageError::NotDownloaded)
        }
        CoreError::Draft(DraftError::RebuiltFromParts) => {
            CoreError::from(DraftError::RebuiltNotRedirected)
        }
        other => other,
    })?;
    let reached: Vec<Address> = original.to.iter().chain(&original.cc).cloned().collect();
    let identity = identity_of(
        store,
        account.clone(),
        identity_addressed(store, account.clone(), &reached),
    )?;
    let id = DraftId::generate();
    let post = mail_domain::mime::resent(
        &bytes,
        &mail_domain::mime::Resending {
            from: &identity.from,
            to,
            at: now,
            id,
        },
    )?;
    let raw = store.blobs().put(&post.message)?;
    // The entry's `next_attempt`: the outbox hands nothing out before it, so until then the
    // redirect can be withdrawn.
    let commit = super::freeze::unattached(
        account.clone(),
        id,
        (&post, raw),
        now + grace,
        super::freeze::Ids::generate(),
    );
    match store.commit(&commit) {
        Ok(_) => {}
        Err(mail_store::StoreError::NotQueued) => {
            return Err(CoreError::from(DraftError::NotQueued));
        }
        Err(other) => return Err(other.into()),
    }
    Ok(Redirected {
        to: post.rcpt_to,
        account,
        draft: id,
        at: now,
    })
}

/// Take back a redirect that has not left: its outbox entry goes, as a discarded draft's does.
///
/// There is no draft behind it, and deleting a draft that is not there withdraws the entry keyed
/// by that id all the same. One that was already sent is gone from the outbox and this does nothing.
pub fn withdraw_redirect(store: &SqliteStore, redirected: &Redirected) -> Result<(), CoreError> {
    store.apply(
        redirected.account.clone(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftDelete(redirected.draft)],
        },
        redirected.at,
    )?;
    Ok(())
}
