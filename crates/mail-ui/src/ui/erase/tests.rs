//! The window erases what Delete moved under "deletes now", and nothing under the defaults.

use super::use_eraser;
use crate::ui::fixtures::{
    acct_account, dispatching, inbox_query, realistic, rebuild_settled, settle_for,
    settle_until_read,
};
use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use mail_domain::*;
use mail_ui_kit::view::Shell;
use mail_ui_model::settings::{DeleteMeans, MailSettings};
use std::time::Duration;

#[component]
fn Settings(delete: DeleteMeans) -> Element {
    use_hook(|| {
        let mut settings = MailSettings::default();
        settings.mailboxes.delete = delete;
        provide_context(Signal::new(settings));
    });
    rsx! { Erasing {} }
}

#[component]
fn Erasing() -> Element {
    let shell = use_signal(Shell::default);
    use_eraser(shell);
    rsx! {}
}

/// Delete moves a conversation to Trash; the window erases it only when Delete means "deletes
/// now".
#[tokio::test]
async fn delete_now_is_erased_by_the_window_and_trash_is_kept() {
    for (delete, kept) in [(DeleteMeans::Trash, true), (DeleteMeans::Now, false)] {
        let (store, _dir) = realistic().await;
        let client = crate::ui::fixtures::client(&store);
        let thread = client
            .stored()
            .threads(
                &mail_ui_kit::space::Scope::All,
                &inbox_query(),
                jiff::Timestamp::now(),
            )
            .await
            .unwrap()
            .items[0]
            .id;
        let messages = client.stored().thread(thread).await.unwrap().messages;
        // Delete's move, as the server has already taken it: nothing of it waits to be sent.
        let moved = Patch {
            id: ChangeId::generate(),
            changes: messages
                .iter()
                .map(|m| Change::MessageMailbox(*m, MailboxRole::Trash))
                .collect(),
        };
        // A day ago: a message is binned from the move that put it in Trash, and a deletion is
        // erased only once the Undo it offered has run out.
        let long_ago = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(24);
        mail_core::client::testing::in_write!(store, |write| {
            mail_core::client::testing::core::write::apply(
                &mut write,
                &acct_account(),
                &moved,
                long_ago,
            )
            .await
            .unwrap();
            if delete == DeleteMeans::Now {
                let undo = mail_logic::undo::Undo {
                    thread: Some(thread),
                    account: acct_account(),
                    forward: moved.clone(),
                    inverse: Patch {
                        id: ChangeId::generate(),
                        changes: Vec::new(),
                    },
                    remote: None,
                    resend: None,
                };
                mail_core::client::testing::core::erase::mark_deleted(
                    &mut write,
                    &[undo],
                    long_ago,
                )
                .await
                .unwrap();
            }
        });
        dispatching();
        let mut dom = VirtualDom::new_with_props(Settings, SettingsProps { delete })
            .with_root_context(client.clone());
        let mut seen = rebuild_settled(&mut dom).await;
        let held = async || {
            let mut all = true;
            for m in &messages {
                all &= client.stored().message(*m).await.is_ok();
            }
            all
        };
        if kept {
            // Nothing to wait for: the window is given its time, and nothing is erased.
            settle_for(&mut dom, &mut seen, Duration::from_millis(400)).await;
        } else {
            settle_until_read(
                &mut dom,
                &mut seen,
                Duration::from_millis(80),
                Duration::from_secs(10),
                async |_| !held().await,
            )
            .await;
        }
        assert_eq!(held().await, kept, "{delete:?}");
    }
}
