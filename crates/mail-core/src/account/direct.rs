//! Signing in straight in the browser: no form and no review, as a sign-in link on the web does.
//!
//! A provider whose accounts sign in with an OAuth redirect needs nothing typed: the browser page
//! is the whole conversation, and the issuer says afterwards whose account it was. So a front end
//! that knows the issuer ("Google") can open the page, wait for the loopback redirect (RFC 8252)
//! and add the account with the services the review step keeps (mail), with nothing of its own
//! on screen but a way to cancel. [`sign_in_with`] is that, from the pieces the add-account step
//! uses: [`super::oauth_client`], the runtime's browser sign-in, and [`super::add_receiving`] with
//! the credential already obtained.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use jiff::Timestamp;
use mail_auth::authorize::{SignInFault, Whom, identity_scopes, sign_in_told, whoami};
use mail_domain::presets::{self, Preset};
use mail_domain::{AccountPlan, AuthPlan};

use mail_auth::ClientRegistry;
use mail_domain::OAuthIssuer;
use mail_domain::providers::{Provider, Providers};
use mail_store::Store;

use mail_logic::account::Mode;

use super::{
    Added, Credentials, Receive, Requested, Setup, add_receiving, oauth_client, with_current_scopes,
};
use crate::environment::Environment;

/// Why a direct sign-in ended without an account. Each says itself in plain words
/// (`Display`); what to offer next is the front end's.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SignInError {
    /// This installation has no OAuth client for the issuer, so its page cannot be opened.
    #[error("Mail has no sign-in set up for {}.", named(.0))]
    NoClient(OAuthIssuer),
    /// The account does not sign in with this issuer.
    #[error("Mail can't sign in to this account with {}.", named(.0))]
    NotMail(OAuthIssuer),
    /// The person closed or denied the sign-in on the issuer's page.
    #[error("Sign-in cancelled")]
    Declined,
    /// The issuer would not let the sign-in be made, in its own words.
    #[error("Couldn't sign in: {0}")]
    Refused(String),
    /// The sign-in was cancelled here, before the browser came back.
    #[error("Sign-in cancelled")]
    Cancelled,
    /// No browser came back in time.
    #[error("The sign-in took too long. Try again when you're ready.")]
    TimedOut,
    /// The person signed in again as someone other than the account that asked.
    #[error("You signed in as {signed}, not {asked}.")]
    OtherAccount { asked: String, signed: String },
    /// A provider the person added answered with an address that is not one of its own.
    #[error("You signed in as {signed}, which isn't an address {provider} is set up for.")]
    NotItsAddress { signed: String, provider: String },
    /// No browser would open the page.
    #[error("Couldn't open your browser: {0}")]
    Browser(String),
    /// The issuer could not be reached, or answered with something that was not a sign-in.
    #[error("Couldn't finish signing in: {0}")]
    Network(String),
    /// The account or its sign-in could not be kept.
    #[error("Couldn't save the account: {0}")]
    Store(String),
}

/// An issuer as the person knows it, for the words of an error, which hold it by reference.
fn named(issuer: &OAuthIssuer) -> &str {
    mail_domain::providers::issuer_label(issuer)
}

/// What [`sign_in_with`] reaches the world with.
pub struct Direct<'a> {
    pub store: &'a Store,
    /// Where the sign-in's token is kept.
    pub secrets: &'a mail_auth::Vault,
    /// The OAuth clients earlier sign-ins recorded.
    pub saved: &'a ClientRegistry,
    /// What the program was started with: an OAuth client typed there wins.
    pub environment: &'a Environment,
    /// Open the sign-in page in the person's browser.
    pub browse: &'a (dyn Fn(&str) -> std::io::Result<()> + Sync),
    /// The providers known, the person's own among them.
    pub providers: &'a Providers,
    /// How long the browser has to come back ([`WAIT`]).
    pub wait: Duration,
    pub now: Timestamp,
}

// By hand: the browser is a closure.
impl std::fmt::Debug for Direct<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Direct")
            .field("wait", &self.wait)
            .field("now", &self.now)
            .finish_non_exhaustive()
    }
}

/// Sign in with `issuer` in the browser and add the account, or sign `Mode::Again`'s account in
/// again: open the page, wait for the browser to come back, ask the issuer whose account it was,
/// and keep it.
///
/// Ends early when `cancel` resolves (a front end's Cancel, or its handle dropped), and dropping
/// the future cancels it too; either way the loopback listener is closed with it.
///
/// Whose account it is is only known once it has signed in, so adding one that is here already,
/// read in a way that takes other permissions (a Microsoft account over IMAP), opens the page
/// again for that account and what it asks for.
pub async fn sign_in_with(
    issuer: OAuthIssuer,
    mode: Mode,
    direct: Direct<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<Added, SignInError> {
    let mut cancel = std::pin::pin!(cancel);
    match attempt(&issuer, mode, &direct, cancel.as_mut()).await? {
        Signed::Added(added) => Ok(added),
        Signed::AsksForMore(address) => {
            match attempt(&issuer, Mode::Again { address }, &direct, cancel).await? {
                Signed::Added(added) => Ok(added),
                Signed::AsksForMore(_) => Err(SignInError::NotMail(issuer)),
            }
        }
    }
}

/// How one trip through the browser ended.
enum Signed {
    Added(Added),
    /// The account at this address is here, and its plan asks for what this sign-in did not.
    AsksForMore(String),
}

async fn attempt(
    issuer: &OAuthIssuer,
    mode: Mode,
    direct: &Direct<'_>,
    cancel: Pin<&mut impl Future<Output = ()>>,
) -> Result<Signed, SignInError> {
    let Direct {
        store,
        secrets,
        saved,
        environment,
        browse,
        providers,
        wait,
        now,
    } = *direct;
    let client = oauth_client(issuer, environment, saved)
        .ok_or_else(|| SignInError::NoClient(issuer.clone()))?;
    // An issuer whose provider is no longer in the person's file has nothing to add an account at.
    let provider = providers
        .by_issuer(issuer)
        .ok_or_else(|| SignInError::NoClient(issuer.clone()))?;
    let fresh = |address: &str| {
        presets::in_the_browser(provider, address, now)
            .ok_or_else(|| SignInError::NotMail(issuer.clone()))
    };
    // What the account will be: the issuer's own servers for a new one, the stored plan for one
    // signed in again (a Microsoft account that reads through Graph keeps doing so).
    let kept = match &mode {
        Mode::Add => None,
        Mode::Again { address } => Some(stored(store, address, provider, issuer, &fresh).await?),
    };
    let scopes = match &kept {
        Some(preset) => scopes_of(&preset.plan.auth),
        None => scopes_of(&fresh("")?.plan.auth),
    };
    let mut scopes = with_identity(scopes, issuer);
    // Contacts the person turned on for this account are asked for with it.
    if let Mode::Again { address } = &mode {
        let contacts = crate::contacts::consent::kept_scope(store, providers, issuer, address)
            .await
            .map_err(|why| SignInError::Store(why.to_string()))?;
        scopes.extend(contacts);
    }

    // The page is opened as soon as the listener has its port; a browser that would not open
    // ends the wait, since nobody will come back to it.
    let (unopened, mut refused) = tokio::sync::mpsc::unbounded_channel::<String>();
    let on_url = move |url: &str| {
        if let Err(why) = browse(url) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the wait reads this; if it has already ended there is nobody left to tell"
            )]
            let _ = unopened.send(why.to_string());
        }
    };
    let at = now;
    let hint = match &mode {
        Mode::Add => None,
        Mode::Again { address } => Some(address.clone()),
    };
    let signing = sign_in_told(&client, &scopes, hint.as_deref(), &on_url, at, wait);
    let credential = tokio::select! {
        biased;
        () = cancel => return Err(SignInError::Cancelled),
        Some(why) = refused.recv() => return Err(SignInError::Browser(why)),
        signed = signing => signed.map_err(fault)?,
    };

    let whom = whoami(&client, &credential, now)
        .await
        .map_err(|why| SignInError::Network(why.to_string()))?;
    // The account signed in again keeps the address it is here under, which may be the login name
    // its provider also knows it by.
    let signed_as = match &mode {
        Mode::Again { address } if !whom.is(address) => {
            return Err(SignInError::OtherAccount {
                asked: address.to_lowercase(),
                signed: whom.address,
            });
        }
        Mode::Again { address } => address.to_lowercase(),
        // One mailbox can be here under another of its names, and is not added twice.
        Mode::Add => match here(store, &whom).await? {
            None => whom.address,
            Some((address, theirs)) => {
                let asks_here =
                    matches!(&theirs.auth, AuthPlan::OAuth { issuer: own, .. } if own == issuer);
                if asks_here
                    && scopes_of(&with_current_scopes(theirs, provider).auth)
                        .iter()
                        .any(|scope| !scopes.contains(scope))
                {
                    return Ok(Signed::AsksForMore(address));
                }
                address
            }
        },
    };
    let preset = match kept {
        Some(preset) => preset,
        // Whose account it was is that server's word alone, so it is taken only for the addresses
        // its row is for: a home server that knows its person by their Gmail address would
        // otherwise turn the Gmail account here into one of its own.
        _ if matches!(issuer, OAuthIssuer::Named(_)) && !is_its_own(provider, &signed_as) => {
            return Err(SignInError::NotItsAddress {
                signed: signed_as,
                provider: provider.name.clone(),
            });
        }
        _ => fresh(&signed_as)?,
    };
    let setup = Setup::Discovered(Box::new(preset));
    add_receiving(
        store,
        Requested {
            address: &signed_as,
            manual: Some(&setup),
            microsoft: false,
            graph: false,
            receive: Receive::Imap,
        },
        now,
        Credentials {
            password: None,
            saved,
            secrets,
            environment,
            // The page was opened above, and is not opened again.
            on_url: &|_| {},
            signed: Some(&credential),
        },
    )
    .await
    .map(Signed::Added)
    .map_err(|why| SignInError::Store(why.to_string()))
}

/// The address `whom`'s account is here under already, whichever of its names that is, and how it
/// is set up.
async fn here(store: &Store, whom: &Whom) -> Result<Option<(String, AccountPlan)>, SignInError> {
    let accounts = async {
        let mut read = store.read().await?;
        mail_store::account::list(&mut read).await
    };
    let accounts = accounts
        .await
        .map_err(|why| SignInError::Store(why.to_string()))?;
    Ok(accounts
        .into_iter()
        .map(|account| (account.plan.address.clone(), account.plan))
        .find(|(address, _)| whom.is(address)))
}

/// Whether `address` is at one of `provider`'s domains.
fn is_its_own(provider: &Provider, address: &str) -> bool {
    address
        .rsplit_once('@')
        .is_some_and(|(_, domain)| provider.claims(&domain.to_lowercase()).is_some())
}

/// The account at `address` as stored, as the preset it was added from: its plan, asking for what
/// `provider` asks for now, and what its server was last seen to support (or the issuer's
/// expectation, before it ever connected).
async fn stored(
    store: &Store,
    address: &str,
    provider: &Provider,
    issuer: &OAuthIssuer,
    fresh: &(dyn Fn(&str) -> Result<Preset, SignInError> + Sync),
) -> Result<Preset, SignInError> {
    let address = address.to_lowercase();
    let failed = |why: mail_store::StoreError| SignInError::Store(why.to_string());
    let account = {
        let mut read = store.read().await.map_err(failed)?;
        mail_store::account::by_address(&mut read, &address)
            .await
            .map_err(failed)?
            .ok_or_else(|| SignInError::NotMail(issuer.clone()))?
    };
    let plan = account.plan;
    let issuer_of_plan = match &plan.auth {
        AuthPlan::OAuth { issuer: theirs, .. } => Some(theirs),
        AuthPlan::Password { .. } => None,
    };
    if issuer_of_plan != Some(issuer) {
        return Err(SignInError::NotMail(issuer.clone()));
    }
    let expected_caps = match account.caps {
        Some(caps) => caps,
        None => fresh(&address)?.expected_caps,
    };
    Ok(Preset {
        plan: with_current_scopes(plan, provider),
        expected_caps,
    })
}

/// The scopes an OAuth plan signs in with; none for any other.
fn scopes_of(auth: &AuthPlan) -> Vec<String> {
    match auth {
        AuthPlan::OAuth { scopes, .. } => scopes.clone(),
        AuthPlan::Password { .. } => Vec::new(),
    }
}

/// `scopes` and what the issuer needs to say whose account signed in, each once. The identity's
/// go last, so a Microsoft code is still redeemed for the mail resource named first.
pub(crate) fn with_identity(mut scopes: Vec<String>, issuer: &OAuthIssuer) -> Vec<String> {
    for scope in identity_scopes(issuer) {
        if !scopes.iter().any(|have| have == scope) {
            scopes.push((*scope).to_owned());
        }
    }
    scopes
}

/// An issuer's words about a sign-in it refused, fit to show.
pub(crate) fn refusal(words: &str) -> String {
    mail_logic::fetch::said(words, mail_logic::fetch::REASON_AT_MOST)
        // Words that say nothing once cleaned: the refusal itself is still said.
        .unwrap_or_else(|| "the provider refused it".to_owned())
}

/// The runtime's fault as the person's reason.
fn fault(fault: SignInFault) -> SignInError {
    match fault {
        SignInFault::Declined(said) if said.by_the_person() => SignInError::Declined,
        SignInFault::Declined(said) => SignInError::Refused(refusal(&said.to_string())),
        SignInFault::TimedOut => SignInError::TimedOut,
        other => SignInError::Network(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_scope_is_added_once_and_last() {
        let google = vec!["https://mail.google.com/".to_owned(), "email".to_owned()];
        assert_eq!(with_identity(google.clone(), &OAuthIssuer::Google), google);
        let microsoft = with_identity(
            vec![
                "https://outlook.office.com/IMAP.AccessAsUser.All".to_owned(),
                "offline_access".to_owned(),
            ],
            &OAuthIssuer::Microsoft,
        );
        assert_eq!(
            microsoft.last().map(String::as_str),
            Some(mail_domain::providers::graph().profile_scope.as_str())
        );
        // The resource a code is redeemed for is the first one named: still the mail one.
        assert_eq!(
            microsoft[0],
            "https://outlook.office.com/IMAP.AccessAsUser.All"
        );
    }
}
