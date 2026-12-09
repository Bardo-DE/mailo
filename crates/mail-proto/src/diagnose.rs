//! Turning a server's refusal into something the user can act on.
//!
//! A mail server that refuses you is usually right, and usually says so in a way that means
//! nothing to the person reading it. `535 5.7.139 Authentication unsuccessful` is the tenant
//! administrator having switched SMTP AUTH off; `534-5.7.9 Application-specific password
//! required` is two-factor authentication needing an App Password. Both look identical to "wrong
//! password" from the client's side, and a user who believes that will retype a correct password
//! for as long as their patience lasts.
//!
//! What this maps are **documented, provider-specific codes**, not guesses at prose. Every entry
//! is a string the provider publishes and versions; nothing here pattern-matches on wording that
//! a server might reasonably change, because a confident wrong explanation is worse than the raw
//! text it replaced.
//!
//! Advice, never a decision: this changes what is printed, never whether something is retried.
//! The program's retry policy owns that, and a diagnosis that quietly altered retry behaviour would be
//! a second policy disagreeing with the first.

use crate::machine::ProtoError;

/// What a refusal turned out to be, when it is one we recognise.
///
/// The words for each are the caller's: this crate names the cause and no front-end's wording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnosis {
    /// A Microsoft 365 tenant with SMTP client authentication switched off (`5.7.139`): an
    /// administrator's setting, and nothing about the password.
    TenantSmtpAuthOff,
    /// The server wants `STARTTLS` before it will authenticate (`5.7.3`).
    StartTlsFirst,
    /// A Google account with two-factor authentication needs an App Password (`5.7.9`).
    AppPasswordNeeded,
    /// Google refused the credential: account passwords no longer work for IMAP or SMTP, and an
    /// App Password does (`5.7.8`).
    GoogleRejectedCredential,
    /// The protocol is switched off for this mailbox, which is not the credential being wrong
    /// and is fixed by someone else.
    ProtocolSwitchedOff,
}

/// What a refusal means, when it is one we recognise.
///
/// `None` is the common case and the safe one: the server's own words are shown unchanged.
pub fn diagnose(error: &ProtoError) -> Option<Diagnosis> {
    let text = match error {
        ProtoError::AuthRejected(text) => text,
        ProtoError::Refused { text, .. } => text,
        _ => return None,
    };
    diagnose_text(text)
}

/// The same, for a reply that was not turned into a `ProtoError`.
pub fn diagnose_text(text: &str) -> Option<Diagnosis> {
    // The codes and phrases are the providers' own, published and versioned, and live in
    // `providers.toml` with the provider each belongs to; the first entry that matches wins.
    mail_domain::providers::refusals()
        .iter()
        .find(|refusal| refusal.matches(text))
        .and_then(|refusal| cause(&refusal.cause))
}

/// The diagnosis a refusal's `cause` names in `providers.toml`.
fn cause(name: &str) -> Option<Diagnosis> {
    Some(match name {
        "tenant_smtp_auth_off" => Diagnosis::TenantSmtpAuthOff,
        "start_tls_first" => Diagnosis::StartTlsFirst,
        "app_password_needed" => Diagnosis::AppPasswordNeeded,
        "google_rejected_credential" => Diagnosis::GoogleRejectedCredential,
        "protocol_switched_off" => Diagnosis::ProtocolSwitchedOff,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every refusal in `providers.toml` names a diagnosis, so none is a dead entry.
    #[test]
    fn every_refusal_names_a_diagnosis() {
        for refusal in mail_domain::providers::refusals() {
            assert!(cause(&refusal.cause).is_some(), "{}", refusal.cause);
        }
    }
}
