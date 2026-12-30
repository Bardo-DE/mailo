use super::*;
use crate::fetch::Pause;
use crate::sync::report::{AccountReport, Counts, Trouble};
use mail_domain::id::account_id_from_uuid;

fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000d1"))
}

fn finished(trouble: Vec<Trouble>) -> PassEnd {
    PassEnd::Finished(AccountReport {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        counts: Counts::default(),
        trouble,
    })
}

fn failed() -> PassEnd {
    PassEnd::Failed {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
        retry: Retry::After(Duration::from_secs(5)),
        error: std::sync::Arc::new(crate::sync::PassError::KeyringUnreachable {
            why: "cannot connect",
        }),
        pause: Pause::Unreachable,
        offer: None,
    }
}

fn cancelled() -> PassEnd {
    PassEnd::Cancelled {
        account: acct_account(),
        address: "me@nowhere.example".to_owned(),
    }
}

fn trouble(retry: Retry, why: Option<&str>) -> Trouble {
    Trouble {
        mailbox: None,
        retry,
        why: why.map(str::to_owned),
    }
}

/// A fetch that ran is done even with trouble elsewhere that is not a refusal; a refused
/// sign-in, trouble with the folder itself, or a fetch that never ran, is refused in the server's
/// words; one cancelled is refused, so it is fetched on the next opening.
#[test]
fn a_fetch_on_opening_ends_done_or_refused() {
    let slow = trouble(Retry::After(Duration::from_secs(60)), None);
    let odd = trouble(Retry::Now, Some("Archive: cannot select"));
    let refused = trouble(Retry::NeedsReauth, Some("login failed"));
    let elsewhere = Trouble {
        mailbox: Some("Projects".to_owned()),
        ..trouble(Retry::Fatal, Some("Projects: cannot select"))
    };
    let here = Trouble {
        mailbox: Some("Archive".to_owned()),
        ..trouble(Retry::Fatal, Some("Archive: no such mailbox"))
    };
    let cases = [
        (Ok(finished(Vec::new())), FolderEvent::Done),
        (Ok(finished(vec![elsewhere])), FolderEvent::Done),
        (
            Ok(finished(vec![here])),
            FolderEvent::Refused("Archive: no such mailbox".to_owned()),
        ),
        (Ok(finished(vec![slow, odd])), FolderEvent::Done),
        (
            Ok(finished(vec![refused])),
            FolderEvent::Refused("login failed".to_owned()),
        ),
        (
            Ok(failed()),
            FolderEvent::Refused("cannot connect".to_owned()),
        ),
        (
            Err("cannot connect".to_owned()),
            FolderEvent::Refused("cannot connect".to_owned()),
        ),
        (Ok(cancelled()), FolderEvent::Refused(String::new())),
    ];
    for (result, event) in cases {
        let said = format!("{result:?}");
        assert_eq!(ended(result, "Archive"), event, "{said}");
    }
}
