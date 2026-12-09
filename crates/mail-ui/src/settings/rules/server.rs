//! The account's rules and vacation reply compiled to Sieve and installed on its server, as
//! `mailo sieve push` does: what every save on the Rules page ends with.
//!
//! What pushes is a context, [`Pusher`], so a test can answer for the server; the real one signs
//! in the way the command line does (`rules::server::pushed`). It runs on a blocking thread. A
//! server with no ManageSieve is not asked.
//!
//! A vacation reply kept where a JMAP or Graph server keeps one (`rules::server::away_server`)
//! is set there instead, through [`AwaySetter`], a context for the same reason.

use mail_core::client::Client;
use mail_core::client::rules::server::AwayServer;
use mail_domain::AccountPlan;
use mail_proto::sieve::Pushed;
use std::sync::Arc;

use mail_core::client::sync::Configured;
use mail_ui_kit::data::AccountRow;

/// Install an account's script: [`mail_core::client::RuleOps::push`], with the takeover decided. Given the
/// client by `Arc`, which is what a `Mail` is made over.
pub type Push =
    Arc<dyn Fn(&Client, &Configured, jiff::Timestamp) -> Result<Pushed, String> + Send + Sync>;

/// What puts rules on a server. The real one unless a test provided its own.
#[derive(Clone)]
pub struct Pusher(pub Push);

impl std::fmt::Debug for Pusher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pusher")
    }
}

impl Pusher {
    /// The server, signed in to as `mailo sieve push` signs in. Never replaces a script someone
    /// else made: the refusal says so, and the command line is where that is chosen.
    #[cfg(not(any(test, feature = "testing")))]
    pub fn server() -> Self {
        Self(Arc::new(|client, account, _now| {
            client
                .net()
                .push_rules(account)
                .map_err(mail_ui_kit::remedy::told)
        }))
    }

    /// Not in a test build: the real one reads the keyring and opens a socket, and a test that
    /// forgot to provide its own must fail in words rather than reach either.
    #[cfg(any(test, feature = "testing"))]
    pub fn server() -> Self {
        Self(Arc::new(|_, account, _| {
            Err(format!(
                "a test pushed {} without providing a Pusher; the real one reaches the server",
                account.address
            ))
        }))
    }
}

/// Set an account's kept vacation reply where its JMAP or Graph server keeps one:
/// [`mail_core::RuleOps::put_away`]. Given the client by `Arc`, which is what a `Mail` is made over.
pub type SetAway = Arc<dyn Fn(&Client, &Configured) -> Result<(), String> + Send + Sync>;

/// What sets a vacation reply on a JMAP or Graph server. The real one unless a test provided its
/// own; a Sieve server's reply goes with the rules, through [`Pusher`].
#[derive(Clone)]
pub struct AwaySetter(pub SetAway);

impl std::fmt::Debug for AwaySetter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AwaySetter")
    }
}

impl AwaySetter {
    /// The server, signed in to as `mailo vacation on` signs in.
    #[cfg(not(any(test, feature = "testing")))]
    pub fn server() -> Self {
        use mail_core::client::rules::server::PushDone;
        Self(Arc::new(|client, account| {
            match client.net().put_away(account) {
                PushDone::NotPushed(why) => Err(mail_ui_kit::remedy::told(why)),
                PushDone::Set { .. } | PushDone::Pushed { .. } => Ok(()),
            }
        }))
    }

    /// Not in a test build, as [`Pusher::server`] is not.
    #[cfg(any(test, feature = "testing"))]
    pub fn server() -> Self {
        Self(Arc::new(|_, account| {
            Err(format!(
                "a test set {}'s vacation reply without providing an AwaySetter; the real one \
                 reaches the server",
                account.address
            ))
        }))
    }
}

/// Where the account's vacation reply is kept on its server, or why it has nowhere to go, in a
/// sentence.
pub fn reach_away(plan: &AccountPlan) -> Result<AwayServer, String> {
    mail_core::client::rules::server::away_server(plan).map_err(|why| why.to_string())
}

/// Set `row`'s kept reply on its JMAP or Graph server through `set`. Blocking.
pub fn set_away(
    client: &Client,
    row: &AccountRow,
    set: &SetAway,
    now: jiff::Timestamp,
) -> Result<(), String> {
    set(client, &configured(client, row, now))
}

/// Whether the account's server can run rules at all, and why not, in a sentence.
pub fn reach(plan: &AccountPlan) -> Result<(), String> {
    mail_proto::sieve::endpoint(plan)
        .map(|_| ())
        .map_err(|why| why.to_string())
}

/// The account as the command line's push takes it: what the server was last seen to support.
pub fn configured(client: &Client, row: &AccountRow, now: jiff::Timestamp) -> Configured {
    Configured {
        id: row.id.clone(),
        address: row.address.clone(),
        plan: row.plan.clone(),
        caps: client.stored().caps(row.id.clone(), now),
        keep: mail_core::client::offline::Keep::default(),
        every: mail_core::client::offline::Every::default(),
        window: mail_core::client::offline::Window::default(),
        remove: mail_core::client::offline::Remove::default(),
        junk: mail_core::client::junk::Policy::default(),
    }
}

/// Push `row`'s rules and reply through `push`, and say what the server did. Blocking.
pub fn put(
    client: &Client,
    row: &AccountRow,
    push: &Push,
    now: jiff::Timestamp,
) -> Result<String, String> {
    reach(&row.plan)?;
    let account = configured(client, row, now);
    let pushed = push(client, &account, now)?;
    Ok(mail_os::said::rules::said(&account.address, &pushed))
}
