//! `mailo send`: queue a draft, at once or for later, with encryption taken off first when that
//! is asked.

use super::{compose, pgp, remedy};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::compose::{Scheduled, queue, queue_without_encryption};
use mail_core::error::CoreError;
use mail_core::pgp::PgpError;
use mail_core::smime::SmimeError;
use mail_core::{Environment, Store};
use mail_domain::{DraftId, Mode};
use mail_logic::compose::Leaves;
use mail_logic::snooze::snooze_until;
use mail_logic::when::HourCycle;

/// What to send, and how.
pub(super) struct Sending<'a> {
    pub draft: DraftId,
    /// The words of `--at`; empty to send at once.
    pub at: &'a [String],
    /// Take encryption off the draft before it is queued, as the window's bar does when its
    /// "without" button is pressed.
    pub without_encryption: bool,
}

/// Queue it. A send that is refused leaves the draft asking what it asked before.
pub(super) async fn send(
    store: &Store,
    signing: &mail_core::Vault,
    env: &Environment,
    sending: Sending<'_>,
    now: Timestamp,
    clock: HourCycle,
) -> Result<String, String> {
    let Sending {
        draft,
        at,
        without_encryption,
    } = sending;
    let zone = TimeZone::system();
    let leaves = if at.is_empty() {
        Leaves::Now
    } else {
        let at = snooze_until(&at.join(" "), now, &zone).map_err(remedy::error)?;
        Leaves::At(at)
    };
    // The terminal is asked for a passphrase only if the draft is signed or encrypted with a
    // protected key.
    let ask = |fingerprint| pgp::terminal_passphrase(env, fingerprint);
    let queued = if without_encryption {
        queue_without_encryption(store, signing, &ask, draft, leaves, now).await
    } else {
        queue(store, signing, &ask, draft, leaves, now).await
    };
    let why = match queued {
        Ok((draft, post)) => {
            return Ok(match leaves {
                Leaves::Now => compose::queued(&draft, &post),
                Leaves::At(at) => {
                    let held = Scheduled { draft, post, at };
                    compose::scheduled(&held, now, &zone, clock)
                }
            });
        }
        Err(why) => CoreError::from(why),
    };
    Err(match way_out(store, draft, &why).await? {
        Some(step) => format!("{}; {step}", remedy::told(&why)),
        None => remedy::told(&why),
    })
}

/// How to send `draft` anyway, when `why` refused it for want of something encryption needs.
/// `None` when taking encryption off would not help.
async fn way_out(store: &Store, draft: DraftId, why: &CoreError) -> Result<Option<String>, String> {
    // Whether it is the sender's own key that is missing, which a signature needs too.
    let own = match why {
        CoreError::Pgp(PgpError::NoOwnKey(_)) | CoreError::Smime(SmimeError::NoOwnCert(_)) => true,
        CoreError::Pgp(PgpError::NoKeyFor(_) | PgpError::BlindRecipients(_))
        | CoreError::Smime(
            SmimeError::NoCertFor(_)
            | SmimeError::OwnCertCannotEncrypt(_)
            | SmimeError::BlindRecipients(_),
        ) => false,
        _ => return Ok(None),
    };
    let mut read = store.read().await.map_err(remedy::error)?;
    let stored = mail_core::read::draft(&mut read, draft)
        .await
        .map_err(remedy::error)?;
    let helps = stored
        .and_then(|draft| draft.openpgp.or(draft.smime))
        .is_some_and(|mode: Mode| mode.encrypts() && !(own && mode.signs()));
    Ok(helps.then(|| format!("`mailo send {draft} --without-encryption` sends it unencrypted")))
}
