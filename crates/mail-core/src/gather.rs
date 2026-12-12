//! Reading what a decision is made over. Reads only: the stores and the settings files in, a
//! value out, so that what decides never reads either itself.

use crate::error::{CoreError, Logged};
use mail_domain::{JunkCounts, Thread};
use mail_logic::accounts::{Account, Accounts, Prefs, Settings};
use mail_logic::act::ThreadView;
use mail_logic::arrival::{Evidence, Standing};
use mail_store::account::{StoredAccount, Syncing};
use mail_store::{Reads, Store, StoreError};
use std::path::Path;

/// The settings the accounts are read with: the choices in `offline.json` under `config` (every
/// account at the defaults when there is no such directory or the file will not read) and the
/// junk policy the window set.
pub fn settings(config: Option<&Path>, junk: mail_logic::junk::Policy) -> Settings {
    Settings {
        // no directory, or an unreadable file, keeps the defaults
        kept: config.map(crate::offline::load).unwrap_or_default(),
        junk,
    }
}

/// Every account, in the order they were added, with its plan, what its server was last observed
/// to support and what `settings` say about syncing it. One snapshot of its own.
pub async fn accounts(store: &Store, settings: &Settings) -> Result<Accounts, CoreError> {
    let mut read = store.read().await?;
    Ok(accounts_in(&mut read, settings).await?)
}

/// [`accounts`], in the transaction the caller holds.
pub async fn accounts_in(
    reads: &mut impl Reads,
    settings: &Settings,
) -> Result<Accounts, StoreError> {
    Ok(Accounts::new(
        mail_store::account::list(reads)
            .await?
            .into_iter()
            .map(|stored| account_of(stored, settings))
            .collect(),
    ))
}

/// Why `account` is not among [`accounts`], when it is stored and its row will not read: the
/// error a call for that one account answers with, so that it is not reported as an account that
/// does not exist. `None` for one that reads, and for one that is not stored.
pub async fn unreadable(store: &Store, account: &mail_domain::AccountId) -> Option<CoreError> {
    let mut read = store
        .read()
        .await
        .or_log("the store could not be read to see whether an account reads")?;
    mail_store::account::get(&mut read, account)
        .await
        .err()
        .map(CoreError::from)
}

/// One stored account as an [`Account`].
fn account_of(stored: StoredAccount, settings: &Settings) -> Account {
    Account {
        prefs: Prefs::of(settings, &stored.id),
        address: stored.plan.address.clone(),
        paused: stored.syncing == Syncing::Paused,
        id: stored.id,
        plan: stored.plan,
        caps: stored.caps,
    }
}

/// Every account as what an act is decided over: whether it has a server, and what that server was
/// last seen to support. What an act never reads (how often an account is synced, whether the
/// person paused it) is left as the defaults. With none known, which makes an act here alone, when
/// the accounts cannot be read: the reason is logged.
pub async fn acting_accounts(reads: &mut impl Reads) -> Accounts {
    accounts_in(reads, &Settings::default())
        .await
        .or_log_default("the accounts could not be read to act on mail")
}

/// [`acting_accounts`], read in a snapshot of its own.
pub async fn acting_accounts_of(store: &Store) -> Accounts {
    let read = async {
        let mut read = store.read().await?;
        Ok::<_, StoreError>(acting_accounts(&mut read).await)
    };
    read.await
        .or_log_default("the accounts could not be read to act on mail")
}

/// The conversation `thread` and every message of it, for an act to be decided over. `None` when
/// there is no such conversation.
pub async fn thread_view(
    reads: &mut impl Reads,
    thread: mail_domain::ThreadId,
) -> Result<Option<ThreadView>, StoreError> {
    Ok(crate::read::conversation(reads, thread)
        .await?
        .map(|(summary, messages)| ThreadView {
            thread: Thread {
                summary,
                messages: messages.iter().map(|message| message.id).collect(),
            },
            messages,
        }))
}

/// The label that marks junk on `account`, if it has one.
pub async fn junk_label(
    reads: &mut impl Reads,
    account: &mail_domain::AccountId,
) -> Result<Option<mail_domain::LabelId>, StoreError> {
    Ok(mail_store::label::list(reads, account)
        .await?
        .into_iter()
        .find(|l| l.name.eq_ignore_ascii_case(mail_logic::junk::JUNK_LABEL))
        .map(|l| l.id))
}

/// What an arrival is decided over, read: the account's rules and labels, the VIPs, the user's
/// names, the conversations the messages are in and what is known of each message.
#[derive(Debug, Clone, Default)]
pub struct ArrivalInput {
    pub rules: Vec<mail_domain::Rule>,
    pub labels: Vec<mail_domain::Label>,
    pub vips: Vec<mail_domain::EmailAddress>,
    pub names: Vec<String>,
    pub threads: Vec<ThreadView>,
    pub evidence: Vec<mail_logic::arrival::Evidence>,
}

impl ArrivalInput {
    /// The snapshot a decision is made over, for an account with or without a server and what its
    /// server was seen to support.
    pub fn snapshot<'a>(
        &'a self,
        account: &'a mail_domain::AccountId,
        has_server: bool,
        caps: &'a mail_domain::AccountCaps,
        policy: mail_logic::junk::Policy,
    ) -> mail_logic::arrival::ArrivalSnapshot<'a> {
        mail_logic::arrival::ArrivalSnapshot {
            account,
            has_server,
            caps,
            rules: &self.rules,
            labels: &self.labels,
            vips: &self.vips,
            names: &self.names,
            policy,
            threads: &self.threads,
            evidence: &self.evidence,
        }
    }
}

/// Read what `messages` of `account` are decided over, with `rules` to run over them. A message
/// that is gone, or on another account, is left out.
///
/// What only the junk filter asks (the user's names, who the sender is, the server's verdict, the
/// counts of the words) is read for the messages it can judge, and not at all with the filter off.
pub async fn arrival_input(
    reads: &mut impl Reads,
    account: &mail_domain::AccountId,
    messages: &[mail_domain::MessageId],
    rules: Vec<mail_domain::Rule>,
    policy: &mail_logic::junk::Policy,
) -> Result<ArrivalInput, StoreError> {
    use mail_logic::junk::Filtering;
    let judging = policy.filtering == Filtering::On;
    let labels = mail_store::label::list(reads, account).await?;
    let vips = mail_store::contact::vips(reads)
        .await?
        .iter()
        // Text that is no address names no mailbox: it can match or reach nobody, so it is left out.
        .filter_map(|vip| vip.address.parse().ok())
        .collect();
    let names = if judging {
        mail_store::account::identities(reads, account)
            .await?
            .into_iter()
            .filter_map(|identity| identity.from.name)
            .filter(|name| !name.trim().is_empty())
            .collect()
    } else {
        Vec::new()
    };
    let held = crate::read::each(messages, async |id| crate::read::message(reads, *id).await)
        .await
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .flatten()
        .filter(|message| message.account == *account)
        .collect::<Vec<_>>();
    let mut seen = std::collections::HashSet::new();
    let thread_ids: Vec<mail_domain::ThreadId> = held
        .iter()
        .map(|message| message.thread)
        .filter(|thread| seen.insert(*thread))
        .collect();
    let threads: Vec<ThreadView> = crate::read::each(thread_ids, async |thread| {
        thread_view(reads, thread).await
    })
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?
    .into_iter()
    .flatten()
    .collect();
    // A message whose conversation cannot be read is left out with it.
    let held = held
        .into_iter()
        .filter(|message| {
            threads
                .iter()
                .any(|view| view.thread.summary.id == message.thread)
        })
        .collect::<Vec<_>>();
    let evidence = crate::read::each(held, async |message| {
        let standing = standing_of(reads, account, &message, policy, &names).await?;
        Ok::<_, StoreError>(Evidence {
            message: message.id,
            standing,
            places: mail_store::remote::placing(reads, message.id).await?,
        })
    })
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    Ok(ArrivalInput {
        rules,
        labels,
        vips,
        names,
        threads,
        evidence,
    })
}

/// What is known of `message` for the junk filter to judge it by: nothing, for a message it cannot
/// judge.
async fn standing_of(
    reads: &mut impl Reads,
    account: &mail_domain::AccountId,
    message: &mail_domain::Message,
    policy: &mail_logic::junk::Policy,
    names: &[String],
) -> Result<Standing, StoreError> {
    use mail_domain::{Body, MailboxRole};
    use mail_logic::junk::{Filtering, Heed};
    let judgeable = policy.filtering == Filtering::On
        && message.mailbox == MailboxRole::Inbox
        && !matches!(message.body, Body::Absent);
    if !judgeable {
        return Ok(Standing::default());
    }
    // A sender no one has named is a stranger.
    let acquaintance = match &message.from {
        Some(from) => acquaintance(reads, from.email.as_str()).await,
        None => mail_logic::junk::Acquaintance::default(),
    };
    if mail_logic::junk::spared(acquaintance, message, policy, names) {
        return Ok(Standing {
            acquaintance,
            ..Standing::default()
        });
    }
    let server_spam = match &message.body {
        Body::Present { raw, .. } if policy.server_says == Heed::Yes => {
            mail_store::blob::get(reads, raw)
                .await
                .or_log("a message's bytes could not be read for the server's verdict")
                .flatten()
                .is_some_and(|bytes| mail_logic::junk::server_says_spam(&bytes))
        }
        _ => false,
    };
    let counts = if server_spam {
        JunkCounts::default()
    } else {
        mail_store::junk::counts(reads, account, &mail_logic::junk::words(message)).await?
    };
    Ok(Standing {
        acquaintance,
        server_spam,
        counts,
    })
}

/// What the records say of the sender at `address`: whether the contacts hold them, and whether
/// the user has written to them.
async fn acquaintance(reads: &mut impl Reads, address: &str) -> mail_logic::junk::Acquaintance {
    let contact = mail_store::contact::get(reads, address)
        .await
        .or_log("a sender could not be looked up")
        .flatten();
    mail_logic::junk::Acquaintance {
        in_contacts: contact
            .as_ref()
            .is_some_and(|contact| contact.origin != mail_store::contact::Origin::History),
        written_to: contact
            .as_ref()
            .is_some_and(|contact| contact.written.count > 0),
    }
}

/// What pressing send on `draft` is decided over: the draft as it stands, the identity it sends
/// as, the message it answers and each attachment's bytes, pictures made as small as `pictures`
/// says. Reads only; a draft that cannot be sent at all says so first
/// ([`crate::compose::freeze::admits`]), before anything else is looked for.
pub async fn sending(
    reads: &mut impl Reads,
    draft: mail_domain::DraftId,
    pictures: mail_logic::picture::PictureSize,
) -> Result<crate::compose::freeze::Snapshot, CoreError> {
    let draft = crate::read::draft(reads, draft)
        .await?
        .ok_or(StoreError::NotFound { what: "draft" })?;
    let has_server = !acting_accounts(reads)
        .await
        .local()
        .contains(&draft.account);
    crate::compose::freeze::admits(&draft, has_server)?;
    let identity =
        crate::compose::identity_of(reads, &draft.account, Some(draft.identity)).await?;
    let parent = match draft.in_reply_to {
        Some(id) => crate::read::message(reads, id)
            .await
            .or_log("a message could not be read"),
        None => None,
    }
    .flatten();

    // Attachment bytes come from the blob store, because `posting` is pure and takes them as
    // an argument rather than reading anything.
    let parts = crate::read::each(&draft.attachments, async |attachment| {
        let bytes = mail_store::blob::get(reads, &attachment.blob)
            .await?
            .ok_or(StoreError::NotFound { what: "blob" })?;
        let bytes = match crate::compose::sized(&bytes, pictures) {
            std::borrow::Cow::Owned(smaller) => smaller,
            std::borrow::Cow::Borrowed(_) => bytes,
        };
        Ok::<_, StoreError>((attachment.blob, bytes))
    })
    .await
    .into_iter()
    .collect::<Result<Vec<_>, _>>()?;
    Ok(crate::compose::freeze::Snapshot {
        draft,
        identity,
        parent,
        parts,
    })
}
