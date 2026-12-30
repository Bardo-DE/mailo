//! A JMAP account's arrivals meet the user's rules, muted conversations and rule replies, as an
//! IMAP account's do.
//!
//! Between its bodies and its outbox the pass runs the junk filter, the rules, the muting of
//! conversations and the replies of rules, so a filing rule, a muting rule and a rule's reply act
//! on a JMAP account as on any other. Each test here runs a whole pass (`sync::run`'s) against the
//! fake JMAP server the runtime's own tests use.

#[allow(
    dead_code,
    reason = "the runtime's tests use more of the fake than these do"
)]
#[path = "../jmap_fake/mod.rs"]
mod jmap_fake;

use crate::support::account;
use jiff::Timestamp;
use jmap_fake::{Fake, PASSWORD, USER};
use mail_auth::ClientRegistry;
use mail_auth::{Credential, SecretText};
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_core::rules::server::{PushDone, VacationCmd, VacationDone, run_vacation};
use mail_core::sync::report::{Hooks, PassEnd};
use mail_domain::*;
use mail_logic::rules::server::{Owed, Refusal, ServerCopy};
use mail_store::account::{self, NewAccount};
use std::sync::Arc;
use std::time::Duration;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

/// Just after the mail below was dated, so it is fresh enough for a rule to answer.
fn now() -> Timestamp {
    jiff::civil::date(2026, 9, 1)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

/// The fake, served from a runtime of its own so that the pass under test can run its own.
fn start_fake() -> Fake {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            tx.send(jmap_fake::start().await).unwrap();
            std::future::pending::<()>().await;
        });
    });
    rx.recv().unwrap()
}

struct Setup {
    _dir: TempDir,
    fake: Fake,
    store: Arc<Store>,
    secrets: mail_auth::Vault,
}

async fn setup() -> Setup {
    let fake = start_fake();
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let preset = presets::jmap(USER, fake.session_url().parse().unwrap(), HttpAuth::Basic);
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan: &preset.plan,
            caps: Some(&crate::support::caps()),
            at: now(),
        },
    )
    .await
    .unwrap());
    seed::add_identity(&store, &account(), USER, IsDefault::Default).await;
    let secrets = mail_auth::Vault::in_memory();
    for purpose in [
        mail_auth::Slot::IncomingPassword,
        mail_auth::Slot::OutgoingPassword,
    ] {
        secrets
            .set(
                &mail_auth::Entry::new(&account(), purpose),
                &Credential::Password(SecretText::new(PASSWORD.to_owned())),
            )
            .await
            .unwrap();
    }
    Setup {
        _dir: dir,
        fake,
        store,
        secrets,
    }
}

impl Setup {
    /// One pass over the account, as the program runs it.
    async fn pass(&self) -> mail_core::sync::report::AccountReport {
        let secrets: mail_auth::Vault = self.secrets.clone();
        let ends = crate::blocking::run(
            self.store.clone(),
            secrets,
            &ClientRegistry::default(),
            now(),
            Hooks::default(),
        )
        .await
        .expect("the run");
        let [PassEnd::Finished(report)] = ends.as_slice() else {
            panic!("one account, one finished pass: {ends:?}");
        };
        assert!(
            report.trouble.is_empty(),
            "a clean pass: {:?}",
            report.trouble
        );
        report.clone()
    }

    async fn held(&self, n: u32) -> Message {
        let rfc = mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap();
        let mut read = self.store.read().await.unwrap();
        let id = mail_store::message::by_rfc_id(&mut read, &account(), &rfc)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("message {n} is not here"));
        mail_core::read::message(&mut read, id)
            .await
            .unwrap()
            .unwrap()
    }

    /// The mailboxes the server holds email `id` in.
    fn on_server(&self, id: &str) -> Vec<String> {
        self.fake
            .state
            .lock()
            .unwrap()
            .email(id)
            .expect("the server holds it")
            .mailboxes
            .clone()
    }

    async fn rule(&self, name: &str, filter: Filter, actions: Vec<RuleAction>) {
        in_write!(self.store, |write| mail_store::rule::put(
            &mut write,
            &Rule {
                id: RuleId::generate(),
                account: account(),
                name: name.to_owned(),
                position: 1,
                state: RuleState::Enabled,
                filter,
                actions,
                after: AfterMatch::Continue,
                made: now() - jiff::SignedDuration::from_hours(24 * 30),
                reply_days: 4,
            }
        )
        .await
        .unwrap());
    }
}

/// An email as the server hands it over, from Ada, with a machine-free `Return-Path`.
fn raw(n: u32, subject: &str, extra: &str) -> Vec<u8> {
    format!(
        "Return-Path: <ada@example.test>\r\nFrom: Ada <ada@example.test>\r\nTo: {USER}\r\n\
         Subject: {subject}\r\nMessage-ID: <m{n}@example.test>\r\n{extra}\
         Date: Tue, 01 Sep 2026 09:0{n}:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\nabout pelicans\r\n"
    )
    .into_bytes()
}

fn ada() -> Filter {
    Filter::From(TextMatch::Contains("ada@example.test".to_owned()))
}

#[tokio::test]
async fn a_filing_rule_runs_on_a_jmap_account_and_the_server_hears_of_it_in_the_same_pass() {
    let s = setup().await;
    s.rule(
        "Pelicans",
        ada(),
        vec![RuleAction::MarkRead, RuleAction::Archive],
    )
    .await;
    let id = s.fake.state.lock().unwrap().deliver(
        &raw(1, "Hello", ""),
        &["mbI"],
        &[],
        "2026-09-01T09:01:00Z",
    );

    let report = s.pass().await;

    let hello = s.held(1).await;
    assert_eq!(hello.mailbox, MailboxRole::Archive, "the rule filed it");
    assert_eq!(hello.read, ReadState::Read);
    assert_eq!(report.counts.ruled.len(), 1, "and the pass said so");
    let there = s.on_server(&id);
    assert!(
        !there.contains(&"mbI".to_owned()),
        "the server was told in the same pass: {there:?}"
    );
}

#[tokio::test]
async fn a_muted_conversations_reply_arrives_read_and_archived_on_a_jmap_account() {
    let s = setup().await;
    let first = s.fake.state.lock().unwrap().deliver(
        &raw(1, "Hello", ""),
        &["mbI"],
        &[],
        "2026-09-01T09:01:00Z",
    );
    s.pass().await;
    let thread = s.held(1).await.thread;
    assert!(
        mail_core::act::perform(
            &s.store,
            mail_domain::On::Conversation(thread),
            Op::SetMute(Mute::Muted),
            mail_logic::erase::Delete::ToTrash,
            jiff::Timestamp::now()
        )
        .await
        .is_ok()
    );

    let reply = s.fake.state.lock().unwrap().deliver(
        &raw(
            2,
            "Re: Hello",
            "In-Reply-To: <m1@example.test>\r\nReferences: <m1@example.test>\r\n",
        ),
        &["mbI"],
        &[],
        "2026-09-01T09:02:00Z",
    );
    s.pass().await;

    let (hello, replied) = (s.held(1).await, s.held(2).await);
    assert_eq!(replied.thread, thread, "it is a reply in the conversation");
    assert_eq!(hello.mailbox, MailboxRole::Inbox, "what was here stays");
    assert_eq!(replied.mailbox, MailboxRole::Archive);
    assert_eq!(replied.read, ReadState::Read);
    assert!(!s.on_server(&reply).contains(&"mbI".to_owned()));
    assert!(s.on_server(&first).contains(&"mbI".to_owned()));
}

#[tokio::test]
async fn a_rules_reply_is_sent_by_a_jmap_account_in_the_pass_that_brought_the_mail() {
    let s = setup().await;
    in_write!(s.store, |write| {
        let kept = mail_core::compose::draft_new(
            &mut write,
            account(),
            &[],
            "",
            "Back soon.",
            now(),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        mail_core::template::save(&mut write, kept.id, "Away", now())
            .await
            .unwrap()
    });
    s.rule("Away", ada(), vec![RuleAction::Reply("Away".to_owned())])
        .await;
    s.fake.state.lock().unwrap().deliver(
        &raw(1, "Hello", ""),
        &["mbI"],
        &[],
        "2026-09-01T09:01:00Z",
    );

    let report = s.pass().await;

    assert_eq!(
        report.counts.submitted, 1,
        "the reply left in the same pass"
    );
    let submitted = s.fake.state.lock().unwrap().submitted.clone();
    assert_eq!(submitted.len(), 1);
    assert_eq!(submitted[0].rcpt_to, vec!["ada@example.test".to_owned()]);
}

fn reply() -> Vacation {
    Vacation {
        account: account(),
        subject: "Away".to_owned(),
        body: "Back on Monday.".to_owned(),
        days: 7,
        addresses: vec![USER.to_owned()],
        from: None,
        during: DateRange::default(),
    }
}

/// What the server is still owed of the reply.
async fn owed(s: &Setup) -> Option<Owed> {
    let mut read = s.store.read().await.unwrap();
    mail_store::owed::owed(&mut read, &account(), ServerCopy::Reply)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_reply_the_server_refused_stays_owed_with_why_until_a_sign_in_or_a_change() {
    let s = setup().await;
    let reply = reply();
    in_write!(s.store, |write| mail_store::rule::put_vacation(
        &mut write,
        &account(),
        Some(&reply),
        now()
    )
    .await
    .unwrap());
    s.fake.state.lock().unwrap().refuse_vacation = true;
    s.pass().await;
    let refused = owed(&s).await.expect("a refused reply was forgotten");
    assert_eq!(refused.failures, 1);
    assert!(
        matches!(refused.refused, Some(Refusal::Said(_))),
        "{refused:?}"
    );

    // At the same instant the wait is not over: the server is not asked again.
    s.fake.state.lock().unwrap().refuse_vacation = false;
    s.pass().await;
    assert_eq!(s.fake.state.lock().unwrap().vacation, None);

    in_write!(s.store, |write| mail_store::owed::forgive(
        &mut write,
        &account()
    )
    .await
    .unwrap());
    s.pass().await;
    let set = s.fake.state.lock().unwrap().vacation.clone();
    assert_eq!(
        set.expect("the server was not sent the reply")["isEnabled"],
        serde_json::json!(true)
    );
    assert_eq!(owed(&s).await, None);
}

/// A reply kept here and then switched off, the server not yet told of either.
async fn switched_off(s: &Setup) {
    let reply = reply();
    for vacation in [Some(&reply), None] {
        in_write!(s.store, |write| mail_store::rule::put_vacation(
            &mut write,
            &account(),
            vacation,
            now()
        )
        .await
        .unwrap());
    }
}

#[tokio::test]
async fn cancelling_a_pass_ends_it_while_a_server_is_silent_about_the_reply() {
    let s = setup().await;
    switched_off(&s).await;
    s.fake.state.lock().unwrap().silent_on_vacation = true;
    let cancel = CancellationToken::new();
    let hooks = Hooks {
        cancel: [(account(), cancel.clone())].into_iter().collect(),
        ..Hooks::default()
    };
    let state = s.fake.state.clone();
    tokio::spawn(async move {
        while !state
            .lock()
            .unwrap()
            .calls
            .iter()
            .any(|(name, _)| name == "VacationResponse/set")
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        cancel.cancel();
    });
    let registry = ClientRegistry::default();
    let pass = crate::blocking::run(s.store.clone(), s.secrets.clone(), &registry, now(), hooks);
    // Well inside the thirty seconds the request itself is given.
    tokio::time::timeout(Duration::from_secs(10), pass)
        .await
        .expect("the pass outlived its cancellation")
        .expect("the run");
}

#[tokio::test]
async fn a_pass_tells_the_server_of_a_reply_switched_off_here() {
    let s = setup().await;
    switched_off(&s).await;
    s.pass().await;
    let set = s.fake.state.lock().unwrap().vacation.clone();
    assert_eq!(
        set.expect("the server was not told")["isEnabled"],
        serde_json::json!(false)
    );
    assert_eq!(owed(&s).await, None);
}

#[tokio::test]
async fn switching_off_again_tries_a_server_that_did_not_hear() {
    let s = setup().await;
    switched_off(&s).await;
    let accounts = crate::support::accounts(&s.store).await;
    let off = VacationCmd::Off { account: None };
    for attempt in ["first", "second"] {
        // No credential: the server cannot be told.
        let done = run_vacation(
            &s.store,
            &accounts,
            mail_auth::Vault::in_memory(),
            &off,
            &ClientRegistry::default(),
            now(),
        )
        .await
        .unwrap();
        assert!(
            matches!(
                done,
                VacationDone::Off {
                    pushed: Some(PushDone::NotPushed(_)),
                    ..
                }
            ),
            "{attempt}: {done:?}"
        );
    }
}
