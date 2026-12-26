//! Why an account could not be used as asked.

use mail_logic::remedy::{Remedy, SignInWith};

/// An account was not there, not usable, or not the kind of account an operation needs.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum AccountError {
    /// There are no accounts at all.
    #[error("no accounts")]
    NoAccounts,
    /// An account was named by its address and there is none like it. `known` is the addresses
    /// there are, when the caller has them to offer.
    #[error("no account {address:?}{}", known_note(.known))]
    Unknown { address: String, known: Vec<String> },
    /// The account is no longer configured: it was removed while its message, draft or address
    /// book was being used.
    #[error("that account is no longer configured")]
    Gone,
    /// Several accounts could do it and none was said.
    #[error("which account? one of: {}", .known.join(", "))]
    Ambiguous { known: Vec<String> },
    /// The account is paused, so nothing connects for it.
    #[error("{address} is paused")]
    Paused { address: String },
    /// An account was needed and none was named.
    #[error("name the account")]
    NotNamed,
    /// The account has no credential stored; what to do about it depends on how it signs in.
    #[error("{}", super::no_credential(.auth))]
    NoCredential {
        address: String,
        auth: mail_domain::AuthPlan,
    },
    /// The keyring that holds the account's credential did not answer: it is locked, or not
    /// reachable. The credential may be perfectly good, so this is a wait, not a sign-in.
    #[error("{address}: {why}")]
    KeyringUnreachable { address: String, why: &'static str },
    /// What the keyring holds for the account is not a sign-in.
    #[error("the credential stored for {address} is not a sign-in")]
    NotASignIn { address: String },
    /// The browser signed in as someone other than the account it was asked for.
    #[error("You signed in as {signed}, not {asked}. If both are yours, use {signed}.")]
    SignedInAsAnother { asked: String, signed: String },
    /// No password is stored for a login.
    #[error("no password stored for {login}")]
    NoServicePassword { login: String },
    /// An account that is not a work or school Microsoft account reading over IMAP has nothing to
    /// move to Microsoft Graph.
    #[error(
        "{address} is not a work or school Microsoft account reading over IMAP, so there is \
         nothing to move to Microsoft Graph"
    )]
    NotMicrosoftImap { address: String },
    #[error("no JMAP session URL for {address}")]
    NoJmapSession { address: String },
    /// No preset covers the address's domain, so the servers have to be named. `known` is the
    /// domains an address proves a provider by, comma separated.
    #[error(
        "no preset for {address:?}: it is not one of the known domains ({known}), so the \
         servers have to be named"
    )]
    NoPreset { address: String, known: String },
    /// The account is not an IMAP account, so it has no mailboxes to upload into.
    #[error("{address} is not an IMAP account, so it has no mailboxes to upload into")]
    NotImap { address: String },
    /// A push relay is for an account whose server has nothing to wait on.
    #[error("{address} does not read through Microsoft Graph, which is all a relay is for")]
    NotRelayed { address: String },
    /// The folder picked for a use is not one its server lists, or is the inbox.
    #[error("{path:?} is not a folder of the account that can be {role}")]
    NotAFolder {
        path: String,
        role: mail_domain::MailboxRole,
    },
    /// Only IMAP leaves attachments on the server.
    #[error("only IMAP leaves attachments on the server")]
    OnlyImapLeavesAttachments,
    /// Folders are labels at the account, so a folder's mail arrives with its label.
    #[error("on {address} folders are labels: a folder's mail arrives with its label")]
    FoldersAreLabels { address: String },
}

/// `. This one has: a, b` after a name that matched no account, when the accounts are known.
fn known_note(known: &[String]) -> String {
    if known.is_empty() {
        String::new()
    } else {
        format!(". This one has: {}", known.join(", "))
    }
}

impl AccountError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<Remedy> {
        Some(match self {
            AccountError::NoAccounts => Remedy::AddAccount,
            AccountError::Unknown { .. } => Remedy::ListAccounts,
            AccountError::Paused { address } => Remedy::Resume {
                address: address.clone(),
            },
            AccountError::NoJmapSession { address } => Remedy::NameJmapSession {
                address: address.clone(),
            },
            AccountError::NoPreset { address, .. } => Remedy::NameServers {
                address: address.clone(),
            },
            AccountError::NoCredential { address, auth } => Remedy::SignIn {
                address: address.clone(),
                with: SignInWith::of(auth),
            },
            _ => return None,
        })
    }
}
