//! The Add Account window: a [`Flow`] on screen. What the person does and what the world answers go
//! through [`Flow::update`]; this does the one thing it asks for (start a job, open the browser,
//! close) and draws the step.
//!
//! A job runs in a task of the window, so closing the window ends a browser sign-in that waits.
//!
//! What a finished add leaves for the rest of the app is the client's (the account) and the
//! window's notice: the current Space takes it in when it shows some accounts and not others.
//! Every window draws the new account as the client says the store moved.

use crate::ui::style::css;
use dioxus::html::input_data::keyboard_types::NamedKey;
use std::sync::Arc;

use dioxus::core::Task;
use dioxus::prelude::*;
use futures_util::StreamExt as _;
use mail_core::client::Client;
use mail_domain::presets::{self, Manual, ManualPop3, Preset};
use mail_domain::providers::ProviderId;
use mail_domain::{AccountCaps, AccountPlan, Incoming};

use super::Join;
use super::size;
use super::steps;
use crate::ui::style::STYLE;
use mail_ui_kit::frame::Frame;
use mail_ui_kit::need::Needing;
use mail_ui_kit::space::{self, Spaces};
use mail_ui_model::add_account::flow::{Do, Event, Flow, Request, Step};
use mail_ui_model::add_account::run::{Seams, run};

/// Open an address in the system browser.
pub type Browse = dyn Fn(&str) -> Result<(), String> + Send + Sync;

/// What the window reaches the world with: the sign-in's seams, and the system's browser.
/// Compared by identity, as every other window's props are.
#[derive(Clone)]
pub struct Wiring(Arc<Reach>);

struct Reach {
    seams: Seams,
    browse: Arc<Browse>,
}

impl PartialEq for Wiring {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Wiring {
    /// The network, the keyring, the program's OAuth clients and the browser.
    pub(super) fn real(client: Client) -> Wiring {
        Wiring::new(
            Seams::real(client),
            Arc::new(|url| webbrowser::open(url).map_err(|why| why.to_string())),
        )
    }

    /// `seams` and `browse`, which a test makes.
    pub fn new(seams: Seams, browse: Arc<Browse>) -> Wiring {
        Wiring(Arc::new(Reach { seams, browse }))
    }
}

/// The window as the UI kit opens it: the settings watched as the first window's root
/// watches them, then [`AddAccountShell`].
#[component]
pub(super) fn AddAccountWindow(
    wiring: Wiring,
    prefill: Option<String>,
    provider: Option<ProviderId>,
    join: Join,
) -> Element {
    mail_ui_kit::prefs::use_window_settings();
    rsx! { AddAccountShell { wiring, prefill, provider, join } }
}

/// What a test hands the window as a root context: how it signs in, and who is being signed in
/// again.
#[derive(Clone)]
pub struct Opened {
    wiring: Wiring,
    prefill: Option<String>,
    join: Join,
}

impl Opened {
    /// The window drawn for `wiring`, with `prefill` in its address when one is being signed in
    /// again; an account added in it joins the Space on screen.
    pub fn new(wiring: Wiring, prefill: Option<String>) -> Opened {
        Opened {
            wiring,
            prefill,
            join: Join::OnScreen,
        }
    }
}

/// The window as a test drives it: [`AddAccountShell`] over the [`Opened`] its root context
/// names, without the watch on the settings directory.
pub fn add_account_root() -> Element {
    let Opened {
        wiring,
        prefill,
        join,
    } = consume_context::<Opened>();
    rsx! { AddAccountShell { wiring, prefill, provider: None, join } }
}

#[component]
fn AddAccountShell(
    wiring: Wiring,
    prefill: Option<String>,
    provider: Option<ProviderId>,
    join: Join,
) -> Element {
    // The provider icons as the first window read them, fetched here too when any is missing:
    // the list offers every known provider before an account is on one.
    let loaded =
        try_consume_context::<mail_core::client::provider::icon::Loaded>().unwrap_or_default();
    let icons = use_signal(|| loaded);
    use_context_provider(|| icons);
    mail_ui_kit::provider_chip::use_fetch_missing(icons);
    mail_ui_kit::host::use_window_host();
    let waiting = mail_ui_kit::ending::use_ending(mail_ui_kit::ending::Rank::Other, |_| true);
    let dirs = try_consume_context::<mail_ui_kit::appearance::WindowDirs>();
    let _ = mail_ui_kit::prefs::use_prefs(dirs.as_ref());
    // The Spaces as the first window keeps them: this window wears the Space and may add to it.
    let mut spaces = use_signal({
        let dirs = dirs.clone();
        move || {
            dirs.as_ref()
                .map(space::load)
                .or_else(try_consume_context::<Spaces>)
                .unwrap_or_else(|| mail_ui_kit::space::first_run(&[]))
        }
    });
    let mut flow = use_signal({
        let providers = Arc::clone(&wiring.0.seams.providers);
        let prefill = prefill.clone();
        move || Flow::new(providers, prefill).at(provider.as_ref())
    });
    let needing = try_consume_context::<Needing>();
    // A window that came to sign an account in again reads how that account is set up.
    let read_here = use_callback(move |address: String| {
        let Some(client) = mail_ui_kit::live::try_client() else {
            return;
        };
        spawn(async move {
            if let Some(account) = stored(&client, &address).await {
                let now = std::mem::take(&mut *flow.write());
                flow.set(now.signing_in_again(account));
            }
        });
    });
    use_hook(move || {
        if let Some(address) = prefill {
            read_here.call(address);
        }
    });
    let mut joins = use_signal(|| join);
    let mut running = use_hook(|| CopyValue::new(None::<Task>));
    // What a job says, handed on in the order it is said.
    let said = use_hook(|| CopyValue::new(None::<Callback<Event>>));
    let told = use_coroutine(move |mut events: UnboundedReceiver<Event>| async move {
        while let Some(event) = events.next().await {
            let heard = *said.peek();
            if let Some(heard) = heard {
                heard.call(event);
            }
        }
    });
    let handle = ui_blitz::use_window_handle();
    let reach = Arc::clone(&wiring.0);
    let seams = use_hook({
        let seams = wiring.0.seams.clone();
        let needing = needing.clone();
        move || reporting(seams, mail_ui_kit::live::try_client(), needing)
    });
    let send = use_callback(move |event: Event| {
        let now = std::mem::take(&mut *flow.write());
        let (next, todo) = now.update(event, jiff::Timestamp::now());
        // What was started and is not waited for any more ends here.
        if (!next.waits() || matches!(todo, Some(Do::Start(_))))
            && let Some(task) = running.write().take()
        {
            task.cancel();
        }
        flow.set(next);
        match todo {
            None => {}
            Some(Do::Start(job)) => {
                let answers = told.tx();
                let tell = move |event| {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "nobody listens once the window is gone, and nothing is left to do"
                    )]
                    let _ = answers.unbounded_send(event);
                };
                running.set(Some(spawn(run(job, seams.clone(), tell))));
            }
            Some(Do::OpenPage(page)) => {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the address is on screen too, to copy, when no browser takes it"
                )]
                let _ = (reach.browse)(&page);
            }
            Some(Do::Keep(address)) => {
                spawn(async move {
                    took_in(&mut spaces, &address, *joins.peek()).await;
                });
            }
            Some(Do::Close(added)) => {
                let handle = handle.clone();
                spawn(async move {
                    if let Some(address) = added {
                        took_in(&mut spaces, &address, *joins.peek()).await;
                    }
                    if let Some(handle) = &handle {
                        handle.close();
                    }
                });
            }
        }
    });
    use_hook(move || {
        let mut said = said;
        said.set(Some(send));
    });

    // A provider picked in another window while this one is open; what is typed here is kept.
    let providers = use_hook(|| Arc::clone(&wiring.0.seams.providers));
    use_future(move || {
        let providers = Arc::clone(&providers);
        async move {
            let mut asked = super::asked_since();
            while asked.changed().await.is_ok() {
                let ask = asked.borrow_and_update().clone();
                if flow.peek().is_free() {
                    joins.set(ask.join);
                    match ask.address {
                        Some(address) => {
                            flow.set(Flow::new(Arc::clone(&providers), Some(address.clone())));
                            read_here.call(address);
                        }
                        None => {
                            let now = std::mem::take(&mut *flow.write());
                            flow.set(now.at(ask.provider.as_ref()));
                        }
                    }
                }
            }
        }
    });

    let on_screen = flow.read();
    // The window is as tall as the step it shows, measured after each layout, at the step's
    // width (`size`).
    let fit = ui_blitz::use_content_fit(size::width(&on_screen.step), size::least());
    let slug = steps::slug(&on_screen.step);
    let again = matches!(&on_screen.step, Step::Failed { address, .. } if on_screen.signs_in_again(address));
    rsx! {
        Frame { spaces,
            style { {*STYLE} }
            div {
                class: css::add_account_window,
                "data-step": slug,
                tabindex: "0",
                onkeydown: move |event| {
                    if event.key() == Key::Named(NamedKey::Escape) {
                        send.call(Event::Cancel);
                    }
                },
                if !matches!(on_screen.step, Step::Closed) {
                    // One column per step: a new step mounts afresh and the keyboard lands on its
                    // default control again.
                    div {
                        class: css::add_account_step,
                        key: "{slug}",
                        onmounted: move |event| fit.on_mounted(event),
                        {steps::draw(&on_screen.step, &on_screen.choices, again, send)}
                    }
                }
                mail_ui_kit::ending::AskBeforeQuitting { question: waiting }
            }
        }
    }
}

/// The account at `address` joins the Space `join` names.
async fn took_in(spaces: &mut Signal<Spaces>, address: &str, join: Join) {
    let Some(account) = mail_ui_kit::add_account::account_at(address).await else {
        return;
    };
    mail_ui_kit::add_account::into_scope(spaces, account, join);
}

/// `seams`, whose add tells the first window itself that an account's sign-in was kept: it runs
/// on the client's runtime, so it ends and is heard when this window was closed while it ran.
pub(super) fn reporting(seams: Seams, client: Option<Client>, needing: Option<Needing>) -> Seams {
    let (Some(client), Some(needing)) = (client, needing) else {
        return seams;
    };
    let add = Arc::clone(&seams.add);
    Seams {
        add: Arc::new(move |request: Request| {
            let (add, client, needing) = (Arc::clone(&add), client.clone(), needing.clone());
            Box::pin(async move {
                client
                    .on_runtime(async move |client| {
                        let address = request.address.clone();
                        let answer = add(request).await;
                        if answer.is_ok()
                            && let Some(row) = mail_ui_kit::data::account_rows(&client)
                                .await
                                .into_iter()
                                .find(|row| row.address.eq_ignore_ascii_case(&address))
                        {
                            needing.signed_in(row.id);
                        }
                        answer
                    })
                    .await
            })
        }),
        ..seams
    }
}

/// The account that is here at `address`, as it was added: its plan, and what its server was last
/// seen to support.
async fn stored(client: &Client, address: &str) -> Option<Preset> {
    let row = mail_ui_kit::data::account_rows(client)
        .await
        .into_iter()
        .find(|row| row.address.eq_ignore_ascii_case(address))?;
    let expected_caps = match client.sync().caps_of(row.id).await {
        Some(caps) => caps,
        None => unconnected(&row.plan)?,
    };
    Some(Preset {
        plan: row.plan,
        expected_caps,
    })
}

/// What is expected of the server of an account that has never connected, by its protocol; `None`
/// for one that has no server a password signs in to.
fn unconnected(plan: &AccountPlan) -> Option<AccountCaps> {
    let now = jiff::Timestamp::now();
    let preset = match &plan.incoming {
        Incoming::Imap(at) => {
            let manual = Manual {
                imap: at.clone(),
                smtp: at.clone(),
                login: None,
            };
            presets::manual(&plan.address, &manual, now)
        }
        Incoming::Pop3 { endpoint, .. } => {
            let manual = ManualPop3 {
                pop3: endpoint.clone(),
                smtp: endpoint.clone(),
                login: None,
            };
            presets::manual_pop3(&plan.address, &manual)
        }
        Incoming::Jmap { session, auth } => presets::jmap(&plan.address, session.clone(), *auth),
        Incoming::Graph | Incoming::Local => return None,
    };
    Some(preset.expected_caps)
}

// By hand: the wiring holds closures.
impl std::fmt::Debug for Wiring {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Wiring")
    }
}

impl std::fmt::Debug for Opened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Opened")
            .field("prefill", &self.prefill)
            .finish_non_exhaustive()
    }
}
