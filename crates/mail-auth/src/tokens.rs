//! Keeping an account signed in for as long as a process runs, and the seam engines get tokens
//! through.
//!
//! An access token lasts about an hour. [`TokenSource`] is what an engine asks before every
//! operation, and again when a server refuses a token that looked valid: "give me the credential
//! to present", "renew it once, because it was refused". The engine takes tokens from nowhere
//! else. [`OAuthTokens`] is the source that renews in process, over the
//! account's secrets (the [`Vault`]).
//!
//! It holds each of the account's access tokens to the issuer's schedule, not the pass's: the
//! incoming one in a [`Held`] cell that the backend's session factory reads each time it
//! connects, and, for an account that sends through Graph, the separate Graph token, which lives
//! in the account's secrets where [`TokenSource::current`] reads it.

use crate::clients::OAuthClient;
use crate::oauth::{self, redeem_scope};
use crate::{Credential, CredentialError, Entry, SecretText, SecretTrouble, Slot, Vault};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{AccountPlan, AuthPlan, Incoming, OAuthIssuer, Outgoing, Retry, Retryable};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

type Answer<'a, T> = Pin<Box<dyn Future<Output = Result<T, CredentialError>> + Send + 'a>>;

/// Where a source reads the time.
///
/// A function rather than an argument, which is the one place this runtime does that, because
/// the source outlives every call that could pass one: a token expires in wall-clock time while
/// an `IDLE` sits parked or a first backfill runs for half an hour, and the `now` a pass began
/// with is stale by then. Injected, so a test fixes it, and a one-shot pass can hand in the
/// instant it was given.
pub type Now = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// Which of an account's access tokens an operation presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Token {
    /// The incoming server's: IMAP, and SMTP where the account submits over SMTP.
    Incoming,
    /// Microsoft Graph's, for an account whose plan says [`Outgoing::Graph`]. Anywhere else it
    /// is the incoming one, since that is what an SMTP submission authenticates with. An
    /// account that reads through Graph presents this one for [`Token::Incoming`] too.
    Sending,
}

/// What a second attempt is worth, after a server refused a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterRefusal {
    /// A new token was minted; the operation should be tried once more with it.
    TryAgain,
    /// The token refused is one this source minted after a refusal already. A third token would
    /// be refused for the same reason, and asking for it is a loop against the issuer.
    ///
    /// Nor is it the user's to fix by signing in again: the issuer has just stood by the grant,
    /// and a new sign-in mints the same token. See `mail_core::runtime::error::refused_fresh`.
    StillRefused,
    /// What was refused is not a token this source renews, a password: its refusal is the
    /// user's to answer.
    NotRenewable,
}

/// Where an engine gets the credential it presents.
///
/// The rule every engine follows (IMAP and SMTP `XOAUTH2`, Graph's bearer): [`ahead`] before an
/// operation; present [`current`]; if the server refuses the token (`NeedsReauth`), ask
/// [`after_refusal`] once and, on [`AfterRefusal::TryAgain`], run the operation once more; only
/// then report that the account needs signing in.
///
/// [`ahead`]: TokenSource::ahead
/// [`current`]: TokenSource::current
/// [`after_refusal`]: TokenSource::after_refusal
pub trait TokenSource: Send + Sync {
    /// Renew `token` if it is inside the refresh margin, before anything presents it. No network
    /// and no keyring when it is not.
    fn ahead<'a>(&'a self, token: Token) -> Answer<'a, ()>;

    /// A server refused `token`. Renew it once, unless this source already has.
    fn after_refusal<'a>(&'a self, token: Token) -> Answer<'a, AfterRefusal>;

    /// The credential to present for `token` now.
    fn current<'a>(&'a self, token: Token) -> Answer<'a, Credential>;
}

/// The incoming credential, shared between a source and whatever opens sessions with it.
///
/// A cell rather than a value because the backend's session factory is built once and called
/// on every connection: capturing the credential itself is how a watch came to present its first
/// token for ever.
#[derive(Debug, Clone)]
pub struct Held(Arc<Mutex<Credential>>);

impl Held {
    pub fn new(credential: Credential) -> Self {
        Self(Arc::new(Mutex::new(credential)))
    }

    /// The credential to sign in with now.
    pub fn current(&self) -> Credential {
        self.lock().clone()
    }

    fn replace(&self, credential: Credential) {
        *self.lock() = credential;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Credential> {
        // A poisoned cell still holds a whole credential: nothing panics while writing one.
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// A credential nothing renews: a password, a pasted token, or a sign-in this installation has no
/// client id for.
impl TokenSource for Held {
    fn ahead<'a>(&'a self, _: Token) -> Answer<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn after_refusal<'a>(&'a self, _: Token) -> Answer<'a, AfterRefusal> {
        Box::pin(async { Ok(AfterRefusal::NotRenewable) })
    }

    fn current<'a>(&'a self, _: Token) -> Answer<'a, Credential> {
        Box::pin(async { Ok(Held::current(self)) })
    }
}

/// What an account sends with where nothing renews it, read from the vault each time it is
/// presented.
pub struct Stored {
    secrets: Vault,
    account: AccountId,
    /// Whether what it receives with sends too, where nothing of its own is kept for sending.
    shared: bool,
}

// By hand: the vault holds secrets.
impl std::fmt::Debug for Stored {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stored")
            .field("account", &self.account)
            .field("shared", &self.shared)
            .finish_non_exhaustive()
    }
}

impl Stored {
    /// Most servers take one password for both directions; a few hosts really do differ, and
    /// Graph never takes the incoming server's.
    pub fn new(account: AccountId, plan: &AccountPlan, secrets: Vault) -> Self {
        Self {
            secrets,
            account,
            shared: plan.outgoing != Outgoing::Graph,
        }
    }

    async fn get(&self, slot: Slot) -> Result<Credential, CredentialError> {
        Ok(self.secrets.get(&Entry::new(&self.account, slot)).await?)
    }
}

impl TokenSource for Stored {
    fn ahead<'a>(&'a self, _: Token) -> Answer<'a, ()> {
        Box::pin(async { Ok(()) })
    }

    fn after_refusal<'a>(&'a self, _: Token) -> Answer<'a, AfterRefusal> {
        Box::pin(async { Ok(AfterRefusal::NotRenewable) })
    }

    fn current<'a>(&'a self, token: Token) -> Answer<'a, Credential> {
        Box::pin(async move {
            match token {
                Token::Incoming => self.get(Slot::IncomingPassword).await,
                Token::Sending => match self.get(Slot::OutgoingPassword).await {
                    Err(_) if self.shared => self.get(Slot::IncomingPassword).await,
                    kept => kept,
                },
            }
        })
    }
}

/// How long before an access token expires it counts as due, in seconds: renewed, and not presented
/// again, so none expires on its way to a server.
const RENEW_MARGIN: i64 = 60;

fn is_due(expires_at: Timestamp, now: Timestamp) -> bool {
    expires_at.as_second() - now.as_second() <= RENEW_MARGIN
}

/// The refresh token to spend, when `credential` is an OAuth one that is due; none for a password,
/// which does not expire on a schedule, and for a token with time left.
fn due_refresh(credential: &Credential, now: Timestamp) -> Option<SecretText> {
    match credential {
        Credential::OAuth {
            refresh,
            expires_at,
            ..
        } if is_due(*expires_at, now) => Some(refresh.clone()),
        _ => None,
    }
}

/// Whether `credential` can be used as it stands.
pub fn is_fresh(credential: &Credential, now: Timestamp) -> bool {
    due_refresh(credential, now).is_none()
}

/// The scopes to name when renewing the access token the incoming server signs in with.
///
/// Empty when the sign-in was for one resource, which asks for what it was for: Google's
/// `mail.google.com`, or Exchange's IMAP and SMTP together. A sign-in that also consented to a
/// second resource (Graph's `Mail.Send`) must name the first one's scopes on every refresh:
/// Microsoft issues each access token for one resource and refuses a request that spans two
/// (`AADSTS28003`).
///
/// The incoming resource is the one that is not Graph's, wherever the sign-in listed it: a
/// renewal that took the first resource named would mint a Graph token for IMAP from a sign-in
/// that happened to list Graph first, and a bare `User.Read`, which Microsoft reads as Graph's,
/// would put a second resource in the request.
///
/// Only Microsoft divides a sign-in that way. Any other issuer's access token covers all the
/// person agreed to, and naming a part of it would lose the rest.
pub fn incoming_scopes(issuer: &OAuthIssuer, scopes: &[String]) -> Vec<String> {
    if *issuer != OAuthIssuer::Microsoft {
        return Vec::new();
    }
    let resources: Vec<&str> = scopes.iter().filter_map(|s| resource_of(s)).collect();
    let Some(incoming) = resources
        .iter()
        .find(|r| **r != mail_domain::providers::graph().host)
    else {
        // Graph's alone, or no resource at all: one resource, asked for as it was.
        return Vec::new();
    };
    if resources.iter().all(|r| r == incoming) {
        // The common case, and the shape `redeem_scope` leaves unnamed.
        return redeem_scope(scopes)
            .map(|chosen| chosen.split(' ').map(str::to_owned).collect())
            // no scope chosen is no scopes
            .unwrap_or_default();
    }
    scopes
        .iter()
        .filter(|s| resource_of(s).is_none_or(|r| r == *incoming))
        .cloned()
        .collect()
}

/// The tenant an access token was issued in: its `tid` claim, when the token is a JWT that
/// carries one.
///
/// Read, not verified. The token came straight from the issuer over TLS, and what is read here
/// only chooses how an account is set up (`presets::microsoft_account`); it grants nothing, so a
/// forged one would only misconfigure the forger's own account. A work or school account's
/// tokens are JWTs naming its organisation's tenant; a personal account's are opaque and name
/// none, which is `None` here, and the caller falls back on the address.
pub fn tenant_of(credential: &Credential) -> Option<String> {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let Credential::OAuth { access, .. } = credential else {
        return None;
    };
    let claims = access.expose().split('.').nth(1)?;
    // Claims that are not base64url are no JWT's, and name no tenant.
    let decoded = URL_SAFE_NO_PAD.decode(claims.trim_end_matches('=')).ok()?;
    // Nor do claims that are not JSON.
    let claims: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
    claims
        .get("tid")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

/// The resource a scope is for: the host of one written as a URL, Graph's for a bare permission
/// such as `User.Read` (Microsoft's default resource), and none for the OpenID Connect scopes,
/// which every resource's token request may carry.
fn resource_of(scope: &str) -> Option<&str> {
    if let Some(rest) = scope.strip_prefix("https://") {
        return rest.split('/').next();
    }
    match scope {
        "openid" | "profile" | "email" | "offline_access" => None,
        _ => Some(mail_domain::providers::graph().host.as_str()),
    }
}

/// Spend `refresh_token` on a new access token, naming `scopes` when there are any. The refresh
/// token is carried through when the issuer does not rotate it: dropping it would log the user
/// out at the next expiry.
pub(crate) async fn refresh(
    client: &OAuthClient,
    refresh_token: &SecretText,
    scopes: &[String],
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    oauth::renew(client, refresh_token, scopes, now)
        .await?
        .credential(Some(refresh_token.clone()))
        .ok_or(CredentialError::NoTokenIssued)
}

/// An access token for `scopes`, minted from a browser sign-in's refresh token and kept nowhere:
/// what a service beside the mail asks with. The kept sign-in is not written, so a refusal leaves
/// mail as it was. Where one sign-in's token covers one resource (Microsoft's), this is how
/// another resource is reached, and how it is learned whether the person has agreed to it.
pub async fn mint(
    client: &OAuthClient,
    credential: &Credential,
    scopes: &[String],
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    let Credential::OAuth { refresh: kept, .. } = credential else {
        return Err(CredentialError::NotABrowserSignIn);
    };
    refresh(client, kept, scopes, now).await
}

/// Bring a credential up to date before it is used, storing whatever comes back.
///
/// Returns the credential to authenticate with. A password is returned untouched: this is the
/// one place that knows expiry is an OAuth concept, and making the caller ask first would put
/// that knowledge in every caller. `scopes` are the account plan's.
pub async fn renew(
    account: AccountId,
    client: &OAuthClient,
    scopes: &[String],
    credential: Credential,
    secrets: &Vault,
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    let Some(refresh_token) = due_refresh(&credential, now) else {
        return Ok(credential);
    };
    renew_incoming(
        account,
        client,
        &incoming_scopes(&client.issuer, scopes),
        &refresh_token,
        secrets,
        now,
    )
    .await
}

/// Spend `refresh_token` on a new incoming access token, whatever the old one's expiry said, and
/// keep it.
async fn renew_incoming(
    account: AccountId,
    client: &OAuthClient,
    scopes: &[String],
    refresh_token: &SecretText,
    secrets: &Vault,
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    let renewed = refresh(client, refresh_token, scopes, now).await?;
    // A refresh token the issuer rotated is in `renewed`, so it is saved here too: the sign-in's
    // credential is the one entry, and the Graph token is spent from it.
    secrets
        .set(&Entry::new(&account, Slot::IncomingPassword), &renewed)
        .await?;
    Ok(renewed)
}

/// What an account's Graph token has to be good for, which decides the scopes it is minted with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphReach {
    /// Sending only: an account that reads over IMAP. See [`mint_graph`] for why only
    /// `Mail.Send` is named.
    Send,
    /// Reading and sending: an account whose plan says [`mail_domain::Incoming::Graph`]. Its
    /// sign-in consented to `Mail.ReadWrite` because the preset asked for it, so naming it is
    /// safe, and one token then serves both directions.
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

    fn scopes(self) -> Vec<String> {
        let mut scopes = vec![
            mail_domain::providers::graph()
                .send_scope
                .as_str()
                .to_owned(),
        ];
        if self == GraphReach::ReadAndSend {
            scopes.insert(
                0,
                mail_domain::providers::graph()
                    .write_scope
                    .as_str()
                    .to_owned(),
            );
        }
        scopes.push("offline_access".to_owned());
        scopes
    }
}

/// A Graph access token for an account that sends through [`Outgoing::Graph`], or reads through
/// [`Incoming::Graph`].
///
/// Kept as the account's *outgoing* credential, beside the incoming one for Exchange's IMAP:
/// Microsoft's tokens are each for one resource, so an account that reads over IMAP and sends
/// through Graph holds two. Minted from the sign-in's refresh token the first time, and from its
/// own after that; a still-valid one is returned without touching the network.
pub async fn graph_token(
    account: AccountId,
    client: &OAuthClient,
    reach: GraphReach,
    secrets: &Vault,
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    let held = kept_graph(secrets, account.clone()).await?;
    let refresh_token = match held {
        Some(held @ Credential::OAuth { .. }) => match due_refresh(&held, now) {
            None => return Ok(held),
            Some(refresh_token) => refresh_token,
        },
        // A password here is left over from an SMTP setup, and none at all is a first mint; the
        // sign-in's token is spent either way.
        _ => sign_in_refresh(secrets, account.clone()).await?,
    };
    mint_graph(account, client, reach, &refresh_token, secrets, now).await
}

/// The refresh token a new Graph token is minted from: the Graph token's own, or the sign-in's.
async fn graph_refresh(secrets: &Vault, account: AccountId) -> Result<SecretText, CredentialError> {
    match kept_graph(secrets, account.clone()).await? {
        Some(Credential::OAuth { refresh, .. }) => Ok(refresh),
        _ => sign_in_refresh(secrets, account).await,
    }
}

/// The Graph token kept as the account's outgoing credential, or `None` when there is none to
/// use yet.
///
/// None kept is the ordinary first mint, from the sign-in's refresh token, and nothing to warn
/// about. A keyring that did not answer is the error itself: minting from the sign-in would ask
/// the same keyring, and the account waits for it as it does for any other read.
async fn kept_graph(
    secrets: &Vault,
    account: AccountId,
) -> Result<Option<Credential>, CredentialError> {
    let key = Entry::new(&account, Slot::OutgoingPassword);
    match secrets.get(&key).await {
        Ok(held) => Ok(Some(held)),
        Err(why) => match SecretTrouble::of_vault(&why) {
            SecretTrouble::Absent => Ok(None),
            SecretTrouble::Unreachable(_) => Err(why.into()),
        },
    }
}

/// Spend `refresh_token` on a Graph token, and keep it as the account's outgoing credential.
///
/// Named with Graph's scope alone: one resource per request, or Microsoft refuses it.
///
/// For a sending-only account only `Mail.Send` is named, not `Mail.ReadWrite` too, although a
/// message over 4 MB needs it: Microsoft's token carries every permission already consented to
/// for the resource, not only the ones named, while naming one that was never consented to, as
/// a sign-in from before `send_through_graph` asked for it was not, would fail the refresh, and
/// with it every send. An account that reads through Graph has always asked for both.
async fn mint_graph(
    account: AccountId,
    client: &OAuthClient,
    reach: GraphReach,
    refresh_token: &SecretText,
    secrets: &Vault,
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    let minted = refresh(client, refresh_token, &reach.scopes(), now).await?;
    secrets
        .set(&Entry::new(&account, Slot::OutgoingPassword), &minted)
        .await?;
    Ok(minted)
}

/// The refresh token the browser sign-in stored.
async fn sign_in_refresh(
    secrets: &Vault,
    account: AccountId,
) -> Result<SecretText, CredentialError> {
    match secrets
        .get(&Entry::new(&account, Slot::IncomingPassword))
        .await?
    {
        Credential::OAuth { refresh, .. } => Ok(refresh),
        _ => Err(CredentialError::NotAMicrosoftSignIn),
    }
}

/// What this source has already spent, so that nothing it does can become a loop.
#[derive(Debug, Default)]
struct Spent {
    /// The access token a refusal last minted, per token. Refused again, it is not renewed again.
    incoming: Option<SecretText>,
    sending: Option<SecretText>,
    /// The issuer's own refusal to renew, per token. It does not change within a process: the
    /// grant is revoked or expired, and only the user signing in again brings it back. Per token,
    /// because an administrator can withdraw consent to Graph's `Mail.Send` and leave IMAP be.
    refused_incoming: Option<String>,
    refused_sending: Option<String>,
}

/// One OAuth account's tokens, kept fresh in process.
pub struct OAuthTokens {
    account: AccountId,
    address: String,
    client: OAuthClient,
    incoming_scopes: Vec<String>,
    outgoing: Outgoing,
    incoming: Incoming,
    secrets: Vault,
    held: Held,
    /// The Graph token last read or minted, so that presenting it for one request after another
    /// does not ask the keyring each time.
    graph: Mutex<Option<Credential>>,
    now: Now,
    spent: Mutex<Spent>,
    /// Held across a renewal, so two sessions finding the token due at once spend its refresh
    /// token once: an issuer that rotates them (Microsoft) takes the second spend of the same one
    /// as theft, and revokes the sign-in.
    renewing: tokio::sync::Mutex<()>,
}

// By hand: the client carries an application secret and the cell a credential.
impl std::fmt::Debug for OAuthTokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OAuthTokens")
            .field("account", &self.account)
            .field("issuer", &self.client.issuer)
            .finish()
    }
}

impl OAuthTokens {
    /// A source for `plan`'s account, around the incoming credential in `held`.
    ///
    /// Reads the wall clock until told otherwise by [`OAuthTokens::with_clock`].
    pub fn new(
        account: AccountId,
        plan: &AccountPlan,
        client: OAuthClient,
        secrets: Vault,
        held: Held,
    ) -> Self {
        let incoming_scopes = match &plan.auth {
            AuthPlan::OAuth { issuer, scopes } => incoming_scopes(issuer, scopes),
            AuthPlan::Password { .. } => Vec::new(),
        };
        Self {
            account,
            address: plan.address.clone(),
            client,
            incoming_scopes,
            outgoing: plan.outgoing.clone(),
            incoming: plan.incoming.clone(),
            secrets,
            held,
            graph: Mutex::new(None),
            now: Arc::new(Timestamp::now),
            spent: Mutex::new(Spent::default()),
            renewing: tokio::sync::Mutex::new(()),
        }
    }

    /// Read the time from `now` instead of the wall clock.
    pub fn with_clock(mut self, now: Now) -> Self {
        self.now = now;
        self
    }

    /// The incoming credential's cell, for the session factory to read.
    pub fn held(&self) -> Held {
        self.held.clone()
    }

    async fn ahead_of(&self, token: Token) -> Result<(), CredentialError> {
        // Whoever waited here finds the token the one before renewed, no longer due.
        let _turn = self.renewing.lock().await;
        let token = self.which(token);
        self.refused(token)?;
        let now = (self.now)();
        match token {
            Token::Incoming => {
                let Some(refresh_token) = due_refresh(&self.held.current(), now) else {
                    return Ok(());
                };
                self.incoming(&refresh_token, now).await.map(|_| ())
            }
            Token::Sending => {
                if let Some(kept) = &*self.graph()
                    && due_refresh(kept, now).is_none()
                {
                    return Ok(());
                }
                let minted = graph_token(
                    self.account.clone(),
                    &self.client,
                    self.reach(),
                    &self.secrets,
                    now,
                )
                .await;
                let minted = self.judge(Token::Sending, minted)?;
                *self.graph() = Some(minted);
                Ok(())
            }
        }
    }

    async fn after_refused(&self, token: Token) -> Result<AfterRefusal, CredentialError> {
        let _turn = self.renewing.lock().await;
        let token = self.which(token);
        self.refused(token)?;
        let now = (self.now)();
        match token {
            Token::Incoming => {
                let Credential::OAuth {
                    access, refresh, ..
                } = self.held.current()
                else {
                    // A password is not renewed; its refusal is the user's to answer.
                    return Ok(AfterRefusal::NotRenewable);
                };
                if self.spent().incoming.as_ref().map(SecretText::expose) == Some(access.expose()) {
                    return Ok(AfterRefusal::StillRefused);
                }
                let renewed = self.incoming(&refresh, now).await?;
                self.spent().incoming = access_of(&renewed);
            }
            Token::Sending => {
                let held = kept_graph(&self.secrets, self.account.clone()).await?;
                if let Some(Credential::OAuth { access, .. }) = &held
                    && self.spent().sending.as_ref().map(SecretText::expose)
                        == Some(access.expose())
                {
                    return Ok(AfterRefusal::StillRefused);
                }
                let refresh_token = graph_refresh(&self.secrets, self.account.clone()).await?;
                let minted = mint_graph(
                    self.account.clone(),
                    &self.client,
                    self.reach(),
                    &refresh_token,
                    &self.secrets,
                    now,
                )
                .await;
                let minted = self.judge(Token::Sending, minted)?;
                self.spent().sending = access_of(&minted);
                *self.graph() = Some(minted);
            }
        }
        Ok(AfterRefusal::TryAgain)
    }

    /// Renew the incoming token from `refresh_token`, and hand the result to the sessions.
    async fn incoming(
        &self,
        refresh_token: &SecretText,
        now: Timestamp,
    ) -> Result<Credential, CredentialError> {
        let renewed = renew_incoming(
            self.account.clone(),
            &self.client,
            &self.incoming_scopes,
            refresh_token,
            &self.secrets,
            now,
        )
        .await;
        let renewed = self.judge(Token::Incoming, renewed)?;
        self.held.replace(renewed.clone());
        Ok(renewed)
    }

    /// Remember an issuer's refusal, and say it the way the user can act on.
    ///
    /// Anything else, an issuer that could not be reached, passes through as it is, and is
    /// tried again at the next operation.
    fn judge(
        &self,
        token: Token,
        outcome: Result<Credential, CredentialError>,
    ) -> Result<Credential, CredentialError> {
        let e = match outcome {
            Ok(credential) => return Ok(credential),
            Err(e) => e,
        };
        if !matches!(e.retry(), Retry::NeedsReauth) {
            return Err(e);
        }
        let said = e.to_string();
        let mut spent = self.spent();
        match token {
            Token::Incoming => spent.refused_incoming = Some(said.clone()),
            Token::Sending => spent.refused_sending = Some(said.clone()),
        }
        Err(CredentialError::SignInRefused {
            address: self.address.clone(),
            said,
        })
    }

    /// The refusal already heard for `token`, if there was one, so it is not asked again.
    fn refused(&self, token: Token) -> Result<(), CredentialError> {
        let spent = self.spent();
        let refused = match token {
            Token::Incoming => &spent.refused_incoming,
            Token::Sending => &spent.refused_sending,
        };
        match refused {
            Some(said) => Err(CredentialError::SignInRefused {
                address: self.address.clone(),
                said: said.clone(),
            }),
            None => Ok(()),
        }
    }

    /// `token` as this account actually has it: Graph's own only where Graph is used.
    ///
    /// An account that reads through Graph presents Graph's token for everything, so its
    /// incoming token *is* the Graph one: one token, one resource, both directions.
    fn which(&self, token: Token) -> Token {
        match (token, &self.incoming, &self.outgoing) {
            (_, Incoming::Graph, _) => Token::Sending,
            (Token::Sending, _, Outgoing::Graph) => Token::Sending,
            _ => Token::Incoming,
        }
    }

    fn reach(&self) -> GraphReach {
        match self.incoming {
            Incoming::Graph => GraphReach::ReadAndSend,
            _ => GraphReach::Send,
        }
    }

    fn sending_key(&self) -> Entry {
        Entry::new(&self.account, Slot::OutgoingPassword)
    }

    fn graph(&self) -> std::sync::MutexGuard<'_, Option<Credential>> {
        // One credential, written whole: a poisoned lock still holds a coherent value.
        self.graph
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn spent(&self) -> std::sync::MutexGuard<'_, Spent> {
        // Four `Option`s, each written whole: a poisoned lock still holds a coherent value.
        self.spent
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl TokenSource for OAuthTokens {
    fn ahead<'a>(&'a self, token: Token) -> Answer<'a, ()> {
        Box::pin(self.ahead_of(token))
    }

    fn after_refusal<'a>(&'a self, token: Token) -> Answer<'a, AfterRefusal> {
        Box::pin(self.after_refused(token))
    }

    fn current<'a>(&'a self, token: Token) -> Answer<'a, Credential> {
        Box::pin(async move {
            match self.which(token) {
                Token::Incoming => Ok(self.held.current()),
                Token::Sending => {
                    let kept = self.graph().clone();
                    match kept {
                        Some(kept) => Ok(kept),
                        None => Ok(self.secrets.get(&self.sending_key()).await?),
                    }
                }
            }
        })
    }
}

fn access_of(credential: &Credential) -> Option<SecretText> {
    match credential {
        Credential::OAuth { access, .. } => Some(access.clone()),
        // Not an OAuth sign-in: nothing to renew. A pasted bearer has no refresh by definition,
        // and neither has a kind this build does not know.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No Graph token kept yet is the first mint, not a failure; a keyring that does not answer
    /// is the failure, and is not taken for an empty one.
    #[tokio::test]
    async fn no_kept_graph_token_is_a_first_mint_and_an_unreachable_keyring_is_an_error() {
        let account = mail_domain::id::account_id_from_uuid(uuid::uuid!(
            "00000000-0000-4000-8000-0000000000a1"
        ));
        let empty = Vault::in_memory();
        assert!(kept_graph(&empty, account.clone()).await.unwrap().is_none());

        let down = Vault::unavailable();
        let why = kept_graph(&down, account).await.unwrap_err();
        assert_eq!(
            SecretTrouble::of(&why),
            SecretTrouble::Unreachable("the keyring is not reachable")
        );
    }

    /// A Graph token that is not due is read from the keyring once, however many requests
    /// present it.
    #[tokio::test]
    async fn a_graph_token_not_yet_due_is_read_from_the_keyring_once() {
        let now = Timestamp::UNIX_EPOCH;
        let account = mail_domain::id::account_id_from_uuid(uuid::uuid!(
            "00000000-0000-4000-8000-0000000000a1"
        ));
        let token = |access: &str| Credential::OAuth {
            access: SecretText::new(access.to_owned()),
            refresh: SecretText::new("r1".to_owned()),
            expires_at: now + jiff::SignedDuration::from_hours(1),
            granted: None,
        };
        let kept = Entry::new(&account, Slot::OutgoingPassword);
        let secrets = Vault::in_memory();
        secrets.blocking_set(&kept, &token("first")).unwrap();
        let preset = mail_domain::presets::microsoft_preset("me@example.test", now);
        let source = OAuthTokens::new(
            account,
            &mail_domain::presets::receive_through_graph(preset).plan,
            crate::clients::entry(&mail_domain::OAuthIssuer::Microsoft, "client-id", None).unwrap(),
            secrets.clone(),
            Held::new(token("sign-in")),
        )
        .with_clock(Arc::new(move || now));
        source.ahead(Token::Incoming).await.unwrap();

        secrets.blocking_set(&kept, &token("second")).unwrap();
        source.ahead(Token::Incoming).await.unwrap();
        let presented = access_of(&source.current(Token::Incoming).await.unwrap());
        assert_eq!(presented.unwrap().expose(), "first");
    }

    fn scopes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn a_two_resource_sign_in_renews_the_incoming_token_with_the_first_resources_scopes() {
        assert_eq!(
            incoming_scopes(
                &OAuthIssuer::Microsoft,
                &scopes(&[
                    "https://outlook.office.com/IMAP.AccessAsUser.All",
                    "offline_access",
                    "openid",
                    "https://graph.microsoft.com/Mail.Send",
                ])
            ),
            scopes(&[
                "https://outlook.office.com/IMAP.AccessAsUser.All",
                "offline_access",
                "openid"
            ])
        );
        // One resource: nothing is named, and the renewal asks for what the sign-in was for.
        assert!(
            incoming_scopes(
                &OAuthIssuer::Microsoft,
                &scopes(&[
                    "https://outlook.office.com/IMAP.AccessAsUser.All",
                    "https://outlook.office.com/SMTP.Send",
                    "offline_access",
                ])
            )
            .is_empty()
        );
        assert!(
            incoming_scopes(
                &OAuthIssuer::Google,
                &scopes(&["https://mail.google.com/", "email"])
            )
            .is_empty()
        );
    }

    /// Another server's scopes are its own words, and none is left out of a renewal by being read
    /// as Microsoft's.
    #[test]
    fn an_added_providers_renewal_names_no_scope() {
        let home = OAuthIssuer::try_from("home".to_owned()).unwrap();
        let mixed = scopes(&["https://mail.example/imap", "smtp", "offline_access"]);
        assert!(incoming_scopes(&home, &mixed).is_empty());
    }

    /// The order a sign-in listed its scopes in does not choose the incoming resource, and a
    /// bare Graph permission (`User.Read`, read as Graph's) is Graph's, not a second resource
    /// riding along with IMAP's.
    #[test]
    fn the_incoming_token_is_never_graphs_whatever_the_order() {
        let imap = scopes(&[
            "https://outlook.office.com/IMAP.AccessAsUser.All",
            "https://outlook.office.com/SMTP.Send",
            "offline_access",
            "openid",
        ]);
        let mut graph_first = scopes(&[
            "https://graph.microsoft.com/Mail.Send",
            "https://graph.microsoft.com/Mail.ReadWrite",
        ]);
        graph_first.extend(imap.clone());
        assert_eq!(incoming_scopes(&OAuthIssuer::Microsoft, &graph_first), imap);

        let mut with_profile = imap.clone();
        with_profile.push("User.Read".to_owned());
        assert_eq!(
            incoming_scopes(&OAuthIssuer::Microsoft, &with_profile),
            imap
        );

        // The plan an IMAP-reading, Graph-sending account carries.
        let sending = scopes(&[
            "https://outlook.office.com/IMAP.AccessAsUser.All",
            "offline_access",
            "openid",
            "https://graph.microsoft.com/Mail.Send",
            "https://graph.microsoft.com/Mail.ReadWrite",
            "https://graph.microsoft.com/User.Read",
        ]);
        assert_eq!(
            incoming_scopes(&OAuthIssuer::Microsoft, &sending),
            scopes(&[
                "https://outlook.office.com/IMAP.AccessAsUser.All",
                "offline_access",
                "openid"
            ])
        );
    }

    /// A JWT's tenant is read; an opaque token, a malformed one and a password name none.
    #[test]
    fn the_tenant_is_read_from_a_jwt_and_from_nothing_else() {
        use base64::Engine as _;
        let jwt = |claims: &str| {
            let part = |text: &str| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(text);
            Credential::OAuth {
                access: SecretText::new(format!(
                    "{}.{}.signature",
                    part(r#"{"alg":"RS256","typ":"JWT"}"#),
                    part(claims)
                )),
                refresh: SecretText::new("r".to_owned()),
                expires_at: Timestamp::UNIX_EPOCH,
                granted: None,
            }
        };
        let tid = "0b5f3c2e-1d4a-4f6b-9c8d-7e6f5a4b3c2d";
        assert_eq!(
            tenant_of(&jwt(format!(
                r#"{{"tid":"{tid}","upn":"me@example.test"}}"#
            )
            .as_str())),
            Some(tid.to_owned())
        );
        assert_eq!(tenant_of(&jwt(r#"{"upn":"me@example.test"}"#)), None);
        let opaque = Credential::OAuth {
            access: SecretText::new("EwBwA8l6BAAU-opaque".to_owned()),
            refresh: SecretText::new("r".to_owned()),
            expires_at: Timestamp::UNIX_EPOCH,
            granted: None,
        };
        assert_eq!(tenant_of(&opaque), None);
        assert_eq!(
            tenant_of(&Credential::Password(SecretText::new("hunter2".to_owned()))),
            None
        );
    }

    #[test]
    fn a_token_is_due_inside_the_margin_and_a_password_never_is() {
        let now = Timestamp::from_second(1_700_000_000).unwrap();
        let oauth = |seconds: i64| Credential::OAuth {
            access: SecretText::new("a"),
            refresh: SecretText::new("the-refresh-token"),
            expires_at: now + jiff::SignedDuration::from_secs(seconds),
            granted: None,
        };
        assert!(is_fresh(&oauth(30 * 60), now));
        assert!(is_fresh(&oauth(61), now));
        assert_eq!(
            due_refresh(&oauth(60), now)
                .as_ref()
                .map(SecretText::expose),
            Some("the-refresh-token")
        );
        // The state every OAuth account reached an hour after setup.
        assert!(!is_fresh(&oauth(-7200), now));
        assert!(is_fresh(&Credential::Password(SecretText::new("p")), now));
    }

    #[test]
    fn a_held_credential_debug_does_not_print_the_token() {
        let held = Held::new(Credential::OAuth {
            access: SecretText::new("ya29.secret-access"),
            refresh: SecretText::new("1//secret-refresh"),
            expires_at: Timestamp::UNIX_EPOCH,
            granted: None,
        });
        let rendered = format!("{held:?}");
        assert!(!rendered.contains("secret-access"), "{rendered}");
        assert!(!rendered.contains("secret-refresh"), "{rendered}");
    }
}
