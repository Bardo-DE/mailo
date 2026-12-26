//! A draft sent through the library and read back as the outbox holds it, for the tests of what
//! OpenPGP and S/MIME make of it. The two files differ in the account, the clock, and the one
//! field of the draft that asks for sealing; the rest is written here once.

use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_core::compose;
use mail_core::fixtures::in_write;
use mail_domain::AccountId;
use mail_domain::*;

/// `addresses` as bare recipients.
pub fn to(addresses: &[&str]) -> Vec<Address> {
    addresses
        .iter()
        .map(|email| Address {
            name: None,
            email: (*email).parse().unwrap(),
        })
        .collect()
}

/// A saved draft of "Secret plans" to `recipients`, with `bcc` blind, after `ask` has set what it
/// asks of the sender's keys.
pub async fn draft(
    store: &Store,
    account: AccountId,
    now: Timestamp,
    ask: impl FnOnce(&mut Draft),
    recipients: &[&str],
    bcc: &[&str],
) -> Draft {
    in_write!(store, |write| {
        let mut draft = compose::draft_new(
            &mut write,
            account,
            &to(recipients),
            "Secret plans",
            "meet at the usual place",
            now,
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        ask(&mut draft);
        draft.bcc = to(bcc);
        compose::save(&mut write, &draft).await.unwrap();
        draft
    })
}

/// A queued submission, as far as the tests read one.
pub struct Submission {
    pub op: ProtoOp,
    pub next_attempt: Timestamp,
}

/// What the outbox holds for `account`, due a year on.
pub async fn submissions(store: &Store, account: AccountId, now: Timestamp) -> Vec<Submission> {
    let far = now + jiff::SignedDuration::from_hours(24 * 365);
    mail_core::fixtures::seed::outbox_due(store, &account, far)
        .await
        .into_iter()
        .map(|entry| Submission {
            op: entry.op,
            next_attempt: entry.next_attempt,
        })
        .collect()
}

/// The frozen bytes of the only queued submission.
pub async fn frozen(store: &Store, account: AccountId, now: Timestamp) -> Vec<u8> {
    let entries = submissions(store, account, now).await;
    assert_eq!(entries.len(), 1, "one submission queued");
    let ProtoOp::Submit { raw, .. } = &entries[0].op else {
        panic!("{:?}", entries[0].op);
    };
    mail_core::fixtures::seed::blob_bytes(store, raw).await
}

/// Send `draft` as the command line does, and say what it printed or why it refused.
pub async fn send(
    store: &Store,
    secrets: &mail_core::Vault,
    draft: DraftId,
    now: Timestamp,
) -> Result<String, String> {
    compose::send(
        store,
        secrets,
        &mail_logic::protection::no_passphrase,
        draft,
        now,
    )
    .await
    .map(|(draft, post)| cli::compose::queued(&draft, &post))
    .map_err(|e| e.to_string())
}
