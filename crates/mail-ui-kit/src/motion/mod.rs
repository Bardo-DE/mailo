//! Motion keyed to state.
//!
//! Every animation here starts because something the window already knows became true, never
//! because a timer stands in for it, and every one is the UI kit's, timed by the UI kit's motion clock
//! (`ui_components::prelude::settle`), never by an `animationend` event (coherence rule 4):
//!
//! - a row leaves because an op was applied and the row no longer belongs to the list: the UI kit's
//!   `List` plays the exit for a key that stops being listed and closes the gap;
//! - the undo toast is up because an op was applied, and it names it (the UI kit's `ToastHost`).
//!
//! **The row leaves on the press.** The write goes to the client (`mail_core::client::Act`), which
//! applies it off the thread that draws; the list stops drawing what it takes out at once
//! (`list_query::hide`), and the undo and the toast that names it come when it is done.

pub mod drag;
mod onward;
mod toast;

pub use drag::Ghost;
pub use toast::Toast;

use crate::ops::resolve;
use crate::view::Shell;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::act::{Destroyed, Keep, Performed, TookBack};
use mail_core::client::{Acted, Destroy, Perform, TakeBack, Ticket};
use mail_core::client::{CallError, Fault};
use mail_domain::*;
use mail_logic::act::Refused;
use mail_logic::undo::{Undo, UndoHandle};
use mail_ui_model::copy;
use ui_components::stack::toast_hub::{ToastAction, ToastHub, UndoToken};

/// What the toast says, and which op it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub text: String,
    pub serial: u64,
    pub follow: Follow,
}

/// What the toast offers beside its words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Follow {
    /// The tab that takes back the op the stack holds under this handle.
    Undo(UndoHandle),
    /// A button of the feature's own, which it made and which does what it knows how: archive
    /// what a list already sent, or try a sign-in again.
    Do(Deed),
    /// Undo for something deleted in Settings that is not mail: put it back as it was.
    Restore(Restore),
    /// After Block Sender: take back the conversation's move to Spam (`undo`, when it moved) and
    /// take the block off the list (`sender`, none when they were blocked already, so that
    /// block is not this gesture's to remove).
    Unblock {
        sender: Option<SenderPattern>,
        undo: Option<UndoHandle>,
    },
    /// Nothing to take back: an unsubscribe, once made, is the list's.
    Nothing,
}

/// What a [`Deed`] does: given the client and the window's shell.
type DeedFn = dyn Fn(&Client, Signal<Shell>);

/// A toast button made by the part of the window that said the toast: the words it wears, and
/// what it does when pressed, given the client and the window's shell. The window's motion does
/// not know what any of them do, so a part is not named here for the sake of its button.
#[derive(Clone)]
pub struct Deed {
    label: &'static str,
    run: std::rc::Rc<DeedFn>,
}

impl Deed {
    /// A button labelled `label` that does `run` when it is pressed.
    pub fn new(label: &'static str, run: impl Fn(&Client, Signal<Shell>) + 'static) -> Self {
        Self {
            label,
            run: std::rc::Rc::new(run),
        }
    }

    /// The button's words.
    pub fn label(&self) -> &'static str {
        self.label
    }

    /// Do what the button does.
    pub fn press(&self, client: &Client, shell: Signal<Shell>) {
        (self.run)(client, shell);
    }
}

impl std::fmt::Debug for Deed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Deed")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Deed {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label && std::rc::Rc::ptr_eq(&self.run, &other.run)
    }
}

impl Eq for Deed {}

/// Something deleted in Settings that a toast's Undo puts back as it was. Mail goes on the undo
/// stack as a patch; these are records of their own, so each keeps the whole record instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restore {
    Rule(Rule),
    Key(PgpKey),
    Cert(SmimeCert),
    Signature(Signature),
    Template(Box<mail_core::client::template::Deleted>),
    View(View),
    /// A conversation taken out of History.
    Opened(mail_logic::history::Opened),
    /// A redirect still in its grace period: Undo withdraws it.
    Redirect(mail_core::client::compose::Redirected),
    /// An address taken out of the recipient suggestions: Undo offers it again.
    Suggestion(String),
    /// Cards made one: Undo makes them several again.
    Merged(Box<mail_core::client::contacts::people::Merged>),
}

impl Restore {
    /// Put it back in `client`, or say why not.
    pub async fn put_back(&self, client: &Client) -> Result<(), String> {
        match self {
            Restore::Rule(rule) => client
                .rules_manage()
                .restore(rule)
                .await
                .map_err(not_put_back),
            Restore::Key(key) => client.keys().restore(key).await.map_err(not_put_back),
            Restore::Cert(cert) => client.certs().restore(cert).await.map_err(not_put_back),
            Restore::Signature(had) => client.signing().restore(had).await.map_err(not_put_back),
            Restore::Template(had) => client.template().restore(had).await.map_err(not_put_back),
            Restore::View(view) => match client.act(Keep::View(view.clone())).await {
                Some(Acted { done, .. }) => done.map(|_| ()).map_err(not_put_back),
                None => Err(copy::errors::NOT_KEPT_CLOSING.to_owned()),
            },
            Restore::Opened(had) => client.history().put_back(*had).await.map_err(not_put_back),
            Restore::Redirect(redirected) => client
                .compose()
                .withdraw_redirect(redirected)
                .await
                .map_err(not_put_back),
            Restore::Suggestion(address) => {
                client.book().restore(address).await.map_err(not_put_back)
            }
            Restore::Merged(done) => client.people().unmerge(done).await.map_err(not_put_back),
        }
    }
}

/// What Undo says when the client would not take back what it deleted.
fn not_put_back(why: impl std::fmt::Display) -> String {
    crate::remedy::plainly(mail_ui_model::copy::errors::NOT_KEPT_HERE, why)
}

/// the UI kit's toast host, and what its buttons do: made by a component that lives as long as the
/// window, because the handler belongs to the scope that made it and must outlive the toast.
#[derive(Debug, Clone, Copy)]
pub struct Toasts {
    pub hub: ToastHub,
    pub on_undo: EventHandler<UndoToken>,
    /// What the button of a feature's own deed does ("Archive All", "Try Again"): it reads the
    /// deed it offered from [`Motion::toast`] when pressed.
    pub on_deed: EventHandler<()>,
    /// What the Undo of a deletion in Settings does: it reads what to put back from
    /// the window's motion when pressed.
    pub on_restore: EventHandler<()>,
    /// What the Undo of Block Sender does: it reads the block and the move to take back from
    /// [`Motion::toast`] when pressed.
    pub on_unblock: EventHandler<()>,
}

/// The motion state the window shares.
#[derive(Debug, Clone, Copy)]
pub struct Motion {
    /// The follow-up a toast on screen offers that is not an undo (archive what a list already
    /// sent, or take a block back), kept here for its button's handler to read. The toast
    /// itself is the UI kit's, through [`Motion::toasts`].
    pub toast: Signal<Option<Said>>,
    /// What was deleted last that is not mail, for ⌘Z: kept past its toast, and let go when it is
    /// put back or something newer can be undone.
    put_away: CopyValue<Option<Restore>>,
    /// The window root's toast host and the handlers its buttons call, once the list has mounted
    /// under the root. Not reactive: only a toast being said reads it.
    pub toasts: CopyValue<Option<Toasts>>,
    /// The place a hovered Archive or Snooze button would send the row to.
    pub dest: Signal<Option<&'static str>>,
    pub drag: Signal<drag::Drag>,
    /// The ids the list drew last, in order. Not reactive: only an op reads it.
    pub order: CopyValue<Vec<ThreadId>>,
    /// The message each of `order`'s rows is, while the list gives a message to a row; empty
    /// otherwise.
    pub messages: CopyValue<Vec<MessageId>>,
    /// Writes asked of the client that are not done yet, and the undos pressed meanwhile.
    pub underway: CopyValue<Underway>,
    /// How a send that was taken back goes again for its time: the composer's, so the window
    /// that composes says how ([`use_motion_resending`]), and a window that does not never
    /// has one to undo.
    pub resend: Resender,
}

/// Queue a send again for its time, sealed again as it asks: whether it could be.
pub type Resender = for<'a> fn(&'a Client, mail_logic::undo::Resend) -> Resent<'a>;

/// What a [`Resender`] answers: whether the send could be queued again.
pub type Resent<'a> = std::pin::Pin<Box<dyn std::future::Future<Output = bool> + 'a>>;

fn no_resend<'a>(_: &'a Client, _: mail_logic::undo::Resend) -> Resent<'a> {
    Box::pin(std::future::ready(false))
}

/// What a press has asked of the client that has not come back, so an Undo pressed in between
/// takes back that press's gesture and not an older one.
///
/// Gestures are told apart, not counted: they are done in the order the client finishes them,
/// which is not always the order they were asked in, so the entry an Undo owes is found by the
/// gesture it was pressed for, never by being the newest on the stack when it is made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Underway {
    next: u64,
    /// Gestures asked and not done, oldest first, and whether an Undo is owed to each.
    gestures: Vec<(u64, bool)>,
}

impl Underway {
    /// A gesture is asked: the number it is done under.
    fn asked(&mut self) -> u64 {
        let this = self.next;
        self.next += 1;
        self.gestures.push((this, false));
        this
    }

    /// An Undo is pressed: whether it waits for the newest gesture underway that is not owed
    /// one already, rather than taking back the entry on the stack, which is an older
    /// gesture's.
    fn undo_pressed(&mut self) -> bool {
        match self.gestures.iter_mut().rev().find(|(_, owed)| !*owed) {
            Some((_, owed)) => {
                *owed = true;
                true
            }
            None => false,
        }
    }

    /// Gesture `this` is done, its entry kept or not. Whether an Undo was waiting for it, to be
    /// made now.
    fn done(&mut self, this: u64) -> bool {
        match self.gestures.iter().position(|(asked, _)| *asked == this) {
            Some(at) => self.gestures.remove(at).1,
            None => false,
        }
    }
}

/// Make the motion state for the window. Called once, from `App`.
pub fn use_motion() -> Motion {
    use_motion_resending(no_resend)
}

/// [`use_motion`] for a window that composes: a send taken back by Undo goes again by `resend`.
pub fn use_motion_resending(resend: Resender) -> Motion {
    // At the root, not at this component: a task that outlives the component that started it
    // runs on the window's root scope, and what it has to say is looked up from there.
    use_hook(|| {
        dioxus::core::provide_root_context(Motion {
            toast: Signal::new(None),
            put_away: CopyValue::new(None),
            toasts: CopyValue::new(None),
            dest: Signal::new(None),
            drag: Signal::new(drag::Drag::Idle),
            order: CopyValue::new(Vec::new()),
            messages: CopyValue::new(Vec::new()),
            underway: CopyValue::new(Underway::default()),
            resend,
        })
    })
}

/// The window's motion state, when there is a window around the caller.
pub fn motion() -> Option<Motion> {
    try_consume_context::<Motion>()
}

/// Apply what a button means, and let the window show it.
pub async fn act_kind(client: &Client, shell: Signal<Shell>, on: On, kind: OpKind) -> bool {
    match resolve(client, on.thread(), kind).await {
        Some(op) => act(client, shell, on, op),
        None => false,
    }
}

/// Apply `op` to `on` now, keep its undo, and start whatever motion it means.
pub fn act(client: &Client, shell: Signal<Shell>, on: On, op: Op) -> bool {
    act_all(client, shell, vec![(on, op)]) > 0
}

/// Apply each op to its conversation now, as one gesture: one undo entry that takes every one
/// of them back, and one toast that counts them. Returns how many were applied, when that is
/// known as it returns (a client that applies on this thread); `0` while the write is still
/// under way, which is not a claim that nothing will be applied: the list shows a refusal when
/// the client reports it ([`Hiding::settle`]), and nothing moves on a count that is a guess.
///
/// `Op::apply` is about one thread, so the ops are applied one by one; what makes them one
/// gesture is that their undos are kept together (`UndoStack::push_all`). A row that no longer
/// belongs to the list leaves with it: the UI kit's `List` plays that exit.
pub fn act_all(client: &Client, shell: Signal<Shell>, ops: Vec<(On, Op)>) -> usize {
    act_saying(client, shell, ops, None)
}

/// [`act_all`], its toast saying `instead` rather than what the ops did, when there is more to
/// say than the op: the toast goes up once the ops are done, so words put up before then would
/// be replaced by the op's own.
pub(crate) fn act_saying(
    _store: &Client,
    shell: Signal<Shell>,
    ops: Vec<(On, Op)>,
    instead: Option<String>,
) -> usize {
    if ops.is_empty() {
        return 0;
    }
    let place = crate::bin::filed_shown(&shell.peek());
    let ops: Vec<(On, Op)> = ops
        .into_iter()
        .map(|(on, op)| (on, mail_core::client::conversation::meant_in(place, on, op)))
        .collect();
    let hours = crate::clock::hours();
    let hiding = crate::list_query::hide(&ops);
    let delete = delete_means();
    let motion = motion();
    let filed: Vec<On> = ops
        .iter()
        .filter(|(_, op)| onward::files(op))
        .map(|(on, _)| *on)
        .collect();
    let onward = onward::Onward::after(motion, shell, &filed);
    let gesture = begin(motion);
    let ticket = crate::live::client().act(Perform { ops, delete });
    if let Some(mut motion) = motion {
        motion.dest.set(None);
    }
    when_done(ticket, move |acted| {
        let Some(Acted { done, generation }) = acted else {
            hiding.settle(None, &[]);
            end(motion, shell, gesture, None);
            return 0;
        };
        // What was refused stays where it was, so it is drawn again.
        let refused: Vec<On> = done.refused.iter().map(|(on, _)| *on).collect();
        hiding.settle(Some(generation), &refused);
        // One refused is still there to be read.
        let onward = onward.filter(|onward| !refused.iter().any(|on| on.holds(onward.from())));
        let (applied, kept) = performed(motion, shell, done, |op, count| {
            instead.unwrap_or_else(|| {
                copy::toasts::performed_on(op, count, &jiff::tz::TimeZone::system(), hours)
            })
        });
        end(motion, shell, gesture, kept);
        if let Some(onward) = onward {
            onward.go(shell);
        }
        applied
    })
    .unwrap_or(0)
}

/// A gesture is asked of the client: the number to hand [`end`] when it is done.
pub fn begin(motion: Option<Motion>) -> u64 {
    motion.map_or(0, |mut motion| motion.underway.write().asked())
}

/// Gesture `gesture`, asked by [`begin`], is done, and `kept` is the entry it left on the stack
/// (none when it applied nothing). An Undo pressed meanwhile takes back exactly that entry now,
/// whatever other gestures finished first; a gesture that kept nothing leaves nothing to take
/// back, and the Undo is not spent on an older one.
pub fn end(motion: Option<Motion>, shell: Signal<Shell>, gesture: u64, kept: Option<UndoHandle>) {
    let Some(mut owner) = motion else {
        return;
    };
    let owed = owner.underway.write().done(gesture);
    if let (true, Some(handle)) = (owed, kept) {
        let client = crate::live::client();
        // Outlives the component that asked, as the gesture it takes back does.
        dioxus::core::spawn_forever(async move {
            undo_by(&client, shell, motion, handle).await;
        });
    }
}

/// Keep what `performed` takes back as one entry and say it, in the words `say` has for the op and
/// how many it was applied to, with why anything was refused: what an
/// op applied comes to in the window. Returns how many were applied, and the handle of the entry
/// kept.
pub fn performed(
    motion: Option<Motion>,
    shell: Signal<Shell>,
    Performed { done, refused }: Performed,
    say: impl FnOnce(&Op, usize) -> String,
) -> (usize, Option<UndoHandle>) {
    let count = done.len();
    let Some((_, op, _)) = done.first() else {
        if let Some(why) = why_nothing(&refused) {
            tell_through(motion, copy::toasts::not_done(&why));
        }
        return (0, None);
    };
    let words = match done.iter().all(|(_, op, undo)| is_to_sent(op, undo)) {
        true => copy::toasts::MOVED_TO_SENT.to_owned(),
        false => say(op, count),
    };
    let said = with_refused(words, &refused);
    let undos = done.into_iter().map(|(.., undo)| undo).collect();
    match record_through(motion, shell, undos, said) {
        Some(handle) => (count, Some(handle)),
        None => (0, None),
    }
}

/// Whether `op` brought back only what the person had sent, which goes to Sent and not the inbox.
fn is_to_sent(op: &Op, undo: &Undo) -> bool {
    matches!(op, Op::Restore | Op::RestoreFrom(_))
        && undo
            .forward
            .changes
            .iter()
            .all(|change| matches!(change, Change::MessageMailbox(_, MailboxRole::Sent)))
}

/// Why a gesture that did nothing did nothing: the first refusal that is about more than a thing
/// being so already, which nobody needs telling.
fn why_nothing<T>(refused: &[(T, CallError)]) -> Option<String> {
    refused
        .iter()
        .map(|(_, why)| why)
        .find(|why| *why.fault() != Fault::Refused(Refused::Already))
        .map(|why| crate::remedy::told(why.clone()))
}

/// `said` of what a gesture did, with what it could not do: one that was passed over
/// ([`Refused::passed_over`]) among several goes without a word.
fn with_refused<T>(said: String, refused: &[(T, CallError)]) -> String {
    let failed: Vec<&CallError> = refused
        .iter()
        .map(|(_, why)| why)
        .filter(|why| !matches!(why.fault(), Fault::Refused(why) if why.passed_over()))
        .collect();
    match failed.first() {
        Some(why) => {
            copy::toasts::done_but(&said, failed.len(), &crate::remedy::told((*why).clone()))
        }
        None => said,
    }
}

/// What Delete means in this window's settings.
pub fn delete_means() -> mail_core::client::erase::Delete {
    try_consume_context::<Signal<mail_ui_model::settings::MailSettings>>()
        .map(|settings| settings.peek().mailboxes.delete)
        .unwrap_or_default()
        .into()
}

/// Hand what `ticket` says to `then` once it is done: here and now when it already is (a client
/// that applies on this thread), otherwise from a task of the window's that outlives the
/// component that asked, so a row that has left still has its undo kept. Returns what `then`
/// did, when it ran here.
///
/// Tasks are woken in no order of their own, so two tickets the client answered one after the
/// other can reach their tasks the other way round, and the second gesture's undo would then sit
/// under the first's on the stack. What comes of the tickets is therefore handed on in the order
/// they were asked ([`Turns`]).
pub fn when_done<D: 'static, T: 'static>(
    mut ticket: Ticket<D>,
    then: impl FnOnce(Option<Acted<D>>) -> T + 'static,
) -> Option<T> {
    if let Some(acted) = ticket.now() {
        if Turns::idle() {
            return Some(then(Some(acted)));
        }
        // Answered already, but behind a ticket asked before it that is not handed on yet.
        Turns::take().run(Box::new(move || {
            then(Some(acted));
        }));
        return None;
    }
    let mut place = Turns::take();
    dioxus::core::spawn_forever(async move {
        let acted = ticket.await;
        place.run(Box::new(move || {
            then(acted);
        }));
    });
    None
}

thread_local! {
    static TURNS: std::cell::RefCell<Turns> = const { std::cell::RefCell::new(Turns::new()) };
}

type Handing = Box<dyn FnOnce()>;

/// The order the window's tickets were asked in, and the answers that came early, kept until
/// every ticket asked before them has been handed on.
struct Turns {
    /// The turn the next ticket asked is given.
    next: u64,
    /// The turn to be handed on next.
    serving: u64,
    /// Answers that came before their turn; `None` for a turn given up.
    early: std::collections::BTreeMap<u64, Option<Handing>>,
}

impl Turns {
    const fn new() -> Self {
        Self {
            next: 0,
            serving: 0,
            early: std::collections::BTreeMap::new(),
        }
    }

    /// Whether every ticket asked has been handed on.
    fn idle() -> bool {
        TURNS.with_borrow(|turns| turns.serving == turns.next)
    }

    /// The next turn.
    fn take() -> Place {
        TURNS.with_borrow_mut(|turns| {
            let at = turns.next;
            turns.next += 1;
            Place { at, spent: false }
        })
    }

    /// Keep `handing` for turn `at`, then hand on every answer kept whose turn has come.
    fn answer(at: u64, handing: Option<Handing>) {
        TURNS.with_borrow_mut(|turns| turns.early.insert(at, handing));
        loop {
            // Not held while handing on, which may ask another ticket.
            let ready = TURNS.with_borrow_mut(|turns| {
                let handing = turns.early.remove(&turns.serving)?;
                turns.serving += 1;
                Some(handing)
            });
            match ready {
                Some(Some(handing)) => handing(),
                Some(None) => {}
                None => return,
            }
        }
    }
}

/// One ticket's turn.
struct Place {
    at: u64,
    spent: bool,
}

impl Place {
    fn run(&mut self, handing: Handing) {
        self.spent = true;
        Turns::answer(self.at, Some(handing));
    }
}

impl Drop for Place {
    /// A task dropped before its ticket was answered gives up its turn, or the ones after wait
    /// on it for good.
    fn drop(&mut self) {
        // Not while the thread's own state is being torn down, when no one waits any more.
        if !self.spent && TURNS.try_with(|_| ()).is_ok() {
            Turns::answer(self.at, None);
        }
    }
}

/// Keep what the person made or forgot, written off the thread that draws like an op is: `then`
/// is handed what came of it once it is done (the label a [`Keep::Label`] made, else `None`), or
/// the sentence that says why not.
pub fn keep(keep: Keep, then: impl FnOnce(Result<Option<mail_domain::LabelId>, String>) + 'static) {
    let ticket = crate::live::client().act(keep);
    when_done(ticket, move |acted| {
        then(match acted {
            Some(Acted { done, .. }) => {
                done.map_err(|why| crate::remedy::plainly(copy::errors::NOT_KEPT_HERE, why))
            }
            None => Err(copy::errors::NOT_KEPT_CLOSING.to_owned()),
        })
    });
}

/// The same, as a future: for a write that runs inside a task.
pub async fn kept(keep: Keep) -> Result<(), String> {
    match crate::live::client().act(keep).await {
        Some(Acted { done, .. }) => done
            .map(|_| ())
            .map_err(|why| crate::remedy::plainly(copy::errors::NOT_KEPT_HERE, why)),
        None => Err(copy::errors::NOT_KEPT_CLOSING.to_owned()),
    }
}

/// The one way an undoable action is kept and shown: `undos` go on the window's stack as one
/// entry, taken back together by ⌘Z or by the toast's Undo, and `said` goes up in that toast.
/// Nothing to undo is still said, in plain words, and keeps no entry.
pub fn record(shell: Signal<Shell>, undos: Vec<Undo>, said: String) -> Option<UndoHandle> {
    record_through(motion(), shell, undos, said)
}

/// [`record`], through motion state looked up earlier: for what is kept once a write the
/// window gave the client is done, from a task that no longer finds the window's.
pub fn record_through(
    motion: Option<Motion>,
    mut shell: Signal<Shell>,
    undos: Vec<Undo>,
    said: String,
) -> Option<UndoHandle> {
    let handle = shell.write().undo.push_all(undos);
    if let Some(motion) = motion {
        motion.say(said, handle.map_or(Follow::Nothing, Follow::Undo));
    }
    handle
}

/// Apply what a button means to each of `targets`, as one gesture ([`act_all`]).
///
/// One it is not for is refused by the client and passed over: archiving a selection that holds
/// something already archived archives the rest and leaves that one be, and its undo does not
/// "restore" what the gesture never moved.
pub async fn act_kind_all(
    client: &Client,
    shell: Signal<Shell>,
    targets: &[On],
    kind: OpKind,
) -> usize {
    let mut ops = Vec::with_capacity(targets.len());
    for on in targets {
        if let Some(op) = resolve(client, on.thread(), kind).await {
            ops.push((*on, op));
        }
    }
    act_all(client, shell, ops)
}

/// Delete forever what each of `targets` holds in `bin`, as one gesture the user has already
/// confirmed. Nothing goes on the undo stack, and what is there about those messages is
/// forgotten, so ⌘Z cannot claim to bring any of them back. Returns how many messages were
/// deleted. The rows leave with the list: the UI kit's `List` plays the exit, and the toast has no
/// Undo.
pub fn destroy_all(_store: &Client, mut shell: Signal<Shell>, targets: &[On]) -> usize {
    if targets.is_empty() {
        return 0;
    }
    let ops: Vec<(On, Op)> = targets.iter().map(|on| (*on, Op::Destroy)).collect();
    let hiding = crate::list_query::hide(&ops);
    let ticket = crate::live::client().act(Destroy(targets.to_vec()));
    let asked = targets.len();
    let targets = targets.to_vec();
    let motion = motion();
    let onward = onward::Onward::after(motion, shell, &targets);
    when_done(ticket, move |acted| {
        let Some(Acted {
            done: Destroyed { gone, refused },
            generation,
        }) = acted
        else {
            hiding.settle(None, &[]);
            return 0;
        };
        let kept: Vec<On> = refused.iter().map(|(on, _)| *on).collect();
        hiding.settle(Some(generation), &kept);
        if gone.is_empty() {
            if let Some(why) = why_nothing(&refused) {
                tell_through(motion, copy::toasts::not_done(&why));
            }
            return 0;
        }
        shell.write().undo.forget_messages(&gone);
        if let Some(onward) = onward {
            onward.go(shell);
        }
        {
            let mut shell = shell.write();
            let read = shell.opened().map(|open| shell.shown_of(open));
            if read.is_some_and(|read| targets.iter().any(|on| on.holds(read))) {
                shell.close();
            }
        }
        if let Some(motion) = motion {
            motion.say(
                with_refused(crate::bin::said(gone.len()), &refused),
                Follow::Nothing,
            );
        }
        gone.len()
    })
    .unwrap_or(asked)
}

/// Put up the toast for something that is not an op on one row.
pub fn tell(text: String, follow: Follow) {
    if let Some(motion) = motion() {
        motion.say(text, follow);
    }
}

/// [`tell`], through motion state looked up earlier: for a task that outlives the component
/// that started it, where the lookup would no longer find the window's.
pub fn tell_through(motion: Option<Motion>, text: String) {
    if let Some(motion) = motion {
        motion.say(text, Follow::Nothing);
    }
}

/// Say `text` through motion state looked up earlier, with an Undo that puts `restore` back: for
/// a task that outlives the component that started it. Hands the words back when there is no
/// window to say them in.
pub fn offer_restore(motion: Option<Motion>, text: String, restore: Restore) -> Result<(), String> {
    match motion {
        Some(motion) => {
            motion.say(text, Follow::Restore(restore));
            Ok(())
        }
        None => Err(text),
    }
}

/// Block Sender's second half: file `thread` in Spam as Mark as Spam does, and say `text` once,
/// with the one Undo that takes back both that move and `sender`, the block just made
/// ([`Follow::Unblock`]).
pub async fn spam_and_offer_unblock(
    client: &Client,
    mut shell: Signal<Shell>,
    thread: ThreadId,
    sender: Option<SenderPattern>,
    text: String,
) {
    let onward = onward::Onward::after(motion(), shell, &[On::Conversation(thread)]);
    let acted = client
        .act(Perform {
            ops: vec![(On::Conversation(thread), Op::Spam)],
            delete: delete_means(),
        })
        .await;
    // A client that has stopped moved nothing.
    let (undos, text) = acted.map_or((Vec::new(), text.clone()), |acted| {
        let Performed { done, refused } = acted.done;
        (
            done.into_iter().map(|(.., undo)| undo).collect(),
            with_refused(text, &refused),
        )
    });
    let moved = shell.write().undo.push_all(undos);
    if let Some(onward) = onward.filter(|_| moved.is_some()) {
        onward.go(shell);
    }
    tell(
        text,
        Follow::Unblock {
            sender,
            undo: moved,
        },
    );
}

/// Report `thread` as phishing, then block `sender` when asked to, and say it once with the one
/// Undo that takes back the report and the move, and the block just made.
pub fn report_phishing(mut shell: Signal<Shell>, thread: ThreadId, sender: Option<EmailAddress>) {
    let client = crate::live::client();
    let motion = motion();
    let onward = onward::Onward::after(motion, shell, &[On::Conversation(thread)]);
    // The alert that asked is gone by now, so the task is the window's.
    dioxus::core::spawn_forever(async move {
        let undos = match client.phishing().report(thread).await {
            Ok(undos) => undos,
            Err(why) => {
                let why = crate::remedy::told(why);
                tell_through(motion, copy::warnings::not_reported(&why));
                return;
            }
        };
        // A report that did nothing is refused above.
        if undos.is_empty() {
            return;
        }
        if let Some(onward) = onward {
            onward.go(shell);
        }
        let Some(sender) = sender else {
            record_through(
                motion,
                shell,
                undos,
                copy::warnings::REPORTED_TOAST.to_owned(),
            );
            return;
        };
        match client.blocking().block(&SenderPattern::of(&sender)).await {
            Ok(blocked) => {
                let made = match blocked {
                    mail_core::client::rules::block::Blocked::Made(made) => Some(made),
                    mail_core::client::rules::block::Blocked::Already(_) => None,
                };
                let undo = shell.write().undo.push_all(undos);
                if let Some(motion) = motion {
                    motion.say(
                        copy::warnings::REPORTED_AND_BLOCKED.to_owned(),
                        Follow::Unblock { sender: made, undo },
                    );
                }
            }
            Err(why) => {
                let why = crate::remedy::told(why);
                record_through(
                    motion,
                    shell,
                    undos,
                    copy::toasts::not_blocked(sender.as_str(), &why),
                );
            }
        }
    });
}

/// Take back the report of `thread` as phishing ([`mail_core::phishing::withdraw`]) and say so,
/// with the one Undo that reports it again.
pub fn withdraw_phishing(shell: Signal<Shell>, thread: ThreadId) {
    let client = crate::live::client();
    let motion = motion();
    // The banner that asked is gone once the report is, so the task is the window's.
    dioxus::core::spawn_forever(async move {
        match client.phishing().withdraw(thread).await {
            Ok(undos) => {
                record_through(
                    motion,
                    shell,
                    undos,
                    copy::warnings::WITHDRAWN_TOAST.to_owned(),
                );
            }
            Err(why) => {
                let why = crate::remedy::told(why);
                tell_through(motion, copy::warnings::not_withdrawn(&why));
            }
        }
    });
}

/// Put back what an Undo offered to, saying why where it cannot be.
async fn put_back(client: &Client, restore: Restore) {
    if let Err(why) = restore.put_back(client).await {
        tell(why, Follow::Nothing);
    }
}

/// Keep ⌘Z and Ctrl+Z pressed in a field from the window around it, whose Undo is not the field's.
pub fn keep_undo(event: &KeyboardEvent) {
    let chord = event
        .modifiers()
        .intersects(Modifiers::META | Modifiers::CONTROL);
    if chord && matches!(event.key(), Key::Character(z) if z.eq_ignore_ascii_case("z")) {
        event.stop_propagation();
    }
}

/// Take back the newest op: ⌘Z.
///
/// A gesture asked a moment ago and not done yet is the newest one: the undo waits for it and
/// then takes it back, rather than taking back the one before.
pub(crate) async fn undo_last(client: &Client, mut shell: Signal<Shell>) -> bool {
    if let Some(mut motion) = motion()
        && motion.underway.write().undo_pressed()
    {
        return true;
    }
    // A view, rule or signature deleted since the newest op is what was done last.
    if let Some(put_away) = motion().and_then(Motion::take_restore) {
        put_back(client, put_away).await;
        return true;
    }
    let Some(entry) = shell.write().undo.pop() else {
        return false;
    };
    restore(client, shell, motion(), entry).await
}

/// The ids the list drew last, in order: what a click on a row measures a range over.
pub fn drawn_order() -> Vec<ThreadId> {
    motion()
        .map(|state| state.order.read().clone())
        .unwrap_or_default()
}

/// The messages the list drew last, one for each of the rows [`drawn_order`] gives, while it
/// lists a message to a row; empty while it lists conversations.
pub fn drawn_messages() -> Vec<MessageId> {
    motion()
        .map(|state| state.messages.read().clone())
        .unwrap_or_default()
}

/// What an action on the row of `on` means: the selection when the row is in it, what the row
/// stands for when it is not (`Shell::with_selection`).
pub fn with_selection(shell: Signal<Shell>, on: On) -> Vec<On> {
    shell.peek().with_selection(on, &drawn_order())
}

/// Take back the op the toast named, by the handle its undo carried: the toast's tab.
pub(crate) async fn undo_by(
    client: &Client,
    mut shell: Signal<Shell>,
    motion: Option<Motion>,
    handle: UndoHandle,
) -> bool {
    let Some(entry) = shell.write().undo.take(handle) else {
        return false;
    };
    restore(client, shell, motion, entry).await
}

/// Put `entry` back, every part of it, and take down the toast that offered it. A part that
/// is refused is said, and goes back on the stack, as an entry of its own gesture's parts, unless it
/// can never be taken back.
async fn restore(
    client: &Client,
    mut shell: Signal<Shell>,
    motion: Option<Motion>,
    entry: Vec<Undo>,
) -> bool {
    let resender = motion.map_or(no_resend as Resender, |motion| motion.resend);
    // Newest first, as the parts were done oldest first. A send taken back goes again for its
    // time: the window seals and queues it. The rest is the client's to take back.
    let (sends, parts): (Vec<Undo>, Vec<Undo>) = entry
        .into_iter()
        .rev()
        .partition(|part| part.resend.is_some());
    let mut sent: Vec<Undo> = Vec::with_capacity(sends.len());
    let mut unsent: Vec<Undo> = Vec::new();
    for part in sends {
        let again = match part.resend {
            Some(resend) => resender(client, resend).await,
            None => false,
        };
        if again {
            sent.push(part);
        } else {
            unsent.push(part);
        }
    }
    if sent.is_empty() && parts.is_empty() {
        let _ = shell.write().undo.push_all(unsent);
        return false;
    }
    // A row listed again while it leaves stays where it was (the UI kit's `List`), and one whose
    // exit has settled enters again: the list is told nothing.
    if let Some(mut motion) = motion {
        motion.toast.set(None);
        if let Some(toasts) = *motion.toasts.peek() {
            toasts.hub.hide();
        }
    }
    let mut keep = move |parts: Vec<Undo>| {
        let _ = shell
            .write()
            .undo
            .push_all(parts.into_iter().rev().collect());
    };
    if parts.is_empty() {
        keep(unsent);
        return true;
    }
    let ticket = crate::live::client().act(TakeBack(parts.clone()));
    when_done(ticket, move |acted| {
        let refused = match acted {
            Some(Acted {
                done: TookBack { refused, .. },
                ..
            }) => refused,
            // Not done: all of it is still there to take back.
            None => {
                keep(unsent.into_iter().chain(parts).collect());
                return;
            }
        };
        if let Some((_, why)) = refused.first() {
            tell_through(
                motion,
                copy::toasts::not_undone(&crate::remedy::told(why.clone())),
            );
        }
        // What can never be taken back is not offered again, over what can.
        let again = refused
            .into_iter()
            .filter(|(_, why)| *why.fault() != Fault::Refused(Refused::TooLate))
            .map(|(part, _)| part);
        keep(unsent.into_iter().chain(again).collect());
    });
    true
}

/// The keys motion owns: Esc drops a drag, undo undoes, and the hover card takes Space and
/// Esc. `undo` is whether the keymap resolved the press to the standard Undo action (⌘Z on a
/// Mac or our desktop, Ctrl+Z elsewhere). Returns whether the key was handled. Never while
/// typing: undo in a field is the field's own.
pub fn key(name: &str, undo: bool, typing: bool, shell: Signal<Shell>) -> bool {
    if name == "Escape" && motion().is_some_and(drag::cancel) {
        return true;
    }
    if typing {
        return false;
    }
    if undo {
        let client = crate::live::client();
        spawn(async move {
            undo_last(&client, shell).await;
        });
        return true;
    }
    false
}

impl Motion {
    /// What was deleted last that can be put back: taken, so it is put back once, and with it the
    /// toast that offers it, if that is still up.
    fn take_restore(mut self) -> Option<Restore> {
        let offered = self.put_away.write().take()?;
        let up = matches!(
            self.toast.peek().as_ref().map(|said| &said.follow),
            Some(Follow::Restore(_))
        );
        if up {
            self.toast.set(None);
            if let Some(toasts) = *self.toasts.peek() {
                toasts.hub.hide();
            }
        }
        Some(offered)
    }

    /// Put up the toast. The next op replaces it; otherwise it leaves on its own. All of them are
    /// the UI kit's: an undo, plain words, or one button of the follow-up's own ("Archive All", or
    /// "Undo" for a block).
    fn say(mut self, text: String, follow: Follow) {
        let toasts = *self.toasts.peek();
        match &follow {
            Follow::Restore(restore) => self.put_away.set(Some(restore.clone())),
            Follow::Undo(_) | Follow::Unblock { .. } => self.put_away.set(None),
            Follow::Do(_) | Follow::Nothing => {}
        }
        match (follow, toasts) {
            (Follow::Undo(handle), Some(toasts)) => {
                self.toast.set(None);
                toasts
                    .hub
                    .push_undoable(text, UndoToken(handle.0), toasts.on_undo);
            }
            (Follow::Nothing, Some(toasts)) => {
                self.toast.set(None);
                toasts.hub.push(text, None);
            }
            (Follow::Do(deed), Some(toasts)) => {
                let serial = self.toast.peek().as_ref().map_or(0, |said| said.serial) + 1;
                let label = deed.label();
                self.toast.set(Some(Said {
                    text: text.clone(),
                    serial,
                    follow: Follow::Do(deed),
                }));
                toasts
                    .hub
                    .push_action(text, ToastAction::new(label), toasts.on_deed);
            }
            (follow @ Follow::Restore(_), Some(toasts)) => {
                let serial = self.toast.peek().as_ref().map_or(0, |said| said.serial) + 1;
                self.toast.set(Some(Said {
                    text: text.clone(),
                    serial,
                    follow,
                }));
                toasts.hub.push_action(
                    text,
                    ToastAction::new(mail_ui_model::copy::controls::UNDO),
                    toasts.on_restore,
                );
            }
            (follow @ Follow::Unblock { .. }, Some(toasts)) => {
                let serial = self.toast.peek().as_ref().map_or(0, |said| said.serial) + 1;
                self.toast.set(Some(Said {
                    text: text.clone(),
                    serial,
                    follow,
                }));
                toasts.hub.push_action(
                    text,
                    ToastAction::new(mail_ui_model::copy::controls::UNDO),
                    toasts.on_unblock,
                );
            }
            // No host yet (a window still mounting): the words are kept, as before.
            (follow, None) => {
                let serial = self.toast.peek().as_ref().map_or(0, |said| said.serial) + 1;
                self.toast.set(Some(Said {
                    text,
                    serial,
                    follow,
                }));
            }
        }
    }
}

/// Whether `thread`, as the client now holds it, is still in the list `shell` shows.
///
/// A search is global, so a row there stays whatever happened to it; a place is its filter,
/// asked of the thread with the folders the server holds its messages in, so a folder's place
/// keeps a row that was starred and lets go of one whose mail has left the folder. What the
/// list draws is the client's own answer to that query; this asks it of one thread, for the
/// tests that pin the two to each other.
#[cfg(any(test, feature = "testing"))]
pub async fn belongs(
    client: &Client,
    shell: &Shell,
    thread: ThreadId,
    now: jiff::Timestamp,
) -> bool {
    if shell.replaces_place() {
        return true;
    }
    let Ok(after) = client.stored().thread(thread).await else {
        return false;
    };
    let mut folders: Vec<Placed> = Vec::new();
    for message in &after.messages {
        // A message whose places cannot be read has none.
        if let Ok(placed) = client.stored().placed(*message).await {
            folders.extend(placed);
        }
    }
    let listed = shell.listed_scope().over(shell.query(1).filter);
    listed.fit(&MatchCtx {
        summary: &after.summary,
        corpus: None,
        folders: &folders,
        sizes: &[],
        via: &[],
        cc: &[],
        vips: shell.vips.addresses(),
        attachments: &[],
        now,
    })
}

#[cfg(test)]
mod tests;
