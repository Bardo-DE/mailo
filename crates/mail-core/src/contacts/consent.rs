//! Turning contact sync on for an account: asking its provider for the permission to read
//! contacts, only now and only from the person who asked, and never at the mail's expense.
//!
//! A sign-in made for mail may not read contacts. Then the browser is opened on the account's own
//! scopes and the contacts one, and what comes back is kept only when it grants both: a person who
//! unticks contacts, closes the page or signs in as someone else leaves the sign-in that was
//! there, and mail goes on as before.

use super::sources::{account_credential, new_id, new_source, offered};
use crate::account::direct::refusal;
use crate::account::{AccountError, file_sign_in, oauth_client};
use crate::error::CoreError;
use crate::mail::{ContactOps, Mail};
use mail_auth::authorize::{SignInFault, identity_scopes, sign_in_told, whoami};
use mail_auth::{Credential, CredentialError, ExchangeFault};
use mail_domain::providers::{Contacts, Providers};
use mail_domain::{AccountId, AuthPlan, OAuthIssuer};
use mail_logic::accounts::Configured;
use mail_store::Store;
use mail_store::contact::{self, Source, SourceKind};
use std::time::Duration;

/// Open the sign-in page in the person's browser.
pub type Browse = dyn Fn(&str) -> std::io::Result<()> + Sync;

/// Whether a sign-in that already allows contacts is used as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Open the browser only when the permission is missing.
    IfMissing,
    /// Sign in again whatever is held: the person said the one held does not work.
    Again,
}

/// Why contact sync was not turned on. Mail is as it was after any of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConsentError {
    #[error("this account's provider offers no contacts to sync")]
    NotOffered,
    #[error("there is no sign-in set up for this provider")]
    NoClient,
    #[error("sign-in cancelled")]
    Declined,
    /// The issuer would not let the sign-in be made, in its own words.
    #[error("the sign-in was refused: {0}")]
    Refused(String),
    #[error("the sign-in took too long")]
    TimedOut,
    /// The sign-in came back without the permission to read contacts.
    #[error("permission to read contacts was not given")]
    NoContacts,
    /// The sign-in came back without what mail needs, so it was not kept.
    #[error("that sign-in left out access to mail, so it was not kept")]
    NoMail,
    #[error("signed in as {signed}, not {asked}")]
    OtherAccount { asked: String, signed: String },
    #[error("the browser would not open: {0}")]
    Browser(String),
    #[error("the sign-in could not be finished: {0}")]
    Network(String),
    #[error("could not be saved: {0}")]
    Store(String),
}

fn stored(error: impl std::fmt::Display) -> ConsentError {
    ConsentError::Store(error.to_string())
}

/// What a token for a resource of its own is asked with.
fn resource_scopes(service: &Contacts) -> Vec<String> {
    vec![service.scope.clone(), "offline_access".to_owned()]
}

/// A token Graph takes for `owner`'s contacts, minted and kept nowhere.
/// [`super::ContactError::NotPermitted`] when the issuer will not give one.
pub(crate) async fn graph_token(
    mail: &Mail,
    owner: &Configured,
    service: &Contacts,
) -> Result<Credential, CoreError> {
    let credential = account_credential(mail, owner).await?;
    let client = client_of(mail, &owner.plan.auth).ok_or(CoreError::from(AccountError::Gone))?;
    mail_auth::tokens::mint(&client, &credential, &resource_scopes(service), mail.now())
        .await
        .map_err(|error| match error {
            // The mail token was just had from the same refresh token: what is refused is the
            // permission.
            CredentialError::Exchange {
                fault: ExchangeFault::Refused,
                ..
            } => super::ContactError::NotPermitted.into(),
            other => other.into(),
        })
}

fn client_of(mail: &Mail, auth: &AuthPlan) -> Option<mail_auth::OAuthClient> {
    let AuthPlan::OAuth { issuer, .. } = auth else {
        return None;
    };
    oauth_client(issuer, mail.environment(), &mail.saved_clients())
}

/// Whether the sign-in held for `owner` reads contacts already.
async fn permitted(mail: &Mail, owner: &Configured, service: &Contacts) -> bool {
    match service.carddav {
        // A token that covers everything agreed to, and says what that was.
        Some(_) => matches!(
            account_credential(mail, owner).await,
            Ok(Credential::OAuth { granted: Some(granted), .. }) if granted.contains(&service.scope)
        ),
        None => graph_token(mail, owner, service).await.is_ok(),
    }
}

/// The source of `account`'s own contacts, if it was ever turned on.
pub(crate) async fn source_of(
    store: &Store,
    account: &AccountId,
) -> Result<Option<Source>, mail_store::StoreError> {
    let mut read = store.read().await?;
    Ok(contact::sources(&mut read)
        .await?
        .into_iter()
        .find(|source| matches!(&source.kind, SourceKind::Account(id) if id == account)))
}

/// What a sign-in of `address` again must ask for beside the mail's scopes, so that it does not
/// drop the contacts the person turned on: where one token covers everything, and only there.
pub(crate) async fn kept_scope(
    store: &Store,
    providers: &Providers,
    issuer: &OAuthIssuer,
    address: &str,
) -> Result<Option<String>, mail_store::StoreError> {
    let Some(service) = providers
        .by_issuer(issuer)
        .and_then(|provider| provider.contacts.as_ref())
        .filter(|service| service.carddav.is_some())
    else {
        return Ok(None);
    };
    let mut read = store.read().await?;
    let Some(account) = mail_store::account::by_address(&mut read, &address.to_lowercase()).await?
    else {
        return Ok(None);
    };
    drop(read);
    Ok(source_of(store, &account.id)
        .await?
        .filter(|source| source.enabled)
        .map(|_| service.scope.clone()))
}

/// Ask for the permission in the browser, and keep the sign-in that comes back only when it has
/// everything.
async fn sign_in(
    mail: &Mail,
    owner: &Configured,
    service: &Contacts,
    browse: &Browse,
    wait: Duration,
) -> Result<(), ConsentError> {
    let AuthPlan::OAuth { issuer, scopes } = &owner.plan.auth else {
        return Err(ConsentError::NotOffered);
    };
    let client = client_of(mail, &owner.plan.auth).ok_or(ConsentError::NoClient)?;
    let mut asked = scopes.clone();
    // After the mail's: a Microsoft code is redeemed for the resource named first.
    asked.push(service.scope.clone());
    for scope in identity_scopes(issuer) {
        if !asked.iter().any(|have| have == scope) {
            asked.push(scope.to_owned());
        }
    }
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
    let now = mail.now();
    let signing = sign_in_told(&client, &asked, Some(&owner.address), &on_url, now, wait);
    let credential = tokio::select! {
        biased;
        Some(why) = refused.recv() => return Err(ConsentError::Browser(why)),
        signed = signing => signed.map_err(|fault| match fault {
            SignInFault::Declined(said) if said.by_the_person() => ConsentError::Declined,
            SignInFault::Declined(said) => ConsentError::Refused(refusal(&said.to_string())),
            SignInFault::TimedOut => ConsentError::TimedOut,
            other => ConsentError::Network(other.to_string()),
        })?,
    };
    let whom = whoami(&client, &credential, now)
        .await
        .map_err(|why| ConsentError::Network(why.to_string()))?;
    if !whom.is(&owner.address) {
        return Err(ConsentError::OtherAccount {
            asked: owner.address.clone(),
            signed: whom.address,
        });
    }
    match &service.carddav {
        // A person may agree to some of what was asked and not the rest. A token endpoint that
        // says nothing granted it all (RFC 6749 §5.1).
        Some(_) => {
            if let Credential::OAuth {
                granted: Some(granted),
                ..
            } = &credential
            {
                if scopes
                    .iter()
                    .filter(|scope| scope.starts_with("https://"))
                    .any(|scope| !granted.contains(scope))
                {
                    return Err(ConsentError::NoMail);
                }
                if !granted.contains(&service.scope) {
                    return Err(ConsentError::NoContacts);
                }
            }
        }
        // Another resource than the mail token's: learned by asking for a token for it.
        None => {
            mail_auth::tokens::mint(&client, &credential, &resource_scopes(service), now)
                .await
                .map_err(|why| match why {
                    CredentialError::Exchange {
                        fault: ExchangeFault::Refused,
                        ..
                    } => ConsentError::NoContacts,
                    other => ConsentError::Network(other.to_string()),
                })?;
        }
    }
    file_sign_in(
        mail.store(),
        &mail.vault(),
        &owner.id,
        &owner.plan,
        &credential,
        now,
    )
    .await
    .map_err(stored)
}

impl ContactOps<'_> {
    /// Turn contact sync on for `account`, asking for the permission first where the sign-in does
    /// not have it. It is on only when this answers `Ok`; its first sync is the caller's to ask
    /// for, or the next mail pass's.
    pub async fn turn_on(
        &self,
        account: &AccountId,
        ask: Ask,
        browse: &Browse,
        wait: Duration,
    ) -> Result<(), ConsentError> {
        let mail = self.0;
        let roster = mail.roster().await.map_err(stored)?;
        crate::sync::unpaused(&roster, account).map_err(stored)?;
        let owner = crate::sync::connected_one(&roster, account).ok_or(ConsentError::NotOffered)?;
        let service = offered(mail, &owner).ok_or(ConsentError::NotOffered)?;
        if ask == Ask::Again || !permitted(mail, &owner, service).await {
            sign_in(mail, &owner, service, browse, wait).await?;
        }
        let held = source_of(mail.store(), account).await.map_err(stored)?;
        let source = Source {
            enabled: true,
            ..held.unwrap_or_else(|| new_source(new_id(), SourceKind::Account(account.clone())))
        };
        let mut write = mail.store().write().await.map_err(stored)?;
        contact::put_source(&mut write, &source)
            .await
            .map_err(stored)?;
        contact::forgive_sources(&mut write, account)
            .await
            .map_err(stored)?;
        write.commit().await.map_err(stored)?;
        Ok(())
    }

    /// Stop syncing `account`'s contacts. Those here stay.
    pub async fn turn_off(&self, account: &AccountId) -> Result<(), CoreError> {
        let store = self.0.store();
        if let Some(source) = source_of(store, account).await? {
            let mut write = store.write().await?;
            contact::put_source(
                &mut write,
                &Source {
                    enabled: false,
                    ..source
                },
            )
            .await?;
            write.commit().await?;
        }
        Ok(())
    }
}
