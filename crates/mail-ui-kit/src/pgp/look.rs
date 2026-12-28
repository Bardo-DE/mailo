//! Opening a message the reader shows, in the window's words.
//!
//! A message is asked of OpenPGP first and of S/MIME when OpenPGP finds none, and what was found
//! is kept per message and body: all of that is [`mail_core::client::message::Looks`]'s. This module turns
//! what it found into what the reader draws: the lines said about the protection, and the
//! attachments inside an opened message.

use std::path::{Path, PathBuf};

use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::Vault;
use mail_core::client::message::{Looks, Opening, Protection, Sealed};
use mail_domain::mime::Parsed;
use mail_domain::*;

use super::said::for_someone_else;
use super::{Said, Scheme, Tried, said, said_smime};
use crate::text::{AttachmentRow, Kept as Where};
use mail_logic::password::Password;

/// What a protected message's glyph in the reader's head says at a glance: the best thing that
/// can be said for it. What went wrong is a banner of its own (`seal::Seal`), not a glyph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// Encrypted, and opened for reading.
    Encrypted,
    /// Signed, and the signature checks.
    Signed,
    /// Protected, and nothing about it could be confirmed: a key or a certificate this client
    /// does not hold, or a signature that does not check.
    Unconfirmed,
}

/// The mark for `encrypted` (opened for reading) and `signed` (a signature that checks).
fn mark_of(encrypted: bool, signed: bool) -> Mark {
    match (encrypted, signed) {
        (true, _) => Mark::Encrypted,
        (false, true) => Mark::Signed,
        (false, false) => Mark::Unconfirmed,
    }
}

/// A message opened: what to say about it, and the body to show in place of the stored one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Opened {
    /// Which protection it carries.
    pub scheme: Scheme,
    /// Its glyph in the head.
    pub mark: Mark,
    pub said: Vec<Said>,
    /// The decrypted or unwrapped message, parsed. `None` when there is nothing to show but
    /// what is stored: it could not be read.
    pub shown: Option<Box<Parsed>>,
}

/// What opening a message found, as the reader keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// It carries no OpenPGP or S/MIME, or only its headers are here.
    Plain,
    Opened(Box<Opened>),
    /// Encrypted to the user's OpenPGP key `key`, whose passphrase is needed.
    Locked {
        key: Fingerprint,
        tried: Tried,
    },
    /// Opening it failed, in words.
    Failed(String),
}

/// What the reader draws for `opening`.
fn look_of(opening: Opening, from: Option<&str>) -> Look {
    match opening {
        Opening::Plain => Look::Plain,
        Opening::Locked { key, tried } => Look::Locked { key, tried },
        Opening::Failed { scheme, why } => Look::Failed(format!(
            "Can\u{2019}t open {}: {why}",
            scheme_of(scheme).name()
        )),
        Opening::Opened(sealed) => {
            let Sealed { protection, shown } = *sealed;
            let (scheme, mark, said) = match protection {
                Protection::OpenPgp(protected) => (
                    Scheme::OpenPgp,
                    mark_of(
                        protected.encryption == Encryption::Decrypted,
                        matches!(protected.verification, Verification::Good { .. })
                            && !for_someone_else(&protected, from),
                    ),
                    said(&protected, from),
                ),
                Protection::Smime(protected) => (
                    Scheme::Smime,
                    mark_of(
                        matches!(
                            protected.encryption,
                            SmimeEncryption::Decrypted | SmimeEncryption::DecryptedAuthenticated
                        ),
                        matches!(protected.verification, SmimeVerification::Good { .. }),
                    ),
                    said_smime(&protected),
                ),
            };
            Look::Opened(Box::new(Opened {
                scheme,
                mark,
                said,
                shown,
            }))
        }
    }
}

fn scheme_of(scheme: mail_core::client::message::Scheme) -> Scheme {
    match scheme {
        mail_core::client::message::Scheme::OpenPgp => Scheme::OpenPgp,
        mail_core::client::message::Scheme::Smime => Scheme::Smime,
    }
}

/// What was found for `message` holding `body`, if it was opened under the keys held now. A
/// signature is held against `from`, the sender the reader shows.
pub fn cached(
    looks: &Looks,
    message: MessageId,
    body: Option<BlobHash>,
    from: Option<&str>,
) -> Option<Look> {
    looks
        .sealed_cached(message, body)
        .map(|found| look_of(found, from))
}

/// What was last found for `message` holding `body`, under whichever keys: what the reader draws
/// beside the body that opening showed, until the message is opened again. The head's glyph
/// reads this, so a key added or removed elsewhere never leaves the glyph saying less than the
/// body it sits over.
pub fn last(
    looks: &Looks,
    message: MessageId,
    body: Option<BlobHash>,
    from: Option<&str>,
) -> Option<Look> {
    looks
        .sealed_last(message, body)
        .map(|found| look_of(found, from))
}

/// [`cached`], else the message opened with no passphrase, remembered. This decrypts and may
/// read the keyring: it runs off the frame, for a message the reader has open, and nowhere else.
pub async fn lookup(
    looks: &Looks,
    client: &Client,
    secrets: &Vault,
    message: MessageId,
    body: Option<BlobHash>,
    from: Option<&str>,
) -> Look {
    let found = client
        .looking(looks)
        .sealed(secrets, message, body, Timestamp::now())
        .await;
    look_of(found, from)
}

/// Open `message` again with the passphrase typed for it, and keep what that found. The
/// passphrase is dropped when this returns. Runs off the frame, and only from Unlock.
pub async fn unlock(
    looks: &Looks,
    client: &Client,
    secrets: &Vault,
    message: MessageId,
    body: Option<BlobHash>,
    passphrase: Password,
    from: Option<&str>,
) -> Look {
    let found = client
        .looking(looks)
        .unlocked(secrets, message, body, passphrase, Timestamp::now())
        .await;
    look_of(found, from)
}

/// The attachments to list for `message` when it was opened to a body of its own: those inside
/// it. Its stored parts are then its wrapping — the signature, the ciphertext — and not
/// attachments anyone sent. `None` lists what is stored.
pub fn attachments(looks: &Looks, message: &Message) -> Option<Vec<AttachmentRow>> {
    let parsed = looks.opened_body(message)?;
    Some(
        parsed
            .attachments
            .iter()
            .enumerate()
            .map(|(index, part)| AttachmentRow {
                index,
                name: mail_core::client::attach::safe_name(&part.name),
                size: mail_core::client::attach::human_size(part.bytes.len() as u64),
                kept: Where::Opened,
            })
            .collect(),
    )
}

/// Save attachment `index` of what `message` holding `body` was opened to into `dir`, numbered
/// as [`attachments`] lists them. Writes a file: run it off the thread that draws.
pub fn save_attachment(
    looks: &Looks,
    message: MessageId,
    body: Option<BlobHash>,
    index: usize,
    dir: &Path,
) -> Result<PathBuf, String> {
    let Some(Opening::Opened(opened)) = looks.sealed_last(message, body) else {
        return Err("The message is closed. Open it again.".to_owned());
    };
    let shown = opened.shown.ok_or("Can\u{2019}t read the attachments.")?;
    let attachment = mail_core::client::attach::opened_attachment(&shown, index)?;
    mail_core::client::attach::save_opened(&attachment, dir).map_err(String::from)
}
