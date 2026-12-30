//! Account configuration, discovered capability, auth, and credentials.
//!
//! [`AccountPlan`] and [`AccountCaps`] are deliberately separate types. A plan is *configured*
//! — it comes from a preset or the user, it is persisted, and it changes only when the user
//! edits it. Capabilities are *discovered* from `CAPABILITY` and `LIST` on every connect.
//! Nesting the second inside the first forces presets that lie, or a rewrite of the user's
//! saved configuration on every connect.

use crate::content::Address;
use crate::id::{AccountId, IdentityId};
use crate::state::{IsDefault, MailboxRole};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use url::Url;

/// What an account uses Microsoft Graph for, which decides what its Graph token has to be good
/// for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphReach {
    /// Sending only: an account that reads over IMAP.
    Send,
    /// Reading and sending: an account whose plan says [`Incoming::Graph`].
    ReadAndSend,
}

impl GraphReach {
    /// What `plan` uses Graph for.
    pub fn of(plan: &AccountPlan) -> Self {
        match plan.incoming {
            Incoming::Graph => GraphReach::ReadAndSend,
            _ => GraphReach::Send,
        }
    }
}

/// Everything the user configured about an account. Persisted as JSON in `accounts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPlan {
    pub address: String,
    pub incoming: Incoming,
    pub outgoing: Outgoing,
    pub auth: AuthPlan,
    pub identities: Vec<Identity>,
}

impl AccountPlan {
    /// The name to authenticate as.
    ///
    /// On this plan rather than on the caller because getting it wrong is an authentication
    /// failure with no explanation attached, and because two callers deriving it separately is
    /// how one of them keeps working while the other silently cannot log in. Some campus
    /// servers want the local part; most providers want the whole address.
    pub fn username(&self) -> String {
        match &self.auth {
            AuthPlan::Password { username, .. } => username.resolve(&self.address),
            AuthPlan::OAuth { .. } => self.address.clone(),
        }
    }

    /// Mechanisms this account will use, most preferred first.
    pub fn sasl(&self) -> Vec<SaslMech> {
        match &self.auth {
            AuthPlan::Password { sasl, .. } => sasl.clone(),
            AuthPlan::OAuth { .. } => vec![SaslMech::XOauth2],
        }
    }

    /// The name to send in `EHLO`.
    ///
    /// The sender's own domain. A client has no reliable way to learn a name that resolves
    /// back to it, and submission servers do not check: they authenticate the session instead.
    /// `localhost` is the one answer some servers actively reject, so it is not the fallback.
    ///
    /// An address with no domain falls back to `fallback`, which the caller picks: a name under
    /// `.invalid` (RFC 2606) that says whose client this is.
    pub fn ehlo_or(&self, fallback: &str) -> String {
        match self.address.rsplit_once('@') {
            Some((_, domain)) if !domain.is_empty() => domain.to_owned(),
            _ => fallback.to_owned(),
        }
    }
}

/// How mail arrives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Incoming {
    Imap(Endpoint),
    Pop3 {
        #[serde(flatten)]
        endpoint: Endpoint,
        leave: LeaveOnServer,
    },
    /// No server at all: mail kept only on this computer, the way other clients keep "Local
    /// Folders". Imported mail lands here.
    ///
    /// A variant rather than a missing value because every place that decides what to do with
    /// an account has to decide this too: sync skips it, a folder change refuses it, and it
    /// never has a `remote_map` row, so every change made to its mail is local and complete.
    Local,
    /// Microsoft Graph's mail API, for a Microsoft 365 mailbox whose tenant has switched IMAP
    /// off. HTTPS to a fixed host with the account's OAuth sign-in, so, like
    /// [`Outgoing::Graph`], there is nothing to configure.
    ///
    /// Graph rather than Exchange Web Services: Exchange Online retires EWS from 2026-10-01, and
    /// an on-premises Exchange offers IMAP. Folders are listed from `mailFolders`, each followed
    /// with a delta query whose link is the folder's [`crate::SyncCursor::Graph`], and bodies
    /// arrive as the message's own MIME, so everything downstream reads real RFC 5322 bytes.
    Graph,
    /// JMAP (RFC 8620 and RFC 8621): HTTPS to one session resource, which names every other URL
    /// the account uses — the API endpoint, blob download and upload, and push.
    ///
    /// A URL rather than a host and a port, because that is what the protocol hands out: the
    /// session lives at `/.well-known/jmap` on the mail domain, or wherever that redirects.
    Jmap {
        /// The session resource, e.g. `https://jmap.example.com/.well-known/jmap`.
        session: Url,
        /// How each request proves who is asking.
        auth: HttpAuth,
    },
}

/// How an HTTP request carries the account's secret.
///
/// The secret itself is the account's password either way, kept in the keyring by `mail_auth`
/// under its incoming-password slot; this says only which header it travels in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HttpAuth {
    /// `Authorization: Basic`, with [`AccountPlan::username`] and the password.
    Basic,
    /// `Authorization: Bearer`, with an access token the provider issued for this client.
    Bearer,
}

/// How mail leaves. SMTP is not an incoming backend; IMAP and POP3 accounts submit through it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Outgoing {
    Smtp(Endpoint),
    /// Microsoft Graph's `sendMail`, for a Microsoft 365 mailbox whose tenant has SMTP AUTH
    /// switched off — the default in many. HTTPS to a fixed host with the account's OAuth
    /// sign-in, so there is nothing to configure: no host, no port, no TLS mode.
    Graph,
    /// JMAP's `EmailSubmission` (RFC 8621 §7), on the server the account reads from: the
    /// message is uploaded, filed in Drafts, and submitted with the envelope named separately,
    /// so blind copies go where they should without a header that says so.
    Jmap,
    /// Nothing leaves from this account. A [`Incoming::Local`] account's, which has no server
    /// to submit to; a send from it is refused before anything is queued.
    Nowhere,
}

impl Outgoing {
    /// The submission server mail is handed to: SMTP's. `None` for Graph and JMAP, which are
    /// HTTPS to a fixed host or a session URL, and for an account that sends nowhere.
    pub fn server(&self) -> Option<&Endpoint> {
        match self {
            Self::Smtp(endpoint) => Some(endpoint),
            Self::Graph | Self::Jmap | Self::Nowhere => None,
        }
    }
}

/// A mail server reached over a socket: the host, the port and how the connection is secured.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub tls: Tls,
}

/// Transport security.
///
/// There is no opportunistic-STARTTLS variant on purpose. Opportunistic STARTTLS is
/// strippable by an active attacker and downgrades silently to cleartext credentials.
/// The upgrade is required, or there is none to make: a connection without TLS is refused where
/// it is opened (`mail_net::Transport::connect`), since every one signs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tls {
    /// TLS from the first byte (993 / 995 / 465).
    Implicit,
    /// Plaintext connect, then a mandatory `STARTTLS`. Failure to upgrade aborts.
    StartTlsRequired,
    /// No encryption. Refused when connecting, except in tests that talk to a fake on loopback.
    Plaintext,
}

/// Whether POP3 deletes what it has downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeaveOnServer {
    Keep,
    DeleteAfterFetch,
}

/// An authorization server that mail is read through with OAuth. Its serde form is the issuer's
/// name, which is what a persisted [`AuthPlan`] holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum OAuthIssuer {
    /// Google, for Gmail.
    Google,
    /// The Microsoft identity platform, for Exchange Online and Outlook.com.
    Microsoft,
    /// One a person's own provider signs in with, known by what its row says and no more.
    Named(IssuerName),
}

/// The name of an issuer the program does not know: lower-case letters, digits and hyphens, and
/// never the name of one it does.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IssuerName(String);

impl IssuerName {
    /// The name a provider's id gives its issuer, which [`crate::providers`] has checked.
    pub(crate) fn of(id: &str) -> Self {
        Self(id.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Text that names no issuer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not an issuer's name: lower-case letters, digits and hyphens")]
pub struct NotAnIssuer(String);

impl OAuthIssuer {
    /// The name it is kept under.
    pub fn as_str(&self) -> &str {
        match self {
            OAuthIssuer::Google => "google",
            OAuthIssuer::Microsoft => "microsoft",
            OAuthIssuer::Named(name) => name.as_str(),
        }
    }
}

impl TryFrom<String> for OAuthIssuer {
    type Error = NotAnIssuer;

    fn try_from(name: String) -> Result<Self, NotAnIssuer> {
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        match name.as_str() {
            "google" => Ok(OAuthIssuer::Google),
            "microsoft" => Ok(OAuthIssuer::Microsoft),
            other if !other.is_empty() && other.chars().all(plain) => {
                Ok(OAuthIssuer::Named(IssuerName(name)))
            }
            _ => Err(NotAnIssuer(name)),
        }
    }
}

impl From<OAuthIssuer> for String {
    fn from(issuer: OAuthIssuer) -> String {
        issuer.as_str().to_owned()
    }
}

/// How to authenticate. One plan covers both directions in v1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum AuthPlan {
    /// The OAuth client id is deliberately absent. It is deployment configuration — it differs
    /// per build channel and is not a property of the user's account — so it lives in runtime
    /// config, keyed by [`OAuthIssuer`], and never in a persisted `AccountPlan`. That config is
    /// `mail_auth::clients`; without it an expired token cannot be renewed,
    /// which is what an OAuth account needs about once an hour.
    OAuth {
        issuer: OAuthIssuer,
        scopes: Vec<String>,
    },
    Password {
        username: Username,
        /// Acceptable SASL mechanisms, most preferred first. A list because some servers
        /// offer only `LOGIN`.
        sasl: Vec<SaslMech>,
    },
}

/// How to derive the login name from the account address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Username {
    /// `user@example.edu` logs in as `user@example.edu`.
    SameAsAddress,
    /// `user@example.edu` logs in as `user`.
    LocalPart,
    /// A login name unrelated to the address.
    Literal(String),
}

impl Username {
    /// Resolve against an account address.
    pub fn resolve(&self, address: &str) -> String {
        match self {
            Username::SameAsAddress => address.to_owned(),
            Username::LocalPart => address.split('@').next().unwrap_or(address).to_owned(),
            Username::Literal(name) => name.clone(),
        }
    }
}

/// A SASL mechanism.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SaslMech {
    Plain,
    Login,
    XOauth2,
}

// CRAM-MD5 is deliberately absent. Probing POP3 found `SASL PLAIN` only, Gmail and Microsoft
// both want XOAUTH2, and a mechanism we cannot exercise against a real server is one we should
// not claim to support. Add it back when an account needs it, with a trace.

/// A send-as address belonging to an account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    pub id: IdentityId,
    pub account: AccountId,
    pub from: Address,
    pub reply_to: Option<Address>,
    pub signature: Option<String>,
    pub default: IsDefault,
}

/// An identity as the person typed it: a name, an address and a Reply-To, each as written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Typed {
    pub name: String,
    pub email: String,
    pub reply_to: String,
}

impl Typed {
    /// What `identity` says, as its fields would show it.
    pub fn of(identity: &Identity) -> Typed {
        // No name and no Reply-To are empty fields.
        let name = identity.from.name.clone().unwrap_or_default();
        let reply_to = identity.reply_to.as_ref().map(ToString::to_string);
        // As above: none is an empty field.
        let reply_to = reply_to.unwrap_or_default();
        Typed {
            name,
            email: identity.from.email.to_string(),
            reply_to,
        }
    }
}

/// What the server turned out to support. Discovered, cached, and refreshed — never part of
/// the user's saved configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCaps {
    pub labels: ServerLabels,
    pub threads: ServerThreads,
    pub watch: WatchMode,
    pub archive: ArchiveMeans,
    pub folders: FolderRoles,
    pub condstore: Condstore,
    pub move_ext: MoveExt,
    /// Whether `\Deleted` + `EXPUNGE` may ever be issued. See [`ExpungeMeans`].
    #[serde(default)]
    pub expunge: ExpungeMeans,
    /// POP3 `TOP`: fetch headers without marking the message read.
    #[serde(default)]
    pub top: Supported,
    /// POP3 `PIPELINING`: send several commands before reading replies.
    #[serde(default)]
    pub pipelining: Supported,
    /// How many connections this server tolerates at once.
    #[serde(default)]
    pub connections: ConnectionBudget,
    /// When these were last observed. Stale caps are re-fetched on connect.
    pub observed_at: Timestamp,
}

/// Whether the server can hold label membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerLabels {
    /// Mailboxes are labels: Gmail's `X-GM-LABELS`, JMAP's mailboxes.
    Supported,
    /// Labels exist only in our store. Every POP3 account, and IMAP servers without keywords.
    LocalOnly,
    /// An IMAP server with folders and no labels, whose `PERMANENTFLAGS` lists `\*`: a label is
    /// a keyword on the message ([`crate::label_keyword`]). Folders stay folders.
    Keywords,
}

/// Where conversation grouping comes from. JWZ runs either way, so POP3 and IMAP share one
/// set of [`crate::ThreadId`] rules; `ProviderId` adds the id the server gave each message
/// (Gmail's `X-GM-THRID`) as one more reason for messages to share a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerThreads {
    ProviderId,
    Jwz,
}

/// How we learn that new mail arrived.
///
/// `Idle` is any push the server offers while a connection is held open: IMAP `IDLE`, and JMAP's
/// event source (RFC 8620 §7.3), which unlike Gmail's IDLE reports flag changes as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum WatchMode {
    Idle,
    Poll { every: Duration },
}

/// What "archive" does on this server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum ArchiveMeans {
    /// Gmail: remove `INBOX` membership, the message stays in All Mail.
    DropInbox,
    /// Generic IMAP: move to a named folder.
    MoveToFolder(String),
    /// POP3: archiving exists only in our store.
    LocalOnly,
}

/// Which IMAP folder path plays which role, from `LIST (SPECIAL-USE)` plus name heuristics.
/// Paths not listed here become [`crate::LabelOrigin::Provider`] labels.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FolderRoles(pub Vec<(String, MailboxRole)>);

impl FolderRoles {
    /// The path serving `role`, if any.
    pub fn path(&self, role: MailboxRole) -> Option<&str> {
        self.0
            .iter()
            .find(|(_, r)| *r == role)
            .map(|(p, _)| p.as_str())
    }

    /// The role of `path`, if it has one.
    pub fn role(&self, path: &str) -> Option<MailboxRole> {
        self.0.iter().find(|(p, _)| p == path).map(|(_, r)| *r)
    }

    /// Where a message the server holds in `path` is filed here.
    ///
    /// `INBOX` by name, whatever the listing said, because RFC 3501 gives it that name on every
    /// server and matches it case-insensitively. Then the role the server gave the folder:
    /// `Sent`, `Trash`, `Spam`, `Archive`, `Drafts`. Any other folder — `Projects/2026`, one
    /// the user made — is [`MailboxRole::Archive`]: kept, and out of the inbox. There is no
    /// role per user folder, and none is needed to list one; that is what
    /// [`crate::Filter::InFolder`] is for. Filing it as `Inbox` instead, which is what the
    /// runtime did while only the inbox was fetched, would list every folder's mail there.
    pub fn filed_as(&self, path: &str) -> MailboxRole {
        if path.eq_ignore_ascii_case("INBOX") {
            return MailboxRole::Inbox;
        }
        self.role(path).unwrap_or(MailboxRole::Archive)
    }
}

/// Whether a capability is available.
///
/// Three-valued on purpose. `Absent` means the server did not advertise it; `Withdrawn` means it
/// advertised it and then misbehaved, which is a different fact and must not be undone by the
/// next capability refresh. Servers lie in both directions: UW IMAP advertises `UIDPLUS` and
/// omits `APPENDUID`, and Thunderbird trusting that deleted the wrong draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Supported {
    Yes,
    #[default]
    Absent,
    /// Advertised, then observed not to work. Latched: never re-enabled by an advertisement.
    Withdrawn,
}

impl Supported {
    /// Whether the capability may be used.
    pub fn usable(self) -> bool {
        matches!(self, Supported::Yes)
    }

    /// Record that the capability misbehaved. Latches, so a later `CAPABILITY` cannot undo it.
    pub fn withdraw(&mut self) {
        *self = Supported::Withdrawn;
    }
}

/// Whether this account may ever be told to expunge.
///
/// `Forbidden` is the default wherever labels are server-side, and it is not a performance
/// choice. Gmail routes `EXPUNGE` through a per-account `expungeBehavior` whose values include
/// `deleteForever`, and there is no capability, no `STATUS` item and no other way to read it over
/// IMAP. On an account set that way, `\Deleted` + `EXPUNGE` destroys mail irrecoverably, and a
/// local undo patch restores only our own row.
///
/// It guards [`crate::ProtoOp::Expunge`], expunging in general, and nothing flips it. A move on a
/// server without `MOVE` still expunges the original it has copied, never on Gmail. The other
/// exception is [`crate::ProtoOp::Destroy`]: the user's explicit "Delete forever" of mail in the
/// Trash or Spam folder, which the backend checks by the folder's role, and which on IMAP
/// expunges exactly its own UIDs (`UID EXPUNGE`, RFC 4315). Destroying there is what the user
/// asked for, so Gmail's `deleteForever` setting cannot make it worse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExpungeMeans {
    /// Never issue `EXPUNGE` of its own accord.
    #[default]
    Forbidden,
    /// The server deletes only what is flagged, and only in the selected mailbox.
    Allowed,
}

/// How many connections a server tolerates before it starts refusing or locking the account.
///
/// Gmail allows roughly fifteen simultaneous IMAP connections and punishes excess with a lockout
/// measured in hours, so this is a budget to stay under rather than a limit to discover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionBudget {
    pub max: u8,
}

impl Default for ConnectionBudget {
    fn default() -> Self {
        // One to watch, one to work. Raising this needs evidence that a server tolerates it.
        Self { max: 2 }
    }
}

/// Whether `CONDSTORE` is available, and `QRESYNC` on top of it.
///
/// Without `CONDSTORE`, noticing that a message was marked read in another client means
/// `FETCH 1:* (FLAGS)` across the whole mailbox on every poll. With it, one `CHANGEDSINCE`.
///
/// `QRESYNC` (RFC 7162, and it requires `CONDSTORE`) goes further: one `SELECT` returns what
/// changed *and* what was expunged since a known modseq, where otherwise finding deletions means
/// listing every UID in the mailbox. A level rather than a second flag because it is one: a
/// server cannot offer `QRESYNC` without `CONDSTORE`. Gmail offers `CONDSTORE` only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Condstore {
    Supported,
    Qresync,
    Absent,
}

impl Condstore {
    /// Whether `CHANGEDSINCE` may be sent: true at either level.
    pub fn changedsince(self) -> bool {
        matches!(self, Condstore::Supported | Condstore::Qresync)
    }
}

/// Whether the `MOVE` extension is available, or a copy/store/expunge dance is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveExt {
    Supported,
    Absent,
}
