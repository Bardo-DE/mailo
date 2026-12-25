//! Read receipts: message disposition notifications (RFC 8098, which replaced RFC 3798).
//!
//! Three separate facts, kept as three types because they belong to three different objects:
//! whether a draft *asks* for one ([`ReceiptRequest`], on the draft), what this client did about
//! a message that asked ([`ReceiptAnswer`], recorded per message so it is asked once), and the
//! server-side keyword that tells every other client the same thing ([`Keyword::MdnSent`]).
//!
//! Nothing here sends anything. RFC 8098 §2.1 is explicit that a receipt must not go out
//! without the user's say-so, and the only path that builds one is a command the user runs.

use crate::state::ReplyMark;
use serde::{Deserialize, Serialize};

/// Whether a draft asks its recipients to confirm they have displayed it.
///
/// Written as `Disposition-Notification-To` naming the sender. Most recipients' clients will
/// ask their user first, and many never answer: a receipt that arrives is evidence, one that
/// does not is evidence of nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptRequest {
    /// The default, and what every draft stored before receipts existed deserializes as.
    #[default]
    Unrequested,
    Requested,
}

/// What the user did when a message asked for a receipt.
///
/// Either answer settles it: RFC 3503 sets `$MDNSent` for a receipt sent *and* for one the
/// user declined, because in both cases the question has been put and must not be put again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptAnswer {
    Sent,
    Declined,
}

/// An IMAP keyword this client sets on a message. Closed: a keyword is a flag other clients
/// read, and one this client invents on the fly is noise in every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keyword {
    /// RFC 3503 `$MDNSent`: a receipt for this message was sent or declined.
    MdnSent,
    /// The message has been replied to: IMAP's system flag `\Answered`, JMAP's `$answered`.
    Answered,
    /// The message has been forwarded: `$Forwarded` (RFC 9051 §2.3.2), JMAP's `$forwarded`.
    Forwarded,
    /// `$Phishing`: the message was reported as an attempt to deceive (RFC 9051 §2.3.2,
    /// RFC 8621 §4.1.1).
    Phishing,
}

impl Keyword {
    /// The reply mark this keyword says a message has.
    pub const fn mark(self) -> Option<ReplyMark> {
        match self {
            Keyword::MdnSent | Keyword::Phishing => None,
            Keyword::Answered => Some(ReplyMark::Replied),
            Keyword::Forwarded => Some(ReplyMark::Forwarded),
        }
    }

    /// The keyword that says a message has `mark`.
    pub const fn of(mark: ReplyMark) -> Keyword {
        match mark {
            ReplyMark::Replied => Keyword::Answered,
            ReplyMark::Forwarded => Keyword::Forwarded,
        }
    }
}

/// Whether a draft asks the servers that carry it to report its delivery: a delivery status
/// notification (RFC 3461), as `NOTIFY=SUCCESS,FAILURE` on each `RCPT TO`.
///
/// Apart from [`ReceiptRequest`] because it is answered by different machines about a different
/// event: a read receipt comes from the recipient's client when a person opens the message, and
/// may never come; a delivery report comes from the receiving server when the message reaches the
/// mailbox, whatever anyone does with it. Only a request: a submission server that does not offer
/// `DSN` is sent the message without it, and nothing is said.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryReport {
    /// The default, and what every draft and outbox row stored before reports existed
    /// deserializes as. The envelope carries no DSN parameters, and the server's own default
    /// stands: a bounce on failure.
    #[default]
    Unrequested,
    Requested,
}
