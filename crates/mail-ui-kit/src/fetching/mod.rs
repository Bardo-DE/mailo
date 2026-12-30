//! Mail fetching in the window: every account's [`Link`], as the one scheduler moves them.
//!
//! The client fetches (`mail_core::client::fetch`): it runs the one scheduler (`mail_core::client::schedule`,
//! the loop `mailo watch` runs too), which holds every account's link and does what each asks (a
//! pass, a cancel, a timer). [`Fetching`] is what the window shares of it, provided once by
//! `App`: the links, where each folder opened on demand stands, and the [`Operation`] a spinner
//! reads while a pass runs, followed into signals. Everything that happens to a link is an
//! [`Event`] sent with [`Fetching::send`]. What reaches a server is the window's to lend
//! ([`seams`]), so a test lends its own. What the screen says is derived from the links and not
//! stored: see [`Fetching::status`].

pub mod delegate;
mod face;
mod folder;
pub mod folder_open;
mod host;
pub mod live;
mod marks;
pub mod pass;
mod scope;

use crate::view::Shell;
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::fetch::{Announce, Fetched, Seams, Speaking};
use mail_core::client::fetch::{Event, FolderFetch, Link, Trigger};
use mail_core::client::schedule::Timing;
use mail_core::client::sync::fresh::Pace;
use mail_core::client::sync::report::Offer;
use mail_core::client::{Client, Snapshot};
use mail_domain::AccountId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use ui_components::motion::detail::operation::Operation;

use crate::need::{self, Need, needs_you};
pub use delegate::Delegate;
pub use face::{HasRows, ListFace, broken_why, list_face};
pub use folder::opened;
use mail_ui_model::fetching::status::{StatusLine, status_line};
pub use marks::sync_availability;
pub use pass::Passer;

/// The window's mail fetching. Copy, so a handler can take it.
#[derive(Clone, Copy, Debug)]
pub struct Fetching {
    links: Signal<BTreeMap<AccountId, Link>>,
    /// What each account's pass is doing, for a spinner.
    ops: Signal<BTreeMap<AccountId, Operation>>,
    folders: Signal<BTreeMap<(AccountId, String), FolderFetch>>,
    /// What each account's last pass offered beside its failure.
    offers: Signal<BTreeMap<AccountId, Offer>>,
    /// The accounts signed in in this run that have had no finished pass since, each with its
    /// link as it was then.
    untried: Signal<BTreeMap<AccountId, Link>>,
    client: Signal<Client>,
    /// How fresh each account is judged to be besides its link, as the client keeps it read.
    paces: Memo<Snapshot<Vec<(AccountId, Pace)>>>,
}

impl Fetching {
    /// Tell an account's link that `event` happened. Never blocks, and is ignored for an account
    /// that has no link or whose link has nothing to do with it.
    pub fn send(&self, account: AccountId, event: Event) {
        self.client.peek().tell(account, event);
    }

    /// Ask each of `accounts` for a pass. A link already running one ignores it.
    pub fn sync(&self, accounts: &[AccountId], trigger: Trigger) {
        for account in accounts {
            self.send(account.clone(), Event::Start(trigger));
        }
    }

    /// Ask every account for a pass, as the tests start one.
    #[cfg(any(test, feature = "testing"))]
    pub fn sync_all(&self, trigger: Trigger) {
        let all: Vec<AccountId> = self.links.peek().keys().cloned().collect();
        self.sync(&all, trigger);
    }

    /// What `account`'s pass is doing, for a spinner, as a test reads it.
    #[cfg(any(test, feature = "testing"))]
    pub fn operation(&self, account: &AccountId) -> Option<Operation> {
        self.ops.read().get(account).copied()
    }

    /// The credential of `account` was replaced.
    pub fn signed_in(&self, account: AccountId) {
        // An account with no link yet has had no pass.
        let then = self
            .links
            .peek()
            .get(&account)
            .cloned()
            .unwrap_or(Link::Fresh);
        let mut untried = self.untried;
        untried.write().insert(account.clone(), then);
        self.send(account, Event::SignedIn);
    }

    /// Whether `account` was signed in in this run of the app and has had no finished pass since,
    /// so that asking for a sign-in again has to say the last one did not help.
    pub fn untried(&self, account: &AccountId) -> bool {
        self.untried.read().contains_key(account)
    }

    /// Every link. Read in a component, it redraws when any of them moves.
    /// One account's link, or `None` for one with nothing to fetch.
    pub fn link(&self, account: AccountId) -> Option<Link> {
        self.links.read().get(&account).cloned()
    }

    /// What `account`'s last pass offered beside its failure, if anything: the sign-in
    /// question's Use Microsoft Graph (`reauth`).
    pub fn offer(&self, account: &AccountId) -> Option<Offer> {
        self.offers.read().get(account).copied()
    }

    /// What `account`'s pass is doing, for a spinner: running from the moment it starts.
    /// The accounts `shell` is showing that have something to fetch.
    pub fn in_view(&self, shell: &Shell) -> Vec<AccountId> {
        let with_links: BTreeSet<AccountId> = self.links.read().keys().cloned().collect();
        scope::in_view(&with_links, shell)
    }

    /// Whether any account `shell` is showing is fetching, which is when Sync waits.
    pub fn busy_in(&self, shell: &Shell) -> bool {
        let links = self.links.read();
        self.in_view(shell)
            .iter()
            .any(|id| links.get(id).is_some_and(Link::is_busy))
    }

    /// Every account's link, in no order a person would know. Read in a component, it redraws
    /// when any of them moves.
    pub fn all_links(&self) -> Vec<(AccountId, Link)> {
        self.links
            .read()
            .iter()
            .map(|(id, link)| (id.clone(), link.clone()))
            .collect()
    }

    /// The accounts waiting for the person to sign in again or to allow Mail again. Read in a
    /// component, it redraws when any link moves.
    pub fn needs(&self) -> Vec<(AccountId, Need)> {
        needs_you(&self.all_links())
    }

    /// Those of [`Fetching::needs`] that `shell` is showing.
    pub fn needs_in_view(&self, shell: &Shell) -> Vec<(AccountId, Need)> {
        needs_you(&self.links_in_view(shell))
    }

    /// Whether every account has had its first pass say how it stands, so that "needs nothing"
    /// is known and not only not yet asked.
    pub fn settled(&self) -> bool {
        need::settled(&self.all_links())
    }

    /// The links of the accounts in view, with whom they belong to.
    pub fn links_in_view(&self, shell: &Shell) -> Vec<(AccountId, Link)> {
        let links = self.links.read();
        self.in_view(shell)
            .into_iter()
            .filter_map(|id| links.get(&id).map(|link| (id, link.clone())))
            .collect()
    }

    /// The operation to draw for the accounts in view: running while any of them is.
    pub fn op_in_view(&self, shell: &Shell) -> Operation {
        let ops = self.ops.read();
        self.in_view(shell)
            .iter()
            .filter_map(|id| ops.get(id).copied())
            .find(|op| matches!(op, Operation::Running(_)))
            .unwrap_or_default()
    }

    /// What `account`'s freshness is judged by besides its link: when the store last recorded a
    /// finished pass of it, by this window or by a watch beside it, and what its server allows.
    /// As the client has it read: a watch's passes move nothing in this window's links, and the
    /// store is not read here. An account not read yet is taken to poll at the default interval.
    pub fn pace(&self, account: &AccountId) -> Pace {
        self.paces
            .read()
            .value()
            .and_then(|paces| {
                paces
                    .iter()
                    .find(|(id, _)| id == account)
                    .map(|(_, pace)| *pace)
            })
            .unwrap_or_else(|| {
                Pace::of_watch(&mail_domain::WatchMode::Poll {
                    every: mail_core::client::sync::due::IDLE,
                })
            })
    }

    /// `account`'s own status line, what its tile's mark says: `None` for an account with
    /// nothing to fetch (local folders).
    pub fn account_line(&self, account: &AccountId, now: Timestamp) -> Option<StatusLine> {
        let link = self.links.read().get(account).cloned()?;
        Some(status_line(
            &[(&link, self.pace(account))],
            now,
            &jiff::tz::TimeZone::system(),
            crate::clock::hours(),
        ))
    }

    pub fn status(&self, shell: &Shell, now: Timestamp) -> StatusLine {
        let links = self.links.read();
        let shown: Vec<(&Link, Pace)> = self
            .in_view(shell)
            .iter()
            .filter_map(|id| links.get(id).map(|link| (link, self.pace(id))))
            .collect();
        status_line(
            &shown,
            now,
            &jiff::tz::TimeZone::system(),
            crate::clock::hours(),
        )
    }
}

/// What Sync says when what it would fetch is already being fetched.
pub const ALREADY_SYNCING: &str = "Already checking for mail.";

/// Sync what `shell` is showing, from the toolbar button and the command menu alike.
///
/// While any of it is already fetching a second press is the same request, and starts nothing;
/// it says so, because a press that does nothing visible reads as a button that is broken. Every
/// folder fetched on opening is fetched again the next time it is opened.
pub fn sync_now(shell: &Shell) {
    let Some(fetching) = try_consume_context::<Fetching>() else {
        return;
    };
    if fetching.busy_in(shell) {
        crate::motion::tell(ALREADY_SYNCING.to_owned(), crate::motion::Follow::Nothing);
        return;
    }
    fetching.forget_folders();
    fetching.sync(&fetching.in_view(shell), Trigger::Manual);
}

/// Sync `account` alone, from its tile's menu, as [`sync_now`] does for what is shown: a second
/// ask while it fetches starts nothing, and says so.
pub fn sync_account(account: AccountId) {
    let Some(fetching) = try_consume_context::<Fetching>() else {
        return;
    };
    if fetching
        .link(account.clone())
        .is_some_and(|link| link.is_busy())
    {
        crate::motion::tell(ALREADY_SYNCING.to_owned(), crate::motion::Follow::Nothing);
        return;
    }
    fetching.forget_folders();
    fetching.sync(&[account], Trigger::Manual);
}

/// How often the status line is read again, so "5 minutes ago" moves on. A minute is the finest
/// the words go.
const STATUS_EVERY: std::time::Duration = std::time::Duration::from_secs(30);

/// What the accounts `shell` shows are doing, as [`Fetching::status`] says it, read again every
/// [`STATUS_EVERY`]. `None` in a window with no fetching. A hook: the component that calls it is
/// the one a tick of the clock draws again, so it is called by the small parts that say the
/// line (the sidebar's sync mark, the list's bar and its ⋯), never by the list.
pub fn use_status(shell: Signal<Shell>) -> Option<StatusLine> {
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            base_machine::time::clock::sleep(STATUS_EVERY).await;
            tick += 1;
        }
    });
    let _ = tick();
    let fetching = try_consume_context::<Fetching>()?;
    Some(fetching.status(&shell.read(), crate::clock::now()))
}

/// Say which accounts came since the window last looked, once it has looked: an account added in
/// its own window (or by `mailo account add`) is otherwise seen only as the sidebar changing. As
/// the client keeps the accounts read; the first reading is only what was already there.
fn announce_added() {
    let accounts = crate::live::use_live(|| mail_core::client::query::Accounts);
    let known = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(None::<BTreeSet<AccountId>>)));
    use_effect(move || {
        let Snapshot::Ready { value, .. } = &*accounts.read() else {
            return;
        };
        let rows = crate::data::rows_of(value);
        let mut known = known.borrow_mut();
        if let Some(before) = known.as_ref() {
            for row in rows.iter().filter(|row| !before.contains(&row.id)) {
                crate::motion::tell(
                    mail_ui_model::copy::toasts::account_added(&row.address),
                    crate::motion::Follow::Nothing,
                );
            }
        }
        *known = Some(rows.iter().map(|row| row.id.clone()).collect());
    });
}

/// What the client's fetching reaches, as this window lends it: the servers, unless a test
/// provided its own pass, watch, folder fetch or word on who schedules. A pass that stored mail
/// says so through the window's notices, as `speaking` has them.
fn seams(client: &Client, speaking: Arc<std::sync::Mutex<Speaking>>) -> Seams {
    let pass = try_consume_context::<Passer>().unwrap_or_else(|| Passer::server(client));
    let listener = try_consume_context::<live::Listener>().unwrap_or_default();
    let delegate = try_consume_context::<Delegate>().unwrap_or_default();
    let folder = try_consume_context::<folder_open::Fetcher>()
        .unwrap_or_else(|| folder_open::Fetcher::server(client));
    Seams {
        pass: pass.0,
        listen: listener.listen,
        pushers: listener.pushers,
        daemon: listener.daemon,
        schedule: delegate.0,
        folder: folder.0,
        announce: try_consume_context::<crate::notices::Notices>().map(|notices| Announce {
            notifier: notices.0,
            speaking,
        }),
        timing: Timing {
            beat: listener.beat,
            first: listener.first,
            retry: listener.retry,
        },
    }
}

/// Provide [`Fetching`] for the window, and have the client fetch. Once, from `App`.
pub fn use_fetching() -> Fetching {
    let client = crate::live::use_client();
    // The first window to ask starts it: the program's client fetches on a thread of its own
    // from then on, and one that reads here hands back what this window runs.
    let speaking = use_hook(|| Arc::new(std::sync::Mutex::new(Speaking::default())));
    let settings = try_consume_context::<Signal<mail_ui_model::settings::MailSettings>>();
    // What the notices say follows Settings, as it is changed.
    {
        let speaking = speaking.clone();
        use_effect(move || {
            if let Some(settings) = settings {
                let notifications = settings.read().notifications.clone();
                *speaking
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Speaking {
                    on: notifications.new_mail == mail_ui_model::settings::NewMail::On,
                    whom: notifications.notify_for.into(),
                };
            }
        });
    }
    // Asked once: the client runs the fetching on a task of its own until it stops.
    use_hook({
        let client = client.clone();
        let speaking = speaking.clone();
        move || client.fetch(seams(&client, speaking))
    });
    let first = client
        .fetched()
        .map(|fetched| fetched.borrow().clone())
        .unwrap_or_default();
    let links = use_signal(|| first.links.clone());
    let offers = use_signal(|| first.offers.clone());
    let folders = use_signal(|| first.folders.clone());
    let ops = use_signal(BTreeMap::new);
    let untried = use_signal(BTreeMap::new);
    let held = use_signal(|| client.clone());
    let paces = crate::live::use_live(move || {
        mail_core::client::query::Paces(links.read().keys().cloned().collect())
    });
    let fetching = use_context_provider(|| Fetching {
        links,
        ops,
        folders,
        offers,
        untried,
        client: held,
        paces,
    });
    announce_added();
    let _following = use_future(move || {
        let fetched = held.peek().fetched();
        async move {
            let Some(mut fetched) = fetched else {
                return;
            };
            loop {
                let now = fetched.borrow_and_update().clone();
                follow(fetching, &now);
                if fetched.changed().await.is_err() {
                    return;
                }
            }
        }
    });
    fetching
}

/// Write what the client's fetching now is into the window's signals, each only if it moved.
/// Which accounts came is [`announce_added`]'s, from the accounts the client has read.
fn follow(fetching: Fetching, now: &Fetched) {
    let Fetching {
        mut links,
        mut ops,
        mut folders,
        mut offers,
        mut untried,
        ..
    } = fetching;
    let passed = |id: &AccountId, then: &Link| {
        now.links
            .get(id)
            .is_some_and(|link| link.passed_since(then))
    };
    if untried.peek().iter().any(|(id, then)| passed(id, then)) {
        untried.write().retain(|id, then| !passed(id, then));
    }
    if *links.peek() != now.links {
        let next: BTreeMap<AccountId, Operation> = now
            .links
            .iter()
            .map(|(id, link)| {
                let before = ops.peek().get(id).copied().unwrap_or_default();
                (id.clone(), host::operation(before, link))
            })
            .collect();
        if *ops.peek() != next {
            ops.set(next);
        }
        links.set(now.links.clone());
    }
    if *offers.peek() != now.offers {
        offers.set(now.offers.clone());
    }
    if *folders.peek() != now.folders {
        folders.set(now.folders.clone());
    }
}
