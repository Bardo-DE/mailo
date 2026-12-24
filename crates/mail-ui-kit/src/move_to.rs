//! "Move to…": a conversation filed into one of its account's own folders; and "Copy to…": put
//! in one of them as well, and left where it is.
//!
//! The row's menu and the reader's tools open the one menu on the account's folders; a
//! folder row in the sidebar takes a dropped row. All three file through [`Op::File`], the op a
//! rule's "move to folder" performs, applied by `motion::act`, so the undo and the toast are the
//! ones every other op has. A copy is [`Op::Copy`], from the same menus and the same list.
//!
//! Both stay within the account. A folder is one server's, and neither goes to another
//! account's: that would be an upload of the message there, which a move or a copy within one
//! server is not. Copy to… says so above its folders.
//!
//! `Op::File` names a label: the server's label that *is* the folder, where mailboxes are labels,
//! and elsewhere the label a move into it files under, named by its path — the same one a rule
//! finds or makes (`mail_core::client::rules`), so a folder is one label whichever way mail got there.

use crate::menu::{MenuItem, anchor_for, narrowed, palette_groups};
use crate::motion::drag::Drag;
use crate::motion::with_selection;
use crate::motion::{act_all, motion};
use crate::view::Shell;
use crate::widgets::pick_list::PickList;
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::AccountId;
use mail_domain::Label;
use mail_domain::*;
use mail_ui_model::copy;
use ui_components::components::content::avatar::AvatarSize;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

/// What a pick in the menu does with the conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// Out of where it is, into the folder: [`Op::File`].
    Move,
    /// Into the folder as well: [`Op::Copy`].
    Copy,
}

impl Gesture {
    /// The op that puts a conversation in the folder `label` names.
    fn op(self, label: LabelId) -> Op {
        match self {
            Gesture::Move => Op::File(label),
            Gesture::Copy => Op::Copy(label),
        }
    }
}

/// One folder a conversation can be moved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The folder's path, as the server names it and the menu shows it.
    pub path: String,
}

/// The account's own folders that hold mail, by path: never the inbox or a special-use folder,
/// which are places with ops of their own, never a label that is only a label, and never a
/// mailbox with no name of the person's ([`Folder::named`]).
pub async fn destinations(client: &Client, account: AccountId) -> Vec<Destination> {
    let mut folders: Vec<Folder> = client
        .stored()
        .folders(account)
        .await
        // An account whose folders cannot be read offers none.
        .unwrap_or_default()
        .into_iter()
        .filter(|f| f.protected().is_none() && f.named() && f.holds == Holds::Mail)
        .collect();
    folders.sort_by(|a, b| a.path.cmp(&b.path));
    folders
        .into_iter()
        .map(|f| Destination { path: f.path })
        .collect()
}

/// The label `Op::File` files under for the folder at `path`: the server's own label of that
/// name where there is one, made (as the server's) where there is not.
pub async fn folder_label(
    client: &Client,
    account: AccountId,
    path: &str,
) -> Result<LabelId, String> {
    let labels = client
        .stored()
        .labels(account.clone())
        .await
        .map_err(|e| e.to_string())?;
    if let Some(label) = labels
        .iter()
        .find(|l| l.origin == LabelOrigin::Provider && l.name == path)
    {
        return Ok(label.id);
    }
    let label = Label {
        id: LabelId::generate(),
        account: account.clone(),
        name: path.to_owned(),
        color: None,
        origin: LabelOrigin::Provider,
    };
    client
        .stored()
        .apply(
            account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::LabelUpsert(label.clone())],
            },
            jiff::Timestamp::now(),
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(label.id)
}

/// The account `thread` belongs to.
pub async fn account_of(client: &Client, thread: ThreadId) -> Option<AccountId> {
    // A conversation or message that cannot be read has no account to name.
    let loaded = client.stored().thread(thread).await.ok()?;
    let first = loaded.messages.first()?;
    client
        .stored()
        .message(*first)
        .await
        .ok()
        .map(|m| m.account)
}

/// File each of `threads` on the folder's account into it, with the undo and the toast, as one
/// gesture: one undo puts them all back. Nothing happens to one on another account: a folder is
/// one server's. Returns how many were filed.
pub(crate) async fn file_all_into(
    client: &Client,
    shell: Signal<Shell>,
    threads: &[ThreadId],
    folder: &MailboxRef,
) -> usize {
    put_all_into(client, shell, threads, folder, Gesture::Move).await
}

/// [`file_all_into`], moving or copying as `gesture` says.
pub(crate) async fn put_all_into(
    client: &Client,
    shell: Signal<Shell>,
    threads: &[ThreadId],
    folder: &MailboxRef,
    gesture: Gesture,
) -> usize {
    let mut ours: Vec<ThreadId> = Vec::with_capacity(threads.len());
    for thread in threads {
        if account_of(client, *thread).await == Some(folder.account.clone()) {
            ours.push(*thread);
        }
    }
    if ours.is_empty() {
        return 0;
    }
    match folder_label(client, folder.account.clone(), &folder.path).await {
        Ok(label) => {
            let ops = ours
                .into_iter()
                .map(|thread| (thread, gesture.op(label)))
                .collect();
            act_all(client, shell, ops)
        }
        Err(why) => {
            log::warn!("{gesture:?} to {}: {why}", folder.path);
            0
        }
    }
}

/// Whether a row is being dragged. Read while drawing, so a folder row lights up for it.
pub fn dragging() -> bool {
    motion().is_some_and(|state| matches!(*state.drag.read(), Drag::Live { .. }))
}

/// A row let go over the folder row for `folder`: file it there, as the menu would. Returns
/// whether a dragged row was there to take; the window's own release then has nothing to drop.
pub fn drop_on(shell: Signal<Shell>, folder: &MailboxRef) -> bool {
    let Some(mut state) = motion() else {
        return false;
    };
    let Drag::Live { thread, .. } = state.drag.peek().clone() else {
        return false;
    };
    state.drag.set(Drag::Idle);
    let client = crate::live::client();
    let threads = with_selection(shell, thread);
    let folder = folder.clone();
    spawn(async move {
        file_all_into(&client, shell, &threads, &folder).await;
    });
    true
}

/// The menu's rows: one per folder, keyed by its path.
pub fn items(destinations: &[Destination]) -> Vec<MenuItem> {
    destinations
        .iter()
        .map(|d| MenuItem::icon(d.path.clone(), Icon::FolderInput, d.path.clone()))
        .collect()
}

/// The folders `thread` can be moved or copied to, and the move or the copy: the UI kit's `PickList`
/// under the control that opened it, its field narrowing the account's folders as it is typed
/// into.
#[component]
pub(crate) fn MoveMenu(
    thread: ThreadId,
    shell: Signal<Shell>,
    anchor: Option<MountedRef>,
    /// The opener's rect once measured, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
    /// What a pick does: Move to…'s, unless Copy to… opened it.
    #[props(default = Gesture::Move)]
    gesture: Gesture,
    on_close: EventHandler<()>,
) -> Element {
    // The folders are read off the frame: nothing is shown until they are in.
    let mut loaded = use_signal(|| None::<(Option<AccountId>, Vec<Destination>)>);
    let _reading = use_resource(move || {
        let client = crate::live::client();
        async move {
            let account = account_of(&client, thread).await;
            let found = match account.clone() {
                Some(account) => destinations(&client, account).await,
                None => Vec::new(),
            };
            loaded.set(Some((account, found)));
        }
    });
    // The component that holds this menu: it outlives the menu, which a pick closes.
    let home = use_hook(|| dioxus::dioxus_core::parent_scope().unwrap_or(ScopeId::ROOT));
    // Before the read ends there is no account and no folder.
    let (account, found) = loaded.read().clone().unwrap_or_default();
    // The folders are in memory, so the list narrows on every keystroke. Escape closes the list
    // whatever the field holds: the UI kit's `PickList` keeps the field's keys to itself and its
    // popover takes Escape, so the clear-then-close rule (`escape`) cannot be put in front.
    let mut query = use_signal(String::new);
    let rows = match (gesture, &account) {
        // Said above the folders: they are this account's, and no other's.
        (Gesture::Copy, Some(account)) => {
            let address = shell
                .read()
                .accounts
                .iter()
                .find(|(_, id)| id == account)
                .map(|(address, _)| address.clone())
                .unwrap_or_default();
            within(items(&found), &copy::menus::copy_within(&address))
        }
        _ => items(&found),
    };
    let shown = narrowed(&rows, &query());
    let (label, placeholder) = match gesture {
        Gesture::Move => (copy::menus::MOVE_TO_LIST, copy::menus::MOVE_TO),
        Gesture::Copy => (copy::menus::COPY_TO_LIST, copy::menus::COPY_TO),
    };
    rsx! {
        PickList {
            anchor: anchor_for(anchor, placed),
            label,
            placeholder,
            query: query(),
            groups: palette_groups(&shown, AvatarSize::Size22, None),
            empty: if found.is_empty() {
                copy::empty::NO_FOLDERS.to_owned()
            } else {
                copy::empty::NO_FOLDER_MATCHES.to_owned()
            },
            oninput: move |text: String| query.set(text),
            onpick: move |path: String| {
                let Some(account) = account.clone() else { return };
                let client = crate::live::client();
                let folder = MailboxRef { account, path };
                on_close.call(());
                // The whole selection when this row is picked, as one gesture.
                let threads = with_selection(shell, thread);
                // The closed menu takes its own tasks with it; the filing is read and then made, so
                // it runs in the scope the menu hangs from, with the window's contexts.
                dioxus::dioxus_core::Runtime::current().in_scope(home, || {
                    spawn(async move {
                        put_all_into(&client, shell, &threads, &folder, gesture).await;
                    })
                });
            },
            onclose: move |()| on_close.call(()),
        }
    }
}

/// `rows` as one group, titled `title`.
fn within(rows: Vec<MenuItem>, title: &str) -> Vec<MenuItem> {
    rows.into_iter()
        .map(|row| MenuItem {
            group: Some(title.to_owned()),
            ..row
        })
        .collect()
}
