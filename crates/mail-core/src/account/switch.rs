//! Setting a Microsoft account that reads over IMAP up again over Microsoft Graph, for an
//! organisation that switched IMAP off.
//!
//! Thunderbird migrates nothing: an account whose server will not take it over IMAP is removed
//! and added again as a Graph one. Here it stays the same account, because everything that would
//! be lost by removing it is safe to keep. The address, the account's id (its keyring key), its
//! identity and signature, its rules and its mail are what they were; only the plan, and where
//! each message is on the server, change. The messages are found again by their `Message-ID` on
//! the first Graph sync ([`mail_store::remote::forget_account`]), as a message a server
//! moved is. Nothing is done unasked: a pass that Microsoft refuses says so and offers this
//! ([`graph_offer`]), and the person chooses it.

use super::{Added, Credentials, Receive, Requested, add_receiving, microsoft_account_of};
use crate::account::AccountError;
use crate::error::CoreError;
use mail_domain::AccountId;
use mail_domain::presets::MicrosoftAccount;
use mail_domain::{AccountPlan, AuthPlan, Outgoing};
use mail_logic::remedy::Offer;
use mail_store::Store;

/// What the window offers beside a pass that ended with the protocol refused: Graph, for a
/// work or school Microsoft account that reads over IMAP, and nothing for any other.
///
/// A personal account is not offered it: its IMAP is not the organisation's to switch off, and
/// what refused it is something Graph would not mend.
pub fn graph_offer(plan: &AccountPlan) -> Option<Offer> {
    let microsoft = matches!(
        plan.auth,
        AuthPlan::OAuth {
            issuer: mail_domain::OAuthIssuer::Microsoft,
            ..
        }
    );
    let imap = plan.incoming.caps().writes_mailboxes;
    let organisation = microsoft_account_of(&plan.address, None) == MicrosoftAccount::Organisation;
    (microsoft && imap && organisation).then_some(Offer::UseGraph)
}

/// Set `account` up again to read and send through Microsoft Graph, and sign it in for Graph.
///
/// The same account afterwards: its plan is rewritten to Graph's, where its messages are on the
/// server and how far each mailbox was fetched are let go of so the first Graph sync starts
/// from nothing, and the Graph token an account sending through Graph kept (minted for
/// `Mail.Send` alone) is forgotten so one for reading too is minted. Then it signs in as adding
/// it does, in the browser unless `credentials` hands over a sign-in already made, and the
/// result says how that went: [`super::Outcome::SignedIn`], or what it still needs.
///
/// Refused, with nothing changed, for an account [`graph_offer`] would not offer it to.
pub async fn switch_to_graph(
    store: &Store,
    account: AccountId,
    now: jiff::Timestamp,
    credentials: Credentials<'_>,
) -> Result<Added, CoreError> {
    let stored = {
        let mut read = store.read().await?;
        mail_store::account::get(&mut read, &account)
            .await?
            .ok_or(CoreError::from(AccountError::Gone))?
    };
    let plan = stored.plan;
    if graph_offer(&plan).is_none() {
        return Err(CoreError::from(AccountError::NotMicrosoftImap {
            address: plan.address,
        }));
    }
    // Before anything is let go of: a sign-in that is declined leaves the account on IMAP.
    let signed = match credentials.signed {
        Some(credential) => Some(credential.clone()),
        None => {
            let ask = super::Asking {
                saved: credentials.saved,
                environment: credentials.environment,
                on_url: credentials.on_url,
            };
            let graph = mail_domain::presets::receive_through_graph(
                mail_domain::presets::microsoft_preset(&plan.address, now),
            );
            super::sign_in_first(store, &plan.address, &graph, Receive::Graph, ask, now).await?
        }
    };
    let mut write = store.write().await?;
    mail_store::remote::forget_account(&mut write, &account).await?;
    write.commit().await?;
    if plan.outgoing == Outgoing::Graph {
        credentials
            .secrets
            .delete(&mail_auth::Entry::new(
                &account,
                mail_auth::Slot::OutgoingPassword,
            ))
            .await?;
    }
    // `--microsoft --receive graph`: named, so an account on IMAP is moved, as asked.
    add_receiving(
        store,
        Requested {
            address: &plan.address,
            manual: None,
            microsoft: true,
            graph: false,
            receive: Receive::Graph,
        },
        now,
        Credentials {
            signed: signed.as_ref(),
            ..credentials
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::environment::Environment;
    use crate::support_tests::now;
    use mail_auth::ClientRegistry;
    use mail_auth::{Credential, SecretText};
    use mail_domain::{
        Body, Fetched, Incoming, Ingest, MailboxRef, Message, RemoteRef, SyncCursor, UidValidity,
    };
    use mail_logic::account::Outcome;
    use mail_store::testing;

    const ADDRESS: &str = "someone@contoso.onmicrosoft.com";

    fn token(access: &str) -> Credential {
        Credential::OAuth {
            access: SecretText::new(access.to_owned()),
            refresh: SecretText::new("refresh".to_owned()),
            expires_at: now() + jiff::SignedDuration::from_hours(1),
            granted: None,
        }
    }

    fn inbox(account: &AccountId) -> MailboxRef {
        MailboxRef {
            account: account.clone(),
            path: "INBOX".to_owned(),
        }
    }

    /// An account reading `ADDRESS` over IMAP and sending through Graph, as a work account is
    /// added for a tenant with SMTP off, with one message in its inbox and a cursor there.
    async fn on_imap(
        store: &Store,
        secrets: &mail_auth::Vault,
    ) -> (AccountId, mail_domain::MessageId) {
        let added = super::super::add_receiving(
            store,
            Requested {
                address: ADDRESS,
                manual: None,
                microsoft: true,
                graph: true,
                receive: Receive::Imap,
            },
            now(),
            Credentials {
                password: None,
                saved: &ClientRegistry::default(),
                secrets,
                environment: &Environment::default(),
                on_url: &|url| panic!("a sign-in asked for a browser: {url}"),
                signed: None,
            },
        )
        .await
        .unwrap();
        let account = added.account;
        testing::folders(store, &account, &["INBOX"]).await;
        let raw = "From: ada@example.test\r\nTo: someone@contoso.onmicrosoft.com\r\n\
                   Subject: the plan\r\nDate: Tue, 22 Sep 2026 09:00:00 +0800\r\n\
                   Message-ID: <plan@example.test>\r\n\r\nthe body\r\n";
        let mut write = store.write().await.unwrap();
        let raw = mail_store::blob::put(&mut write, raw.as_bytes())
            .await
            .unwrap();
        write.commit().await.unwrap();
        let message = Message {
            account: account.clone(),
            body: Body::Present {
                text: Some("the body".to_owned()),
                raw,
            },
            ..mail_domain::testing::message(1, "ada@example.test", "the plan", "")
        };
        let remote = RemoteRef::Imap {
            mailbox: "INBOX".to_owned(),
            uidvalidity: 1,
            uid: 7,
        };
        crate::write::ingest(
            store,
            &account,
            Ingest {
                mailbox: inbox(&account),
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Imap {
                    uidvalidity: 1,
                    uidnext: 8,
                    modseq: None,
                }),
                messages: vec![Fetched {
                    remote,
                    key: message.key.clone(),
                    raw,
                    message,
                }],
                flags: Vec::new(),
                labels: Vec::new(),
                label_names: Vec::new(),
                flag_colors: Vec::new(),
                reply_marks: Vec::new(),
                provider_threads: Vec::new(),
                gone: Vec::new(),
            },
            &[],
            now(),
        )
        .await
        .unwrap();
        let message = testing::message_ids(store, &account).await[0];
        secrets
            .set(
                &mail_auth::Entry::new(&account, mail_auth::Slot::OutgoingPassword),
                &token("graph-send-only"),
            )
            .await
            .unwrap();
        (account, message)
    }

    /// Switching keeps the account and its mail, rewrites its plan to Graph's, lets go of its
    /// IMAP addresses and cursors and of the send-only Graph token, and asks for a sign-in for
    /// Graph's scopes.
    #[tokio::test]
    async fn switching_to_graph_keeps_the_account_and_its_mail_and_asks_for_a_sign_in() {
        let (_dir, store) = testing::open().await;
        let secrets = mail_auth::Vault::in_memory();
        let (account, message) = on_imap(&store, &secrets).await;
        let inbox = inbox(&account);
        {
            let mut read = store.read().await.unwrap();
            assert!(
                mail_store::sync::cursor(&mut read, &inbox)
                    .await
                    .unwrap()
                    .is_some(),
                "precondition"
            );
            assert_eq!(
                mail_store::remote::held_in(&mut read, &inbox)
                    .await
                    .unwrap()
                    .len(),
                1,
                "precondition"
            );
            let before = mail_store::account::get(&mut read, &account)
                .await
                .unwrap()
                .expect("the account");
            assert_eq!(
                graph_offer(&before.plan),
                Some(Offer::UseGraph),
                "a work account on IMAP is offered Graph"
            );
        }

        let switched = switch_to_graph(
            &store,
            account.clone(),
            now(),
            Credentials {
                password: None,
                saved: &ClientRegistry::default(),
                secrets: &secrets,
                environment: &Environment::default(),
                on_url: &|url| panic!("a sign-in asked for a browser: {url}"),
                signed: None,
            },
        )
        .await
        .unwrap();

        assert_eq!(switched.account, account, "the same account");
        assert!(switched.updated);
        let mut read = store.read().await.unwrap();
        let plan = mail_store::account::get(&mut read, &account)
            .await
            .unwrap()
            .expect("the account")
            .plan;
        assert_eq!(plan.incoming, Incoming::Graph);
        assert_eq!(plan.outgoing, Outgoing::Graph);
        assert_eq!(plan.address, ADDRESS);
        assert_eq!(plan.identities.len(), 1, "the identity is kept");
        assert_eq!(graph_offer(&plan), None, "nothing more to offer");

        assert_eq!(
            mail_store::sync::cursor(&mut read, &inbox).await.unwrap(),
            None,
            "the IMAP cursor is gone"
        );
        assert!(
            mail_store::remote::held_in(&mut read, &inbox)
                .await
                .unwrap()
                .is_empty(),
            "the IMAP addresses are gone"
        );
        assert!(
            mail_store::message::get(&mut read, message)
                .await
                .unwrap()
                .is_some(),
            "the mail is kept, to be found again by its Message-ID"
        );
        assert!(
            secrets
                .get(&mail_auth::Entry::new(
                    &account,
                    mail_auth::Slot::OutgoingPassword
                ))
                .await
                .is_err(),
            "the send-only Graph token is forgotten"
        );

        // A sign-in is asked for, for Graph's scopes: with no client at hand (the registry handed
        // in is empty, on purpose), it says so.
        let Outcome::NeedsClientId { issuer, scopes, .. } = switched.outcome else {
            panic!("{:?}", switched.outcome)
        };
        assert_eq!(issuer, mail_domain::OAuthIssuer::Microsoft);
        let mut scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
        scopes.sort_unstable();
        let mut graph: Vec<&str> = mail_domain::providers::graph()
            .scopes
            .iter()
            .map(String::as_str)
            .collect();
        graph.sort_unstable();
        assert_eq!(scopes, graph);
    }

    /// Only a work or school Microsoft account on IMAP is moved; anything else is refused and
    /// left as it was.
    #[tokio::test]
    async fn only_a_work_account_on_imap_is_offered_graph_or_switched() {
        let microsoft = |address: &str| mail_domain::presets::microsoft_preset(address, now()).plan;
        assert_eq!(
            graph_offer(&microsoft("me@contoso.example")),
            Some(Offer::UseGraph)
        );
        assert_eq!(graph_offer(&microsoft("me@outlook.com")), None, "personal");
        let graph = mail_domain::presets::receive_through_graph(
            mail_domain::presets::microsoft_preset("me@contoso.example", now()),
        );
        assert_eq!(graph_offer(&graph.plan), None, "already on Graph");
        let gmail = mail_domain::presets::gmail("me@gmail.com", now());
        assert_eq!(graph_offer(&gmail.plan), None, "not Microsoft");

        let (_dir, store) = testing::open().await;
        let id = mail_domain::id::new_account_id();
        let mut write = store.write().await.unwrap();
        mail_store::account::put(
            &mut write,
            &mail_store::account::NewAccount {
                id: &id,
                plan: &gmail.plan,
                caps: None,
                at: now(),
            },
        )
        .await
        .unwrap();
        write.commit().await.unwrap();
        let refused = switch_to_graph(
            &store,
            id.clone(),
            now(),
            Credentials {
                password: None,
                saved: &ClientRegistry::default(),
                secrets: &mail_auth::Vault::in_memory(),
                environment: &Environment::default(),
                on_url: &|url| panic!("a sign-in asked for a browser: {url}"),
                signed: None,
            },
        )
        .await;
        assert!(
            matches!(
                refused,
                Err(CoreError::Account(AccountError::NotMicrosoftImap { .. }))
            ),
            "{refused:?}"
        );
        let mut read = store.read().await.unwrap();
        let kept = mail_store::account::get(&mut read, &id)
            .await
            .unwrap()
            .expect("the account")
            .plan;
        assert_eq!(kept, gmail.plan, "nothing changed");
    }
}
