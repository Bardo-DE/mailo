//! The parts of an account's page the person changes: what the account is called, whether it
//! syncs, whether its labels are kept on its server, and which folder plays each role.
//!
//! The description and the switch are kept the moment they change, in the client's
//! `account_prefs`, and the revision moves, so the sidebar's tile and every list that names the
//! account follow at once. A paused account is left out of every sync (`Account::paused`)
//! and its tile's mark says so.
//!
//! A folder picked for a role is laid over what the server says (the client's `with_picks`), so
//! the next refresh of the server's folders keeps it; "Automatic" gives the role back.

use crate::settings::field::leave_field;
use dioxus::prelude::*;
use mail_core::client::Syncing;
use mail_domain::MailboxRole;
use mail_ui_kit::common::Problem;
use mail_ui_kit::data::AccountRow;
use mail_ui_model::copy;
use mail_ui_model::copy::fields::account as field;
use mail_ui_model::copy::status::account as said;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// Write one preference with `write`, off the frame (the store's writer may be held by a sync): what names the account reads it again when the client sees the store move,
/// and a write that fails is said in `failed`.
fn keep<Fut>(
    write: impl FnOnce(mail_core::client::Client) -> Fut + 'static,
    mut failed: Signal<Option<String>>,
) where
    Fut: std::future::Future<Output = Result<(), mail_core::client::CallError>> + 'static,
{
    let Some(client) = mail_ui_kit::live::try_client() else {
        return;
    };
    spawn(async move {
        match write(client).await {
            Ok(()) => failed.set(None),
            Err(why) => failed.set(Some(why.to_string())),
        }
    });
}

/// The account's description and its Sync switch.
#[component]
pub fn About(row: AccountRow) -> Element {
    let failed = use_signal(|| None::<String>);
    let mut typed = use_signal({
        let had = row.description.clone();
        // No description yet is an empty field, the address its placeholder.
        move || had.unwrap_or_default()
    });
    let syncing = row.syncing;
    let id = row.id.clone();
    let described = id.clone();
    rsx! {
        FormSection {
            FieldRow { label: field::DESCRIPTION,
                TextField {
                    label: field::DESCRIPTION.to_owned(),
                    value: typed(),
                    placeholder: row.address.clone(),
                    common: Common { id: Some("acct-description".to_owned()), ..Common::default() },
                    onkey: leave_field,
                    oninput: move |value: String| typed.set(value),
                    onchange: move |value: String| {
                        let account = described.clone();
                        keep(
                            move |client| async move {
                                client
                                    .stored()
                                    .set_account_description(account, Some(&value))
                                    .await
                            },
                            failed,
                        );
                    },
                }
            }
            FieldRow {
                label: field::SYNC,
                Toggle {
                    label: field::SYNC_THIS_ACCOUNT,
                    value: if syncing == Syncing::On { Check::On } else { Check::Off },
                    onchange: move |now: Check| {
                        let account = id.clone();
                        let to = if now == Check::On { Syncing::On } else { Syncing::Paused };
                        keep(
                            move |client| async move {
                                client.stored().set_account_syncing(account, to).await
                            },
                            failed,
                        );
                    },
                }
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| { let mut failed = failed; failed.set(None) } }
        }
    }
}

/// Whether the account's labels are kept on its server, where they can be.
#[component]
pub fn KeepLabels(row: AccountRow) -> Element {
    let failed = use_signal(|| None::<String>);
    let labels = use_resource({
        let row = row.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
            let row = row.clone();
            async move { keeping_labels(&row).await }
        }
    });
    // Not offered until the first read is in.
    let (keeps_offered, keeps) = (*labels.read()).unwrap_or_default();
    let labelled = row.id.clone();
    rsx! {
        if keeps_offered {
            FormSection {
                FieldRow {
                    label: field::KEEP_LABELS_ON_THE_SERVER,
                    help: Some(TextLine::from(said::KEEP_LABELS_HELP)),
                    help_on_request: true,
                    Toggle {
                        label: field::KEEP_LABELS_ON_THE_SERVER,
                        value: if keeps { Check::On } else { Check::Off },
                        onchange: move |now: Check| {
                            let account = labelled.clone();
                            keep(
                                move |client| async move {
                                    client
                                        .stored()
                                        .set_account_keeps_labels(account, now == Check::On)
                                        .await
                                },
                                failed,
                            );
                        },
                    }
                }
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| { let mut failed = failed; failed.set(None) } }
        }
    }
}

/// Whether labels can be kept on `row`'s server as keywords, and whether the person said to: an
/// IMAP account whose server is not Gmail, which has labels of its own.
async fn keeping_labels(row: &AccountRow) -> (bool, bool) {
    let Some(client) = mail_ui_kit::live::try_client() else {
        return (false, false);
    };
    let offered = row.plan.incoming.caps().writes_mailboxes
        && client
            .sync()
            .caps_of(row.id.clone())
            .await
            .is_some_and(|caps| caps.labels != mail_domain::ServerLabels::Supported);
    let keeps = client
        .stored()
        .account_prefs(row.id.clone())
        .await
        .is_ok_and(|prefs| prefs.keep_labels);
    (offered, keeps)
}

/// The roles a person may give a folder, in the order the page lists them, with their words.
const ROLES: [(MailboxRole, &str); 5] = [
    (MailboxRole::Drafts, field::DRAFTS),
    (MailboxRole::Sent, field::SENT),
    (MailboxRole::Spam, field::JUNK),
    (MailboxRole::Trash, field::TRASH),
    (MailboxRole::Archive, field::ARCHIVE),
];

/// Which folder plays each role, for an account whose server has folders and has listed them.
#[component]
pub fn FolderRoles(row: AccountRow) -> Element {
    let failed = use_signal(|| None::<String>);
    let mut unread_seen = use_signal(|| false);
    let listed = use_resource({
        let row = row.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(
                mail_core::client::Watch::FOLDERS | mail_core::client::Watch::ACCOUNTS,
            );
            let row = row.clone();
            async move {
                let client = mail_ui_kit::live::try_client()?;
                if !row.plan.incoming.caps().lists_folders {
                    return None;
                }
                let read = async {
                    let folders = client.stored().folders(row.id.clone()).await?;
                    let picks = client.stored().account_prefs(row.id.clone()).await?.folders;
                    Ok::<_, mail_core::client::CallError>((folders, picks))
                }
                .await;
                let observed = client
                    .sync()
                    .caps_of(row.id.clone())
                    .await
                    .map(|caps| caps.folders);
                Some(
                    read.map(|(folders, picks)| (folders, picks, observed))
                        .map_err(|why| why.to_string()),
                )
            }
        }
    });
    // What cannot be read is said, once, and the group is not drawn: a menu drawn from nothing
    // would offer Automatic over a pick the person made.
    let Some(Some(read)) = listed.read().clone() else {
        return rsx! {};
    };
    let (folders, picks, observed) = match read {
        Ok(read) => read,
        Err(why) if !unread_seen() => {
            return rsx! {
                Problem { title: copy::titles::NOT_READ, why, onclose: move |()| unread_seen.set(true) }
            };
        }
        Err(_) => return rsx! {},
    };
    // Before the first listing there is nothing to pick from, and the group is not drawn.
    if folders.is_empty() {
        return rsx! {};
    }
    let paths: Vec<String> = folders
        .into_iter()
        .filter(|folder| !folder.path.eq_ignore_ascii_case("INBOX"))
        .map(|folder| folder.path)
        .collect();
    rsx! {
        FormSection { title: Some(copy::headers::FOLDERS.to_owned()),
            for (role, label) in ROLES {
                {
                    let picked = picks.iter().find(|(had, _)| *had == role).map(|(_, path)| path.clone());
                    // A pick the server no longer lists is said as missing; the server's own
                    // folder plays the role meanwhile, which Automatic names.
                    let missing = picked.clone().filter(|path| !paths.contains(path));
                    let automatic = match (&picked, &missing) {
                        (Some(_), None) => said::automatic(None),
                        _ => said::automatic(observed.as_ref().and_then(|roles| roles.path(role))),
                    };
                    let mut items = vec![MenuItem::new(None, automatic)];
                    items.extend(missing.map(|path| {
                        let label = said::missing(&path);
                        MenuItem::new(Some(path), label)
                    }));
                    items.extend(paths.iter().map(|path| MenuItem::new(Some(path.clone()), path.clone())));
                    let account = row.id.clone();
                    rsx! {
                        FieldRow { key: "{label}", label,
                            PopUpButton::<Option<String>> {
                                items,
                                value: Some(picked),
                                common: Common { aria_label: Some(copy::aria::folder_for(label)), ..Common::default() },
                                onpick: move |path: Option<String>| {
                                    let account = account.clone();
                                    keep(
                                        move |client| async move {
                                            client.stored().set_folder_role(account, role, path.as_deref()).await
                                        },
                                        failed,
                                    );
                                },
                            }
                        }
                    }
                }
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| { let mut failed = failed; failed.set(None) } }
        }
    }
}
