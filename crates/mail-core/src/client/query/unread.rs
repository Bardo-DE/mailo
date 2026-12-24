//! The unread count an app's launcher shows: the window's, a watch's and the Dock's alike.

use jiff::Timestamp;
use mail_domain::{Filter, MailboxRef, MailboxRole};
use mail_logic::mailbox_filter::{for_role, unread_in};
use mail_logic::notify::Places;
use mail_logic::scope::Scope;
use mail_store::{Read, StoreError};

/// How many unread conversations there are at `now` in the accounts of `scope`, in the places
/// `places` counts.
pub async fn unread(
    read: &mut Read,
    scope: &Scope,
    places: Places,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let followed = match places {
        Places::Inbox => Vec::new(),
        Places::Followed => followed_folders(read).await?,
    };
    super::count(read, &filter_over(&followed, scope), now).await
}

/// The mailboxes the accounts' servers list as followed ([`mail_logic::accounts::followed`]).
async fn followed_folders(read: &mut Read) -> Result<Vec<MailboxRef>, StoreError> {
    let mut folders = Vec::new();
    for account in mail_store::account::list(read).await? {
        folders.extend(
            mail_store::folder::list(read, &account.id)
                .await?
                .into_iter()
                .map(|stored| stored.folder),
        );
    }
    Ok(mail_logic::accounts::followed(&folders))
}

/// The conversations counted, in the accounts of `scope`: those unread in the inbox, and those
/// unread in one of `followed`.
///
/// The inbox's own badge filter (`place::unread_in` of the inbox place, which the sidebar's badge
/// uses too), so the launcher and the sidebar's Inbox badge cannot disagree about what "unread in
/// the inbox" means: snoozed conversations are away, and read ones are read.
fn filter_over(followed: &[MailboxRef], scope: &Scope) -> Filter {
    let inbox = unread_in(for_role(MailboxRole::Inbox));
    let mut any: Vec<Filter> = followed
        .iter()
        .filter(|mailbox| scope.shows(mailbox.account.clone()))
        .map(|mailbox| unread_in(Filter::InFolder(mailbox.clone())))
        .collect();
    if any.is_empty() {
        return scope.over(inbox);
    }
    any.insert(0, inbox);
    scope.over(Filter::Or(any))
}
