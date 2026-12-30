//! Sending apart from receiving.
//!
//! Thunderbird's rule, and the one here: an account's outgoing side is not its incoming one, and
//! a message that could not be sent waits in the outbox, saying why, to go again later. So a
//! failure to send — the sending credential missing or refused, the submission server refusing
//! the protocol, a wait it asked for — is the outbox row's (its `last_error` and its next
//! attempt) and the draft's, never the account's: it does not ask the person to sign in to
//! receive, does not hold the account's next pass, and does not stop the pass that met it.
//! Failures in receiving are what they always were.
//!
//! Two places meet sending trouble, and both ask here: the outbox's drain, for a submission
//! that failed ([`settles`], [`tells_the_pass`]), and a pass that makes sure of a Graph token
//! before it starts ([`sending_alone`]).

mod settle;

pub use settle::{Login, Outcome, Settled, Then, settle};

use crate::runtime::turn::free_turn;
use crate::runtime::{Logged, RuntimeError};
use jiff::Timestamp;
use mail_auth::TokenSource;
use mail_backends::graph::Client;
use mail_backends::socket::Smtp;
use mail_backends::{Answer, Error, Letter, Submit};
use mail_domain::{
    AccountId, AccountPlan, ChangeId, DraftId, Endpoint, Incoming, Keyword, MailboxRef, Membership,
    MessageId, OutboxId, Outgoing, Patch, ProtoOp, RemoteIntent, RemoteRef, ReplyMark, Retry,
    Retryable, SendState, SystemFlag,
};
use mail_net::NetError;
use mail_net::time::Clock;
use mail_proto::SizeLimit;
use mail_store::outbox::Settle;
use mail_store::{Store, StoreError, Write};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long a message waits when the server will not take mail from the account over the
/// protocol at all, before it is tried again: a day, as a refused credential's does.
pub const PROTOCOL_REFUSED_WAIT: Duration = Duration::from_secs(24 * 60 * 60);

/// Who files the copy of a message an account submits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SentCopy {
    /// The server does, and a sync reads it back.
    Server,
    /// This client does, in the local Sent: the account has no mailbox for it.
    Here,
    /// This client uploads it to the server's Sent mailbox at this path.
    Upload(String),
}

/// Who files the copy of a message `plan`'s account submits, given the path of the Sent mailbox
/// its server named, if it named one.
///
/// SMTP says only that a message was accepted (RFC 6409), so whether a Sent copy exists
/// afterwards depends on the pairing of servers, and each has one answer:
///
/// - Graph's `sendMail`, JMAP's `EmailSubmission` and a Gmail or Microsoft SMTP server file
///   it themselves, and a sync reads it back from Sent. Keeping one here too would list the
///   message twice.
/// - An IMAP account on any other SMTP server has a Sent mailbox and nobody filing into it,
///   so the client uploads the copy there (`APPEND`, RFC 3501 §6.3.11) when the server's
///   `SPECIAL-USE` listing names one (RFC 6154), or, with none, a folder at the top has a
///   name every client takes for Sent (`Sent`, `Sent Items`: `mail_proto`'s folder roles).
///   With neither, uploading to a guessed path is how a message lands somewhere nobody
///   looks, so the copy is kept here.
/// - A POP3 or local account has no Sent mailbox at all, whichever server sends for it, so
///   the copy is kept here: Graph's lands in a Sent Items a POP3 sync never reads.
pub fn sent_copy(plan: &AccountPlan, sent_folder: Option<String>) -> SentCopy {
    match (&plan.incoming, &plan.outgoing) {
        (_, Outgoing::Jmap | Outgoing::Nowhere) | (Incoming::Jmap { .. } | Incoming::Graph, _) => {
            SentCopy::Server
        }
        (Incoming::Pop3 { .. } | Incoming::Local, _) => SentCopy::Here,
        (Incoming::Imap(_), Outgoing::Graph) => SentCopy::Server,
        (Incoming::Imap(_), Outgoing::Smtp(Endpoint { host, .. })) => {
            if mail_domain::presets::files_sent_itself(host) {
                SentCopy::Server
            } else {
                match sent_folder {
                    Some(path) => SentCopy::Upload(path),
                    None => SentCopy::Here,
                }
            }
        }
    }
}

/// What an account sends through, as `plan` says, signed in with what `tokens` gives. `graph_me` is where Graph is
/// asked.
///
/// Every way of sending is named here, so one added to [`Outgoing`] that is not is an error to
/// compile, not a message posted to the wrong company.
pub(crate) fn through(
    plan: &AccountPlan,
    tokens: Arc<dyn TokenSource>,
    clock: Clock,
    graph_me: &str,
) -> Result<Arc<dyn Submit>, RuntimeError> {
    Ok(match &plan.outgoing {
        Outgoing::Nowhere => Arc::new(Unable("send from an account that has no server")),
        // Sent on the session that reads (`crate::runtime::JmapEngine`).
        Outgoing::Jmap => Arc::new(Unable("send through JMAP beside another server")),
        Outgoing::Graph => Arc::new(Client::new(tokens)?.at(graph_me)),
        Outgoing::Smtp(_) => Arc::new(Smtp::new(plan, tokens, clock)?),
    })
}

/// Sending, where there is nothing to send through: what was attempted.
struct Unable(&'static str);

impl Submit for Unable {
    fn submit<'a>(
        &'a self,
        _: Letter,
        _: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<RemoteRef>, Error>> {
        Box::pin(async { Err(NetError::Unsupported(self.0.to_owned()).into()) })
    }
}

/// The limit a server stated: `None` when it said nothing of one, `Some(None)` when it said there
/// is none. `SIZE` with zero states no limit (RFC 1870 §4).
pub(crate) fn stated(limit: &SizeLimit) -> Option<Option<u64>> {
    match limit {
        SizeLimit::Absent => None,
        SizeLimit::Limited(octets) if *octets > 0 => Some(Some(*octets)),
        SizeLimit::Limited(_) | SizeLimit::Unlimited => Some(None),
    }
}

/// Write down the largest message the submission server said it takes, for the composer to measure
/// the next message against. A server that said nothing of it, or was never heard, leaves what was
/// known. Only a measure: a store that cannot keep it costs the send nothing.
pub(crate) async fn keep_limit(store: &Store, account: &AccountId, limit: &SizeLimit) {
    let Some(octets) = stated(limit) else {
        return;
    };
    let kept = async {
        let mut write = store.write().await?;
        mail_store::account::put_send_limit(&mut write, account, octets).await?;
        write.commit().await?;
        Ok::<_, StoreError>(())
    }
    .await;
    kept.or_log("the submission server's size limit could not be kept");
}

/// A message a server has accepted, and where the copy of it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SentMail {
    pub how: SentCopy,
    /// The bytes the server was handed.
    pub bytes: Vec<u8>,
    pub rcpt_to: Vec<String>,
}

/// Keep `sent`, which went at `at`, as it says: here in Sent ([`crate::runtime::assemble::sent`]),
/// or queued as an upload into the server's Sent mailbox. Going offline leaves the upload queued
/// to be tried again; one the server refuses for good has the copy kept here instead, in the
/// transaction that gives the upload up ([`crate::runtime::pass::settle`]).
///
/// The copy names the blind recipients in a `Bcc` field (RFC 5322 §3.6.3): the transmitted bytes
/// never had one, and the sender's copy should. The stored message when kept here; `None` for an
/// upload, which a sync finds in Sent. The caller commits.
pub(crate) async fn keep_sent(
    write: &mut Write,
    account: &AccountId,
    sent: &SentMail,
    at: Timestamp,
) -> Result<Option<MessageId>, RuntimeError> {
    let copy = mail_domain::mime::with_blind(&sent.bytes, &sent.rcpt_to);
    match &sent.how {
        SentCopy::Server => Ok(None),
        SentCopy::Here => crate::runtime::assemble::sent(write, account.clone(), copy, at).await,
        SentCopy::Upload(path) => {
            let raw = mail_store::blob::put(write, &copy).await?;
            let entry = crate::write::enqueue(
                write,
                account,
                mail_domain::RemoteIntent::Append {
                    mailbox: MailboxRef {
                        account: account.clone(),
                        path: path.clone(),
                    },
                    flags: vec![SystemFlag::Seen],
                    date: Some(at),
                    raw,
                },
                // Nothing to undo: an upload changes nothing here until it has happened.
                &mail_domain::Patch {
                    id: mail_domain::ChangeId::generate(),
                    changes: Vec::new(),
                },
                None,
                at,
            )
            .await?;
            // Nothing is queued where there is nothing to ask of a server, which an upload always
            // has.
            if let Some(entry) = entry {
                mail_store::outbox::set_sent_copy(write, entry).await?;
            }
            Ok(None)
        }
    }
}

/// How an attempt ends that was handed over and never answered: the server may have the message.
pub(crate) fn unanswered() -> RuntimeError {
    mail_backends::Error::Unanswered.into()
}

/// Settle what a process that ended mid-send left, in every account, at `now`. It needs no server,
/// so it is done for a paused account too, and before anything is connected to.
///
/// An attempt begun and never written down as ended may have reached the server, and so may a
/// draft that says it is on its way with nothing queued to send it: each says so
/// ([`Retry::Unanswered`]) and is the person's to decide. An account whose turn is held is being
/// sent from at this moment, and is left alone.
pub async fn recover(store: &Store, now: Timestamp) -> Result<(), RuntimeError> {
    let accounts = {
        let mut read = store.read().await?;
        mail_store::outbox::accounts_sending(&mut read).await?
    };
    for account in accounts {
        let Some(_turn) = free_turn(store, &account) else {
            continue;
        };
        let begun = {
            let mut read = store.read().await?;
            mail_store::outbox::begun(&mut read, &account).await?
        };
        for id in begun {
            let how = Settle::Failed {
                reason: unanswered().to_string(),
                retry: Retry::Unanswered,
            };
            crate::runtime::pass::settle(store, &account, id, how, now).await?;
        }
        let mut write = store.write().await?;
        for draft in mail_store::draft::stranded(&mut write, &account).await? {
            let failed = SendState::Failed {
                reason: unanswered().to_string(),
                retry: Retry::Unanswered,
            };
            mail_store::draft::set_state(&mut write, draft, &failed, now).await?;
        }
        write.commit().await?;
    }
    Ok(())
}

/// What a submission about to be made finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Begun {
    /// It is to be sent, and its draft says it is on its way.
    Now,
    /// It was taken back.
    TakenBack,
    /// It was on its way before, and how that ended was never written down: mailo was stopped, or
    /// the store could not be written. The server may have it.
    Before,
}

/// Mark entry `id`, the submission of `draft`, as on its way, and the draft too where one is kept;
/// and say whether it is still to be made.
/// The caller holds the account's turn, so nobody else is sending it.
///
/// One write, so that a person who takes the message back does so before it, and nothing is sent,
/// or after it, and is told it is too late. A failure to write stops the send: an answer that
/// could not be written down either would have the message sent again.
pub async fn begin(
    store: &Store,
    id: OutboxId,
    draft: DraftId,
    now: Timestamp,
) -> Result<Begun, StoreError> {
    let mut write = store.write().await?;
    match mail_store::outbox::get(&mut write, id).await? {
        Some(entry) if entry.superseded => return Ok(Begun::TakenBack),
        Some(entry) if entry.begun => return Ok(Begun::Before),
        Some(_) => {}
        None => return Ok(Begun::TakenBack),
    }
    mail_store::outbox::set_begun(&mut write, id, true).await?;
    // A redirect or a receipt is queued under a draft that is not kept.
    if mail_store::draft::get(&mut write, draft).await?.is_some() {
        mail_store::draft::set_state(&mut write, draft, &SendState::Sending, now).await?;
    }
    write.commit().await?;
    Ok(Begun::Now)
}

/// Write down that entry `id`, begun, was stopped before the server had it, so that it goes again:
/// the row no longer begun and its draft queued, in one write.
pub async fn stopped(store: &Store, id: OutboxId, now: Timestamp) -> Result<(), StoreError> {
    let mut write = store.write().await?;
    mail_store::outbox::set_begun(&mut write, id, false).await?;
    if let Some(entry) = mail_store::outbox::get(&mut write, id).await?
        && let ProtoOp::Submit { draft, .. } = entry.op
        // A redirect or a receipt is queued under a draft that is not kept.
        && mail_store::draft::get(&mut write, draft).await?.is_some()
    {
        mail_store::draft::set_state(&mut write, draft, &SendState::Queued, now).await?;
    }
    write.commit().await?;
    Ok(())
}

/// Marks what `draft`, accepted by its server, answers or forwards: on the message here, and
/// queued for the server of the account that holds it, which may not be the one that sent. The
/// accounts something was queued for.
pub async fn mark_parent(
    store: &mail_store::Store,
    draft: DraftId,
    now: Timestamp,
) -> Result<Vec<AccountId>, RuntimeError> {
    let mut write = store.write().await?;
    let Some(draft) = mail_store::draft::get(&mut write, draft).await? else {
        return Ok(Vec::new());
    };
    let mut queued = Vec::new();
    let parents = [
        (draft.in_reply_to, ReplyMark::Replied),
        (draft.forward_of, ReplyMark::Forwarded),
    ];
    for (parent, mark) in parents {
        let Some(parent) = parent else { continue };
        // Deleted since the draft was written: there is nothing left to mark.
        let Some(held) = mail_store::message::get(&mut write, parent).await? else {
            continue;
        };
        let account = held.record.account;
        mail_store::message::set_reply_marks(&mut write, &[(parent, mark, Membership::In)]).await?;
        let intent = RemoteIntent::SetKeyword {
            messages: vec![parent],
            keyword: Keyword::of(mark),
            membership: mail_domain::Membership::In,
        };
        // A message that has been sent cannot be taken back, and nor can what it says.
        let nothing = Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        };
        let entry =
            crate::write::enqueue(&mut write, &account, intent, &nothing, None, now).await?;
        if entry.is_some() {
            queued.push(account);
        }
    }
    write.commit().await?;
    Ok(queued)
}

/// How a submission's failure settles its outbox row.
///
/// As the error says, except a server that refuses the protocol itself
/// ([`RuntimeError::RefusedFresh`]: SMTP AUTH switched off for the mailbox), which as `Fatal`
/// would drop the message. It is kept and waits ([`PROTOCOL_REFUSED_WAIT`]), saying why, like a
/// message whose credential was refused: the person may yet send it another way.
pub fn settles(error: &RuntimeError) -> Retry {
    match error {
        RuntimeError::RefusedFresh(_) => Retry::After(PROTOCOL_REFUSED_WAIT),
        _ => error.retry(),
    }
}

/// What a redirect says when the server will not send it, as Graph's refusal up front does.
pub const REDIRECT_REFUSED_FROM: &str = "the server will not send a message as someone who is not \
    on this account, and a redirect keeps its sender. Forward it instead";

/// Servers that refuse a message sent as another person's address say so as SMTP's enhanced
/// status 5.2.252 or 5.7.60 (Exchange Online), or JMAP's `forbiddenFrom` (RFC 8621 §7.5). Where
/// `resent` says the message was a redirect, that refusal is the redirect's, and the person is
/// told to forward it instead; anything else is as the server said.
pub fn redirect_refused(error: RuntimeError, resent: bool) -> RuntimeError {
    use mail_proto::{ProtoError, Refusal};
    let RuntimeError::Proto(ProtoError::Refused {
        kind: Refusal::Permanent,
        text,
    }) = &error
    else {
        return error;
    };
    let from_refused = ["5.2.252", "5.7.60", "forbiddenFrom"]
        .iter()
        .any(|marker| text.contains(marker));
    if resent && from_refused {
        return RuntimeError::Proto(ProtoError::Refused {
            kind: Refusal::Permanent,
            text: format!("{REDIRECT_REFUSED_FROM} ({text})"),
        });
    }
    error
}

/// Whether the account's pass hears of what `op`'s failure asks for (a sign-in, a wait): every
/// operation's but a submission's, which is the outbox row's alone.
///
/// A message refused for good, or refused the protocol for, is still said, as a note: the
/// person has to hear it somewhere. A note holds nothing and stops nothing.
pub fn tells_the_pass(op: &ProtoOp) -> bool {
    !matches!(op, ProtoOp::Submit { .. })
}

/// Whether the Graph token `plan` makes sure of before a pass is for sending alone, so that a
/// failure to get one is sending's: an account that reads over IMAP or POP3 and sends through
/// Graph. One that reads through Graph presents the same token to receive, and its failure is
/// the pass's.
pub fn sending_alone(plan: &AccountPlan) -> bool {
    plan.outgoing == Outgoing::Graph && plan.incoming != Incoming::Graph
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redirect_a_server_will_not_send_as_another_person_says_to_forward_it() {
        use mail_proto::{ProtoError, Refusal};
        let refused = |text: &str| {
            RuntimeError::Proto(ProtoError::Refused {
                kind: Refusal::Permanent,
                text: text.to_owned(),
            })
        };
        let said = |error: RuntimeError| match error {
            RuntimeError::Proto(ProtoError::Refused { text, .. }) => text,
            other => panic!("not a refusal: {other:?}"),
        };
        for server in [
            "550 5.7.60 SMTP; Client does not have permissions to send as this sender",
            "550 5.2.252 SendAsDenied",
            "submitting the message: forbiddenFrom",
        ] {
            let told = said(redirect_refused(refused(server), true));
            assert!(told.contains("Forward it instead"), "{told}");
            assert!(told.contains(server), "what the server said stays: {told}");
            // The same refusal of a message that is not a redirect is the server's own words.
            assert_eq!(said(redirect_refused(refused(server), false)), server);
        }
        assert_eq!(
            said(redirect_refused(refused("550 5.1.1 no such user"), true)),
            "550 5.1.1 no such user"
        );
    }

    #[tokio::test]
    async fn a_sent_copy_whose_upload_is_refused_for_good_is_kept_here_once() {
        use mail_domain::testing::{account, at};
        use mail_domain::{MailboxRole, Missed};
        use mail_store::outbox::Settled;
        let (_dir, store) = mail_store::testing::open().await;
        mail_store::testing::add(&store, &account(), "me@example.test").await;
        let sent = SentMail {
            how: SentCopy::Upload("Sent".to_owned()),
            bytes: b"From: me@example.test\r\nTo: bea@example.test\r\nSubject: Lunch\r\n\
                     Message-ID: <lunch@example.test>\r\n\r\nYes\r\n"
                .to_vec(),
            rcpt_to: vec!["bea@example.test".to_owned()],
        };
        let mut write = store.write().await.unwrap();
        keep_sent(&mut write, &account(), &sent, at(100))
            .await
            .unwrap();
        write.commit().await.unwrap();
        let queued = {
            let mut read = store.read().await.unwrap();
            mail_store::outbox::due(&mut read, &account(), at(100))
                .await
                .unwrap()
        };
        let [entry] = queued.as_slice() else {
            panic!("one upload: {queued:?}");
        };
        let refused = Settle::Failed {
            reason: "NO no such mailbox".to_owned(),
            retry: Retry::Fatal,
        };
        for _ in 0..2 {
            crate::runtime::pass::settle(&store, &account(), entry.id, refused.clone(), at(200))
                .await
                .unwrap();
        }
        assert_eq!(
            crate::runtime::pass::settle(&store, &account(), entry.id, refused, at(300))
                .await
                .unwrap(),
            Settled::Gone
        );

        let held = mail_store::testing::message_ids(&store, &account()).await;
        let [id] = held.as_slice() else {
            panic!("one copy: {held:?}");
        };
        let mut read = store.read().await.unwrap();
        let copy = crate::read::message(&mut read, *id).await.unwrap().unwrap();
        assert_eq!(copy.mailbox, MailboxRole::Sent);
        assert_eq!(copy.subject, "Lunch");
        let said = mail_store::not_done::list(&mut read).await.unwrap();
        let [one] = said.as_slice() else {
            panic!("one notice: {said:?}");
        };
        assert_eq!(
            (&one.kind, one.subject.as_deref()),
            (&Missed::SentCopy, Some("Lunch"))
        );
    }
}
