//! Forwarding a message as an attachment: the message itself, carried whole as a
//! `message/rfc822` part (RFC 2046 §5.2.1), rather than its text written out beneath a header
//! block.
//!
//! What goes is the stored raw message, byte for byte, so the recipient sees every header and
//! every part as they arrived here. That is only true of bytes that *are* the message as it was
//! sent, and two kinds of stored message are not: one whose body was never downloaded, and a
//! large IMAP message rebuilt from its parts with its attachments left on the server
//! (`mail_domain::Body::Present`'s `raw`). Both are refused, and the refusal says why and what
//! to do instead: attaching a rebuilt one would send a stand-in with empty attachments, under
//! the original's name.

use crate::compose::DraftError;
use crate::error::CoreError;
use crate::message::MessageError;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::editor::plain_to_flowed;
use mail_store::{Reads, Write};

use super::{carry_budget, identity_of, message_of, signed};

/// How a forward carries the message it passes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carry {
    /// Its text, beneath a `Forwarded message` header block.
    Inline,
    /// The message itself, as a `message/rfc822` attachment.
    Attached,
}

use mail_logic::compose::ENCLOSED;

/// Whether `message`'s stored bytes `raw` were rebuilt from its parts rather than downloaded
/// whole, so they are not the message as it was sent.
///
/// Either says so: an attachment still on the server, or the markers the rebuild wrote into the
/// bytes, which stay after every such attachment has since been fetched.
pub fn rebuilt(message: &Message, raw: &[u8]) -> bool {
    message
        .attachments
        .iter()
        .any(|a| matches!(a.content, PartContent::Remote { .. }))
        || mail_domain::mime::left_on_server(raw)
}

/// Create and persist a forward of `message` that carries it as an attachment, addressed to
/// `to`, with `body` as the covering note.
///
/// The draft is what [`super::draft_forward`] makes, subject and `forward_of` included, with
/// the note (signed) as its text and the message as its one attachment. Refused, with the reason
/// in words, when the stored bytes are not the message as it was sent.
pub async fn draft_forward_attached(
    write: &mut Write,
    message: MessageId,
    to: &[Address],
    body: &str,
    now: Timestamp,
    writing: &mail_logic::compose::Writing,
) -> Result<Draft, CoreError> {
    let original = message_of(write, message).await?;
    let raw = sent_bytes(write, &original).await?;
    let answered = super::answering(write, &original).await;
    let identity = identity_of(write, original.account.clone(), answered).await?;

    let mut draft = Draft::forward_of(&original, &identity, now);
    draft.to = to.to_vec();
    let signature =
        crate::signature::default_for(write, identity.id, mail_domain::SignatureUse::Replies)
            .await?;
    draft.text = plain_to_flowed(&signed(body, signature.as_ref()));
    super::show_pictures(
        &mut draft,
        signature.as_ref(),
        mail_logic::signature::Placement::BelowQuote,
        writing.format,
    );
    draft.attachments.push(PendingAttachment {
        name: eml_name(&original.subject),
        mime: mail_domain::media_type::parse(ENCLOSED),
        blob: raw,
        cid: None,
    });
    super::start(write, draft, &identity, body, writing).await
}

/// The blob holding `message` as it was sent, or why there is none.
async fn sent_bytes(reads: &mut impl Reads, message: &Message) -> Result<BlobHash, CoreError> {
    let Body::Present { raw, .. } = message.body else {
        return Err(CoreError::from(MessageError::NotDownloaded));
    };
    let bytes = sent_bytes_of(reads, message).await?;
    let size = bytes.len() as u64;
    let budget = carry_budget(reads, &message.account).await;
    if size > budget {
        return Err(CoreError::from(DraftError::MessageTooBig {
            size: mail_domain::human_size(size),
            limit: mail_domain::human_size(budget),
        }));
    }
    Ok(raw)
}

/// `message` as it was sent, byte for byte: refused as [`MessageError::NotDownloaded`] when only
/// its headers are here, and as [`DraftError::RebuiltFromParts`] when what is here was rebuilt.
pub(super) async fn sent_bytes_of(
    reads: &mut impl Reads,
    message: &Message,
) -> Result<Vec<u8>, CoreError> {
    let Body::Present { raw, .. } = message.body else {
        return Err(CoreError::from(MessageError::NotDownloaded));
    };
    let bytes = crate::read::blob(reads, &raw).await?;
    if rebuilt(message, &bytes) {
        return Err(CoreError::from(DraftError::RebuiltFromParts));
    }
    Ok(bytes)
}

/// A message's file name: its subject, with `.eml`. An attached one goes by it, and so does one
/// saved on its own.
///
/// A slash would otherwise make [`mail_logic::attach::safe_name`] keep only what follows it, so
/// "Q3/Q4 plan" would go as "Q4 plan.eml".
pub fn eml_name(subject: &str) -> String {
    let subject: String = subject
        .chars()
        .map(|c| if matches!(c, '/' | '\\') { '-' } else { c })
        .collect();
    let subject = subject.trim();
    let stem = if subject.is_empty() {
        "message"
    } else {
        subject
    };
    mail_logic::attach::safe_name(&format!("{stem}.eml"))
}

#[cfg(test)]
mod tests {
    use super::eml_name;

    #[test]
    fn the_file_is_named_for_the_subject() {
        const CASES: &[(&str, &str)] = &[
            ("Lunch on Friday", "Lunch on Friday.eml"),
            ("Q3/Q4 plan", "Q3-Q4 plan.eml"),
            ("   ", "message.eml"),
            ("", "message.eml"),
            ("line\r\nbreak", "linebreak.eml"),
        ];
        for (subject, expect) in CASES {
            assert_eq!(eml_name(subject), *expect, "{subject:?}");
        }
    }
}
