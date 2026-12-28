//! Server-side rules: Sieve scripts (RFC 5228) and the ManageSieve protocol (RFC 5804) that
//! installs them.
//!
//! [`compile`] turns an account's rules and vacation reply into one script, and says which rules
//! it could not express; [`SieveSession`] is the sans-I/O client that puts that script on the
//! server. Neither decides *whether* to push — that is the caller's, which knows whether the
//! account's server offers ManageSieve at all (Gmail and Microsoft do not).

mod script;
mod session;
mod wire;

pub use script::{Compiled, Places, Unmappable, VacationPlaced, compile, quoted};
pub use session::{
    Active, Deleted, Offered, ScriptEntry, SieveCaps, SieveJob, SieveLogin, SieveOutcome,
    SieveSession, Takeover,
};

use mail_domain::{AccountPlan, AuthPlan, Endpoint, Incoming, OAuthIssuer, Tls};

/// What a push wrote, and what the server said to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pushed {
    pub compiled: Compiled,
    /// [`SieveOutcome::Installed`], [`SieveOutcome::Refused`] when another script is active and
    /// `takeover` did not allow replacing it, or [`SieveOutcome::Removed`] when there was nothing
    /// left to install.
    pub outcome: SieveOutcome,
}

/// What a push that went through left not running on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotRunning {
    /// Another script is the active one, so nothing was installed.
    OtherScript { active: String },
    /// The server's Sieve has no `vacation`, so no reply is sent.
    NoVacation,
    /// The reply has yet to begin and the server cannot test dates, so nothing will start it.
    ReplyNotBegun,
}

impl Pushed {
    /// What is kept here and does not run there; nothing when the server does all it was given.
    pub fn not_running(&self) -> Option<NotRunning> {
        if let SieveOutcome::Refused { active, .. } = &self.outcome {
            return Some(NotRunning::OtherScript {
                active: active.clone(),
            });
        }
        match self.compiled.vacation {
            VacationPlaced::Unsupported => Some(NotRunning::NoVacation),
            VacationPlaced::Outside => Some(NotRunning::ReplyNotBegun),
            VacationPlaced::Absent
            | VacationPlaced::Dated
            | VacationPlaced::Undated
            | VacationPlaced::Ended => None,
        }
    }
}

/// Why an account has no ManageSieve server to talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoSieve {
    /// Its mail is kept on this computer.
    Local,
    /// Its provider runs its own filters and offers no ManageSieve: Google and Microsoft. Their
    /// own filter and vacation settings are reached through their own APIs, which this client
    /// does not use; rules on these accounts run here.
    Provider(OAuthIssuer),
    /// It signs in in the browser, and ManageSieve is signed in to here with a password only.
    NoPassword,
}

impl std::fmt::Display for NoSieve {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NoSieve::Local => f.write_str("this account keeps its mail on this computer"),
            NoSieve::NoPassword => f.write_str(
                "this account signs in in the browser and ManageSieve needs a password, so its \
                 rules run in this client and it has no server-side vacation reply here",
            ),
            NoSieve::Provider(issuer) => write!(
                f,
                "{issuer:?} offers no ManageSieve, so this account's rules run in this client \
                 and it has no server-side vacation reply here"
            ),
        }
    }
}

/// The standard ManageSieve port (RFC 5804 §1.8).
pub const PORT: u16 = 4190;

/// The ManageSieve server an account's plan implies: its incoming host, on [`PORT`], with
/// `STARTTLS` required.
///
/// Required and never optional, because ManageSieve has no implicit-TLS port to prefer and the
/// rule that holds for IMAP and SMTP holds here: an upgrade that may silently not happen is one
/// an attacker chooses for you. A server that does not offer it is not signed in to.
pub fn endpoint(plan: &AccountPlan) -> Result<Endpoint, NoSieve> {
    if let AuthPlan::OAuth { issuer, .. } = &plan.auth {
        return Err(match issuer {
            OAuthIssuer::Google | OAuthIssuer::Microsoft => NoSieve::Provider(issuer.clone()),
            OAuthIssuer::Named(_) => NoSieve::NoPassword,
        });
    }
    let host = match &plan.incoming {
        Incoming::Local => return Err(NoSieve::Local),
        Incoming::Graph => return Err(NoSieve::Provider(OAuthIssuer::Microsoft)),
        // The host the mail is served from, which for JMAP is its session's: JMAP servers that
        // keep Sieve scripts commonly offer ManageSieve beside it, and one that does not
        // refuses the connection, which says so.
        Incoming::Imap(_) | Incoming::Pop3 { .. } | Incoming::Jmap { .. } => {
            match plan.incoming.served_from() {
                Some(host) => host,
                None => return Err(NoSieve::Local),
            }
        }
    };
    // The same providers signed in to with a password, which a manually added account can be.
    let provider = mail_domain::providers::by_host(&host);
    if let Some(issuer) = provider.and_then(|provider| provider.issuer.clone()) {
        return Err(NoSieve::Provider(issuer));
    }
    Ok(Endpoint {
        host,
        port: PORT,
        tls: Tls::StartTlsRequired,
    })
}
