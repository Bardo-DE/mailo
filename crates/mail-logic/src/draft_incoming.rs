//! A draft copy's bytes as a draft that can be written in here, or why it cannot.
//!
//! It errs towards refusing: a draft opened here is put back over the copy it came from, so
//! whatever it does not hold is gone from the server.

mod html;

#[cfg(test)]
mod tests;

pub use html::HtmlLoss;

use jiff::Timestamp;
use mail_domain::mime::{
    Delsp, Flowed, MimeError, Parsed, ParsedPart, Unheld, draft_headers, parse, unflow,
};
use mail_domain::{
    Address, BlobHash, ContentId, Draft, Identity, IdentityId, Inline, IsDefault, Message,
    ReceiptRequest, RfcMessageId,
};
use mime::Mime;

use crate::compose::doc::doc_of;
use crate::editor::{plain_to_flowed, to_flowed};

/// A file of the copy, for the caller to put in the blob store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingFile {
    pub name: String,
    pub mime: Mime,
    pub bytes: Vec<u8>,
    /// Set for an image the HTML shows.
    pub cid: Option<ContentId>,
}

/// A copy read into what a draft stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    /// Being written, with no attachments ([`Incoming::files`] are those) and answering and
    /// forwarding nothing until [`Incoming::answering`] and [`Incoming::forwarding`] say what.
    pub draft: Draft,
    pub files: Vec<IncomingFile>,
    pub message_id: Option<RfcMessageId>,
    /// The message the copy answers, for the caller to look up.
    pub in_reply_to: Option<RfcMessageId>,
    /// Oldest first.
    pub references: Vec<RfcMessageId>,
    /// The message the copy forwards, for the caller to look up.
    pub forward_of: Option<RfcMessageId>,
    /// The order the files were in, by their hashes, for [`Incoming::reorder`].
    pub order: Vec<BlobHash>,
}

/// Why a copy is left on the server.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error(transparent)]
    Unreadable(#[from] MimeError),
    /// Its parts, addresses or protection.
    #[error(transparent)]
    Unheld(#[from] Unheld),
    #[error("only part of the message was read")]
    Incomplete,
    #[error("the message is from none of the account's addresses")]
    NoIdentity,
    #[error("replies are asked for at an address a draft cannot hold")]
    ReplyTo,
    #[error("a read receipt is asked for at another address")]
    ReceiptElsewhere,
    /// It answers a message that is not here, or names a thread and no message it answers.
    #[error("the thread the message belongs to cannot be kept")]
    Thread,
    #[error(transparent)]
    Html(#[from] HtmlLoss),
}

impl Incoming {
    /// This draft answering `parent`, the stored message [`Incoming::in_reply_to`] names. A
    /// draft holds its thread as that message, so without it the thread would be lost.
    pub fn answering(mut self, parent: Option<&Message>) -> Result<Self, Refusal> {
        let Some(wanted) = &self.in_reply_to else {
            return Ok(self);
        };
        let parent = parent
            .filter(|parent| parent.rfc_message_id.as_ref() == Some(wanted))
            .ok_or(Refusal::Thread)?;
        self.draft.in_reply_to = Some(parent.id);
        Ok(self)
    }

    /// This draft forwarding `original`, the stored message [`Incoming::forward_of`] names. It
    /// only marks that message once sent, so a draft without it is taken all the same.
    pub fn forwarding(mut self, original: Option<&Message>) -> Self {
        self.draft.forward_of = original
            .filter(|original| {
                self.forward_of.is_some() && original.rfc_message_id == self.forward_of
            })
            .map(|original| original.id);
        self
    }

    /// Put the files back in the order the draft had them, as far as the copy says. `hash` is
    /// the blob store's.
    pub fn reorder(&mut self, hash: impl Fn(&[u8]) -> BlobHash) {
        let order = &self.order;
        if order.is_empty() {
            return;
        }
        self.files.sort_by_cached_key(|file| {
            let hash = hash(&file.bytes);
            order
                .iter()
                .position(|named| *named == hash)
                .unwrap_or(order.len()) // unnamed files go last, as they came
        });
    }
}

/// `raw`, a draft copy, as a draft of one of `identities`, the account's. `now` is when it is
/// written here. A copy that names no sender is from `was`, the identity of the draft it is a
/// newer writing of, or else from the account's default.
pub fn read(
    raw: &[u8],
    identities: &[Identity],
    was: Option<IdentityId>,
    now: Timestamp,
) -> Result<Incoming, Refusal> {
    let parsed = parse(raw)?;
    if parsed.cut_short {
        return Err(Refusal::Incomplete);
    }
    let headers = draft_headers(raw)?;
    let identity = if headers.sender_unsaid {
        unsaid(identities, was)
    } else {
        sender(&parsed, identities)
    }
    .ok_or(Refusal::NoIdentity)?;
    let reply_to_held = match parsed.reply_to.as_slice() {
        [] => true,
        [only] => identity
            .reply_to
            .as_ref()
            .is_some_and(|own| own.email == only.email),
        _ => false,
    };
    if !reply_to_held {
        return Err(Refusal::ReplyTo);
    }
    if let Some(asked) = &headers.receipt_to
        && !names_only(asked, &identity.from)
    {
        return Err(Refusal::ReceiptElsewhere);
    }
    if parsed.in_reply_to.is_none() && !parsed.references.is_empty() {
        return Err(Refusal::Thread);
    }

    let text = parsed.text.as_deref().map(lf);
    let html = parsed.html.as_deref().map(lf);
    if let Some(text) = &text {
        inline_pgp(text.lines())?;
    }

    let mut draft = Draft::blank(identity, now);
    draft.to = parsed.to;
    draft.cc = parsed.cc;
    draft.bcc = parsed.bcc;
    draft.subject = parsed.subject;
    draft.priority = headers.priority;
    draft.receipt = match headers.receipt_to {
        Some(_) => ReceiptRequest::Requested,
        None => ReceiptRequest::Unrequested,
    };
    draft.automatic = headers.automatic;
    draft.delivery = headers.delivery;
    draft.html = html;

    // The images the HTML shows, which alone keep their `Content-ID`: a draft sends no image
    // that has one the HTML does not name.
    let shown = match &draft.html {
        Some(html) => {
            let checked = html::check(html, &draft, &parsed.attachments)?;
            inline_pgp(checked.lines.iter().map(String::as_str))?;
            checked.images
        }
        None => Vec::new(),
    };
    draft.text = match text {
        // `Draft.text` is `format=flowed; delsp=no`.
        Some(text) => match parsed.flowed {
            Flowed::Flowed { delsp: Delsp::No } => text,
            Flowed::Flowed { delsp: Delsp::Yes } => plain_to_flowed(&unflow(&text, Delsp::Yes)),
            Flowed::Fixed => plain_to_flowed(&text),
        },
        None if draft.html.is_some() => to_flowed(&doc_of(&draft, &parsed.attachments)),
        None => String::new(),
    };

    let files = parsed
        .attachments
        .into_iter()
        .map(|part| file(part, &shown))
        .collect();
    Ok(Incoming {
        draft,
        files,
        message_id: parsed.rfc_message_id,
        in_reply_to: parsed.in_reply_to,
        references: parsed.references,
        forward_of: headers.forward_of,
        order: headers.order,
    })
}

fn file(part: ParsedPart, shown: &[String]) -> IncomingFile {
    let cid = match part.inline {
        Inline::Embedded { cid } if shown.iter().any(|named| named == cid.as_str()) => Some(cid),
        Inline::Embedded { .. } | Inline::Attached => None,
    };
    IncomingFile {
        name: part.name,
        mime: part.mime,
        bytes: part.bytes,
        cid,
    }
}

/// The identity `From` names: of several with its address, the one whose `Reply-To` and then
/// name agree with the copy, then the default.
fn sender<'a>(parsed: &Parsed, identities: &'a [Identity]) -> Option<&'a Identity> {
    let from = parsed.from.as_ref()?;
    identities
        .iter()
        .filter(|identity| identity.from.email == from.email)
        .max_by_key(|identity| {
            let replies = identity.reply_to.as_ref().map(|address| &address.email)
                == parsed.reply_to.first().map(|address| &address.email);
            (
                replies,
                identity.from.name == from.name,
                identity.default == IsDefault::Default,
            )
        })
}

/// The identity of a copy that names none: `was` while the account has it, else the default.
fn unsaid(identities: &[Identity], was: Option<IdentityId>) -> Option<&Identity> {
    let named = |id| identities.iter().find(|identity| identity.id == id);
    was.and_then(named).or_else(|| {
        identities
            .iter()
            .find(|identity| identity.default == IsDefault::Default)
    })
}

/// Whether the header value `asked` is `address` and nothing else.
fn names_only(asked: &str, address: &Address) -> bool {
    let inner = asked
        .split_once('<')
        .and_then(|(_, rest)| rest.strip_suffix('>'))
        // No angle brackets: the value is the address itself.
        .unwrap_or(asked);
    inner.trim().eq_ignore_ascii_case(address.email.as_str())
}

/// Refuse PGP written into the body itself, unquoted.
fn inline_pgp<'a>(lines: impl Iterator<Item = &'a str>) -> Result<(), Unheld> {
    for line in lines {
        match line.trim() {
            "-----BEGIN PGP MESSAGE-----" => return Err(Unheld::Encrypted),
            "-----BEGIN PGP SIGNED MESSAGE-----" => return Err(Unheld::Signed),
            _ => {}
        }
    }
    Ok(())
}

fn lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}
