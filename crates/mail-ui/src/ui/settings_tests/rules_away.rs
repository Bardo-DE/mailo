//! The vacation reply kept and read back, its dates refused in words, and "Put on server" with
//! the server answered by the test.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mail_core::client::testing::{SqliteStore, Store};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_proto::sieve::Pushed;
use mail_proto::sieve::{Compiled, SieveCaps, SieveOutcome, Unmappable, VacationPlaced};

use crate::settings::rules::away::{self, Away, Reply};
use crate::settings::rules::server::{Push, put, reach};
use mail_ui_kit::data::{AccountRow, account_rows};

/// A mail server of the user's own, reached with a password: one that offers ManageSieve.
pub(super) fn acct_own() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000c1"))
}

/// Add an account on `imap.nowhere.example`, as `account add` would with its hosts typed.
pub(super) fn own_server(store: &Arc<SqliteStore>) -> AccountRow {
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let preset = presets::manual("me@nowhere.example", &manual, jiff::Timestamp::now());
    let row = seeded(store, acct_own(), &preset.plan);
    store
        .put_caps(acct_own(), &preset.expected_caps, jiff::Timestamp::now())
        .unwrap();
    row
}

/// `plan` kept as account `id`, as `account add` keeps one, and its row.
pub(super) fn seeded(store: &Arc<SqliteStore>, id: AccountId, plan: &AccountPlan) -> AccountRow {
    mail_core::client::testing::seed::seed_account_plan(
        store,
        id.clone(),
        &plan.address,
        plan,
        Some(jiff::Timestamp::now()),
    );
    account_rows(&crate::ui::fixtures::client(store))
        .into_iter()
        .find(|row| row.id == id)
        .unwrap()
}

/// A fixed "now", so the words about dates do not depend on the day the test runs.
fn now() -> jiff::Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(10, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn filled(until: &str) -> Away {
    Away {
        reply: Reply::On,
        subject: "Away until October".to_owned(),
        body: "Back on the 12th.\nFor anything urgent, call the office.".to_owned(),
        from: "2026-09-28".to_owned(),
        until: until.to_owned(),
        addresses: "me@nowhere.example, Me.Too@Nowhere.Example".to_owned(),
        days: Vacation::DEFAULT_DAYS,
    }
}

#[test]
fn a_reply_kept_from_the_sheet_reads_back_as_it_was_typed() {
    let (store, _dir) = crate::ui::fixtures::empty();
    let row = own_server(&store);
    let fresh = away::load(
        &crate::ui::fixtures::client(&store),
        &row,
        now(),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(fresh.reply, Reply::Off);
    assert_eq!(
        fresh.addresses, "me@nowhere.example",
        "the account's own address is not offered"
    );
    assert_eq!(store.vacation(acct_own()).unwrap(), None);

    let said = away::save(
        &crate::ui::fixtures::client(&store),
        &row,
        &filled("2026-10-12 09:00"),
        now(),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    )
    .unwrap();
    assert!(
        said.starts_with("Saved: “Away until October”, from "),
        "{said}"
    );
    let kept = store
        .vacation(acct_own())
        .unwrap()
        .expect("nothing was kept");
    assert_eq!(kept.subject, "Away until October");
    assert_eq!(
        kept.addresses,
        ["me@nowhere.example", "me.too@nowhere.example"],
        "addresses are compared lowercased"
    );
    assert_eq!(
        kept.during.from,
        Some(
            jiff::civil::date(2026, 9, 28)
                .at(0, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp()
        )
    );
    assert_eq!(
        kept.during.to,
        Some(
            jiff::civil::date(2026, 10, 12)
                .at(9, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp()
        )
    );

    let back = away::load(
        &crate::ui::fixtures::client(&store),
        &row,
        now(),
        &jiff::tz::TimeZone::UTC,
    );
    assert_eq!(back.reply, Reply::On);
    assert_eq!(back.subject, "Away until October");
    assert_eq!(back.body, filled("").body);
    assert_eq!(back.from, "2026-09-28 00:00");
    assert_eq!(back.until, "2026-10-12 09:00");
    assert_eq!(back.addresses, "me@nowhere.example, me.too@nowhere.example");

    // Off takes it away.
    let off = Away {
        reply: Reply::Off,
        ..back
    };
    away::save(
        &crate::ui::fixtures::client(&store),
        &row,
        &off,
        now(),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    )
    .unwrap();
    assert_eq!(store.vacation(acct_own()).unwrap(), None);
}

#[test]
fn a_reply_that_has_already_ended_is_refused_in_words() {
    let (store, _dir) = crate::ui::fixtures::empty();
    let row = own_server(&store);
    let past = away::save(
        &crate::ui::fixtures::client(&store),
        &row,
        &filled("2026-09-01"),
        now(),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    );
    let why = past.unwrap_err();
    assert!(why.starts_with("“Until” has passed: "), "{why}");
    assert_eq!(
        store.vacation(acct_own()).unwrap(),
        None,
        "a refused reply was kept"
    );

    const CASES: &[(&str, &str, &str)] = &[
        (
            "2026-10-12",
            "2026-10-01",
            "“Until” has to be after “From”.",
        ),
        ("soon", "", "“soon” isn’t a time"),
    ];
    for (from, until, said) in CASES {
        let form = Away {
            from: (*from).to_owned(),
            until: (*until).to_owned(),
            ..filled("")
        };
        let why = away::save(
            &crate::ui::fixtures::client(&store),
            &row,
            &form,
            now(),
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        )
        .unwrap_err();
        assert!(why.contains(said), "{from}–{until}: {why}");
    }
    // A snooze's words are a time too.
    assert_eq!(
        away::when("tomorrow", now(), &jiff::tz::TimeZone::UTC).unwrap(),
        Some(
            jiff::civil::date(2026, 9, 25)
                .at(9, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp()
        )
    );
    assert_eq!(
        away::when("", now(), &jiff::tz::TimeZone::UTC).unwrap(),
        None
    );
}

/// A server that installs what it is sent: one rule it runs, one it cannot, and the reply.
pub(super) fn answering(calls: Arc<AtomicUsize>) -> Push {
    Arc::new(move |client: &mail_core::client::Client, account, _now| {
        calls.fetch_add(1, Ordering::SeqCst);
        assert!(client.stored().vacation(account.id.clone()).is_ok());
        Ok(Pushed {
            compiled: Compiled {
                script: String::new(),
                mapped: vec!["Bills".to_owned()],
                local_only: vec![("Tagged".to_owned(), Unmappable::Label)],
                vacation: VacationPlaced::Dated,
            },
            outcome: SieveOutcome::Installed {
                caps: SieveCaps::default(),
                displaced: None,
            },
        })
    })
}

#[test]
fn putting_rules_on_the_server_says_what_the_server_did() {
    let (store, _dir) = crate::ui::fixtures::empty();
    let row = own_server(&store);
    let calls = Arc::new(AtomicUsize::new(0));
    let said = put(
        &crate::ui::fixtures::client(&store),
        &row,
        &answering(calls.clone()),
        now(),
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        said,
        "me@nowhere.example: the server now runs 1 rule(s) and the vacation reply\n  \
         \"Tagged\" runs in this client only: a label exists only in this client\n"
    );
}

#[test]
fn an_account_whose_provider_has_no_sieve_is_never_pushed() {
    let built = crate::ui::fixtures::work();
    let rows = account_rows(&crate::ui::fixtures::client(&built.store));
    let refused: Vec<&AccountRow> = rows.iter().filter(|r| reach(&r.plan).is_err()).collect();
    assert!(
        !refused.is_empty(),
        "the Work Space has no Google or Microsoft account"
    );
    let calls = Arc::new(AtomicUsize::new(0));
    for row in refused {
        let why = put(
            &crate::ui::fixtures::client(&built.store),
            row,
            &answering(calls.clone()),
            now(),
        )
        .unwrap_err();
        assert!(
            why.contains("offers no ManageSieve"),
            "{}: {why}",
            row.address
        );
        let form = away::save(
            &crate::ui::fixtures::client(&built.store),
            row,
            &filled("2026-10-12"),
            now(),
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        );
        assert!(
            form.is_err(),
            "{}: a reply nobody will send was kept",
            row.address
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0, "a push was attempted");
}
