//! What to do about a failure: [`mail_logic::remedy::Remedy`] in the window's words.
//!
//! `mail-core` says which step mends a failure and names no command; the terminal words it as
//! one to type (`cli::remedy`), and this words it as a place to go and a thing to do, because a
//! person in the window has no command line to type into. A failure is told as its own words,
//! then the step as a sentence of its own.

use mail_core::client::{CallError, Fault};
use mail_logic::remedy::{Remedy, SignInWith};
use mail_ui_model::copy::errors;

/// The step, as a sentence without its full stop, so it reads after the failure's own words.
pub fn words(remedy: &Remedy) -> String {
    match remedy {
        Remedy::Sync => "Sync, then try again".to_owned(),
        Remedy::AddAccount => "Add an account in Settings".to_owned(),
        Remedy::ReAddAccount => "Add the account again in Settings".to_owned(),
        Remedy::ListAccounts => "Check the address against your accounts".to_owned(),
        Remedy::Resume { address } => mail_ui_model::copy::errors::turn_on_syncing(address),
        Remedy::Folders { folder, .. } => {
            format!("Choose a folder that exists, or make \u{201c}{folder}\u{201d} first")
        }
        Remedy::SaveInvitation => "Save the invitation to a file instead".to_owned(),
        Remedy::NameJmapSession { .. } => "Enter the JMAP session address".to_owned(),
        Remedy::NameServers { .. } => "Enter the mail server names".to_owned(),
        Remedy::SignIn { address, with } => match with {
            SignInWith::Password => format!("Enter the password for {address} in Settings"),
            SignInWith::OAuth { .. } | SignInWith::Unknown => {
                format!("Sign in to {address} again in Settings")
            }
        },
        Remedy::FindPgpKey => "Find or import a key for each recipient".to_owned(),
        Remedy::MakePgpKey { address } => format!("Make a key for {address} first"),
        Remedy::ExportPgpSecret { .. } => "Export the secret key first".to_owned(),
        Remedy::ImportCertificate => "Import a certificate for each recipient".to_owned(),
        Remedy::ImportOwnCertificate => "Import a certificate of your own".to_owned(),
    }
}

/// A core failure as the window says it: its own words, then the step that mends it, if any.
///
/// Anything that converts into a [`CallError`] will do, as for the terminal's `remedy::error`.
pub fn told(failure: impl Into<CallError>) -> String {
    let failure = failure.into();
    // Failures the window has its own words for.
    match failure.fault() {
        Fault::NotAnAddress(typed) => return errors::not_an_address(typed),
        Fault::AlreadySendsAs(address) => return errors::already_sends_as(address),
        _ => {}
    }
    match failure.remedy() {
        Some(remedy) => format!(
            "{}. {}.",
            failure.to_string().trim_end_matches('.'),
            words(remedy)
        ),
        None => failure.to_string(),
    }
}

/// A failure whose own words are a library's, not a person's: the window says `said`, and the
/// library's words go to the log with the place in the code that met them.
#[track_caller]
pub fn plainly(said: &str, why: impl std::fmt::Display) -> String {
    log::warn!("{}: {why}", std::panic::Location::caller());
    said.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::OAuthIssuer;

    fn address() -> String {
        "ada@example.test".to_owned()
    }

    #[test]
    fn a_refused_address_is_said_in_the_window_s_words() {
        let said = |fault| told(CallError::new(fault, "the store refused the write"));
        assert_eq!(
            said(Fault::AlreadySendsAs(address())),
            errors::already_sends_as(&address())
        );
        assert_eq!(
            said(Fault::NotAnAddress("x".to_owned())),
            errors::not_an_address("x")
        );
    }

    /// One of each. `words` matches without a wildcard, so a new variant is a compile error there
    /// and then a line to add here.
    fn every() -> Vec<Remedy> {
        vec![
            Remedy::Sync,
            Remedy::AddAccount,
            Remedy::ReAddAccount,
            Remedy::ListAccounts,
            Remedy::Folders {
                address: address(),
                folder: "Old".to_owned(),
            },
            Remedy::SaveInvitation,
            Remedy::NameJmapSession { address: address() },
            Remedy::NameServers { address: address() },
            Remedy::SignIn {
                address: address(),
                with: SignInWith::Password,
            },
            Remedy::SignIn {
                address: address(),
                with: SignInWith::OAuth {
                    issuer: OAuthIssuer::Google,
                },
            },
            Remedy::SignIn {
                address: address(),
                with: SignInWith::Unknown,
            },
            Remedy::FindPgpKey,
            Remedy::MakePgpKey { address: address() },
            Remedy::ExportPgpSecret {
                fingerprint: "0123456789abcdef0123456789abcdef01234567"
                    .parse()
                    .expect("a fingerprint"),
            },
            Remedy::ImportCertificate,
            Remedy::ImportOwnCertificate,
        ]
    }

    /// The class: every step has window wording, and none of it is the terminal's. A person in the
    /// window cannot type `mailo sync`, so a step that read like one would be advice they cannot
    /// follow.
    #[test]
    fn every_remedy_has_wording_for_the_window_and_none_names_a_command() {
        for remedy in every() {
            let said = words(&remedy);
            assert!(!said.is_empty(), "{remedy:?}");
            assert!(
                !said.contains("mailo") && !said.contains('`') && !said.contains("--"),
                "a command in the window's words for {remedy:?}: {said}"
            );
            assert!(
                said.chars().next().is_some_and(char::is_uppercase)
                    && !said.ends_with('.')
                    && !said.contains("  "),
                "{remedy:?}: {said:?}"
            );
        }
    }

    #[test]
    fn a_failure_is_its_own_words_then_its_step_if_it_has_one() {
        let cases = [
            (
                "with a step",
                CallError::new(Fault::Other, "only that message's headers are here yet")
                    .mended_by(Remedy::Sync),
                "only that message's headers are here yet. Sync, then try again.",
            ),
            (
                "with none",
                CallError::new(Fault::Other, "the message has no Message-ID"),
                "the message has no Message-ID",
            ),
        ];
        for (name, failure, want) in cases {
            assert_eq!(told(failure), want, "{name}");
        }
    }

    #[test]
    fn the_step_follows_how_the_account_signs_in() {
        let said = |with| {
            told(
                CallError::new(Fault::Other, "no credential").mended_by(Remedy::SignIn {
                    address: address(),
                    with,
                }),
            )
        };
        assert!(
            said(SignInWith::Password)
                .ends_with("Enter the password for ada@example.test in Settings.")
        );
        let oauth = said(SignInWith::Unknown);
        assert!(oauth.ends_with("Sign in to ada@example.test again in Settings."));
    }
}
