//! Whether an account's mail is as current as its schedule promises, judged by the store's record
//! of the passes. The judging is `mail_logic::fetch::fresh`'s.

use crate::error::Logged;
use mail_domain::AccountId;
use mail_domain::WatchMode;
use mail_logic::fetch::fresh::Pace;
use mail_store::Reads;

/// `account`'s pace as the store has it: its recorded finish, and the allowance its stored
/// capabilities give. An account with none yet is taken to poll at the default interval.
pub async fn pace_of(reads: &mut impl Reads, account: &AccountId) -> Pace {
    let recorded = mail_store::account::passes(reads, account)
        .await
        .or_log("how the account's last pass ended could not be read")
        .flatten()
        .and_then(|passes| passes.finished);
    let watch = mail_store::account::caps(reads, account)
        .await
        .or_log("what the account's server can do could not be read")
        .flatten()
        .map_or(
            WatchMode::Poll {
                every: mail_logic::accounts::IDLE,
            },
            |caps| caps.watch,
        );
    Pace {
        recorded,
        ..Pace::of_watch(&watch)
    }
}
