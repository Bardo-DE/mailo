//! Templates and send later from the command line.
//!
//! `mailo send <draft> --at <when>` holds a send in the outbox until then; `mailo unsend` takes
//! it back while it waits; `mailo template …` keeps drafts to start from. Driven through
//! `cli::parse` and `cli::run` against a real store, as a user would reach them.

use crate::store::acct_account;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_app::cli;
use mail_core::Store;
use mail_core::compose;
use mail_core::fixtures::{in_read, in_write};
use mail_core::template;
use mail_domain::*;
use std::sync::Arc;

/// Thursday 24 September 2026, 17:00 UTC.
fn now() -> Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(17, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn utc() -> TimeZone {
    TimeZone::UTC
}

fn args(s: &str) -> Vec<String> {
    s.split(' ').map(str::to_owned).collect()
}

async fn exercise(store: &Arc<Store>, command: &cli::Command) -> Result<String, String> {
    cli::run(&crate::cli_mail::mail_at(store, now()), command).await
}

/// A store with one account that can send.
async fn seeded() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    mail_core::fixtures::seed::add_identity(
        &store,
        &acct_account(),
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    (Arc::new(store), dir)
}

fn someone() -> Vec<Address> {
    vec![Address {
        name: None,
        email: "you@example.test".parse().unwrap(),
    }]
}

async fn a_draft(store: &Store) -> Draft {
    in_write!(store, |write| compose::draft_new(
        &mut write,
        acct_account(),
        &someone(),
        "the plan",
        "see you there",
        now(),
    )
    .await
    .unwrap())
}

async fn submissions(store: &Store) -> Vec<crate::sealed::Submission> {
    crate::sealed::submissions(store, acct_account(), now()).await
}

/// The draft as the store holds it.
async fn stored_draft(store: &Store, id: DraftId) -> Option<Draft> {
    in_read!(store, |read| mail_core::read::draft(&mut read, id)
        .await
        .unwrap())
}

/// Every draft of every account.
async fn all_drafts(store: &Store) -> Vec<Draft> {
    in_read!(store, |read| compose::drafts(&mut read).await.unwrap())
}

/// Every template of every account.
async fn all_templates(store: &Store) -> Vec<Template> {
    in_read!(store, |read| template::all(&mut read).await.unwrap())
        .into_iter()
        .map(|(_, template)| template)
        .collect()
}

async fn save_draft(store: &Store, draft: &Draft) {
    in_write!(store, |write| compose::save(&mut write, draft)
        .await
        .unwrap());
}

async fn attach_bytes(store: &Store, draft: DraftId, name: &str, bytes: &[u8]) -> Draft {
    in_write!(store, |write| compose::attach_bytes(
        &mut write,
        draft,
        name,
        bytes,
        now()
    )
    .await
    .unwrap())
}

async fn save_template(store: &Store, draft: DraftId, name: &str) -> Template {
    in_write!(store, |write| template::save(
        &mut write,
        draft,
        name,
        now()
    )
    .await
    .unwrap())
}

async fn start_template(store: &Store, template: TemplateId, to: &[Address]) -> Draft {
    in_write!(store, |write| template::start(
        &mut write,
        template,
        to,
        now()
    )
    .await
    .unwrap())
}

mod parsing {
    use super::*;

    #[test]
    fn send_and_unsend_parse() {
        enum Want {
            Send(Option<&'static str>),
            Unsend,
            Refused(&'static str),
        }
        // `--at` takes the rest of the line, in the words snooze takes. `{id}` is a draft id.
        const CASES: &[(&str, &str, Want)] = &[
            ("send now", "send {id}", Want::Send(None)),
            (
                "send at a word",
                "send {id} --at tomorrow",
                Want::Send(Some("tomorrow")),
            ),
            (
                "send at an offset",
                "send {id} --at +2h",
                Want::Send(Some("+2h")),
            ),
            (
                "send at a date and time",
                "send {id} --at 2026-09-25 09:00",
                Want::Send(Some("2026-09-25 09:00")),
            ),
            (
                "no time after --at",
                "send {id} --at",
                Want::Refused("--at needs a time: mailo send {id} --at tomorrow"),
            ),
            (
                "a stray option",
                "send {id} --later",
                Want::Refused("unknown option \"--later\""),
            ),
            ("unsend", "unsend {id}", Want::Unsend),
            (
                "unsend with no draft",
                "unsend",
                Want::Refused("unsend needs a draft id"),
            ),
            (
                "unsend a bad id",
                "unsend not-an-id",
                Want::Refused("\"not-an-id\" is not a draft id"),
            ),
        ];
        let id = DraftId::generate();
        let fill = |text: &str| text.replace("{id}", &id.to_string());
        for (name, line, want) in CASES {
            let parsed = cli::parse(&args(&fill(line)));
            match want {
                Want::Send(at) => assert_eq!(
                    parsed,
                    Ok(cli::Command::Send {
                        draft: id,
                        at: at.map(str::to_owned),
                    }),
                    "{name}"
                ),
                Want::Unsend => {
                    assert_eq!(parsed, Ok(cli::Command::Unsend { draft: id }), "{name}")
                }
                Want::Refused(said) => {
                    let err = parsed.expect_err(name);
                    assert!(err.starts_with(&fill(said)), "{name}: {err}");
                }
            }
        }
    }

    #[test]
    fn the_template_verbs_parse() {
        let draft = DraftId::generate();
        let kept = TemplateId::generate();
        let refused = |said: &str| Err::<cli::Command, _>(said.to_owned());
        let cases: Vec<(&str, String, Result<cli::Command, String>)> = vec![
            (
                "list, bare",
                "template".to_owned(),
                Ok(cli::Command::TemplateList),
            ),
            (
                "list",
                "template list".to_owned(),
                Ok(cli::Command::TemplateList),
            ),
            (
                "save with no name",
                format!("template save {draft}"),
                Ok(cli::Command::TemplateSave {
                    draft,
                    name: String::new(),
                }),
            ),
            (
                "save with a name of several words",
                format!("template save {draft} weekly report"),
                Ok(cli::Command::TemplateSave {
                    draft,
                    name: "weekly report".to_owned(),
                }),
            ),
            (
                "use",
                format!("template use {kept}"),
                Ok(cli::Command::TemplateUse {
                    template: kept,
                    to: Vec::new(),
                }),
            ),
            (
                "use with recipients",
                format!("template use {kept} --to you@example.test"),
                Ok(cli::Command::TemplateUse {
                    template: kept,
                    to: someone(),
                }),
            ),
            (
                "delete",
                format!("template delete {kept}"),
                Ok(cli::Command::TemplateDelete { template: kept }),
            ),
            (
                "save with no draft",
                "template save".to_owned(),
                refused("usage: mailo template save <draft-id> [name]"),
            ),
            (
                "save a bad id",
                "template save not-an-id".to_owned(),
                refused("\"not-an-id\" is not a draft id"),
            ),
            (
                "use with no address after --to",
                format!("template use {kept} --to"),
                refused("usage: mailo template use <template-id> [--to a@b[,c@d]]"),
            ),
            (
                "use with --cc",
                format!("template use {kept} --cc you@example.test"),
                refused("usage: mailo template use <template-id> [--to a@b[,c@d]]"),
            ),
            (
                "delete with no template",
                "template delete".to_owned(),
                refused("usage: mailo template delete <template-id>"),
            ),
            (
                "an unknown verb",
                "template rename".to_owned(),
                refused("unknown template command \"rename\""),
            ),
        ];
        for (name, line, want) in cases {
            match (cli::parse(&args(&line)), want) {
                (Err(err), Err(said)) => assert!(err.starts_with(&said), "{name}: {err}"),
                (got, want) => assert_eq!(got, want, "{name}"),
            }
        }
    }
}

mod sending_later {
    use super::*;

    #[tokio::test]
    async fn a_send_at_a_time_is_held_until_then_and_the_draft_says_when() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        let held = compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-25 09:00",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let out = cli::compose::scheduled(&held, now(), &utc(), mail_logic::when::HourCycle::H23);
        assert!(out.contains("Tomorrow 09:00"), "{out}");
        assert!(out.contains(&format!("mailo unsend {}", draft.id)), "{out}");

        let leaves = jiff::civil::date(2026, 9, 25)
            .at(9, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        assert_eq!(
            stored_draft(&store, draft.id).await.unwrap().state,
            SendState::Scheduled { at: leaves }
        );
        assert!(
            mail_core::fixtures::seed::outbox_due(
                &store,
                &acct_account(),
                leaves - jiff::SignedDuration::from_secs(1)
            )
            .await
            .is_empty(),
            "it would leave early"
        );
        assert_eq!(
            mail_core::fixtures::seed::outbox_due(&store, &acct_account(), leaves)
                .await
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn the_command_reads_the_time_the_way_snooze_does() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        exercise(
            &store,
            &cli::Command::Send {
                draft: draft.id,
                at: Some("+2h".to_owned()),
            },
        )
        .await
        .unwrap();
        assert_eq!(
            stored_draft(&store, draft.id)
                .await
                .expect("the draft is stored")
                .state,
            SendState::Scheduled {
                at: now() + jiff::SignedDuration::from_hours(2)
            }
        );
    }

    #[tokio::test]
    async fn drafts_lists_it_as_scheduled_with_its_time() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-25 09:00",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let listed = cli::compose::drafts_in(
            &all_drafts(&store).await,
            now(),
            &utc(),
            mail_logic::when::HourCycle::H23,
        );
        assert!(listed.contains("scheduled"), "{listed}");
        assert!(listed.contains("leaves Tomorrow 09:00"), "{listed}");
    }

    #[tokio::test]
    async fn a_time_that_has_passed_is_refused_and_an_existing_schedule_kept() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-25 09:00",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let err = compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-01",
            now(),
            &utc(),
        )
        .await
        .expect_err("the past")
        .to_string();
        assert!(err.contains("already passed"), "{err}");
        assert!(matches!(
            stored_draft(&store, draft.id)
                .await
                .expect("the draft is stored")
                .state,
            SendState::Scheduled { .. }
        ));
        assert_eq!(submissions(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn scheduling_again_moves_it_rather_than_sending_it_twice() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-25 09:00",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "2026-09-26 09:00",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let queued = submissions(&store).await;
        assert_eq!(queued.len(), 1, "two submissions of one message");
        assert_eq!(
            queued[0].next_attempt,
            jiff::civil::date(2026, 9, 26)
                .at(9, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp()
        );
    }

    #[tokio::test]
    async fn sending_a_queued_draft_again_leaves_one_submission() {
        // Before this, a second `mailo send` put a second submission beside the first, and the
        // recipient got the message twice.
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            now(),
        )
        .await
        .unwrap();
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            now(),
        )
        .await
        .unwrap();
        assert_eq!(submissions(&store).await.len(), 1);
        // And sending now a message that was scheduled sends it now.
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "tomorrow",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            now(),
        )
        .await
        .unwrap();
        let queued = submissions(&store).await;
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].next_attempt, now());
        assert_eq!(
            stored_draft(&store, draft.id)
                .await
                .expect("the draft is stored")
                .state,
            SendState::Queued
        );
    }

    #[tokio::test]
    async fn unsend_takes_a_scheduled_send_back_to_an_editable_draft() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "tomorrow",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let out = exercise(&store, &cli::Command::Unsend { draft: draft.id })
            .await
            .unwrap();
        assert!(out.contains("draft again"), "{out}");
        assert!(
            submissions(&store).await.is_empty(),
            "it would still have gone"
        );
        let back = stored_draft(&store, draft.id)
            .await
            .expect("the draft is stored");
        assert_eq!(back.state, SendState::Editing);
        assert_eq!(back.subject, draft.subject);
        assert_eq!(back.text, draft.text);
        // Editable again: attaching is refused only for a send on its way.
        attach_bytes(&store, draft.id, "notes.txt", b"hello").await;
    }

    #[tokio::test]
    async fn a_scheduled_send_cannot_be_edited_or_discarded_underneath_the_outbox() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "tomorrow",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        let mut write = store.write().await.unwrap();
        assert!(
            compose::attach_bytes(&mut write, draft.id, "late.txt", b"x", now())
                .await
                .is_err()
        );
        assert!(compose::discard(&mut write, draft.id).await.is_err());
        drop(write);
        assert_eq!(submissions(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn once_it_is_on_the_wire_it_cannot_be_taken_back() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;
        compose::send_later(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            draft.id,
            "tomorrow",
            now(),
            &utc(),
        )
        .await
        .unwrap();
        // What the engine writes as it hands the message over.
        let sending = Draft {
            state: SendState::Sending,
            ..stored_draft(&store, draft.id)
                .await
                .expect("the draft is stored")
        };
        save_draft(&store, &sending).await;
        let err = exercise(&store, &cli::Command::Unsend { draft: draft.id })
            .await
            .unwrap_err();
        assert!(err.contains("already being sent"), "{err}");
        assert_eq!(submissions(&store).await.len(), 1);
    }
}

mod templates {
    use super::*;

    #[tokio::test]
    async fn a_draft_kept_as_a_template_starts_new_drafts_and_stays() {
        let (store, _dir) = seeded().await;
        let mut draft = a_draft(&store).await;
        draft.cc = vec![Address {
            name: None,
            email: "lead@example.test".parse().unwrap(),
        }];
        save_draft(&store, &draft).await;
        let draft = attach_bytes(&store, draft.id, "plan.txt", b"the plan").await;

        let kept = save_template(&store, draft.id, "weekly").await;
        assert_eq!(kept.name, "weekly");
        assert!(
            stored_draft(&store, draft.id).await.is_some(),
            "the draft stays a draft"
        );

        let first = start_template(&store, kept.id, &[]).await;
        let second = start_template(&store, kept.id, &[]).await;
        assert_ne!(first.id, second.id);
        for started in [&first, &second] {
            let stored = stored_draft(&store, started.id)
                .await
                .expect("the draft is stored");
            assert_eq!(stored.to, draft.to);
            assert_eq!(stored.cc, draft.cc);
            assert_eq!(stored.subject, draft.subject);
            assert_eq!(stored.text, draft.text);
            assert_eq!(stored.attachments, draft.attachments);
            assert_eq!(stored.identity, draft.identity);
            assert_eq!(stored.state, SendState::Editing);
        }
        assert_eq!(
            all_templates(&store)
                .await
                .into_iter()
                .find(|held| held.id == kept.id),
            Some(kept),
            "the template moved"
        );
        // Templates are not drafts, and do not show up among them.
        assert_eq!(all_drafts(&store).await.len(), 3);
    }

    #[tokio::test]
    async fn to_replaces_the_templates_own_recipients() {
        let (store, _dir) = seeded().await;
        let kept = save_template(&store, a_draft(&store).await.id, "").await;
        let other = vec![Address {
            name: None,
            email: "someone-else@example.test".parse().unwrap(),
        }];
        let started = start_template(&store, kept.id, &other).await;
        assert_eq!(started.to, other);
    }

    #[tokio::test]
    async fn a_draft_from_a_template_can_be_sent() {
        let (store, _dir) = seeded().await;
        let kept = save_template(&store, a_draft(&store).await.id, "").await;
        let started = start_template(&store, kept.id, &[]).await;
        compose::send(
            &store,
            &mail_core::Vault::unavailable(),
            &mail_logic::protection::no_passphrase,
            started.id,
            now(),
        )
        .await
        .unwrap();
        assert_eq!(submissions(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn through_the_command_line() {
        let (store, _dir) = seeded().await;
        let draft = a_draft(&store).await;

        let saved = exercise(
            &store,
            &cli::Command::TemplateSave {
                draft: draft.id,
                name: "weekly report".to_owned(),
            },
        )
        .await
        .unwrap();
        let kept: Vec<Template> = all_templates(&store)
            .await
            .into_iter()
            .filter(|held| held.account == acct_account())
            .collect();
        assert_eq!(kept.len(), 1);
        assert!(saved.contains(&kept[0].id.to_string()), "{saved}");

        let listed = exercise(&store, &cli::Command::TemplateList).await.unwrap();
        assert!(listed.contains("weekly report"), "{listed}");
        assert!(listed.contains(&kept[0].id.to_string()), "{listed}");

        let used = exercise(
            &store,
            &cli::Command::TemplateUse {
                template: kept[0].id,
                to: Vec::new(),
            },
        )
        .await
        .unwrap();
        // The new draft's id comes first, so a script can take it from the first line.
        let first = used.lines().next().unwrap();
        let id: uuid::Uuid = first.strip_prefix("draft ").unwrap().parse().unwrap();
        assert!(
            stored_draft(&store, DraftId::from_uuid(id)).await.is_some(),
            "{used}"
        );

        let deleted = exercise(
            &store,
            &cli::Command::TemplateDelete {
                template: kept[0].id,
            },
        )
        .await
        .unwrap();
        assert!(deleted.contains("weekly report"), "{deleted}");
        assert!(
            exercise(&store, &cli::Command::TemplateList)
                .await
                .unwrap()
                .contains("no templates")
        );
        assert!(
            exercise(
                &store,
                &cli::Command::TemplateDelete {
                    template: kept[0].id,
                },
            )
            .await
            .is_err(),
            "deleting it twice is not reported as done"
        );
    }
}
