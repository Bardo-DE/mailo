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
use std::time::Duration;

use crate::secrets::authorize::{SignInFault, identity_scopes, sign_in_told, whoami};
use jiff::Timestamp;
use mail_domain::presets::{self, Preset};
use mail_domain::{AuthPlan, OAuthIssuer};

use crate::secrets::ClientRegistry;
/// Where the issuer is asked whose account signed in; the real endpoints by default.
pub use crate::secrets::authorize::Profiles;
use account_provider::Issuer;
use mail_store::Store;

use mail_accounts::sign_in::SignInError;
use mail_logic::account::Mode;

use super::{Added, Credentials, Receive, Requested, Setup, add_receiving, oauth_client};
use crate::environment::Environment;

/// What [`sign_in_with`] reaches the world with.
pub struct Direct<'a> {
    pub store: &'a Store,
    /// Where the sign-in's token is kept.
    pub secrets: &'a crate::secrets::Vault,
    /// The OAuth clients earlier sign-ins recorded.
    pub saved: &'a ClientRegistry,
    /// What the program was started with: an OAuth client typed there wins.
    pub environment: &'a Environment,
    /// Open the sign-in page in the person's browser.
    pub browse: &'a dyn Fn(&str) -> std::io::Result<()>,
    /// Where the issuer is asked whose account signed in.
    pub profiles: &'a Profiles,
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
/// the future cancels it too; either way the loopback listener is closed with it. Not `Send`:
/// the browser's callback is borrowed across the wait, so a front end runs it on a thread of its
/// own, as the add-account step runs its sign-in.
pub async fn sign_in_with(
    issuer: Issuer,
    mode: Mode,
    direct: Direct<'_>,
    cancel: impl Future<Output = ()>,
) -> Result<Added, SignInError> {
    let Direct {
        store,
        secrets,
        saved,
        environment,
        browse,
        profiles,
        wait,
        now,
    } = direct;
    let client = oauth_client(issuer, environment, saved).ok_or(SignInError::NoClient(issuer))?;
    // What the account will be: the issuer's own servers for a new one, the stored plan for one
    // signed in again (a Microsoft account that reads through Graph keeps doing so).
    let kept = match &mode {
        Mode::Add => None,
        Mode::Again { address } => Some(stored(store, address, issuer, now).await?),
    };
    let scopes = match &kept {
        Some(preset) => scopes_of(&preset.plan.auth),
        // Whether a Microsoft account is a person's own or an organisation's is only known once
        // it has signed in (its token's tenant), so the sign-in asks for what either plan needs.
        None if issuer == Issuer::Microsoft => presets::microsoft_either_scopes(),
        None => scopes_of(
            &presets::preset_for_issuer(mail_issuer(issuer)?, "", now)
                .plan
                .auth,
        ),
    };
    let scopes = with_identity(scopes, issuer);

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
    let at = base_time::UnixSeconds(now.as_second());
    let signing = sign_in_told(&client, &scopes, &on_url, at, wait);
    let credential = tokio::select! {
        biased;
        () = cancel => return Err(SignInError::Cancelled),
        Some(why) = refused.recv() => return Err(SignInError::Browser(why)),
        signed = signing => signed.map_err(fault)?,
    };

    let signed_as = whoami(&client, &credential, profiles, now)
        .await
        .map_err(|why| SignInError::Network(why.to_string()))?;
    let preset = match (mode, kept) {
        (Mode::Again { address }, Some(preset)) => {
            if !address.eq_ignore_ascii_case(&signed_as) {
                return Err(SignInError::OtherAccount {
                    asked: address.to_lowercase(),
                    signed: signed_as,
                });
            }
            preset
        }
        // A work or school account reads through Graph, a person's own keeps IMAP: the same
        // rule every other way of adding one goes through.
        _ if issuer == Issuer::Microsoft => {
            super::microsoft_preset_for(&signed_as, Some(&credential), now)
        }
        _ => presets::preset_for_issuer(mail_issuer(issuer)?, &signed_as, now),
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
    .map_err(|why| SignInError::Store(why.to_string()))
}

/// The account at `address` as stored, as the preset it was added from: its plan, and what its
/// server was last seen to support (or the issuer's expectation, before it ever connected).
async fn stored(
    store: &Store,
    address: &str,
    issuer: Issuer,
    now: Timestamp,
) -> Result<Preset, SignInError> {
    let address = address.to_lowercase();
    let failed = |why: mail_store::StoreError| SignInError::Store(why.to_string());
    let account = {
        let mut read = store.read().await.map_err(failed)?;
        mail_store::account::by_address(&mut read, &address)
            .await
            .map_err(failed)?
            .ok_or(SignInError::NotMail(issuer))?
    };
    let plan = account.plan;
    let issuer_of_plan = match &plan.auth {
        AuthPlan::OAuth { issuer: theirs, .. } => Some(*theirs),
        AuthPlan::Password { .. } => None,
    };
    let mail = mail_issuer(issuer)?;
    if issuer_of_plan != Some(mail) {
        return Err(SignInError::NotMail(issuer));
    }
    let expected = presets::preset_for_issuer(mail, &address, now).expected_caps;
    let expected_caps = account.caps.unwrap_or(expected);
    Ok(Preset {
        plan,
        expected_caps,
    })
}

/// `issuer` as one an account's plan can name, or why it is not mail.
fn mail_issuer(issuer: Issuer) -> Result<OAuthIssuer, SignInError> {
    mail_accounts::issuer_from_service(issuer).map_err(|_| SignInError::NotMail(issuer))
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
pub(crate) fn with_identity(mut scopes: Vec<String>, issuer: Issuer) -> Vec<String> {
    for scope in identity_scopes(issuer) {
        if !scopes.iter().any(|have| have == scope) {
            scopes.push((*scope).to_owned());
        }
    }
    scopes
}

/// The runtime's fault as the person's reason.
fn fault(fault: SignInFault) -> SignInError {
    match fault {
        SignInFault::Declined(_) => SignInError::Declined,
        SignInFault::TimedOut => SignInError::TimedOut,
        other => SignInError::Network(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_accounts::sign_in::signs_in_directly;

    #[test]
    fn the_identity_scope_is_added_once_and_last() {
        let google = vec!["https://mail.google.com/".to_owned(), "email".to_owned()];
        assert_eq!(with_identity(google.clone(), Issuer::Google), google);
        let microsoft = with_identity(
            vec![
                "https://outlook.office.com/IMAP.AccessAsUser.All".to_owned(),
                "offline_access".to_owned(),
            ],
            Issuer::Microsoft,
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

    #[test]
    fn google_and_microsoft_sign_in_directly_and_no_other_issuer_does() {
        let cases = [
            (Issuer::Google, true),
            (Issuer::Microsoft, true),
            (Issuer::Fastmail, false),
            (Issuer::Dropbox, false),
            (Issuer::Box, false),
        ];
        for (issuer, direct) in cases {
            assert_eq!(signs_in_directly(issuer), direct, "{issuer:?}");
        }
    }

    #[test]
    fn closing_the_page_and_cancelling_here_say_the_same_plain_words() {
        assert_eq!(SignInError::Declined.to_string(), "Sign-in cancelled");
        assert_eq!(SignInError::Cancelled.to_string(), "Sign-in cancelled");
        assert_eq!(
            SignInError::NoClient(Issuer::Google).to_string(),
            "Mail has no sign-in set up for Google."
        );
    }
}
