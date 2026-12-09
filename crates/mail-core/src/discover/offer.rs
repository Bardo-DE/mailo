//! Looking an address up over the network, side by side with the domain's JMAP session, and
//! reading what that comes to ([`settle`]), which is `mail_accounts::discover::offer`'s.

use super::{find_jmap, search};
use jiff::Timestamp;
use mail_domain::presets;

use mail_accounts::discover::offer::{Looked, settle};

/// Look `address` up over the network: the autoconfig search and the domain's `/.well-known/jmap`
/// side by side. Each is handed only what it needs, the address and the well-known URL. The
/// built-in table ([`super::known`]) is the caller's to ask first, since it needs no lookup.
pub async fn resolve(address: &str, now: Timestamp) -> Looked {
    let jmap = async {
        match presets::well_known(address) {
            // a lookup that finds no JMAP offers none
            Some(url) => find_jmap(&url).await.ok(),
            None => None,
        }
    };
    let (found, jmap) = tokio::join!(search(address, now), jmap);
    settle(found, jmap)
}
