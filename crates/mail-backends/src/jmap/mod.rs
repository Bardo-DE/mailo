//! JMAP (RFC 8620, RFC 8621) over HTTPS: one session for reading, changing, searching and
//! listening.

mod client;
mod drafts;
mod extras;
mod pull;
mod push;
mod remote;

pub use client::{Client, find_session};

use super::Error;
use super::login::Login;
use mail_auth::TokenSource;
use mail_domain::{AccountId, AccountPlan, Incoming, JmapEmailId, RemoteRef, Retryable};
use mail_net::NetError;
use mail_net::time::Clock;
use mail_proto::jmap::{Identity, Mailboxes};
use std::sync::Arc;
use tokio::sync::Mutex;

/// One JMAP account's server.
pub struct Jmap {
    account: AccountId,
    session_url: String,
    http: reqwest::Client,
    login: Arc<Login>,
    clock: Clock,
    /// The session, once fetched. Dropped when the server refuses the credential, so the next
    /// use fetches it again.
    client: Mutex<Option<Client>>,
    /// The mailbox list, kept so an unchanged one is not fetched again.
    mailboxes: Mutex<Option<Mailboxes>>,
    identities: Mutex<Option<Vec<Identity>>>,
}

impl std::fmt::Debug for Jmap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Jmap")
            .field("account", &self.account)
            .field("session", &self.session_url)
            .finish_non_exhaustive()
    }
}

impl Jmap {
    pub fn new(
        account: AccountId,
        plan: &AccountPlan,
        tokens: Arc<dyn TokenSource>,
        clock: Clock,
    ) -> Result<Self, Error> {
        let Incoming::Jmap { session, auth } = &plan.incoming else {
            return Err(NetError::Unsupported("not a JMAP account".to_owned()).into());
        };
        Ok(Self {
            account,
            session_url: session.as_str().to_owned(),
            http: mail_net::http::http_client()?,
            login: Arc::new(Login::new(tokens, *auth, plan.username())),
            clock,
            client: Mutex::new(None),
            mailboxes: Mutex::new(None),
            identities: Mutex::new(None),
        })
    }

    /// Time every wait by `clock`.
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The session, fetched if there is none.
    pub async fn session(&self) -> Result<Client, Error> {
        let mut held = self.client.lock().await;
        if let Some(client) = &*held {
            return Ok(client.clone());
        }
        let client = Client::connect(&self.http, &self.session_url, self.login.clone()).await?;
        *held = Some(client.clone());
        Ok(client)
    }

    /// `result`, with the session forgotten if it failed in a way that may mean it is stale.
    async fn noted<T>(&self, result: Result<T, Error>) -> Result<T, Error> {
        if let Err(e) = &result
            && e.retry().needs_person()
        {
            *self.client.lock().await = None;
        }
        result
    }
}

/// The ids among `remotes` that are JMAP emails, each once.
fn email_ids(remotes: &[RemoteRef]) -> Vec<JmapEmailId> {
    let mut seen = std::collections::HashSet::new();
    remotes
        .iter()
        .filter_map(|remote| match remote {
            RemoteRef::Jmap { email_id } => Some(email_id),
            _ => None,
        })
        .filter(|id| seen.insert(*id))
        .cloned()
        .collect()
}

fn at(id: &JmapEmailId) -> RemoteRef {
    RemoteRef::Jmap {
        email_id: id.clone(),
    }
}
