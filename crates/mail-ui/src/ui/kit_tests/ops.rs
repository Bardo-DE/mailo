//! What the window's writes ask of the server, over the window's fixtures.

mod tests {
    use crate::ui::fixtures::{acct_account, gmail_caps, inbox_query, realistic};
    use mail_core::client::Client;
    use mail_core::client::testing::seed;
    use mail_domain::*;
    use mail_ui_kit::ops::apply_op;

    /// What the server is told when the window acts.
    ///
    /// `Op::apply` returns the local patch, its undo, *and* the remote work. `apply_op` used
    /// the first and dropped the third, and built the `AccountCaps` it passed out of safe
    /// defaults rather than reading the account's own — and `remote_intent` is the only
    /// consumer of `caps`, returning `None` for Archive and Trash under `LocalOnly`. So the
    /// operation could not have produced remote work, and would have been discarded if it had.
    mod what_the_server_is_told {
        use super::*;

        async fn first_thread(client: &Client) -> ThreadId {
            client
                .stored()
                .threads(
                    &mail_ui_kit::space::Scope::All,
                    &inbox_query(),
                    jiff::Timestamp::now(),
                )
                .await
                .unwrap()
                .items
                .first()
                .expect("the fixture has mail")
                .id
        }

        #[tokio::test]
        async fn archiving_in_the_window_reaches_the_server() {
            // The conversation used to be archived here and nowhere else: still in the inbox on
            // the phone, and back in this one on the next full sync.
            let (store, _dir) = realistic().await;
            let client = crate::ui::fixtures::client(&store);
            let thread = first_thread(&client).await;

            assert!(apply_op(&client, thread, OpKind::Archive).await);

            let intents: Vec<ProtoOp> = seed::outbox_ops(&store, &acct_account()).await;
            assert!(
                intents.iter().any(|op| matches!(
                    op,
                    ProtoOp::SetMailbox {
                        role: MailboxRole::Archive,
                        ..
                    }
                )),
                "nothing was queued for the server: {intents:?}"
            );
        }

        #[tokio::test]
        async fn marking_read_reaches_the_server_too() {
            // This one produces a remote intent whatever the capabilities say, so it was lost
            // purely to the dropped field — mail read here stayed bold everywhere else.
            let (store, _dir) = realistic().await;
            let client = crate::ui::fixtures::client(&store);
            let thread = first_thread(&client).await;

            assert!(apply_op(&client, thread, OpKind::MarkRead).await);

            let queued = seed::outbox_ops(&store, &acct_account()).await;
            assert!(
                queued
                    .iter()
                    .any(|op| matches!(op, ProtoOp::SetFlags { read: Some(_), .. })),
                "the flag never left this machine: {queued:?}"
            );
        }

        #[tokio::test]
        async fn an_account_that_files_nothing_queues_nothing() {
            // The control, and the reason this was invisible: on a POP3 account
            // `ArchiveMeans::LocalOnly` is the truth and archiving really is local. The account
            // tested against most was the one where the hardcoded value happened to be right.
            let (store, _dir) = realistic().await;
            let client = crate::ui::fixtures::client(&store);
            let local_only = AccountCaps {
                labels: ServerLabels::LocalOnly,
                archive: ArchiveMeans::LocalOnly,
                ..gmail_caps()
            };
            seed::set_caps(&store, &acct_account(), &local_only).await;
            let thread = first_thread(&client).await;

            assert!(apply_op(&client, thread, OpKind::Archive).await);
            let queued = seed::outbox_ops(&store, &acct_account()).await;
            assert!(
                !queued
                    .iter()
                    .any(|op| matches!(op, ProtoOp::SetMailbox { .. })),
                "a POP3 account has nowhere to file anything"
            );
        }

        #[tokio::test]
        async fn a_pin_has_no_server_half_and_queues_nothing() {
            // Pin and snooze are this application's own state. Queueing them would ask the
            // server to do something it has no word for.
            let (store, _dir) = realistic().await;
            let client = crate::ui::fixtures::client(&store);
            let thread = first_thread(&client).await;

            assert!(apply_op(&client, thread, OpKind::Pin).await);
            let queued = seed::outbox_ops(&store, &acct_account()).await;
            assert!(queued.is_empty(), "{queued:?}");
        }
    }
}
