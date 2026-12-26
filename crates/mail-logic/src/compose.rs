//! What composing decides with no store: how large a message is against what its server takes, what
//! a reply answers and quotes, how a stored draft opens as a document, what a file is called by its
//! name. Keeping a draft, queueing a send and reading the account it leaves from are `mail-core`'s.

pub mod addresses;
pub mod doc;
pub mod weight;

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{DraftId, ReplyScope};

/// Where a message puts the address it leaves from, for a copy to come back to its sender.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Myself {
    Cc,
    Bcc,
}

/// What the person chose about the messages they start, which every way of starting one is given.
///
/// There is no default: a caller has read the person's settings, or says that what it starts is
/// nobody's ([`Writing::PLAIN`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Writing {
    /// The address a new message leaves from when nothing about it says; `None` for no choice.
    pub from: Option<String>,
    /// Whether, and where, a message starts with the address it leaves from.
    pub copy_myself: Option<Myself>,
    /// Where a reply's signature goes.
    pub signature: crate::signature::Placement,
}

impl Writing {
    /// A message a program starts, by a rule say: no choice of the person's applies.
    pub const PLAIN: Writing = Writing {
        from: None,
        copy_myself: None,
        signature: crate::signature::Placement::BelowQuote,
    };
}

/// The most a single message may carry, before base64 expands it.
///
/// Encoding inflates by four bytes for every three, so this is about 27 MiB on the wire, which
/// is over the 25 MB Gmail and most of the rest refuse at. The check is here rather than at send
/// because the answer has to arrive while the file is being attached: a refusal at Send is one
/// that comes after the message is written, and there is nothing useful to do with it then.
pub const ATTACHMENT_BUDGET: u64 = 20 * 1024 * 1024;

/// What to call the content of a file, from its name.
///
/// `mime_guess`'s table and `application/octet-stream` for everything else, rather than a
/// dependency that sniffs content. The receiving client re-sniffs anyway, the honest fallback is
/// never wrong — it says "bytes", which they are — and a `Mime` is a well-formed media type by
/// construction, so a wrong guess here cannot forge a header. A saved message (`.eml`) is `message/rfc822`, which the recipient's client shows as the message
/// it is and `mail_domain::mime::build` sends under an encoding RFC 2046 allows.
pub fn media_type_of(name: &str) -> mime::Mime {
    mime_guess::from_path(name).first_or_octet_stream()
}

/// Whether a file named `name` is a picture the body can show (`attach_inline` takes it): by
/// its name, as everything here that types a file does.
pub fn shows_inline(name: &str) -> bool {
    mail_domain::embeddable(&media_type_of(name)).is_some()
}

/// When a queued message may leave the outbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaves {
    /// As soon as a pass drains the outbox.
    Now,
    /// Not before this instant. The draft shows [`SendState::Scheduled`] until it goes.
    At(Timestamp),
}

/// The media type an attached message goes as.
pub const ENCLOSED: &str = "message/rfc822";

/// Whom an answer goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// A reply to the sender, or to everyone, as [`Draft::reply_to`] addresses it.
    Scope(ReplyScope),
    /// A reply to the list the message came through, at the address its `List-Post` names
    /// (RFC 2369 §3.4), and to nobody else: the person who wrote to the list reads it there.
    List,
}

/// What an answer quotes beneath its attribution line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Quote<'a> {
    /// The original's whole text part.
    Whole,
    /// Only this, the text the person had selected in the original when they asked to reply.
    /// Blank is [`Quote::Whole`]: a selection of nothing but space is a click, not a choice.
    Selection(&'a str),
}

/// A redirect that is queued: whom it goes to, and what it takes to withdraw it
/// ([`withdraw_redirect`]) while its grace period runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirected {
    /// The addresses of the envelope, blind ones too.
    pub to: Vec<String>,
    pub account: AccountId,
    /// The id its outbox entry is keyed by. No draft has it.
    pub draft: DraftId,
    /// When it was redirected.
    pub at: Timestamp,
}

/// What a message's body was written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// It has an HTML part: formatting, with or without a plain copy beside it.
    Rich,
    /// Plain text alone.
    Plain,
}
