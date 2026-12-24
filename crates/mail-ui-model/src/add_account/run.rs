//! What the Add Account sheet asks of the world, done: an address looked up, a browser sign-in,
//! an account added.
//!
//! [`run`] does one [`Job`] over [`Seams`] and says what came of it as [`Event`]s. Dropping it
//! ends a browser sign-in that is waiting and frees its listener.

use super::flow::{Auth, Event, Failure, Fault, Job, Looked, Request, SignIn};
use mail_core::client::Client;
use mail_core::client::Credential;
use mail_core::client::Fault as Refusal;
use mail_core::client::account::{Outcome, Setup};
use mail_core::client::discover::{Failed, Found, Looked as Resolved};
use mail_domain::OAuthIssuer;
use mail_domain::presets::{self, Preset};
use mail_domain::{AuthPlan, HttpAuth};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Search an address's domain for servers. Blocks.
pub type Lookup = dyn Fn(&str) -> Result<Found, Failed> + Send + Sync;
/// Follow a domain's `/.well-known/jmap` to its session URL. Blocks.
pub type FindJmap = dyn Fn(&str) -> Result<String, String> + Send + Sync;
/// Whether an OAuth client id is at hand for an issuer.
pub type HasClient = dyn Fn(&OAuthIssuer) -> bool + Send + Sync;
/// Where a browser sign-in's address goes as soon as it exists.
pub type UrlSink = Arc<dyn Fn(&str) + Send + Sync>;
/// Sign the account at an address in with the issuer, in the browser, handing the page's address
/// to the sink before it waits. One signed in as anyone else is a failure. Dropping the future
/// cancels the sign-in and frees its listener.
pub type Authorize = dyn Fn(SignIn, UrlSink) -> Waiting + Send + Sync;
/// A sign-in in a browser, under way.
pub type Waiting = Pin<Box<dyn Future<Output = Result<Credential, String>> + Send>>;
/// Add the account to mailo's client, its secret to the keyring. Blocks.
pub type Add = dyn Fn(Request) -> Result<(), Failure> + Send + Sync;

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
                move |address| client.net().discover(address, jiff::Timestamp::now())
            }),
            jmap: Arc::new({
                let client = client.clone();
                move |domain| client.net().find_jmap(domain).map_err(String::from)
            }),
            client: Arc::new({
                let client = client.clone();
                move |issuer| client.net().has_oauth_client(issuer)
            }),
            authorize: Arc::new(move |whom, urls| {
                let client = signs_in.clone();
                Box::pin(async move {
                    // `sign_in` borrows a callback that is not `Sync`, so it runs on a thread of
                    // its own and the future waits for it. Dropping the future drops `stop`, which
                    // ends the sign-in and frees its listener.
                    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
                    let _stop = stop;
                    let on_thread = client.clone();
                    on_thread.net().on_thread("mailo-sign-in", move || async move {
                        let on_url = |url: &str| urls(url);
                        let net = client.net();
                        tokio::select! {
                            signed = net.authorize(&whom.issuer, &whom.scopes, &whom.address, &on_url, jiff::Timestamp::now()) => signed,
                            _ = stopped => Err("cancelled".to_owned()),
                        }
                    })
                    .await
                    .unwrap_or_else(|| Err(crate::copy::errors::SIGN_IN_STOPPED.to_owned()))
                })
            }),
            add: Arc::new(move |request| {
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
                            password: password.as_ref(),
                            // The sign-in has been made and its address shown already.
                            on_url: &|_| {},
                            signed: signed.as_ref(),
                        },
                    )
                    .map_err(|why| Failure {
                        fault: Fault::Unsaved,
                        detail: Some(why.to_string()),
                    })?;
                // A password is only filed by the add, so the server has not seen it yet. Try it
                // now, while the form is still up: a wrong user name or password is said here in
                // the server's words, not found at the first sync as "sign in again".
                if matches!(added.outcome, Outcome::PasswordStored { bearer: false, .. }) {
                    let checked = client
                        .net()
                        .check_sign_in(&added.address, jiff::Timestamp::now());
                    if let Err(why) = checked {
                        // An account that is new and cannot sign in is not kept, so the person
                        // is not left with one that says "sign in again" and can only be
                        // removed. One that was already here keeps what it had.
                        let removed = if added.updated {
                            Ok(None)
                        } else {
                            client.net().remove_account(added.account.clone()).map(Some)
                        };
                        if let Err(trouble) = removed {
                            log::warn!(
                                "could not remove the account that could not sign in: {trouble}"
                            );
                        }
                        let fault = match why.fault() {
                            Refusal::SignInRefused => Fault::Refused,
                            Refusal::ServerUnreachable => Fault::Unreachable,
                            _ => Fault::Unsaved,
                        };
                        return Err(Failure {
                            fault,
                            detail: Some(why.to_string()),
                        });
                    }
                }
                Ok(())
            }),
        }
    }
}

/// Do `job`, saying each thing that comes of it to `tell`.
pub async fn run(job: Job, seams: Seams, tell: impl Fn(Event) + Clone + Send + Sync + 'static) {
    let event = match job {
        Job::Look { address } => {
            let looked =
                tokio::task::spawn_blocking(move || look(&address, &seams, jiff::Timestamp::now()))
                    .await;
            match looked {
                Ok(Ok(looked)) => Event::Looked(looked),
                Ok(Err(fault)) => Event::Failed(fault.into()),
                Err(_) => Event::Failed(Fault::Unreadable.into()),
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
        Job::Add(request) => {
            match tokio::task::spawn_blocking(move || (seams.add)(request)).await {
                Ok(Ok(())) => Event::Added,
                Ok(Err(failure)) => Event::Failed(failure),
                Err(_) => Event::Failed(Fault::Unsaved.into()),
            }
        }
    };
    tell(event);
}

/// Look `address` up: the built-in table first, which needs no lookup, then the autoconfig search
/// and the JMAP search side by side. Each is handed only what it needs: the search the address,
/// which it reduces to the domain, and the JMAP search the domain's well-known URL. When both
/// answer, what the autoconfig named is the offer.
fn look(address: &str, seams: &Seams, now: jiff::Timestamp) -> Result<Looked, Fault> {
    let (Some(_), Some(well_known)) = (
        mail_core::client::discover::typed_domain(address),
        presets::well_known(address),
    ) else {
        return Err(Fault::Refused);
    };
    if let Some(preset) = mail_core::client::discover::known(address, now) {
        return Ok(discovered(preset));
    }
    let (found, jmap) = std::thread::scope(|scope| {
        let jmap = scope.spawn(|| (seams.jmap)(&well_known));
        let found = (seams.lookup)(address);
        // A search that panicked found nothing.
        (found, jmap.join().ok().and_then(Result::ok))
    });
    match mail_core::client::discover::settle(found, jmap) {
        Resolved::Found(found) => Ok(discovered(found.preset)),
        Resolved::Jmap(session) => Ok(Looked::Found {
            setup: Box::new(Setup::Jmap {
                session: Some(session),
                login: None,
                auth: HttpAuth::Basic,
            }),
            auth: Auth::Password,
        }),
        // A personal mailbox no longer takes a password, and the form cannot say what does.
        Resolved::PersonalMicrosoft(_) => Err(Fault::Forbidden),
        Resolved::Ask(_) => Ok(Looked::Ask),
        Resolved::Unreachable(_) => Err(Fault::Unreachable),
    }
}

fn discovered(preset: Preset) -> Looked {
    let auth = match &preset.plan.auth {
        AuthPlan::Password { .. } => Auth::Password,
        AuthPlan::OAuth { issuer, scopes } => Auth::Browser {
            issuer: issuer.clone(),
            scopes: scopes.clone(),
        },
    };
    Looked::Found {
        setup: Box::new(Setup::Discovered(Box::new(preset))),
        auth,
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
