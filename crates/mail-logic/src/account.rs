//! What adding an account is asked with and what it came to, as values: the servers a person
//! named, where the sign-in stands once the account is added, what minting its Graph token came
//! to, and why a removal ended without one. Doing it, against the keyring and the store, is
//! `mail_core::account`'s.

use mail_domain::{GraphReach, HttpAuth, SaslMech};
use mail_domain::{OAuthIssuer, presets};
use std::time::Duration;

/// Servers the user named, for an address the preset table does not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Setup {
    /// `--imap`: mail is read where it lies, in folders.
    Imap(presets::Manual),
    /// `--pop3`: mail is downloaded from one mailbox, and left there.
    Pop3(presets::ManualPop3),
    /// `--jmap [URL]`: a JMAP server, at the session URL given, or — with none — at
    /// `https://<domain>/.well-known/jmap`, found and confirmed before anything is sent there.
    Jmap {
        session: Option<String>,
        /// `--login NAME`, when the server wants something other than the whole address.
        login: Option<String>,
        /// Which header the secret travels in. The command line parses [`HttpAuth::Basic`]
        /// and `mail_core::account::add` makes it a bearer token when `MAILO_JMAP_TOKEN` is set;
        /// the window says which it was given.
        ///
        /// [`HttpAuth::Basic`]: HttpAuth::Basic
        auth: HttpAuth,
    },
    /// Found by discovery and confirmed by the user. Never parsed from arguments: the binary
    /// puts it here after asking, so `mail_core::account::add` can store it like any other.
    Discovered(Box<presets::Preset>),
}

/// Where the account's credential stands once it is added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The password, or a JMAP bearer token, is in the keyring.
    PasswordStored {
        /// It is a token, not a password.
        bearer: bool,
        /// The name the server is logged in with.
        login: String,
        /// Why the host will probably not take it, when the table knows.
        warning: Option<presets::PasswordWarning>,
    },
    /// No password was given; the account is configured and waits for one.
    PasswordMissing {
        /// A JMAP account, which can also be given a token.
        jmap: bool,
        login: String,
        sasl: Vec<SaslMech>,
    },
    /// The browser sign-in is done and its token is in the keyring.
    SignedIn {
        /// What the account uses Microsoft Graph for, if it goes through it.
        graph: Option<GraphReach>,
        client: ClientRecord,
    },
    /// The browser sign-in is done, and Microsoft Graph would not issue the token the account's
    /// mail takes: with [`GraphReach::Send`] mail is still received, with
    /// [`GraphReach::ReadAndSend`] neither direction works. An outcome of its own rather than a
    /// detail of [`Outcome::SignedIn`], so that nothing asking for that one finds this.
    MailRefused {
        reach: GraphReach,
        /// The issuer's words, as one line fit to show.
        why: String,
        client: ClientRecord,
    },
    /// The password is in the keyring and the incoming server took it, so mail is received; the
    /// server for sending refused it. The account is kept.
    SendingRefused {
        /// The server for sending.
        host: String,
        /// Its words, as one line fit to show.
        why: String,
    },
    /// The issuer's sign-in cannot start: this installation has no OAuth client id for it.
    NeedsClientId {
        issuer: OAuthIssuer,
        scopes: Vec<String>,
        /// The flags that make the same address find the same account again.
        route: MicrosoftRoute,
    },
}

/// Whether the OAuth client of a sign-in was written down for renewing it later.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientRecord {
    /// Nothing was recorded: the client was already known, or there is nowhere to write one.
    NotRecorded,
    /// The client id was written to this file.
    Recorded(std::path::PathBuf),
    /// It could not be written, so renewing the sign-in will need the client id given again.
    Failed(String),
}

/// How the address was added, as far as the Microsoft flags go. The address alone does not
/// reproduce a managed-tenant account, so a front-end that suggests the command to run again
/// needs these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicrosoftRoute {
    /// Not a Microsoft 365 account named as such.
    Other,
    /// `--microsoft`: through Graph.
    Microsoft,
    /// `--microsoft --receive imap`.
    Imap,
    /// `--microsoft --send graph`.
    SendThroughGraph,
    /// `--microsoft --receive graph`.
    ReceiveThroughGraph,
}

/// How long the browser has to come back before the sign-in gives up. Long enough to find a
/// password or a phone for a second factor; short enough that a tab closed without a word does
/// not leave a sign-in waiting all day.
pub const WAIT: Duration = Duration::from_secs(10 * 60);

/// Whose sign-in it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// A new account: whichever the person signs in as.
    Add,
    /// An account already here whose sign-in has to be made again. The person must sign in as
    /// this address; its servers and how it reads and sends stay as they are.
    Again { address: String },
}

/// Why an account was not removed. In every case the account and its mail are still there; after
/// [`RemoveError::Keyring`] or [`RemoveError::Store`], some of its saved sign-ins may already be
/// forgotten (see the module's words), and it asks to sign in again.
#[derive(Debug, thiserror::Error)]
pub enum RemoveError {
    /// No account has this id: removed already, or never added.
    #[error("no such account")]
    Unknown,
    /// The mail kept on this computer and nowhere else. It holds imported mail, which removing
    /// it would delete for good.
    #[error("the account that keeps mail on this computer can’t be removed")]
    Local,
    /// The account's outbox was being sent from and did not finish in time: nothing was touched.
    #[error("a message is still being sent from this account. Remove it once that has finished")]
    Sending,
    /// The keyring would not forget a sign-in: the account and its mail stay, and a sign-in
    /// forgotten before the refusal stays forgotten.
    #[error(
        "the keyring wouldn’t forget a saved sign-in, so the account wasn’t removed \
         (it may ask to sign in again): {0}"
    )]
    Keyring(String),
    /// The database could not be read or written, after the sign-ins were forgotten: the account
    /// and its mail stay, and it asks to sign in again.
    #[error(
        "mailo’s files couldn’t be changed, so the account wasn’t removed (it will ask to sign in again): {0}"
    )]
    Store(String),
}
