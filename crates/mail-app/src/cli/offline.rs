//! `mailo offline [<address> [on|off]]`: set one account, or say where each stands.

use super::Store;
use mail_core::error::CoreError;
use mail_core::offline::{Standing, said, standing};
use mail_domain::AccountId;
use mail_logic::offline::Keep;
use std::path::Path;

/// Run `mailo offline …`. `dir` is `None` when there is no home directory to keep the setting
/// in; then only a request to change it fails.
pub async fn command(
    dir: Option<&Path>,
    store: &Store,
    accounts: &[(AccountId, String)],
    address: Option<&str>,
    set: Option<Keep>,
) -> Result<String, CoreError> {
    let mut read = store.read().await?;
    Ok(render(
        &standing(dir, &mut read, accounts, address, set).await?,
    ))
}

/// One line for each account, or how to add one when there are none.
pub fn render(accounts: &[Standing]) -> String {
    let mut out = String::new();
    for account in accounts {
        let keeps = match account.keep {
            Keep::Everything => "all mail kept offline",
            Keep::Bodies => "large attachments left on the server until opened",
        };
        out.push_str(&format!(
            "{}: {keeps}; {}\n",
            account.address,
            said(&account.counted)
        ));
    }
    if out.is_empty() {
        out.push_str("no accounts. Add one with: mailo account add <address>\n");
    }
    out
}
