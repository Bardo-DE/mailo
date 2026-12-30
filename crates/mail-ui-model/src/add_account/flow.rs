//! The Add Account sheet as a value: what is on screen, and what each thing the person does or
//! the world answers makes of it.
//!
//! [`Flow::update`] is the whole of it: an event in, the next step out, and at most one thing to
//! [`Do`]. Nothing here draws, waits or reaches a server; [`super::run`] does what is asked and
//! answers with the next event.
//!
//! - Nothing is looked up before the form is sent, and a step that waits takes no second send.
//! - A typed password moves from the form into the one [`Do`] that needs it, and is held nowhere
//!   else; a form shown again is empty of it.
//! - An answer that does not belong to the step on screen changes nothing.

use super::form::{Edit, ServerForm};
use mail_core::client::Credential;
use mail_core::client::discover::Standing;
use mail_domain::presets::{self, Manual, PasswordWarning, Preset};
use mail_domain::providers::{Passwords, Provider, ProviderId, Providers, SignIn as Signs};
use mail_domain::{AuthPlan, OAuthIssuer};
use mail_logic::account::Setup;
use mail_logic::password::Password;
use std::sync::Arc;

/// The password a provider takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Takes {
    /// The account's own.
    Password,
    /// One the provider issues for other apps.
    AppPassword,
    /// None: its accounts sign in in a browser.
    Browser,
}

/// A row of the provider list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: ProviderId,
    pub label: String,
    pub takes: Takes,
    /// The domains its own addresses are at. The row that takes any address has none.
    pub domains: Vec<String>,
    /// Whether an app password signs its accounts in too, over IMAP, where there is no client to
    /// sign them in in the browser with.
    pub app_password: bool,
}

impl Choice {
    /// Whether this is the row for any address, at any server.
    pub fn is_other(&self) -> bool {
        self.domains.is_empty()
    }

    /// What it is called where the providers are listed.
    pub fn listed_as(&self) -> String {
        match self.is_other() {
            true => crate::copy::fields::ANY_SERVER.to_owned(),
            false => self.label.clone(),
        }
    }
}

/// How an account that was found signs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Auth {
    Password,
    Browser(OAuthIssuer),
}

/// What looking an address up came to.
#[derive(Debug)]
pub enum Looked {
    Found {
        setup: Box<Setup>,
        auth: Auth,
        /// Whether its servers are shown before the password is sent to them.
        standing: Standing,
    },
    /// Nothing usable is published: the servers are typed.
    Ask,
}

/// Why no account came of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fault {
    /// The sign-in, or the address, was not taken.
    Refused,
    /// The server was not reached.
    Unreachable,
    /// Something answered in a way that cannot be read.
    Unreadable,
    /// This build has no client for the provider's browser sign-in.
    NoClient,
    /// The provider does not let an account like this in.
    Forbidden,
    /// The account could not be kept.
    Unsaved,
    /// The keyring is locked, or there is none, so the account's secret was not kept.
    Keyring,
    /// The address is at another provider than the one picked, so nothing was tried.
    Elsewhere,
    /// The sign-in was made and the account kept, and then refused mail access.
    MailRefused,
    /// The account was kept and receives, and the server for sending refused the sign-in.
    SendingRefused,
}

/// Whether an account that was kept can get mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mail {
    Working,
    /// Refused after the sign-in, in the issuer's words.
    Refused(String),
    /// Received, and refused by the server for sending, in its words.
    SendingRefused(String),
}

impl Fault {
    /// Whether asking again can change it.
    pub fn retries(self) -> bool {
        !matches!(self, Fault::Forbidden | Fault::NoClient)
    }
}

/// A fault, with the words that name its cause when there are any: the server's own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub fault: Fault,
    pub detail: Option<String>,
}

impl From<Fault> for Failure {
    fn from(fault: Fault) -> Self {
        Failure {
            fault,
            detail: None,
        }
    }
}

/// Why the servers are typed, or read, by the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The domain publishes none.
    Unpublished,
    /// Unsigned DNS named them, and nothing is sent until the person has seen them.
    Unvouched,
}

/// The step on screen.
#[derive(Debug, Default)]
pub enum Step {
    Providers {
        query: String,
        cursor: Option<ProviderId>,
    },
    SignIn {
        choice: Choice,
        address: String,
        /// `None` when no password is asked for.
        password: Option<Password>,
        /// Why the address was not looked up when the form was sent, until it is typed in again.
        refused: Option<String>,
    },
    Servers {
        choice: Choice,
        address: String,
        password: Password,
        form: ServerForm,
        why: Why,
    },
    /// The address is being looked up.
    Looking {
        choice: Choice,
        address: String,
        password: Option<Password>,
    },
    /// The browser sign-in: its page, once it has one.
    Browser {
        choice: Choice,
        address: String,
        setup: Box<Setup>,
        page: Option<Page>,
    },
    Adding {
        choice: Choice,
        address: String,
        /// Why the server will probably not take the password being tried.
        warning: Option<PasswordWarning>,
    },
    Failed {
        choice: Choice,
        address: String,
        failure: Failure,
        /// Why the server did not take the password, when the provider is known for it.
        warning: Option<PasswordWarning>,
    },
    /// The window closes.
    #[default]
    Closed,
}

/// The page a browser sign-in waits on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    pub copied: bool,
}

/// Which way an arrow key moves the list's cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toward {
    Next,
    Previous,
}

/// What the person did, or what the world answered.
#[derive(Debug)]
pub enum Event {
    Query(String),
    Cursor(ProviderId),
    /// An arrow key in the search field.
    Move(Toward),
    Pick(ProviderId),
    Address(String),
    Password(Password),
    Server(Edit),
    Submit,
    OpenAgain,
    Copied,
    Back,
    Retry,
    Cancel,
    /// The page that says how to get a client id.
    OpenGuide,
    /// Sign in with an app password, where the browser sign-in has no client.
    UseAppPassword,
    Looked(Looked),
    /// The browser sign-in has its page.
    Page(String),
    /// The browser sign-in ended: its credential, or why there is none.
    Signed(Result<Credential, String>),
    Added,
    /// The account was kept, and refused mail access: why.
    MailRefused(String),
    /// The account was kept and receives, and sending was refused: why.
    SendingRefused(String),
    Failed(Failure),
}

/// What to do next.
#[derive(Debug)]
pub enum Do {
    /// Start this, in place of anything still running.
    Start(Job),
    /// Open this in the person's browser.
    OpenPage(String),
    /// Close the window; the address of the account that was added, if one was.
    Close(Option<String>),
    /// The account at this address was kept and signed in, and the window stays to say what
    /// went wrong after that.
    Keep(String),
}

/// Something to wait for.
#[derive(Debug)]
pub enum Job {
    Look { address: String },
    Browser(SignIn),
    Add(Request),
}

/// Whom to sign in, where, and for being added as what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignIn {
    pub address: String,
    pub issuer: OAuthIssuer,
    pub setup: Box<Setup>,
}

/// What the add is handed. The secret is moved in and dropped with it.
#[derive(Debug)]
pub struct Request {
    pub address: String,
    pub setup: Setup,
    pub password: Option<Password>,
    pub signed: Option<Credential>,
}

/// The sheet. By default it is a closed one.
#[derive(Debug, Default)]
pub struct Flow {
    pub choices: Vec<Choice>,
    providers: Arc<Providers>,
    /// The address of an account being signed in again.
    prefill: Option<String>,
    /// The account that address is here as, once it has been read.
    here: Option<Box<Preset>>,
    /// The servers last typed by hand, and the address they were typed for: they come back when
    /// that address is looked up again, after a failure or Back. No secret is in them.
    typed: Option<(String, ServerForm)>,
    pub step: Step,
}

impl Flow {
    pub fn new(providers: Arc<Providers>, prefill: Option<String>) -> Flow {
        Flow {
            choices: super::choices(&providers),
            providers,
            prefill,
            here: None,
            typed: None,
            step: listing(),
        }
    }

    /// The sheet for `account`, which is here at the address the sheet came with: a password
    /// account opens at its form, to be signed in at the servers and under the user name it
    /// already has. Left as it is when something is typed in it, or the account is another.
    #[must_use]
    pub fn signing_in_again(mut self, account: Preset) -> Flow {
        let address = account.plan.address.clone();
        let ours = self
            .prefill
            .as_deref()
            .is_some_and(|prefill| prefill.eq_ignore_ascii_case(&address));
        if !ours || !self.is_free() {
            return self;
        }
        if matches!(account.plan.auth, AuthPlan::Password { .. })
            && let Some(choice) = choice_of(&self.providers, &self.choices, &account)
        {
            self.step = asked(choice, address);
        }
        self.here = Some(Box::new(account));
        self
    }

    /// Whether `address` is an account that is here, being signed in again.
    pub fn signs_in_again(&self, address: &str) -> bool {
        self.here
            .as_ref()
            .is_some_and(|here| here.plan.address.eq_ignore_ascii_case(address.trim()))
    }

    /// The sheet at the form of a provider picked outside it, for a new account, with the list
    /// behind Back; as it was for none, or for one that is not offered.
    #[must_use]
    pub fn at(mut self, provider: Option<&ProviderId>) -> Flow {
        let choice = provider.and_then(|id| self.choices.iter().find(|choice| choice.id == *id));
        if let Some(choice) = choice {
            self.step = picked(choice, None);
            self.prefill = None;
        }
        self
    }

    /// Whether a provider picked outside the sheet may take its place: nothing is under way, and
    /// nothing typed in it would be lost.
    pub fn is_free(&self) -> bool {
        match &self.step {
            Step::Providers { .. } => true,
            // Back and Try Again keep the address of one that failed.
            Step::Failed { address, .. } => self.is_given(address),
            Step::SignIn {
                address, password, ..
            } => self.is_given(address) && password.as_ref().is_none_or(Password::is_empty),
            Step::Servers { .. }
            | Step::Looking { .. }
            | Step::Browser { .. }
            | Step::Adding { .. }
            | Step::Closed => false,
        }
    }

    /// Whether `address` is none, or the one the sheet came with: not something typed in it.
    fn is_given(&self, address: &str) -> bool {
        address.is_empty() || self.prefill.as_deref() == Some(address)
    }

    /// Whether what was started is still wanted. Once it is not, it is dropped, which ends it.
    pub fn waits(&self) -> bool {
        matches!(
            self.step,
            Step::Looking { .. } | Step::Browser { .. } | Step::Adding { .. }
        )
    }

    /// The sheet after `event`, and what to do about it.
    pub fn update(self, event: Event, now: jiff::Timestamp) -> (Flow, Option<Do>) {
        let Flow {
            choices,
            providers,
            prefill,
            here,
            mut typed,
            step,
        } = self;
        let (step, todo) = match (step, event) {
            (Step::Closed, _) => (Step::Closed, None),
            (_, Event::Cancel) => (Step::Closed, Some(Do::Close(None))),
            (Step::Providers { cursor, .. }, Event::Query(query)) => {
                (Step::Providers { query, cursor }, None)
            }
            (Step::Providers { query, .. }, Event::Cursor(id)) => (
                Step::Providers {
                    query,
                    cursor: Some(id),
                },
                None,
            ),
            (Step::Providers { query, cursor }, Event::Move(toward)) => {
                let cursor = moved(&listed(&choices, &query), cursor, toward);
                (Step::Providers { query, cursor }, None)
            }
            (step @ Step::Providers { .. }, Event::Pick(id)) => {
                match choices.iter().find(|choice| choice.id == id) {
                    Some(choice) => (picked(choice, prefill.as_deref()), None),
                    None => (step, None),
                }
            }
            // Return in the list: the row under the cursor while it is listed, else the first.
            (Step::Providers { query, cursor }, Event::Submit) => {
                let rows = listed(&choices, &query);
                let row = rows
                    .iter()
                    .find(|row| Some(&row.id) == cursor.as_ref())
                    .or(rows.first());
                match row {
                    Some(choice) => (picked(choice, prefill.as_deref()), None),
                    None => (Step::Providers { query, cursor }, None),
                }
            }
            (
                Step::SignIn {
                    choice, password, ..
                },
                Event::Address(address),
            ) => (
                Step::SignIn {
                    choice,
                    address,
                    password,
                    refused: None,
                },
                None,
            ),
            (
                Step::SignIn {
                    choice,
                    address,
                    password: Some(_),
                    refused,
                },
                Event::Password(typed),
            ) => (
                Step::SignIn {
                    choice,
                    address,
                    password: Some(typed),
                    refused,
                },
                None,
            ),
            (
                Step::SignIn {
                    choice,
                    address,
                    password,
                    ..
                },
                Event::Submit,
            ) => match (again_with_password(here.as_deref(), &address), password) {
                (Some(setup), Some(password)) if !password.is_empty() => add(
                    choice,
                    address.trim().to_lowercase(),
                    setup,
                    Some(password),
                    None,
                ),
                (_, password) => sent(&providers, choice, address, password, now),
            },
            (
                Step::Servers {
                    choice,
                    address,
                    password,
                    form,
                    why,
                },
                Event::Server(edit),
            ) => (
                Step::Servers {
                    choice,
                    address,
                    password,
                    form: form.edited(edit),
                    why,
                },
                None,
            ),
            (
                Step::Servers {
                    choice,
                    address,
                    password,
                    form,
                    why,
                },
                Event::Submit,
            ) => {
                typed = Some((address.clone(), form.kept()));
                match form.setup(&address, password, now) {
                    Ok((setup, password)) => add(choice, address, setup, Some(password), None),
                    Err(back) => {
                        let (form, password) = *back;
                        (
                            Step::Servers {
                                choice,
                                address,
                                password,
                                form,
                                why,
                            },
                            None,
                        )
                    }
                }
            }
            (
                Step::Looking {
                    choice,
                    address,
                    password,
                },
                Event::Looked(looked),
            ) => found(choice, address, password, looked, typed.as_ref()),
            (
                Step::Browser {
                    choice,
                    address,
                    setup,
                    page: None,
                },
                Event::Page(url),
            ) => (
                Step::Browser {
                    choice,
                    address,
                    setup,
                    page: Some(Page {
                        url: url.clone(),
                        copied: false,
                    }),
                },
                Some(Do::OpenPage(url)),
            ),
            (
                Step::Browser {
                    choice,
                    address,
                    setup,
                    page: Some(page),
                },
                Event::Copied,
            ) => (
                Step::Browser {
                    choice,
                    address,
                    setup,
                    page: Some(Page {
                        copied: true,
                        ..page
                    }),
                },
                None,
            ),
            (step @ Step::Browser { .. }, Event::OpenAgain) => {
                let open = match &step {
                    Step::Browser {
                        page: Some(page), ..
                    } => Some(Do::OpenPage(page.url.clone())),
                    _ => None,
                };
                (step, open)
            }
            (
                Step::Browser {
                    choice,
                    address,
                    setup,
                    ..
                },
                Event::Signed(Ok(credential)),
            ) => add(choice, address, *setup, None, Some(credential)),
            (
                Step::Browser {
                    choice,
                    address,
                    page,
                    ..
                },
                Event::Signed(Err(why)),
            ) => (
                Step::Failed {
                    choice,
                    address,
                    warning: None,
                    failure: Failure {
                        // One that ended before it had a page never reached the provider.
                        fault: match page {
                            Some(_) => Fault::Refused,
                            None => Fault::Unreachable,
                        },
                        detail: Some(why),
                    },
                },
                None,
            ),
            (Step::Adding { address, .. }, Event::Added) => {
                (Step::Closed, Some(Do::Close(Some(address))))
            }
            (
                Step::Adding {
                    choice, address, ..
                },
                Event::MailRefused(why),
            ) => (
                Step::Failed {
                    choice,
                    address: address.clone(),
                    failure: Failure {
                        fault: Fault::MailRefused,
                        detail: Some(why),
                    },
                    warning: None,
                },
                Some(Do::Keep(address)),
            ),
            (
                Step::Adding {
                    choice, address, ..
                },
                Event::SendingRefused(why),
            ) => (
                Step::Failed {
                    choice,
                    address: address.clone(),
                    failure: Failure {
                        fault: Fault::SendingRefused,
                        detail: Some(why),
                    },
                    warning: None,
                },
                Some(Do::Keep(address)),
            ),
            (
                Step::Adding {
                    choice,
                    address,
                    warning,
                },
                Event::Failed(failure),
            ) => {
                // Said only of a password the server turned down.
                let warning = warning.filter(|_| failure.fault == Fault::Refused);
                (
                    Step::Failed {
                        choice,
                        address,
                        failure,
                        warning,
                    },
                    None,
                )
            }
            (
                Step::Looking {
                    choice, address, ..
                }
                | Step::Browser {
                    choice, address, ..
                },
                Event::Failed(failure),
            ) => (
                Step::Failed {
                    choice,
                    address,
                    failure,
                    warning: None,
                },
                None,
            ),
            (
                Step::Failed {
                    choice,
                    address,
                    failure,
                    ..
                },
                Event::Retry,
            ) if failure.fault.retries() => (asked(choice, address), None),
            (step @ Step::Failed { .. }, Event::OpenGuide) => {
                let open = matches!(&step, Step::Failed { failure, .. } if failure.fault == Fault::NoClient)
                    .then(|| Do::OpenPage(mail_domain::app::SIGN_IN_GUIDE.to_owned()));
                (step, open)
            }
            (
                Step::Failed {
                    choice,
                    address,
                    failure,
                    ..
                },
                Event::UseAppPassword,
            ) if failure.fault == Fault::NoClient && choice.app_password => {
                let choice = Choice {
                    takes: Takes::AppPassword,
                    ..choice
                };
                (asked(choice, address), None)
            }
            // Back is one form back: from the servers to the address and password, and from a
            // failure that asking again can change.
            (
                Step::Servers {
                    choice,
                    address,
                    form,
                    ..
                },
                Event::Back,
            ) => {
                typed = Some((address.clone(), form.kept()));
                (asked(choice, address), None)
            }
            (
                Step::Failed {
                    choice,
                    address,
                    failure,
                    ..
                },
                Event::Back,
            ) if failure.fault.retries() => (asked(choice, address), None),
            (Step::SignIn { .. } | Step::Failed { .. }, Event::Back) => (listing(), None),
            (step, _) => (step, None),
        };
        (
            Flow {
                choices,
                providers,
                prefill,
                here,
                typed,
                step,
            },
            todo,
        )
    }
}

/// The rows a search for `query` keeps, in their order: the providers whose name holds it, and
/// the one for any server, which any search keeps.
pub fn listed<'a>(choices: &'a [Choice], query: &str) -> Vec<&'a Choice> {
    let wanted = query.trim().to_lowercase();
    choices
        .iter()
        .filter(|choice| choice.is_other() || choice.label.to_lowercase().contains(&wanted))
        .collect()
}

/// The row an arrow key moves to: from none, Next is the first and Previous the last; at either
/// end it stays.
fn moved(rows: &[&Choice], cursor: Option<ProviderId>, toward: Toward) -> Option<ProviderId> {
    let last = rows.len().checked_sub(1)?;
    let at = cursor.and_then(|id| rows.iter().position(|row| row.id == id));
    let to = match (at, toward) {
        (None, Toward::Next) => 0,
        (None, Toward::Previous) => last,
        (Some(at), Toward::Next) => (at + 1).min(last),
        (Some(at), Toward::Previous) => at.saturating_sub(1),
    };
    rows.get(to).map(|row| row.id.clone())
}

/// The first form of the row picked. An account that is new has no address to start from.
fn picked(choice: &Choice, prefill: Option<&str>) -> Step {
    asked(choice.clone(), prefill.unwrap_or_default().to_owned())
}

/// The provider list, from the top.
fn listing() -> Step {
    Step::Providers {
        query: String::new(),
        cursor: None,
    }
}

/// The first form of `choice`, with a password asked for unless it signs in in a browser.
fn asked(choice: Choice, address: String) -> Step {
    Step::SignIn {
        password: (choice.takes != Takes::Browser).then(Password::default),
        choice,
        address,
        refused: None,
    }
}

/// The first form, sent: looked up when it is full, the address has the shape of one and it may
/// be the provider's. An app password at a provider that otherwise signs in in the browser needs no
/// lookup: its servers are the provider table's.
fn sent(
    providers: &Providers,
    choice: Choice,
    address: String,
    password: Option<Password>,
    now: jiff::Timestamp,
) -> (Step, Option<Do>) {
    let empty = |password: &Password| password.is_empty();
    if address.trim().is_empty() || password.as_ref().is_some_and(empty) {
        return (
            Step::SignIn {
                choice,
                address,
                password,
                refused: None,
            },
            None,
        );
    }
    if address.trim().parse::<mail_domain::EmailAddress>().is_err() {
        let refused = Some(crate::copy::errors::not_an_address(address.trim()));
        return (
            Step::SignIn {
                choice,
                address,
                password,
                refused,
            },
            None,
        );
    }
    let address = address.trim().to_lowercase();
    // iCloud picked with a Gmail address (an Apple ID often is one) is a mistake to say, not an
    // address to follow to Google's sign-in.
    if let Some(said) = elsewhere(providers, &choice, &address) {
        let failure = Failure {
            fault: Fault::Elsewhere,
            detail: Some(said),
        };
        return (
            Step::Failed {
                choice,
                address,
                failure,
                warning: None,
            },
            None,
        );
    }
    match (
        app_password_setup(providers, &choice, &address, now),
        password,
    ) {
        (Some(setup), Some(password)) => add(choice, address, setup, Some(password), None),
        (_, password) => {
            let look = Job::Look {
                address: address.clone(),
            };
            (
                Step::Looking {
                    choice,
                    address,
                    password,
                },
                Some(Do::Start(look)),
            )
        }
    }
}

/// The account `choice`'s app password makes at the provider's own servers, when it was picked
/// over the browser sign-in the provider otherwise takes.
fn app_password_setup(
    providers: &Providers,
    choice: &Choice,
    address: &str,
    now: jiff::Timestamp,
) -> Option<Setup> {
    if !(choice.app_password && choice.takes == Takes::AppPassword) {
        return None;
    }
    let provider = providers.iter().find(|provider| provider.id == choice.id)?;
    let manual = Manual {
        imap: provider.imap.clone()?,
        smtp: provider.smtp.clone()?,
        login: None,
    };
    Some(Setup::Discovered(Box::new(presets::manual(
        address, &manual, now,
    ))))
}

/// Whether an app password signs `provider`'s accounts in beside its browser sign-in.
pub(super) fn takes_app_password(provider: &Provider) -> bool {
    matches!(provider.sign_in(), Signs::Browser(_))
        && provider.passwords == Passwords::AppOnly
        && provider.imap.is_some()
        && provider.smtp.is_some()
}

/// What to say when `address` is at another provider's own domain than `picked`'s; `None` when
/// it may be `picked`'s: one of its domains, someone's own domain, or any address for the row of any server.
fn elsewhere(providers: &Providers, picked: &Choice, address: &str) -> Option<String> {
    if picked.is_other() {
        return None;
    }
    let other = mail_core::client::discover::claimed_by(providers, address)?;
    (other.id != picked.id).then(|| {
        crate::copy::errors::address_at_other_provider(
            address,
            other.label(),
            &picked.label,
            &picked.domains,
        )
    })
}

/// What the lookup's answer leads to.
fn found(
    choice: Choice,
    address: String,
    password: Option<Password>,
    looked: Looked,
    typed: Option<&(String, ServerForm)>,
) -> (Step, Option<Do>) {
    match (looked, password) {
        (
            Looked::Found {
                setup,
                auth: Auth::Browser(issuer),
                ..
            },
            _,
        ) => (
            Step::Browser {
                choice,
                address: address.clone(),
                setup: setup.clone(),
                page: None,
            },
            Some(Do::Start(Job::Browser(SignIn {
                address,
                issuer,
                setup,
            }))),
        ),
        (
            Looked::Found {
                setup,
                auth: Auth::Password,
                standing,
            },
            Some(password),
        ) => match standing {
            Standing::Vouched => add(choice, address, *setup, Some(password), None),
            // Nothing is sent: the servers are shown, and Continue adds them.
            Standing::Unvouched => {
                let domain = mail_core::client::discover::typed_domain(&address);
                let found = match &*setup {
                    Setup::Discovered(preset) => ServerForm::found(domain.clone(), &preset.plan),
                    _ => None,
                };
                let form = kept_for(typed, &address)
                    .or(found)
                    .unwrap_or_else(|| ServerForm::guessed(domain));
                (
                    Step::Servers {
                        choice,
                        address,
                        password,
                        form,
                        why: Why::Unvouched,
                    },
                    None,
                )
            }
        },
        // The form asked for no password, and the account turns out to want one.
        (_, None) => (
            Step::SignIn {
                choice,
                address,
                password: Some(Password::default()),
                refused: None,
            },
            None,
        ),
        (Looked::Ask, Some(password)) => (
            Step::Servers {
                form: kept_for(typed, &address).unwrap_or_else(|| {
                    ServerForm::guessed(mail_core::client::discover::typed_domain(&address))
                }),
                choice,
                address,
                password,
                why: Why::Unpublished,
            },
            None,
        ),
    }
}

/// The servers last typed for `address`, when the last typed were for it.
fn kept_for(typed: Option<&(String, ServerForm)>, address: &str) -> Option<ServerForm> {
    typed
        .filter(|(of, _)| of == address)
        .map(|(_, form)| form.kept())
}

/// The server `setup` reads mail from, where it has one by name.
fn incoming_host(setup: &Setup) -> Option<&str> {
    match setup {
        Setup::Imap(manual) => Some(&manual.imap.host),
        Setup::Pop3(manual) => Some(&manual.pop3.host),
        Setup::Discovered(preset) => preset.plan.incoming.host(),
        Setup::Jmap { .. } => None,
    }
}

/// The setup of `here`, the account being signed in again, when `address` is its own and it
/// signs in with a password: nothing is looked up, and its servers and user name stay.
fn again_with_password(here: Option<&Preset>, address: &str) -> Option<Setup> {
    here.filter(|here| {
        here.plan.address.eq_ignore_ascii_case(address.trim())
            && matches!(here.plan.auth, AuthPlan::Password { .. })
    })
    .map(|here| Setup::Discovered(Box::new(here.clone())))
}

/// The row a password account that is here signs in under: the provider its address is at, else
/// the one for any server; asking for an app password where the provider otherwise signs in in
/// the browser.
fn choice_of(providers: &Providers, choices: &[Choice], account: &Preset) -> Option<Choice> {
    let claimed = mail_core::client::discover::claimed_by(providers, &account.plan.address);
    let choice = claimed
        .and_then(|provider| choices.iter().find(|choice| choice.id == provider.id))
        .or_else(|| choices.iter().find(|choice| choice.is_other()))?;
    let takes = match choice.takes {
        Takes::Browser => Takes::AppPassword,
        takes => takes,
    };
    Some(Choice {
        takes,
        ..choice.clone()
    })
}

fn add(
    choice: Choice,
    address: String,
    setup: Setup,
    password: Option<Password>,
    signed: Option<Credential>,
) -> (Step, Option<Do>) {
    let warning = password
        .as_ref()
        .and_then(|_| incoming_host(&setup))
        .and_then(presets::password_warning);
    let request = Request {
        address: address.clone(),
        setup,
        password,
        signed,
    };
    (
        Step::Adding {
            choice,
            address,
            warning,
        },
        Some(Do::Start(Job::Add(request))),
    )
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
