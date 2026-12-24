//! The servers of every domain `mail-discover` has an answer written down for, looked up over the
//! network as it is today.
//!
//! **`#[ignore]` on purpose.** It asks a few dozen third parties. Run it deliberately:
//!
//! ```text
//! cargo test -p mail-core --test core -- --ignored --nocapture live_discover::
//! ```
//!
//! No credentials and no mailbox access. A domain that moved its servers fails here, and
//! `outcomes.txt` and `heard.json` in `mail-discover` are what to correct.

use futures_util::StreamExt as _;
use mail_core::{OAuthClients, discover};
use mail_discover::testing::{outcomes, written};
use mail_domain::providers::Providers;

#[tokio::test]
#[ignore = "live: looks up every domain in the table"]
async fn every_domain_still_comes_to_its_servers_over_the_network() {
    let clients = OAuthClients::default();
    let now = jiff::Timestamp::now();
    let wrong: Vec<String> =
        futures_util::stream::iter(outcomes().filter(|(_, exchanger, _)| exchanger.is_none()))
            .map(|(address, _, want)| {
                let clients = &clients;
                async move {
                    let got = written(
                        &discover::search(address, &Providers::default(), clients, now).await,
                    );
                    (got != want).then(|| format!("{address} => {got}\n    not {want}"))
                }
            })
            // A few at a time, so a slow domain is not taken for one that moved.
            .buffered(8)
            .filter_map(std::future::ready)
            .collect()
            .await;
    assert!(wrong.is_empty(), "now:\n{}", wrong.join("\n"));
}
