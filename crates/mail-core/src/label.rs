//! Renaming and deleting a label, here and on the server that keeps it.
//!
//! A label keeps its id through a rename, so its messages, its colour and the saved views that
//! list it stay with it; the rules that name it by words are rewritten. Where the server keeps
//! labels (as keywords, or as Gmail does), it is told through the outbox as any other label
//! change is. A label that is also a folder is renamed as the folder is.

use jiff::Timestamp;
use mail_domain::folder::Refusal as FolderRefusal;
use mail_domain::{
    AccountId, Change, ChangeId, FolderWork, Label, LabelId, Membership, Patch, ProtoOp,
    RemoteIntent, RuleAction, ServerLabels, ThreadId, label_keyword,
};
use mail_logic::accounts::Accounts;
use mail_logic::follow::actions_renamed;
use mail_store::outbox::{self, Queued};
use mail_store::{Reads, Store, StoreError, Write, account, folder, label, rule};

/// Why a label was not renamed or deleted. Nothing has changed.
#[derive(Debug)]
pub enum Refusal {
    /// There is no such label.
    Unknown,
    /// No name was given.
    Blank,
    /// The account has this other label, which the new name would be taken for.
    Taken(String),
    /// The label is a folder on the server. Deleting that folder would take from this computer
    /// the mail held nowhere else that is fetched, so it is not done from here.
    IsFolder(String),
    /// The folder the label is could not be renamed.
    Folder(FolderRefusal),
    Store(StoreError),
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Self {
        Refusal::Store(error)
    }
}

/// What deleting a label would take it off, asked about first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carried {
    pub conversations: usize,
    /// The rules that put it on mail, which will make it again.
    pub rules: usize,
}

/// How many conversations carry the label `id`, and how many rules put it on mail.
pub async fn carried(store: &Store, id: LabelId) -> Result<Carried, Refusal> {
    let mut read = store.read().await?;
    let had = label::get(&mut read, id).await?.ok_or(Refusal::Unknown)?;
    // Refused before the question, not after it.
    let server = labels_on_server(&mut read, &had.account).await?;
    if is_folder(&mut read, &had, server).await? {
        return Err(Refusal::IsFolder(had.name));
    }
    let conversations: Vec<ThreadId> = label::threads(&mut read, id).await?;
    let rules = rule::list(&mut read, &had.account)
        .await?
        .iter()
        .filter(|rule| {
            rule.actions
                .iter()
                .any(|action| matches!(action, RuleAction::Label(name) if *name == had.name))
        })
        .count();
    Ok(Carried {
        conversations: conversations.len(),
        rules,
    })
}

/// Call the label `id` `name`.
pub async fn rename(
    store: &Store,
    accounts: &Accounts,
    id: LabelId,
    name: &str,
    now: Timestamp,
) -> Result<(), Refusal> {
    let name = name.trim();
    if name.is_empty() {
        return Err(Refusal::Blank);
    }
    let mut write = store.write().await?;
    let had = label::get(&mut write, id).await?.ok_or(Refusal::Unknown)?;
    if had.name == name {
        return Ok(());
    }
    let server = labels_on_server(&mut write, &had.account).await?;
    let taken = label::list(&mut write, &had.account)
        .await?
        .into_iter()
        .filter(|other| other.id != id)
        .find(|other| {
            other.name.to_lowercase() == name.to_lowercase()
                || (server == ServerLabels::Keywords && same_keyword(&other.name, name))
        });
    if let Some(other) = taken {
        return Err(Refusal::Taken(other.name));
    }
    if is_folder(&mut write, &had, server).await? {
        drop(write);
        let work = FolderWork::Rename {
            from: had.name,
            to: name.to_owned(),
        };
        return crate::folder::change(store, accounts, had.account, work, now)
            .await
            .map(|_| ())
            .map_err(Refusal::Folder);
    }
    label::rename(&mut write, id, name).await?;
    rewrite_rules(&mut write, &had.account, &had.name, name).await?;
    // Where the server would take the two names for one, there is nothing to tell it: adding the
    // new one and taking the old one off would leave neither.
    let respelled = match server {
        ServerLabels::Supported => !had.name.eq_ignore_ascii_case(name),
        ServerLabels::Keywords => !same_keyword(&had.name, name),
        ServerLabels::LocalOnly => false,
    };
    if respelled {
        retell(&mut write, &had, now).await?;
    }
    write.commit().await?;
    Ok(())
}

/// Take the label `id` off everything that carries it and forget it. No mail is deleted.
pub async fn delete(store: &Store, id: LabelId, now: Timestamp) -> Result<(), Refusal> {
    let mut write = store.write().await?;
    let had = label::get(&mut write, id).await?.ok_or(Refusal::Unknown)?;
    let server = labels_on_server(&mut write, &had.account).await?;
    if is_folder(&mut write, &had, server).await? {
        return Err(Refusal::IsFolder(had.name));
    }
    let messages = label::messages(&mut write, id).await?;
    if server != ServerLabels::LocalOnly && !messages.is_empty() {
        let mut undo = vec![Change::LabelUpsert(had.clone())];
        undo.extend(
            messages
                .iter()
                .map(|message| Change::MessageLabel(*message, id, Membership::In)),
        );
        let intent = RemoteIntent::SetLabels {
            messages,
            add: Vec::new(),
            remove: vec![id],
        };
        // Queued while the label is there to be named.
        crate::write::enqueue(&mut write, &had.account, intent, &patch(undo), None, now).await?;
    }
    label::remove(&mut write, id).await?;
    write.commit().await?;
    Ok(())
}

fn patch(changes: Vec<Change>) -> Patch {
    Patch {
        id: ChangeId::generate(),
        changes,
    }
}

async fn labels_on_server(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<ServerLabels, StoreError> {
    Ok(account::caps(reads, account)
        .await?
        // Nothing is known before the first connection, and nothing is assumed.
        .map_or(ServerLabels::LocalOnly, |caps| caps.labels))
}

/// Whether the label is a mailbox seen as a label, as Gmail's are: the server lists a folder of
/// its name, whoever made the label.
async fn is_folder(
    reads: &mut impl Reads,
    had: &Label,
    server: ServerLabels,
) -> Result<bool, StoreError> {
    if server != ServerLabels::Supported {
        return Ok(false);
    }
    Ok(folder::list(reads, &had.account)
        .await?
        .iter()
        .any(|stored| stored.folder.path == had.name))
}

fn same_keyword(a: &str, b: &str) -> bool {
    match (label_keyword(a), label_keyword(b)) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
        _ => false,
    }
}

/// The rules that put the label `from` on mail, naming it `to`. A rule that files into a folder
/// of that name names the folder, which this does not rename.
async fn rewrite_rules(
    write: &mut Write,
    account: &AccountId,
    from: &str,
    to: &str,
) -> Result<(), StoreError> {
    let renamed = |name: &str| (name == from).then(|| to.to_owned());
    for mut one in rule::list(write, account).await? {
        if let Some(actions) = actions_renamed(&one.actions, &renamed, &|_| None) {
            one.actions = actions;
            rule::put(write, &one).await?;
        }
    }
    Ok(())
}

/// Queue the server's half of a rename: the new name put on the label's messages and the old one
/// taken off, in one operation. `had` is the label as it was; the store holds its new name.
async fn retell(write: &mut Write, had: &Label, now: Timestamp) -> Result<(), StoreError> {
    let messages = label::messages(write, had.id).await?;
    if messages.is_empty() {
        return Ok(());
    }
    // Only the addition is the intent: a removal by the same id would be pending on each
    // message, and taken off it again by the next sync.
    let intent = RemoteIntent::SetLabels {
        messages,
        add: vec![had.id],
        remove: Vec::new(),
    };
    let Some((ProtoOp::SetLabels { remotes, add, .. }, held)) =
        outbox::resolve(write, &had.account, &intent).await?
    else {
        return Ok(());
    };
    let op = ProtoOp::SetLabels {
        remotes,
        add,
        remove: vec![had.name.clone()],
    };
    // A server that refuses it keeps the old name, and the next sync brings that back as a label
    // of its own: there is nothing here to put back.
    outbox::enqueue(
        write,
        &Queued {
            account: &had.account,
            op: &op,
            intent: &intent,
            raw: None,
            messages: &held,
            undo: &patch(Vec::new()),
            undo_blobs: &[],
            forward: None,
            now,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{
        AfterMatch, Filter, Ingest, MailboxRef, RemoteRef, Rule, RuleId, RuleState, UidValidity,
    };
    use mail_store::testing::{self as seed, at, id};

    /// An account whose server keeps labels as keywords, with one labelled message on it.
    async fn labelled() -> (tempfile::TempDir, Store, AccountId, LabelId) {
        let (folder, store) = seed::open().await;
        let ada = id("acct-a");
        seed::add(&store, &ada, "ada@example.test").await;
        let mut caps = seed::caps();
        caps.labels = ServerLabels::Keywords;
        seed::set_caps(&store, &ada, &caps).await;
        let mut write = store.write().await.unwrap();
        account::set_keep_labels(&mut write, &ada, true)
            .await
            .unwrap();
        write.commit().await.unwrap();
        let travel = seed::label(&store, &ada, "Travel").await;
        seed::label(&store, &ada, "Work").await;
        let mut record = seed::record(&ada, ThreadId::generate(), 1);
        record.labels = vec![travel];
        let message = record.id;
        seed::put(&store, &[record]).await;
        let remote = RemoteRef::Imap {
            mailbox: "INBOX".to_owned(),
            uidvalidity: 1,
            uid: 1,
        };
        seed::folders(&store, &ada, &["INBOX"]).await;
        seed::remote_at(&store, &ada, &remote, message).await;
        (folder, store, ada, travel)
    }

    async fn queued(store: &Store, ada: &AccountId) -> Vec<(Vec<String>, Vec<String>)> {
        seed::outbox_due(store, ada, at(10_000_000))
            .await
            .into_iter()
            .filter_map(|entry| match entry.op {
                ProtoOp::SetLabels { add, remove, .. } => Some((add, remove)),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_rename_keeps_the_label_and_tells_the_server_both_names() {
        let (_folder, store, ada, travel) = labelled().await;
        let accounts = Accounts::fixture([]);
        let taken = rename(&store, &accounts, travel, "work", at(1_000)).await;
        assert!(
            matches!(&taken, Err(Refusal::Taken(other)) if other == "Work"),
            "{taken:?}"
        );
        rename(&store, &accounts, travel, "Trips", at(1_000))
            .await
            .unwrap();
        let mut read = store.read().await.unwrap();
        let kept = label::get(&mut read, travel).await.unwrap().unwrap();
        assert_eq!(kept.name, "Trips");
        assert_eq!(label::messages(&mut read, travel).await.unwrap().len(), 1);
        drop(read);
        assert_eq!(
            queued(&store, &ada).await,
            [(vec!["Trips".to_owned()], vec!["Travel".to_owned()])]
        );
    }

    #[tokio::test]
    async fn a_delete_takes_the_label_off_here_and_on_the_server() {
        let (_folder, store, ada, travel) = labelled().await;
        assert_eq!(
            carried(&store, travel).await.unwrap(),
            Carried {
                conversations: 1,
                rules: 0
            }
        );
        delete(&store, travel, at(1_000)).await.unwrap();
        let mut read = store.read().await.unwrap();
        assert!(label::get(&mut read, travel).await.unwrap().is_none());
        drop(read);
        assert_eq!(
            queued(&store, &ada).await,
            [(Vec::new(), vec!["Travel".to_owned()])]
        );
    }

    async fn rule_doing(store: &Store, ada: &AccountId, actions: Vec<RuleAction>) {
        let one = Rule {
            id: RuleId::generate(),
            account: ada.clone(),
            name: "trips".to_owned(),
            position: 0,
            state: RuleState::Enabled,
            filter: Filter::All,
            actions,
            after: AfterMatch::Continue,
            made: at(1_000),
            reply_days: 4,
        };
        let mut write = store.write().await.unwrap();
        rule::put(&mut write, &one).await.unwrap();
        write.commit().await.unwrap();
    }

    async fn actions(store: &Store, ada: &AccountId) -> Vec<RuleAction> {
        let mut read = store.read().await.unwrap();
        rule::list(&mut read, ada).await.unwrap().remove(0).actions
    }

    #[tokio::test]
    async fn a_folder_of_the_label_s_name_is_not_renamed_with_it() {
        let (_folder, store, ada, travel) = labelled().await;
        seed::folders(&store, &ada, &["Travel"]).await;
        let both = |label: &str| {
            vec![
                RuleAction::Label(label.to_owned()),
                RuleAction::File("Travel".to_owned()),
            ]
        };
        rule_doing(&store, &ada, both("Travel")).await;
        assert_eq!(carried(&store, travel).await.unwrap().rules, 1);
        rename(&store, &Accounts::fixture([]), travel, "Trips", at(1_000))
            .await
            .unwrap();
        assert_eq!(actions(&store, &ada).await, both("Trips"));
        a_file_rule_is_not_counted(&store, &ada).await;
    }

    /// A rule that only files into the folder is no rule of the label's.
    async fn a_file_rule_is_not_counted(store: &Store, ada: &AccountId) {
        let mut read = store.read().await.unwrap();
        let mut one = rule::list(&mut read, ada).await.unwrap().remove(0);
        drop(read);
        one.actions = vec![RuleAction::File("Work".to_owned())];
        let mut write = store.write().await.unwrap();
        rule::put(&mut write, &one).await.unwrap();
        let work = label::by_name(&mut write, ada, "Work")
            .await
            .unwrap()
            .unwrap();
        write.commit().await.unwrap();
        assert_eq!(carried(store, work.id).await.unwrap().rules, 0);
    }

    #[tokio::test]
    async fn a_label_made_here_that_the_server_lists_as_a_folder_is_one() {
        let (_folder, store, ada, travel) = labelled().await;
        let mut caps = seed::caps();
        caps.labels = ServerLabels::Supported;
        seed::set_caps(&store, &ada, &caps).await;
        seed::folders(&store, &ada, &["Travel"]).await;
        let refused = carried(&store, travel).await;
        assert!(matches!(refused, Err(Refusal::IsFolder(_))), "{refused:?}");
        let refused = delete(&store, travel, at(1_000)).await;
        assert!(matches!(refused, Err(Refusal::IsFolder(_))), "{refused:?}");
        // The folder's rename moves it.
        let mut write = store.write().await.unwrap();
        folder::rename(&mut write, &ada, "Travel", "Trips", Some('/'))
            .await
            .unwrap();
        write.commit().await.unwrap();
        let mut read = store.read().await.unwrap();
        let kept = label::get(&mut read, travel).await.unwrap().unwrap();
        assert_eq!(kept.name, "Trips");
    }

    /// What the server says of the one message, read before it has had a queued change.
    async fn listed(store: &Store, ada: &AccountId, names: &[&str]) {
        let said = Ingest {
            mailbox: MailboxRef {
                account: ada.clone(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: vec![(
                RemoteRef::Imap {
                    mailbox: "INBOX".to_owned(),
                    uidvalidity: 1,
                    uid: 1,
                },
                names.iter().map(|name| (*name).to_owned()).collect(),
            )],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        };
        crate::write::ingest(store, ada, said, &[], at(3_000))
            .await
            .unwrap();
    }

    async fn names(store: &Store, ada: &AccountId) -> Vec<String> {
        let mut read = store.read().await.unwrap();
        let mut names: Vec<String> = label::list(&mut read, ada)
            .await
            .unwrap()
            .into_iter()
            .map(|label| label.name)
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_name_a_queued_change_is_taking_off_is_not_made_a_label_again() {
        let (_folder, store, ada, travel) = labelled().await;
        let accounts = Accounts::fixture([]);
        rename(&store, &accounts, travel, "Trips", at(1_000))
            .await
            .unwrap();
        listed(&store, &ada, &["Travel"]).await;
        assert_eq!(names(&store, &ada).await, ["Trips", "Work"]);
        let mut read = store.read().await.unwrap();
        assert_eq!(label::messages(&mut read, travel).await.unwrap().len(), 1);
        drop(read);

        // Nor after a delete, whose name is gone from here altogether.
        delete(&store, travel, at(2_000)).await.unwrap();
        listed(&store, &ada, &["Travel", "Trips"]).await;
        assert_eq!(names(&store, &ada).await, ["Work"]);
    }
}
