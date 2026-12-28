//! `mailo sync`, `mailo sync --folder` and `mailo watch`: how a pass is told to a terminal.
//!
//! [`mail_core::sync`] hands back how each account's pass ended, as data. The words are here, so
//! that `sync` and `watch` read a pass the same way: a watch that reported one differently from
//! the command that runs one pass would be two vocabularies for one event.

use mail_core::sync::report::{AccountReport, PassEnd, Watched};
use mail_domain::Retry;
use mail_logic::accounts::Accounts;

/// What `mailo sync` prints for a run over every account.
///
/// `accounts` is asked only when no account ran, to say which of the two reasons that was.
pub fn run_text(accounts: &Accounts, ends: &[PassEnd]) -> String {
    if ends.is_empty() {
        return nothing(!accounts.is_empty()).to_owned();
    }
    ends.iter()
        .map(|end| format!("{}{}", pass_text(end), sign_in_hint(accounts, end)))
        .collect()
}

/// What `mailo sync` exits with once it has printed [`run_text`]: a failure when any account's
/// pass could not run. A paused account has no pass, and one with nothing to fetch finished, so
/// neither is one.
pub fn run_outcome(ends: &[PassEnd]) -> Result<(), String> {
    let failed = ends
        .iter()
        .filter(|end| matches!(end, PassEnd::Failed { .. }))
        .count();
    match failed {
        0 => Ok(()),
        1 => Err("1 account could not be synced".to_owned()),
        more => Err(format!("{more} accounts could not be synced")),
    }
}

/// What to type to sign an account in again, for a pass that was refused its sign-in; nothing for
/// any other end.
///
/// `mail-core` words the refusal without a command and classifies it ([`Retry::NeedsReauth`]);
/// how to mend it depends on how the account signs in, which the store knows.
pub fn sign_in_hint(accounts: &Accounts, end: &PassEnd) -> String {
    let address = match end {
        PassEnd::Failed {
            address,
            retry: Retry::NeedsReauth,
            ..
        } => address,
        PassEnd::Finished(report)
            if report
                .trouble
                .iter()
                .any(|t| matches!(t.retry, Retry::NeedsReauth)) =>
        {
            &report.address
        }
        _ => return String::new(),
    };
    let remedy = mail_core::sync::sign_in_remedy(accounts, address);
    format!(
        "  {}\n",
        super::remedy::words(&remedy).replace('\n', "\n  ")
    )
}

/// Why a run had no account to sync, given whether any account is configured at all.
///
/// An account that keeps its mail here has no server, so a store of only those has nothing to
/// fetch and says so, where a store of none says how to add one.
fn nothing(any_account: bool) -> &'static str {
    if any_account {
        "nothing to sync: the only mail here is kept on this computer\n"
    } else {
        "no accounts. Add one with: mailo account add <address>\n"
    }
}

/// How one account's pass is told to a person: what `sync` and `watch` print.
pub fn pass_text(end: &PassEnd) -> String {
    match end {
        PassEnd::Finished(report) => line(&report.address, report),
        PassEnd::Failed { address, error, .. } => format!("{address}: {error}\n"),
        PassEnd::Cancelled { address, .. } => format!("{address}: cancelled\n"),
    }
}

/// What `mailo watch` prints for each thing the watch does.
pub fn watched_text(watched: &Watched) -> String {
    match watched {
        Watched::Pass(end) => pass_text(end),
        Watched::WaitFailed { address, why } | Watched::AnnounceFailed { address, why } => {
            format!("{address}: {why}\n")
        }
        Watched::RemindersFailed { why } => format!("reminders: {why}\n"),
        Watched::RunFailed { why } => format!("{why}\n"),
    }
}

/// What `mailo sync --folder` prints for a folder fetched, or the failure to exit with.
///
/// A fetch that ran is a line even when it was refused its sign-in, as it always was: the
/// refusal is among the lines it says. One that never got to run is the error.
pub fn folder_text(end: &PassEnd, path: &str) -> Result<String, String> {
    match end {
        PassEnd::Finished(report) => Ok(line(&format!("{} {path}", report.address), report)),
        PassEnd::Failed { error, .. } => Err(error.to_string()),
        PassEnd::Cancelled { .. } => Err("cancelled".to_owned()),
    }
}

/// What one account's pass did, as the user reads it.
fn line(name: &str, report: &AccountReport) -> String {
    let counts = &report.counts;
    let mut out = String::new();
    putln!(
        out,
        "{name}: {} headers, {} bodies, {} queued operations settled, {} sent",
        counts.headers_fetched,
        counts.bodies_fetched,
        counts.outbox_settled,
        counts.submitted
    );
    if counts.parts_fetched > 0 {
        putln!(out, "  {} attachment(s) kept offline", counts.parts_fetched);
    }
    if !counts.ruled.is_empty() {
        putln!(
            out,
            "  rules acted on {} new message(s)",
            counts.ruled.len()
        );
    }
    // Said plainly, because the alternative is what this used to do: someone runs `send` and
    // then `sync`, reads "0 sent", and has no reason to think their mail is still sitting here.
    // It is not an error — it will be retried — but silence reads as success.
    if counts.still_queued > 0 {
        putln!(
            out,
            "  {} still queued; run sync again to retry, or `mailo drafts` to see why",
            counts.still_queued
        );
    }
    for note in report.trouble.iter().filter_map(|t| t.why.as_deref()) {
        putln!(out, "  needs attention: {note}");
        // The server's words stay; this adds what they mean, where we know.
        if let Some(why) = mail_proto::diagnose_text(note).map(meaning) {
            putln!(out, "    → {why}");
        }
    }
    out
}

/// What a diagnosed refusal means, in words a person can act on.
fn meaning(diagnosis: mail_proto::Diagnosis) -> &'static str {
    use mail_proto::Diagnosis;
    match diagnosis {
        Diagnosis::TenantSmtpAuthOff => {
            "the tenant has SMTP client authentication switched off. An administrator enables it \
             per mailbox with Set-CASMailbox -SmtpClientAuthenticationDisabled $false. Nothing \
             about the password is wrong."
        }
        Diagnosis::StartTlsFirst => "the server requires STARTTLS before authenticating.",
        Diagnosis::AppPasswordNeeded => {
            "this account has two-factor authentication, so it needs an App Password rather than \
             the account password."
        }
        Diagnosis::GoogleRejectedCredential => {
            "Google rejected the credential. Account passwords no longer work for IMAP or SMTP; \
             an App Password does."
        }
        Diagnosis::ProtocolSwitchedOff => {
            "the protocol is switched off for this mailbox. An administrator can enable it; your \
             credential isn't the problem."
        }
    }
}

#[cfg(test)]
mod tests {
    async fn accounts_of(store: &mail_core::Store) -> mail_logic::accounts::Accounts {
        mail_core::gather::accounts(store, &Default::default())
            .await
            .unwrap()
    }

    use super::*;
    use mail_core::fetch::Pause;
    use mail_core::sync::report::{Counts, Trouble};
    use mail_domain::AccountId;
    use mail_domain::Retry;
    use mail_domain::id::account_id_from_uuid;

    fn acct_account() -> AccountId {
        account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000f1"))
    }

    fn finished(counts: Counts, trouble: Vec<Trouble>) -> PassEnd {
        PassEnd::Finished(AccountReport {
            account: acct_account(),
            address: "ada@example.test".to_owned(),
            counts,
            trouble,
        })
    }

    #[test]
    fn a_finished_account_reads_as_the_line_it_always_did() {
        let counts = Counts {
            headers_fetched: 3,
            bodies_fetched: 2,
            outbox_settled: 1,
            submitted: 1,
            parts_fetched: 4,
            still_queued: 2,
            ..Counts::default()
        };
        let trouble = vec![
            Trouble {
                mailbox: Some("INBOX".to_owned()),
                retry: Retry::Now,
                why: Some("INBOX: cannot select".to_owned()),
            },
            // Classified and silent: the line above it already said what happened.
            Trouble {
                mailbox: None,
                retry: Retry::NeedsReauth,
                why: None,
            },
        ];
        assert_eq!(
            pass_text(&finished(counts, trouble)),
            "ada@example.test: 3 headers, 2 bodies, 1 queued operations settled, 1 sent\n  \
             4 attachment(s) kept offline\n  \
             2 still queued; run sync again to retry, or `mailo drafts` to see why\n  \
             needs attention: INBOX: cannot select\n"
        );
    }

    #[tokio::test]
    async fn a_run_reads_as_each_account_in_turn() {
        let failed = PassEnd::Failed {
            account: acct_account(),
            address: "bob@example.test".to_owned(),
            retry: Retry::Now,
            error: std::sync::Arc::new(mail_core::sync::PassError::KeyringUnreachable {
                why: "cannot connect",
            }),
            pause: Pause::Unreachable,
            offer: None,
        };
        let (_dir, store) = mail_core::fixtures::seed::open().await;
        assert_eq!(
            run_text(
                &accounts_of(&store).await,
                &[finished(Counts::default(), Vec::new()), failed]
            ),
            "ada@example.test: 0 headers, 0 bodies, 0 queued operations settled, 0 sent\n\
             bob@example.test: cannot connect\n"
        );
    }

    #[test]
    fn a_run_fails_when_any_account_could_not_be_synced_and_not_otherwise() {
        let failed = || PassEnd::Failed {
            account: acct_account(),
            address: "bob@example.test".to_owned(),
            retry: Retry::Now,
            error: std::sync::Arc::new(mail_core::sync::PassError::KeyringUnreachable {
                why: "cannot connect",
            }),
            pause: Pause::Unreachable,
            offer: None,
        };
        let done = || finished(Counts::default(), Vec::new());
        // No end at all is what a run over paused accounts, or none, comes to.
        assert_eq!(run_outcome(&[]), Ok(()));
        assert_eq!(run_outcome(&[done()]), Ok(()));
        assert_eq!(
            run_outcome(&[done(), failed()]),
            Err("1 account could not be synced".to_owned())
        );
        assert_eq!(
            run_outcome(&[failed(), failed()]),
            Err("2 accounts could not be synced".to_owned())
        );
    }

    #[tokio::test]
    async fn syncing_with_no_accounts_explains_how_to_add_one() {
        let (_dir, store) = mail_core::fixtures::seed::open().await;
        let out = run_text(&accounts_of(&store).await, &[]);
        assert!(out.contains("mailo account add"), "{out}");
    }

    #[test]
    fn a_folder_fetched_is_named_with_its_path_and_one_not_run_is_the_error() {
        let ran = finished(Counts::default(), Vec::new());
        assert_eq!(
            folder_text(&ran, "Archive/2023").unwrap(),
            "ada@example.test Archive/2023: 0 headers, 0 bodies, 0 queued operations settled, \
             0 sent\n"
        );
        let failed = PassEnd::Failed {
            account: acct_account(),
            address: "ada@example.test".to_owned(),
            retry: Retry::NeedsReauth,
            error: std::sync::Arc::new(mail_core::sync::PassError::KeyringUnreachable {
                why: "not signed in",
            }),
            pause: Pause::ServerBusy { said: None },
            offer: None,
        };
        assert_eq!(folder_text(&failed, "INBOX").unwrap_err(), "not signed in");
    }

    #[tokio::test]
    async fn a_pass_refused_its_sign_in_is_told_how_to_sign_in_and_another_is_not() {
        let (_dir, store) = mail_core::fixtures::seed::open().await;
        let ended = |retry| PassEnd::Failed {
            account: acct_account(),
            address: "ada@example.test".to_owned(),
            retry,
            error: std::sync::Arc::new(mail_core::sync::PassError::KeyringUnreachable {
                why: "refused",
            }),
            pause: Pause::ServerBusy { said: None },
            offer: None,
        };
        assert_eq!(
            sign_in_hint(&accounts_of(&store).await, &ended(Retry::NeedsReauth)),
            "  sign in again with `mailo account add ada@example.test`\n"
        );
        assert_eq!(
            sign_in_hint(&accounts_of(&store).await, &ended(Retry::Now)),
            ""
        );
        let silent = Trouble {
            mailbox: None,
            retry: Retry::NeedsReauth,
            why: None,
        };
        assert!(
            sign_in_hint(
                &accounts_of(&store).await,
                &finished(Counts::default(), vec![silent])
            )
            .contains("mailo account add")
        );
    }
}
