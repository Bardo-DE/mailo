//! Composition. Local-first: a draft is persisted before it is ever uploaded or sent, so an
//! offline draft is never lost.

use crate::blob_hash::BlobHash;
use crate::content::Address;
use crate::content_id::ContentId;
use crate::id::AccountId;
use crate::id::{DraftId, IdentityId, MessageId};
use crate::message::Message;
use crate::priority::Priority;
use crate::protect::{self, Mode};
use crate::receipt::{DeliveryReport, ReceiptRequest};
use crate::retry::Retry;
use jiff::Timestamp;
use mime::Mime;
use serde::{Deserialize, Serialize};

#[cfg(feature = "digest")]
mod fingerprint;
mod written;

/// A file the user attached, already read into the blob store.
///
/// A [`BlobHash`], never a path: reading the file is I/O and must happen in `mail_core::runtime`
/// *before* the pure domain op.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAttachment {
    pub name: String,
    #[serde(with = "crate::media_type")]
    pub mime: Mime,
    pub blob: BlobHash,
    /// The `Content-ID` of an image shown in the body (`<img src="cid:…">`), without angle
    /// brackets; `None` for a file on the message. Such a part goes out inline, in the HTML's
    /// `multipart/related`. Defaulted, and left out when absent, so drafts persisted before
    /// inline images still load and are written as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cid: Option<ContentId>,
}

/// The message a forward passes on, as it was written: it goes out under what the person writes,
/// and is not edited.
///
/// A copy of what is to be sent, in blobs of its own, so deleting the message it was taken from
/// does not empty the draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Original {
    /// Its header lines and words as `format=flowed` text: what the plain part says after the
    /// person's.
    pub text: String,
    /// Its header lines and HTML, a UTF-8 fragment. It goes out as it is, so whoever makes it
    /// sanitises it first.
    pub html: BlobHash,
    /// The pictures the HTML shows by `cid:`.
    pub pictures: Vec<PendingAttachment>,
}

/// Where a draft is in its lifecycle. Visible in the UI: "Sending…", "Failed — retry".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum SendState {
    Editing,
    Queued,
    /// Queued, and held in the outbox until `at`: a send the user asked to go later.
    ///
    /// Apart from [`SendState::Queued`] because what the user needs to see is different — not
    /// "on its way", but "leaving at nine tomorrow, and you can still take it back". The outbox
    /// entry carries the same instant as its `next_attempt`, which is what actually holds it;
    /// this is the record of it the draft can show.
    Scheduled {
        at: Timestamp,
    },
    Sending,
    Failed {
        reason: String,
        retry: Retry,
    },
    Sent {
        at: Timestamp,
        /// The stored copy, once it comes back from the Sent folder. `None` until then. On POP3,
        /// which has no Sent folder to read, the copy this client kept when it sent.
        message: Option<MessageId>,
    },
}

impl SendState {
    /// The one word for where a draft is in its sending, as the command line lists it and the
    /// window's rows do. A draft still being written is "draft": it is what the user calls it,
    /// and "editing" described what they were doing rather than what the thing was.
    pub fn word(&self) -> &'static str {
        match self {
            SendState::Editing => "draft",
            SendState::Queued => "queued",
            SendState::Scheduled { .. } => "scheduled",
            SendState::Sending => "sending",
            SendState::Failed { .. } => "failed",
            SendState::Sent { .. } => "sent",
        }
    }

    /// Whether the outbox still holds a submission of the draft: queued, held for later, on its
    /// way, or failed in any way but for good, which alone drops it. What leaves was sealed when
    /// it was queued, so such a draft is not written until the send is cancelled.
    pub fn in_outbox(&self) -> bool {
        match self {
            SendState::Queued | SendState::Scheduled { .. } | SendState::Sending => true,
            SendState::Failed { retry, .. } => !retry.gives_up(),
            SendState::Editing | SendState::Sent { .. } => false,
        }
    }

    /// A send that failed and needs the person: it is not tried again by itself
    /// ([`Retry::tries_again`]). A failure that is tried again is still waiting to leave.
    pub fn not_sent(&self) -> bool {
        matches!(self, SendState::Failed { retry, .. } if !retry.tries_again())
    }
}

/// How a reply that has not left stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyStands {
    /// Its send failed and needs the person ([`SendState::not_sent`]).
    Failed,
    /// Still being written.
    Written,
    /// On its way: queued, being sent, or failed and to be tried again.
    Leaving,
    /// Held to leave at `at`.
    Scheduled { at: Timestamp },
}

impl ReplyStands {
    /// How a reply in `state` stands; `None` once it is sent.
    pub fn of(state: &SendState) -> Option<ReplyStands> {
        match state {
            SendState::Editing => Some(ReplyStands::Written),
            SendState::Queued | SendState::Sending => Some(ReplyStands::Leaving),
            SendState::Scheduled { at } => Some(ReplyStands::Scheduled { at: *at }),
            SendState::Failed { .. } if state.not_sent() => Some(ReplyStands::Failed),
            SendState::Failed { .. } => Some(ReplyStands::Leaving),
            SendState::Sent { .. } => None,
        }
    }

    /// Of two replies to one conversation, the one that says more: the failed, then the one
    /// being written, then the one on its way, then the one held, the soonest first.
    pub fn foremost(self, other: ReplyStands) -> ReplyStands {
        let rank = |stands: ReplyStands| match stands {
            ReplyStands::Failed => 3,
            ReplyStands::Written => 2,
            ReplyStands::Leaving => 1,
            ReplyStands::Scheduled { .. } => 0,
        };
        match (self, other) {
            (ReplyStands::Scheduled { at }, ReplyStands::Scheduled { at: other }) => {
                ReplyStands::Scheduled { at: at.min(other) }
            }
            _ if rank(other) > rank(self) => other,
            _ => self,
        }
    }
}

#[cfg(test)]
mod reply_tests {
    use super::*;

    fn at(seconds: i64) -> Timestamp {
        Timestamp::from_second(seconds).unwrap()
    }

    fn failed(retry: Retry) -> SendState {
        SendState::Failed {
            reason: "refused".to_owned(),
            retry,
        }
    }

    #[test]
    fn a_reply_stands_by_its_state_until_it_is_sent() {
        let later = Retry::After(std::time::Duration::from_secs(5));
        let cases = [
            (SendState::Editing, Some(ReplyStands::Written)),
            (SendState::Queued, Some(ReplyStands::Leaving)),
            (SendState::Sending, Some(ReplyStands::Leaving)),
            (
                SendState::Scheduled { at: at(9) },
                Some(ReplyStands::Scheduled { at: at(9) }),
            ),
            (failed(Retry::Now), Some(ReplyStands::Leaving)),
            (failed(later), Some(ReplyStands::Leaving)),
            (failed(Retry::NeedsReauth), Some(ReplyStands::Failed)),
            (failed(Retry::NeedsGrant), Some(ReplyStands::Failed)),
            (failed(Retry::Fatal), Some(ReplyStands::Failed)),
            (failed(Retry::Unanswered), Some(ReplyStands::Failed)),
            (
                SendState::Sent {
                    at: at(1),
                    message: None,
                },
                None,
            ),
        ];
        for (state, want) in cases {
            assert_eq!(ReplyStands::of(&state), want, "{state:?}");
        }
    }

    #[test]
    fn the_reply_needing_the_person_most_wins() {
        use ReplyStands::{Failed, Leaving, Scheduled, Written};
        let soon = Scheduled { at: at(1) };
        let late = Scheduled { at: at(2) };
        let cases = [
            (Failed, Written, Failed),
            (Failed, Leaving, Failed),
            (Failed, soon, Failed),
            (Written, Leaving, Written),
            (Written, soon, Written),
            (Leaving, soon, Leaving),
            (soon, late, soon),
            (Written, Written, Written),
        ];
        for (one, other, want) in cases {
            assert_eq!(one.foremost(other), want, "{one:?}, {other:?}");
            assert_eq!(other.foremost(one), want, "{other:?}, {one:?}");
        }
    }
}

/// A message being composed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Draft {
    pub id: DraftId,
    pub account: AccountId,
    pub identity: IdentityId,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    /// Set when this is a reply, so `In-Reply-To` and `References` can be built correctly.
    pub in_reply_to: Option<MessageId>,
    pub forward_of: Option<MessageId>,
    pub text: String,
    pub html: Option<String>,
    pub attachments: Vec<PendingAttachment>,
    /// The message passed on as it was, under [`Draft::text`] and [`Draft::html`]. Defaulted, and
    /// left out when absent, so drafts persisted without one load and are written as they were.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<Original>,
    /// Whether the message asks for a read receipt. Defaulted so drafts persisted before
    /// receipts existed still load.
    #[serde(default)]
    pub receipt: ReceiptRequest,
    /// Whether the message is signed, encrypted, or both, when it is sent. Defaulted so drafts
    /// persisted before OpenPGP existed still load, as plain.
    #[serde(default, with = "protect::asked")]
    pub openpgp: Option<Mode>,
    /// Whether S/MIME signs it, encrypts it, or both, when it is sent. Defaulted so drafts
    /// persisted before S/MIME existed still load, as plain. Never asked together with
    /// `openpgp`: sending refuses a draft that asks both.
    #[serde(default, with = "protect::asked")]
    pub smime: Option<Mode>,
    /// How urgent the message says it is (`X-Priority` and `Importance`). Defaulted so drafts
    /// persisted before priorities existed still load, as Normal, which writes neither header.
    #[serde(default)]
    pub priority: Priority,
    /// Whether the submission asks the servers to report its delivery (RFC 3461). Defaulted so
    /// drafts persisted before delivery reports existed still load, asking for none.
    #[serde(default)]
    pub delivery: DeliveryReport,
    /// Whether a rule made it, not a person: it goes out with `Auto-Submitted: auto-replied`
    /// (RFC 3834), so another machine's rule knows not to answer it. Defaulted so drafts
    /// persisted before rules sent mail load as a person's.
    #[serde(default)]
    pub automatic: bool,
    pub state: SendState,
    pub updated: Timestamp,
}

/// Who a reply goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyScope {
    /// The sender alone, honouring `Reply-To`.
    Sender,
    /// Everyone on the original except our own identity.
    All,
}

impl Draft {
    /// [`Draft::text`] with the text of the message it passes on under it, a blank line between:
    /// all the draft says in plain text, and the text it is sent with.
    pub fn text_with_original(&self) -> String {
        match &self.original {
            None => self.text.clone(),
            Some(original) => match self.text.trim_end() {
                "" => original.text.clone(),
                written => format!("{written}\r\n\r\n{}", original.text),
            },
        }
    }

    /// Every blob the draft keeps: its attachments', and its [`Original`]'s.
    pub fn blobs(&self) -> impl Iterator<Item = BlobHash> + '_ {
        let original = self.original.iter().flat_map(|original| {
            std::iter::once(original.html)
                .chain(original.pictures.iter().map(|picture| picture.blob))
        });
        self.attachments
            .iter()
            .map(|file| file.blob)
            .chain(original)
    }

    /// A reply to `msg`.
    ///
    /// Sets `in_reply_to` and inherits `References`, so the reply threads correctly for the
    /// recipient as well as for us.
    ///
    /// `Reply-To` wins over `From` when the sender set one (RFC 5322 §3.6.2), which is what
    /// routes a list reply to the list rather than to whoever happened to post.
    ///
    /// A message the person sent themselves, its `From` one of `own`, `identity` among them, is
    /// answered to the people it went to: its `To`, and under [`ReplyScope::All`] its `Cc`. One
    /// sent to nobody else is answered to its `Reply-To` when that is someone else, else to its
    /// `To` as it is, which is the person.
    ///
    /// The person's own addresses are otherwise left off both.
    ///
    /// `text` is left empty: no quoted original. Quoting is a *rendering* decision — the
    /// `>`-prefix depth, the attribution line's wording and locale, whether to quote the
    /// HTML part at all — and doing it here would bake one answer into persisted draft rows
    /// that the composer could never revisit.
    pub fn reply_to(
        msg: &Message,
        identity: &crate::account::Identity,
        own: &[crate::account::Identity],
        scope: ReplyScope,
        now: Timestamp,
    ) -> Draft {
        let sent_by_us = msg.from.as_ref().is_some_and(|from| {
            std::iter::once(identity)
                .chain(own)
                .any(|mine| same_mailbox(from, &mine.from))
        });
        // `Reply-To` when present, else `From`. Under `ReplyScope::All` the original sender
        // is kept as well, so a list reply still reaches the person who wrote it.
        // A message with no sender and no `Reply-To` has nobody to answer: `to` starts empty.
        let mut to: Vec<Address> = if sent_by_us {
            msg.to.clone()
        } else if msg.reply_to.is_empty() {
            msg.from.iter().cloned().collect()
        } else {
            msg.reply_to.clone()
        };
        let mut cc = Vec::new();
        if scope == ReplyScope::All {
            // The original recipients join `to`; the original `Cc` stays `Cc`, which is what
            // every other client does and what the recipients expect to see.
            if !sent_by_us {
                to.extend(msg.from.iter().cloned());
                to.extend(msg.to.iter().cloned());
            }
            cc.extend(msg.cc.iter().cloned());
        }
        // `Bcc` is never carried over: the original's blind recipients were blind for a
        // reason, and on a received message the field is our own address anyway.
        dedup_addresses(&mut to, identity, own);
        dedup_addresses(&mut cc, identity, own);
        if sent_by_us && to.is_empty() && cc.is_empty() {
            // Nobody else was written to. A form on the person's own site writes as them, to them,
            // and names who filled it in as the one to answer.
            to.extend(msg.reply_to.iter().cloned());
            dedup_addresses(&mut to, identity, own);
        }
        if sent_by_us && to.is_empty() {
            // The person wrote to themselves.
            for addr in &msg.to {
                if !to.iter().any(|kept| same_mailbox(kept, addr)) {
                    to.push(addr.clone());
                }
            }
        }
        cc.retain(|addr| !to.iter().any(|kept| same_mailbox(kept, addr)));

        Draft {
            id: DraftId::generate(),
            account: identity.account.clone(),
            identity: identity.id,
            to,
            cc,
            bcc: Vec::new(),
            subject: prefixed(&msg.subject, "Re: ", &["re:"]),
            in_reply_to: Some(msg.id),
            forward_of: None,
            text: String::new(),
            html: None,
            attachments: Vec::new(),
            original: None,
            receipt: ReceiptRequest::Unrequested,
            openpgp: None,
            smime: None,
            priority: Priority::Normal,
            delivery: DeliveryReport::Unrequested,
            automatic: false,
            state: SendState::Editing,
            updated: now,
        }
    }

    /// A forward of `msg`, with no recipients filled in.
    ///
    /// `text` is left empty for the same reason as [`Draft::reply_to`]: the forwarded
    /// original is composed at render time, not frozen into the row. `attachments` is empty
    /// too: which of the original's parts are held, and fit, is the store's to say.
    pub fn forward_of(msg: &Message, identity: &crate::account::Identity, now: Timestamp) -> Draft {
        Draft {
            id: DraftId::generate(),
            account: identity.account.clone(),
            identity: identity.id,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            // `Fw:` counts as an existing forward prefix: Outlook writes it and stacking
            // `Fwd: Fw:` on top reads as noise.
            subject: prefixed(&msg.subject, "Fwd: ", &["fwd:", "fw:"]),
            in_reply_to: None,
            forward_of: Some(msg.id),
            text: String::new(),
            html: None,
            attachments: Vec::new(),
            original: None,
            receipt: ReceiptRequest::Unrequested,
            openpgp: None,
            smime: None,
            priority: Priority::Normal,
            delivery: DeliveryReport::Unrequested,
            automatic: false,
            state: SendState::Editing,
            updated: now,
        }
    }

    /// A message that answers nothing.
    ///
    /// Everything empty but the identity it leaves from. A new message has no original to take
    /// recipients, a subject or a thread from, and there is no answer to any of them that is
    /// not a guess the sender would have to notice and undo.
    ///
    /// `in_reply_to` and `forward_of` are both `None`, which is the whole difference: this is
    /// the one draft that starts a conversation instead of joining one, so `mail_domain::mime` writes
    /// neither `In-Reply-To` nor `References` and the recipient's client threads it as new.
    pub fn blank(identity: &crate::account::Identity, now: Timestamp) -> Draft {
        Draft {
            id: DraftId::generate(),
            account: identity.account.clone(),
            identity: identity.id,
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            in_reply_to: None,
            forward_of: None,
            text: String::new(),
            html: None,
            attachments: Vec::new(),
            original: None,
            receipt: ReceiptRequest::Unrequested,
            openpgp: None,
            smime: None,
            priority: Priority::Normal,
            delivery: DeliveryReport::Unrequested,
            automatic: false,
            state: SendState::Editing,
            updated: now,
        }
    }
}

/// `subject` with `prefix` prepended, unless it already carries one of `existing`.
///
/// Comparison is ASCII case-insensitive and ignores leading whitespace, so `"RE: hi"`,
/// `"re:hi"` and `"  Re: hi"` all count as already-prefixed and nothing stacks. Only the
/// English prefixes are recognised: a localised `"AW:"` or `"Re :"` gains a `"Re: "`, which
/// is ugly but never loses information, and matching every locale's prefix list is how a
/// subject that merely *starts* with a word gets silently truncated.
fn prefixed(subject: &str, prefix: &str, existing: &[&str]) -> String {
    let head = subject.trim_start();
    // Compared as bytes, never as a `&str` slice: `head[..p.len()]` panics on a subject whose
    // third byte lands inside a multi-byte character, and subjects are attacker-supplied.
    let head = head.as_bytes();
    if existing
        .iter()
        .any(|p| head.len() >= p.len() && head[..p.len()].eq_ignore_ascii_case(p.as_bytes()))
    {
        subject.to_owned()
    } else {
        format!("{prefix}{subject}")
    }
}

/// Whether two addresses are the same mailbox. The display name is ignored and the email is
/// compared ASCII case-insensitively — the domain is case-insensitive by RFC 5321 and, while
/// the local part is not, no mail system in practice treats `A@x` and `a@x` as two people.
fn same_mailbox(a: &Address, b: &Address) -> bool {
    a.email == b.email
}

/// Drop our own addresses and any repeats, keeping the first occurrence of each mailbox.
///
/// "Our own" is `identity`'s `from` *and* its `reply_to`: if replies to us are directed to
/// an alias, that alias is us too, and a reply-all that includes it mails ourselves. The `from`
/// of each of `own`, the account's other identities, is us as well.
fn dedup_addresses(
    addresses: &mut Vec<Address>,
    identity: &crate::account::Identity,
    own: &[crate::account::Identity],
) {
    let mut kept: Vec<Address> = Vec::with_capacity(addresses.len());
    for addr in addresses.drain(..) {
        let ours = same_mailbox(&addr, &identity.from)
            || identity
                .reply_to
                .as_ref()
                .is_some_and(|reply_to| same_mailbox(&addr, reply_to))
            || own.iter().any(|mine| same_mailbox(&addr, &mine.from));
        if ours || kept.iter().any(|k| same_mailbox(k, &addr)) {
            continue;
        }
        kept.push(addr);
    }
    *addresses = kept;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_hash::BlobHash;
    use crate::content::Body;
    use crate::id::ThreadId;
    use crate::id::new_account_id;
    use crate::message::MessageKey;
    use crate::state::{MailboxRole, ReadState, Star};
    use crate::testing::identity;

    fn at() -> Timestamp {
        "2026-03-01T12:00:00Z"
            .parse::<Timestamp>()
            .expect("literal is valid RFC 3339")
    }

    fn addr(email: &str) -> Address {
        Address {
            name: None,
            email: email.parse().unwrap(),
        }
    }

    fn message(subject: &str) -> Message {
        Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: new_account_id(),
            key: MessageKey::Rfc(crate::RfcMessageId::parse("original@example.test").unwrap()),
            date: at(),
            from: Some(addr("sender@example.test")),
            reply_to: Vec::new(),
            to: vec![addr("me@example.test"), addr("other@example.test")],
            cc: vec![addr("cc@example.test")],
            bcc: vec![addr("bcc@example.test")],
            subject: subject.to_owned(),
            in_reply_to: None,
            references: Vec::new(),
            rfc_message_id: crate::RfcMessageId::parse("original@example.test"),
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: crate::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: Vec::new(),
            body: Body::Present {
                text: Some("hello".to_owned()),
                raw: BlobHash::of(b"raw message"),
            },
            attachments: Vec::new(),
        }
    }

    #[test]
    fn the_outbox_holds_a_send_until_it_leaves_or_fails_for_good() {
        let failed = |retry| SendState::Failed {
            reason: "no".to_owned(),
            retry,
        };
        let cases = [
            (SendState::Editing, false),
            (SendState::Queued, true),
            (SendState::Sending, true),
            (failed(Retry::Now), true),
            (
                failed(Retry::After(std::time::Duration::from_secs(5))),
                true,
            ),
            (failed(Retry::NeedsReauth), true),
            (failed(Retry::NeedsGrant), true),
            (failed(Retry::Fatal), false),
            (failed(Retry::Unanswered), false),
        ];
        for (state, want) in cases {
            assert_eq!(state.in_outbox(), want, "{state:?}");
        }
    }

    #[test]
    fn reply_goes_to_reply_to_when_the_sender_set_one() {
        // The mailing-list case: List-Post redirects replies away from the individual who
        // happened to post, so replying to `from` here would be wrong.
        let mut msg = message("Lunch");
        msg.reply_to = vec![addr("list@example.test")];
        let me = identity();

        let sender = Draft::reply_to(&msg, &me, &[], ReplyScope::Sender, at());
        assert_eq!(
            sender.to,
            vec![addr("list@example.test")],
            "Reply-To wins over From (RFC 5322 3.6.2)"
        );

        // Reply-all still reaches the person who actually wrote it.
        let all = Draft::reply_to(&msg, &me, &[], ReplyScope::All, at());
        assert!(all.to.iter().any(|a| a.email == "list@example.test"));
        assert!(
            all.to.iter().any(|a| a.email == "sender@example.test"),
            "reply-all must keep the original author, not only the list"
        );
    }

    #[test]
    fn a_reply_to_a_message_with_no_sender_has_nobody_to_write_to() {
        let mut msg = message("Lunch");
        msg.from = None;
        let draft = Draft::reply_to(&msg, &identity(), &[], ReplyScope::Sender, at());
        assert!(draft.to.is_empty());
        let all = Draft::reply_to(&msg, &identity(), &[], ReplyScope::All, at());
        assert_eq!(all.to, vec![addr("other@example.test")]);
    }

    #[test]
    fn reply_to_sender_only() {
        let msg = message("Lunch");
        let me = identity();
        let draft = Draft::reply_to(&msg, &me, &[], ReplyScope::Sender, at());
        assert_eq!(draft.to, vec![addr("sender@example.test")]);
        assert!(draft.cc.is_empty());
        assert!(draft.bcc.is_empty());
        assert_eq!(draft.subject, "Re: Lunch");
        assert_eq!(draft.in_reply_to, Some(msg.id));
        assert_eq!(draft.forward_of, None);
        assert_eq!(draft.state, SendState::Editing);
        assert_eq!(draft.updated, at());
        assert_eq!(draft.identity, me.id);
        assert_eq!(draft.account, me.account);
        assert!(draft.text.is_empty());
    }

    #[test]
    fn reply_all_drops_us_and_bcc() {
        let msg = message("Lunch");
        let me = identity();
        let draft = Draft::reply_to(&msg, &me, &[], ReplyScope::All, at());
        assert_eq!(
            draft.to,
            vec![addr("sender@example.test"), addr("other@example.test")]
        );
        assert_eq!(draft.cc, vec![addr("cc@example.test")]);
        assert!(draft.bcc.is_empty());
    }

    #[test]
    fn reply_all_drops_our_alias_and_repeats() {
        let mut msg = message("Lunch");
        msg.to = vec![
            addr("ME@Example.TEST"),
            addr("alias@example.test"),
            addr("other@example.test"),
        ];
        msg.cc = vec![addr("OTHER@example.test"), addr("cc@example.test")];
        let mut me = identity();
        me.reply_to = Some(addr("alias@example.test"));
        let draft = Draft::reply_to(&msg, &me, &[], ReplyScope::All, at());
        assert_eq!(
            draft.to,
            vec![addr("sender@example.test"), addr("other@example.test")]
        );
        // `other` is already in `to`, so it is not repeated in `cc`.
        assert_eq!(draft.cc, vec![addr("cc@example.test")]);
    }

    #[test]
    fn a_reply_to_ones_own_message_goes_to_whom_it_went() {
        use ReplyScope::{All, Sender};
        let me = identity();
        let mut alias = identity();
        alias.from = addr("alias@example.test");
        let own = [me.clone(), alias];
        // (From, To, Cc, Reply-To, scope, the reply's To, its Cc)
        type Case = (
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            &'static [&'static str],
            ReplyScope,
            &'static [&'static str],
            &'static [&'static str],
        );
        let cases: &[Case] = &[
            (
                "me@example.test",
                &["bea@example.test"],
                &["cy@example.test"],
                &[],
                Sender,
                &["bea@example.test"],
                &[],
            ),
            (
                "me@example.test",
                &["bea@example.test", "me@example.test"],
                &["cy@example.test", "alias@example.test"],
                &[],
                All,
                &["bea@example.test"],
                &["cy@example.test"],
            ),
            // Sent from an alias, which is the person as much as the address answered from.
            (
                "ALIAS@example.test",
                &["bea@example.test"],
                &[],
                &["list@example.test"],
                Sender,
                &["bea@example.test"],
                &[],
            ),
            // A form on the person's own site, filled in by someone else.
            (
                "me@example.test",
                &["me@example.test"],
                &[],
                &["customer@example.test"],
                Sender,
                &["customer@example.test"],
                &[],
            ),
            // Only to oneself.
            (
                "me@example.test",
                &["me@example.test"],
                &[],
                &[],
                Sender,
                &["me@example.test"],
                &[],
            ),
            (
                "me@example.test",
                &["alias@example.test"],
                &[],
                &[],
                All,
                &["alias@example.test"],
                &[],
            ),
            // Blind recipients alone: nobody is named, and nobody is guessed.
            ("me@example.test", &[], &[], &[], All, &[], &[]),
        ];
        let list = |emails: &[&str]| emails.iter().map(|e| addr(e)).collect::<Vec<_>>();
        for (from, to, cc, reply_to, scope, want_to, want_cc) in cases {
            let mut msg = message("Lunch");
            msg.from = Some(addr(from));
            msg.to = list(to);
            msg.cc = list(cc);
            msg.reply_to = list(reply_to);
            let draft = Draft::reply_to(&msg, &me, &own, *scope, at());
            let what = format!("{from} to {to:?} cc {cc:?}, {scope:?}");
            assert_eq!(draft.to, list(want_to), "{what}");
            assert_eq!(draft.cc, list(want_cc), "{what}");
        }
    }

    #[test]
    fn subject_prefixes_do_not_stack() {
        const CASES: &[(&str, &str, &str)] = &[
            ("Lunch", "Re: Lunch", "Fwd: Lunch"),
            ("Re: Lunch", "Re: Lunch", "Fwd: Re: Lunch"),
            ("RE: Lunch", "RE: Lunch", "Fwd: RE: Lunch"),
            ("re:Lunch", "re:Lunch", "Fwd: re:Lunch"),
            ("  Re: Lunch", "  Re: Lunch", "Fwd:   Re: Lunch"),
            ("Fwd: Lunch", "Re: Fwd: Lunch", "Fwd: Lunch"),
            ("FW: Lunch", "Re: FW: Lunch", "FW: Lunch"),
            ("Reunion", "Re: Reunion", "Fwd: Reunion"),
            ("", "Re: ", "Fwd: "),
        ];
        let me = identity();
        for (subject, reply, forward) in CASES {
            let msg = message(subject);
            assert_eq!(
                Draft::reply_to(&msg, &me, &[], ReplyScope::Sender, at()).subject,
                *reply,
                "reply to {subject:?}"
            );
            assert_eq!(
                Draft::forward_of(&msg, &me, at()).subject,
                *forward,
                "forward of {subject:?}"
            );
        }
    }

    #[test]
    fn forward_has_no_recipients() {
        let msg = message("Lunch");
        let me = identity();
        let draft = Draft::forward_of(&msg, &me, at());
        assert!(draft.to.is_empty());
        assert!(draft.cc.is_empty());
        assert!(draft.bcc.is_empty());
        assert_eq!(draft.in_reply_to, None);
        assert_eq!(draft.forward_of, Some(msg.id));
        assert_eq!(draft.state, SendState::Editing);
        assert!(draft.attachments.is_empty());
    }
}
