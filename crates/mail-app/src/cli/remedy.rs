//! What to type about a failure: [`mail_core::Remedy`] in the command line's words.
//!
//! `mail-core` says which step mends a failure and names no command; this is where the terminal
//! turns it into one. A failure is told as its own words, a semicolon, then the step.

use mail_core::account::AccountError;
use mail_core::compose::DraftError;
use mail_core::error::CoreError;
use mail_core::profile::ProfileError;
use mail_core::rules::RuleError;
use mail_domain::OAuthIssuer;
use mail_logic::act::Refused;
use mail_logic::remedy::{Remedy, SignInWith};

/// The step, as a clause that reads after the failure's own words.
pub fn words(remedy: &Remedy) -> String {
    match remedy {
        Remedy::Sync => "run `mailo sync` and try again".to_owned(),
        Remedy::AddAccount => "`mailo account add <address>` adds one".to_owned(),
        Remedy::ReAddAccount => "`mailo account add <address>` adds it again".to_owned(),
        Remedy::Resume { address } => format!("`mailo account resume {address}` syncs it again"),
        Remedy::ListAccounts => "`mailo account list` says which there are".to_owned(),
        Remedy::Folders { address, folder } => format!(
            "`mailo folder list {address}` shows them, and `mailo folder new {address} \
             {folder}` makes one"
        ),
        Remedy::SaveInvitation => "save it with: mailo invite <message-id> --ics FILE".to_owned(),
        Remedy::NameJmapSession { address } => format!(
            "name it:\n\n  mailo account add {address} --jmap \
             https://jmap.example.com/.well-known/jmap"
        ),
        Remedy::NameServers { address } => format!(
            "name them:\n\n  mailo account add {address} --imap imap.example.com --smtp \
             smtp.example.com\n\n\
             Ports default to 993 and 465, both with implicit TLS. A server that offers \
             only POP3 takes --pop3 in place of --imap (port 995). Add --login NAME if \
             the server wants something other than the whole address."
        ),
        Remedy::SignIn { address, with } => sign_in(address, with),
        Remedy::FindPgpKey => {
            "`mailo pgp lookup <address>` finds one (`--keep` keeps it) and `mailo pgp import <file>` imports one"
                .to_owned()
        }
        Remedy::MakePgpKey { address } => format!("make one with `mailo pgp generate {address}`"),
        Remedy::ExportPgpSecret { fingerprint } => format!(
            "export it with `mailo pgp export {fingerprint} --secret`, then delete with \
             --with-secret"
        ),
        Remedy::ImportCertificate => "`mailo smime import <file>` imports one".to_owned(),
        Remedy::ImportOwnCertificate => "`mailo smime import <file.p12>` imports it".to_owned(),
    }
}

/// How to sign in, which depends on how the account does: a password account supplies the
/// password, an OAuth one a client id (and Google's secret), and Microsoft's needs `--microsoft`
/// for the command to reproduce the account at all. Advice that fails when followed is worse than
/// none, so the command carries exactly what that account needs.
fn sign_in(address: &str, with: &SignInWith) -> String {
    match with {
        SignInWith::Password => {
            format!("run:\n    MAILO_PASSWORD=… mailo account add {address}")
        }
        SignInWith::OAuth { issuer } => match issuer {
            // Google will not exchange a code without the application secret it issued.
            OAuthIssuer::Google => format!(
                "run:\n    MAILO_OAUTH_CLIENT_ID=… MAILO_OAUTH_CLIENT_SECRET=… mailo account add \
                 {address}"
            ),
            OAuthIssuer::Microsoft => {
                format!("run:\n    MAILO_OAUTH_CLIENT_ID=… mailo account add {address} --microsoft")
            }
            OAuthIssuer::Named(name) => format!(
                "run:\n    mailo account add {address}\nIts sign-in is the provider {:?}'s in \
                 providers.toml.",
                name.as_str()
            ),
        },
        SignInWith::Unknown => format!("sign in again with `mailo account add {address}`"),
    }
}

/// A core failure as the terminal says it: its own words, then the step that mends it, if any.
///
/// Anything that converts into a [`CoreError`] will do, so a call site that holds a store or a
/// runtime error says it the same way.
pub fn error(failure: impl Into<CoreError>) -> String {
    told(&failure.into())
}

/// [`error`] for a failure held by reference.
pub fn told(failure: &CoreError) -> String {
    if let CoreError::Profile(why) = failure
        && let Some(step) = profile_step(why)
    {
        return format!("{failure}; {step}");
    }
    if let Some(flag) = flag_for(failure) {
        return format!("{failure}; {flag}");
    }
    match failure.remedy() {
        Some(remedy) => format!("{failure}; {}", words(&remedy)),
        None => failure.to_string(),
    }
}

/// What to type about a Profile that could not be run over or removed.
fn profile_step(why: &ProfileError) -> Option<String> {
    Some(match why {
        ProfileError::Unknown(_) => "`mailo profile` says which there are".to_owned(),
        ProfileError::BeingRemoved { id, .. } => {
            format!("`mailo profile remove {id} --yes` finishes it")
        }
        ProfileError::Current(_) => "run it without --profile".to_owned(),
        ProfileError::HasAccounts { id, addresses, .. } => {
            let commands: String = addresses
                .iter()
                .map(|address| format!("\n  mailo --profile {id} account remove {address}"))
                .collect();
            format!("remove each first:{commands}")
        }
        ProfileError::HasPrivateKeys {
            id, openpgp, smime, ..
        } => {
            let pgp = openpgp.iter().map(|key| ("pgp", key));
            let smime = smime.iter().map(|cert| ("smime", cert));
            let commands: String = pgp
                .chain(smime)
                .map(|(family, key)| {
                    format!("\n  mailo --profile {id} {family} delete {key} --with-secret")
                })
                .collect();
            format!(
                "delete each first, which cannot be undone, keeping a copy of any you still \
                 need to read old mail:{commands}"
            )
        }
        _ => return None,
    })
}

/// The flag or command that mends a failure whose words name none: core does not know they
/// are called that, so the terminal says them.
fn flag_for(failure: &CoreError) -> Option<&'static str> {
    Some(match failure {
        CoreError::Account(AccountError::NotNamed) => "name it with --account you@example.com",
        CoreError::Account(AccountError::Ambiguous { .. }) => "say which with --from <address>",
        CoreError::Account(AccountError::NotImap { .. }) => {
            "leave out --to-mailbox to keep the mail on this computer"
        }
        CoreError::Draft(DraftError::SendTimePassed { .. }) => "to send it now, leave out --at",
        CoreError::Draft(DraftError::OnItsWay) => {
            "`mailo unsend <draft-id>` takes it back first, if it has not started to leave"
        }
        CoreError::Act(Refused::NothingToDelete) => "`mailo trash` moves it there",
        CoreError::Rule(RuleError::EndBeforeStart) => "--until has to be after --from",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::invite::InviteError;
    use mail_core::message::MessageError;
    use mail_core::transfer::TransferError;
    use mail_domain::AuthPlan;

    fn told(auth: AuthPlan) -> String {
        error(CoreError::from(AccountError::NoCredential {
            address: "ada@example.test".to_owned(),
            auth,
        }))
    }

    #[test]
    fn a_draft_in_the_outbox_is_said_with_how_to_take_it_back() {
        let out = error(CoreError::from(DraftError::OnItsWay));
        assert!(out.contains("mailo unsend"), "{out}");
    }

    #[test]
    fn a_password_account_is_told_about_the_password() {
        let out = told(AuthPlan::Password {
            username: mail_domain::Username::SameAsAddress,
            sasl: vec![mail_domain::SaslMech::Plain],
        });
        assert!(out.contains("no credential stored"), "{out}");
        assert!(out.contains("MAILO_PASSWORD"), "{out}");
        // The address, not the word "<address>": advice that has to be edited before it can be
        // run is advice someone gets wrong at the point they are least able to tell.
        assert!(out.contains("mailo account add ada@example.test"), "{out}");
        assert!(!out.contains("<address>"), "{out}");
    }

    #[test]
    fn an_oauth_account_is_not_sent_to_find_a_password() {
        let out = told(AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Google,
            scopes: vec!["https://mail.google.com/".to_owned()],
        });
        assert!(
            !out.contains("MAILO_PASSWORD"),
            "a Google account was told to set a password, which Google has not accepted since \
             2022: {out}"
        );
        assert!(out.contains("MAILO_OAUTH_CLIENT_ID"), "{out}");
        assert!(out.contains("MAILO_OAUTH_CLIENT_SECRET"), "{out}");
        assert!(out.contains("mailo account add ada@example.test"), "{out}");
        // Read by a person, and `cargo fmt` collapses a `\`-continuation in a literal into a run
        // of spaces in the middle of the sentence. The indented command is the one place a run
        // of spaces is meant.
        let sentence = out.split_once(";").map_or(out.as_str(), |(head, _)| head);
        assert!(
            !sentence.contains("  "),
            "a run of spaces in a message: {out:?}"
        );
    }

    /// Microsoft needs `--microsoft` to reproduce the account, and an instruction that does not
    /// work when followed is worse than none.
    #[test]
    fn a_microsoft_account_keeps_the_flag_that_makes_the_command_work() {
        let out = told(AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Microsoft,
            scopes: vec!["https://outlook.office.com/IMAP.AccessAsUser.All".to_owned()],
        });
        assert!(
            out.contains("mailo account add ada@example.test --microsoft"),
            "{out}"
        );
        assert!(!out.contains("MAILO_OAUTH_CLIENT_SECRET"), "{out}");
    }

    #[test]
    fn a_failure_with_no_step_is_only_its_own_words() {
        assert_eq!(
            error(CoreError::from(MessageError::NoMessageId)),
            CoreError::from(MessageError::NoMessageId).to_string()
        );
    }

    /// The class: nothing mail-core says contains a command, and each step that had one in its
    /// words is a remedy now, so the terminal still names it.
    #[test]
    fn a_step_core_used_to_spell_out_is_worded_here() {
        for (failure, needle) in [
            (
                CoreError::from(AccountError::NoAccounts),
                "mailo account add",
            ),
            (CoreError::from(MessageError::NotDownloaded), "mailo sync"),
            (CoreError::from(MessageError::NotDownloaded), "mailo sync"),
            (
                CoreError::from(MessageError::ThreadNotDownloaded),
                "mailo sync",
            ),
            (CoreError::from(MessageError::NotDownloaded), "mailo sync"),
            (CoreError::from(InviteError::PublishedEvent), "mailo invite"),
            (
                CoreError::from(DraftError::NoIdentityToSendAs),
                "mailo account add",
            ),
            (
                CoreError::Account(AccountError::Unknown {
                    address: "a@example.test".to_owned(),
                    known: Vec::new(),
                }),
                "mailo account list",
            ),
            (
                CoreError::Transfer(TransferError::NoFolder {
                    address: "a@example.test".to_owned(),
                    folder: "Old".to_owned(),
                }),
                "mailo folder new a@example.test Old",
            ),
            (
                CoreError::Account(AccountError::NoPreset {
                    address: "a@example.test".to_owned(),
                    known: "example.test".to_owned(),
                }),
                "--imap imap.example.com",
            ),
            (
                CoreError::Account(AccountError::NoJmapSession {
                    address: "a@example.test".to_owned(),
                }),
                "--jmap https://jmap.example.com",
            ),
        ] {
            let plain = failure.to_string();
            assert!(!plain.contains("mailo "), "core names a command: {plain}");
            let said = error(failure);
            assert!(said.starts_with(&plain), "{said}");
            assert!(said.contains(needle), "{said}");
        }
    }
}
