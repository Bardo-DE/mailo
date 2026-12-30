//! What the Add Account sheet asks of the world, done: an address looked up, a browser sign-in,
//! an account added.
//!
//! [`run`] does one [`Job`] over [`Seams`] and says what came of it as [`Event`]s. Dropping it
//! ends a browser sign-in that is waiting and frees its listener.

use super::flow::{Auth, Event, Failure, Fault, Job, Looked, Mail, Request, SignIn};
use mail_core::client::Client;
use mail_core::client::Credential;
use mail_core::client::Fault as Refusal;
use mail_core::client::account::{Outcome, Setup};
use mail_core::client::discover::{Failed, Found, Looked as Resolved, Standing};
use mail_core::client::survive;
use mail_domain::OAuthIssuer;
use mail_domain::presets::{self, Preset};
use mail_domain::{AuthPlan, HttpAuth};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// What a seam that waits on the world answers with.
pub type Waiting<T> = Pin<Box<dyn Future<Output = T> + Send>>;
/// Search an address's domain for servers.
pub type Lookup = dyn Fn(String) -> Waiting<Result<Found, Failed>> + Send + Sync;
/// Follow a domain's `/.well-known/jmap` to its session URL.
pub type FindJmap = dyn Fn(String) -> Waiting<Result<String, String>> + Send + Sync;
/// Whether an OAuth client id is at hand for an issuer.
pub type HasClient = dyn Fn(&OAuthIssuer) -> bool + Send + Sync;
/// Where a browser sign-in's address goes as soon as it exists.
pub type UrlSink = Arc<dyn Fn(&str) + Send + Sync>;
/// Sign the account at an address in with the issuer, in the browser, handing the page's address
/// to the sink before it waits. One signed in as anyone else is a failure. Dropping the future
/// cancels the sign-in and frees its listener.
pub type Authorize = dyn Fn(SignIn, UrlSink) -> Waiting<Result<Credential, String>> + Send + Sync;
/// Add the account to mailo's client, its secret to the keyring, and say whether it can get mail.
pub type Add = dyn Fn(Request) -> Waiting<Result<Mail, Failure>> + Send + Sync;

/// The sheet's reach into the world, handed in so tests reach nothing.
#[derive(Clone)]
pub struct Seams {
    /// Whom an account can be at.
    pub providers: Arc<mail_domain::providers::Providers>,
    pub lookup: Arc<Lookup>,
    pub jmap: Arc<FindJmap>,
    pub client: Arc<HasClient>,
    pub authorize: Arc<Authorize>,
    pub add: Arc<Add>,
}

impl Seams {
    /// The network, the keyring and the program's OAuth clients, all the client's.
    pub fn real(client: Client) -> Seams {
        let signs_in = client.clone();
        Seams {
            providers: client.net().providers(),
            lookup: Arc::new({
                let client = client.clone();
                move |address: String| {
                    let client = client.clone();
                    Box::pin(async move {
                        client
                            .net()
                            .discover(&address, jiff::Timestamp::now())
                            .await
                    })
                }
            }),
            jmap: Arc::new({
                let client = client.clone();
                move |domain: String| {
                    let client = client.clone();
                    Box::pin(
                        async move { client.net().find_jmap(&domain).await.map_err(String::from) },
                    )
                }
            }),
            client: Arc::new({
                let client = client.clone();
                move |issuer| client.net().has_oauth_client(issuer)
            }),
            authorize: Arc::new(move |whom, urls| {
                let client = signs_in.clone();
                Box::pin(async move {
                    let net = client.net();
                    let signing =
                        net.authorize(&whom.address, &whom.setup, urls, jiff::Timestamp::now());
                    survive("the browser sign-in", signing)
                        .await
                        .unwrap_or_else(|| Err(crate::copy::errors::SIGN_IN_STOPPED.to_owned()))
                })
            }),
            add: Arc::new(move |request| {
                let client = client.clone();
                Box::pin(async move { add(client, request).await })
            }),
        }
    }
}

/// [`Seams::add`] over the client.
async fn add(client: Client, request: Request) -> Result<Mail, Failure> {
    let Request {
        address,
        setup,
        password,
        signed,
    } = request;
    let added = client
        .net()
        .add_with_password(
            &address,
            Some(&setup),
            false,
            false,
            jiff::Timestamp::now(),
            mail_core::client::Proof {
                password,
                // The sign-in has been made and its address shown already.
                on_url: Arc::new(|_: &str| {}),
                signed,
            },
        )
        .await
        .map_err(|why| {
            let fault = match why.fault() {
                Refusal::SignInRefused => Fault::Refused,
                Refusal::ServerUnreachable => Fault::Unreachable,
                Refusal::KeyringUnreachable => Fault::Keyring,
                _ => Fault::Unsaved,
            };
            Failure {
                fault,
                // The keyring's own words add nothing to the step the sentence names.
                detail: (fault != Fault::Keyring).then(|| why.to_string()),
            }
        })?;
    Ok(match added.outcome {
        Outcome::MailRefused { why, .. } => Mail::Refused(why),
        Outcome::SendingRefused { why, .. } => Mail::SendingRefused(why),
        Outcome::PasswordStored { .. }
        | Outcome::PasswordMissing { .. }
        | Outcome::SignedIn { .. }
        | Outcome::NeedsClientId { .. } => Mail::Working,
    })
}

/// Do `job`, saying each thing that comes of it to `tell`.
pub async fn run(job: Job, seams: Seams, tell: impl Fn(Event) + Clone + Send + Sync + 'static) {
    let event = match job {
        Job::Look { address } => {
            let looking = look(&address, &seams, jiff::Timestamp::now());
            match survive("looking an address up", looking).await {
                Some(Ok(looked)) => Event::Looked(looked),
                Some(Err(fault)) => Event::Failed(fault.into()),
                None => Event::Failed(Fault::Unreadable.into()),
            }
        }
        Job::Browser(whom) if !(seams.client)(&whom.issuer) => {
            Event::Failed(Fault::NoClient.into())
        }
        Job::Browser(whom) => {
            let page = tell.clone();
            let sink: UrlSink = Arc::new(move |url| page(Event::Page(url.to_owned())));
            Event::Signed((seams.authorize)(whom, sink).await)
        }
        Job::Add(request) => match survive("adding an account", (seams.add)(request)).await {
            Some(Ok(Mail::Working)) => Event::Added,
            Some(Ok(Mail::Refused(why))) => Event::MailRefused(why),
            Some(Ok(Mail::SendingRefused(why))) => Event::SendingRefused(why),
            Some(Err(failure)) => Event::Failed(failure),
            None => Event::Failed(Fault::Unsaved.into()),
        },
    };
    tell(event);
}

/// Look `address` up: the built-in table first, which needs no lookup, then the autoconfig search
/// and the JMAP search side by side. Each is handed only what it needs: the search the address,
/// which it reduces to the domain, and the JMAP search the domain's well-known URL. When both
/// answer, what the autoconfig named is the offer.
async fn look(address: &str, seams: &Seams, now: jiff::Timestamp) -> Result<Looked, Fault> {
    let (Some(_), Some(well_known)) = (
        mail_core::client::discover::typed_domain(address),
        presets::well_known(address),
    ) else {
        return Err(Fault::Refused);
    };
    if let Some(preset) = mail_core::client::discover::known(address, now) {
        return Ok(discovered(preset, Standing::Vouched));
    }
    let (found, jmap) = tokio::join!(
        (seams.lookup)(address.to_owned()),
        survive("the JMAP search", (seams.jmap)(well_known)),
    );
    // A search that panicked found nothing.
    let jmap = jmap.and_then(Result::ok);
    match mail_core::client::discover::settle(found, jmap) {
        Resolved::Found(found) => {
            let standing = found.standing(&seams.providers);
            Ok(discovered(found.preset, standing))
        }
        Resolved::Jmap(session) => Ok(Looked::Found {
            setup: Box::new(Setup::Jmap {
                session: Some(session),
                login: None,
                auth: HttpAuth::Basic,
            }),
            auth: Auth::Password,
            // The session was found over https from the address's own domain.
            standing: Standing::Vouched,
        }),
        // A personal mailbox no longer takes a password, and the form cannot say what does.
        Resolved::PersonalMicrosoft(_) => Err(Fault::Forbidden),
        Resolved::Ask(_) => Ok(Looked::Ask),
        Resolved::Unreachable(_) => Err(Fault::Unreachable),
    }
}

fn discovered(preset: Preset, standing: Standing) -> Looked {
    let auth = match &preset.plan.auth {
        AuthPlan::Password { .. } => Auth::Password,
        AuthPlan::OAuth { issuer, .. } => Auth::Browser(issuer.clone()),
    };
    Looked::Found {
        setup: Box::new(Setup::Discovered(Box::new(preset))),
        auth,
        standing,
    }
}

// By hand: the seams are closures.
impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seams")
    }
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
