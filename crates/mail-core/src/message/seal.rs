//! Opening a message the reader shows: OpenPGP first, S/MIME when OpenPGP finds none, and what
//! that found, kept per message and body.
//!
//! What was found is kept with the count of key changes it was found under
//! ([`crate::pgp::epoch`], which S/MIME's moves too): once the keys or certificates change —
//! from the window, the command line, or a certificate learnt from arriving mail — the next
//! opening asks again, and nothing has to remember to clear it. The decrypted body lives in that
//! memory and nowhere else; it is never written down.
//!
//! The answers are typed: which protection a message carries, what was checked, the body it was
//! opened to. The words for them are the front-end's.

use mail_logic::protection::{Opening, Protection, Sealed, Tried};

use super::looks::{Looks, held};
use crate::pgp::OpenPgp;
use crate::protect::Seal;
use crate::smime::Smime;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::mime::Parsed;
use mail_domain::*;
use mail_logic::looks::Read;
use mail_logic::password::Password;
use mail_logic::protection::Ask;
use mail_store::Store;

/// One message's opening, and the count of key changes it was found under.
#[derive(Debug)]
pub(super) struct Kept {
    body: Option<BlobHash>,
    epoch: u64,
    opening: Opening,
}

/// How many messages' openings to keep. A decrypted message is its whole body, so few.
pub(super) const KEPT: usize = 32;

impl Looks {
    /// What was found for `message` holding `body`, if it was opened under the keys held now.
    pub fn sealed_cached(&self, message: MessageId, body: Option<BlobHash>) -> Option<Opening> {
        let now = crate::pgp::epoch();
        held(&self.seals)
            .get(&message)
            .filter(|kept| kept.body == body && kept.epoch == now)
            .map(|kept| kept.opening.clone())
    }

    /// What was last found for `message` holding `body`, under whichever keys. What the reader
    /// draws until the message is opened again: the body and the words stay together.
    pub fn sealed_last(&self, message: MessageId, body: Option<BlobHash>) -> Option<Opening> {
        held(&self.seals)
            .get(&message)
            .filter(|kept| kept.body == body)
            .map(|kept| kept.opening.clone())
    }

    /// [`sealed_cached`](Self::sealed_cached), else the message opened with no passphrase, and
    /// remembered. One a passphrase opened before stays open. This decrypts and may read the keyring, for a message the reader has open,
    /// and nowhere else.
    pub async fn sealed(
        &self,
        store: &Store,
        secrets: &mail_auth::Vault,
        message: MessageId,
        body: Option<BlobHash>,
        now: Timestamp,
    ) -> Opening {
        if let Some(had) = self.sealed_cached(message, body) {
            return had;
        }
        let found = self
            .open(
                store,
                secrets,
                message,
                &mail_logic::protection::no_passphrase,
                Tried::Nothing,
                now,
            )
            .await;
        // Keys changed since it was unlocked: what the passphrase opened stays open, rather than
        // the person being asked for it again in the middle of reading.
        let found = match (&found, self.sealed_last(message, body)) {
            (Opening::Locked { .. }, Some(unlocked @ Opening::Opened(_))) => unlocked,
            _ => found,
        };
        self.keep_sealed(message, body, &found);
        found
    }

    /// Open `message` again with the passphrase typed for it, and keep what that found. The
    /// passphrase is dropped when this returns. Only for an Unlock the person pressed.
    pub async fn unlocked(
        &self,
        store: &Store,
        secrets: &mail_auth::Vault,
        message: MessageId,
        body: Option<BlobHash>,
        passphrase: Password,
        now: Timestamp,
    ) -> Opening {
        let ask = |_: Fingerprint| Some(passphrase.expose().to_owned());
        let found = self
            .open(store, secrets, message, &ask, Tried::Wrong, now)
            .await;
        drop(passphrase);
        self.keep_sealed(message, body, &found);
        found
    }

    /// The body `message` was opened to, when it has one of its own. No decryption here: only
    /// what [`sealed`](Self::sealed) already found.
    pub fn opened_body(&self, message: &Message) -> Option<Box<Parsed>> {
        match self.sealed_last(message.id, message.body.raw())? {
            Opening::Opened(sealed) => sealed.shown,
            _ => None,
        }
    }

    /// Whether the body `message` was opened to may load remote content: not when it was
    /// decrypted from S/MIME encryption that did not prove it unchanged
    /// ([`SmimeEncryption::Decrypted`]), whatever the reader's settings or controls say.
    ///
    /// A message holding an `application/pkcs7-mime` part loads nothing remote until it is
    /// opened: the reader asks this and then, separately, for the body
    /// ([`opened_body`](Self::opened_body)), and an opening that lands between the two would
    /// otherwise hand it a CBC-decrypted body with remote content allowed. So it fails closed,
    /// and the opening draws the reader again.
    pub fn opened_may_load_remote(&self, message: &Message) -> bool {
        match self.sealed_last(message.id, message.body.raw()) {
            Some(Opening::Opened(sealed)) => !matches!(
                &sealed.protection,
                Protection::Smime(protected)
                    if protected.encryption == SmimeEncryption::Decrypted
            ),
            _ => !carries_pkcs7(message),
        }
    }

    /// The subject `message` was opened to, when that differs from the stored one: an encrypted
    /// message's real subject travels inside it, and the outside says `...`.
    pub fn opened_subject(&self, message: &Message) -> Option<String> {
        self.opened_body(message)
            .map(|parsed| parsed.subject)
            .filter(|subject| !subject.trim().is_empty() && *subject != message.subject)
    }

    async fn open(
        &self,
        store: &Store,
        secrets: &mail_auth::Vault,
        message: MessageId,
        ask: Ask<'_>,
        tried: Tried,
        now: Timestamp,
    ) -> Opening {
        self.count(Read::Seal);
        let stored = match store.read().await {
            Ok(mut read) => crate::read::message(&mut read, message).await,
            Err(why) => Err(why),
        };
        // A message that cannot be read has nothing to open.
        let Ok(Some(stored)) = stored else {
            return Opening::Plain;
        };
        match try_open::<OpenPgp>(store, secrets, &stored, ask, tried, now).await {
            Some(opening) => opening,
            None => try_open::<Smime>(store, secrets, &stored, ask, tried, now)
                .await
                .unwrap_or(Opening::Plain),
        }
    }

    /// Keep `opening`, under the count as it stands once the opening is done: opening a signed
    /// message may itself teach a certificate, and what it found already knows it.
    fn keep_sealed(&self, message: MessageId, body: Option<BlobHash>, opening: &Opening) {
        let epoch = crate::pgp::epoch();
        held(&self.seals).put(
            message,
            Kept {
                body,
                epoch,
                opening: opening.clone(),
            },
        );
    }
}

/// What opening `message` as scheme `S` found, or `None` when it carries nothing of `S` and the
/// next scheme should be tried. The opened body is taken out of what was found and the bytes it
/// was parsed from dropped, so the reader keeps the one and never the other.
async fn try_open<S: Seal>(
    store: &Store,
    secrets: &mail_auth::Vault,
    message: &Message,
    ask: Ask<'_>,
    tried: Tried,
    now: Timestamp,
) -> Option<Opening> {
    Some(match S::open(store, secrets, message, ask, now).await {
        Ok(None) => return None,
        Ok(Some(mut protected)) => match S::locked(&protected) {
            Some(key) => Opening::Locked { key, tried },
            None => {
                let (shown, raw) = S::parts(&mut protected);
                let shown = shown.take().map(Box::new);
                *raw = None;
                Opening::Opened(Box::new(Sealed {
                    protection: S::wrap(protected),
                    shown,
                }))
            }
        },
        Err(e) => Opening::Failed {
            scheme: S::SCHEME,
            why: e.to_string(),
        },
    })
}

/// Whether `message` holds an `application/pkcs7-mime` part (either spelling): S/MIME enveloped,
/// auth-enveloped or opaque-signed data; only opening it tells which.
fn carries_pkcs7(message: &Message) -> bool {
    message.attachments.iter().any(|part| {
        ["application/pkcs7-mime", "application/x-pkcs7-mime"].contains(&part.mime.essence_str())
    })
}
