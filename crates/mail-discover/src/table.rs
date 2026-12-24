//! What an address alone proves, from the provider table, with nothing looked up.

use crate::found::{Failed, Gap};
use crate::host::domain_of;
use jiff::Timestamp;
use mail_domain::presets::{self, Manual, MicrosoftAccount, Preset};
use mail_domain::providers::{self, Claim, Provider, Providers};
use mail_domain::{OAuthIssuer, Outgoing};

/// Whether this installation can sign a personal Microsoft account (`outlook.com`, `hotmail.com`)
/// in: it can when one of its OAuth clients is registered for them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PersonalMicrosoft {
    #[default]
    Refused,
    Accepted,
}

/// What a personal Microsoft mailbox is told: it no longer takes a password, and the client
/// supports work and school Microsoft 365 mailboxes only.
const PERSONAL_MICROSOFT: &str = "this is a personal Microsoft mailbox. Those no longer accept \
    passwords, and recent ones refuse client sending even with OAuth; this client supports work \
    and school Microsoft 365 mailboxes only";

/// The provider whose own domain `address` is at (`gmail.com` is Google's). A domain no provider
/// lists, someone's own, is nobody's here: only a lookup finds whose it is.
pub fn claimed_by<'a>(providers: &'a Providers, address: &str) -> Option<&'a Provider> {
    providers
        .claiming(&domain_of(address)?)
        .map(|(provider, _)| provider)
}

/// What `address`'s domain says of a Microsoft account: personal when it is one of Microsoft's own
/// consumer domains (`outlook.com`, `hotmail.com`, `live.com`, `msn.com`), and an organisation's
/// otherwise.
///
/// Only a guess from a name, so it comes second to the tenant a sign-in names
/// (`presets::microsoft_account`).
pub fn microsoft_domain(address: &str) -> MicrosoftAccount {
    match domain_of(address).as_deref().and_then(providers::claiming) {
        Some((provider, claim)) if personal(provider, claim) => MicrosoftAccount::Personal,
        _ => MicrosoftAccount::Organisation,
    }
}

/// The built-in table: what an address alone proves, so that nothing is looked up and nothing
/// need be confirmed.
///
/// A provider that lists the address's domain and signs in with OAuth gives its issuer's preset:
/// Gmail's (`gmail.com`, `googlemail.com`) and a Microsoft 365 tenant's
/// (`<tenant>.onmicrosoft.com`). A domain that merely has an MX at a provider is not proved by
/// its address and goes through [`crate::search`], which shows what it found and asks. Nor is a
/// provider that signs in with a password: its hosts are shown for a yes first. A personal
/// Microsoft domain is not here either: the search says why, or, where a client signs personal
/// accounts in ([`PersonalMicrosoft`]), sets it up as a personal account.
///
/// The address is kept exactly as typed; only the lookup folds case.
pub fn known(address: &str, now: Timestamp) -> Option<Preset> {
    let (provider, claim) = providers::claiming(&domain_of(address)?)?;
    if personal(provider, claim) {
        return None;
    }
    Some(presets::preset_for_issuer(provider.issuer?, address, now))
}

/// Whether an address `provider` claims so is a personal Microsoft one, not a tenant's.
///
/// Basic authentication was retired on personal Outlook.com on 2024-09-16, and recently created
/// personal mailboxes are reported to have SMTP client authentication permanently off, failing
/// even under OAuth. So such an address is set up only where a client signs personal accounts in,
/// and is otherwise told why not, rather than configured to fail at sending.
fn personal(provider: &Provider, claim: Claim) -> bool {
    provider.issuer == Some(OAuthIssuer::Microsoft) && claim == Claim::Own
}

/// How an address `provider` claims, by its domain or by the domain's exchanger (`None`), is set
/// up: its issuer's preset when it signs in with OAuth, otherwise a password at its servers.
pub(crate) fn preset_at(
    provider: &Provider,
    claim: Option<Claim>,
    address: &str,
    microsoft: PersonalMicrosoft,
    now: Timestamp,
) -> Result<Preset, Failed> {
    if claim.is_some_and(|claim| personal(provider, claim)) {
        return personal_preset(address, microsoft, now);
    }
    if let Some(issuer) = provider.issuer {
        return Ok(presets::preset_for_issuer(issuer, address, now));
    }
    let (Some(imap), Some(smtp)) = (&provider.imap, &provider.smtp) else {
        return Err(Failed::no_servers(
            address,
            Gap::Nothing,
            "the provider's servers are not known",
        ));
    };
    let mut preset = presets::manual(
        address,
        &Manual {
            imap: imap.clone(),
            smtp: smtp.clone(),
            login: None,
        },
        now,
    );
    // The table is curated, so a submission server that upgrades with STARTTLS is used.
    preset.plan.outgoing = Outgoing::Smtp(smtp.clone());
    Ok(preset)
}

/// The preset of `issuer` for `address`, except that a personal Microsoft address is never given
/// an organisation's, however it was reached.
pub(crate) fn preset_of(
    issuer: OAuthIssuer,
    address: &str,
    microsoft: PersonalMicrosoft,
    now: Timestamp,
) -> Result<Preset, Failed> {
    if issuer == OAuthIssuer::Microsoft && microsoft_domain(address) == MicrosoftAccount::Personal {
        personal_preset(address, microsoft, now)
    } else {
        Ok(presets::preset_for_issuer(issuer, address, now))
    }
}

fn personal_preset(
    address: &str,
    microsoft: PersonalMicrosoft,
    now: Timestamp,
) -> Result<Preset, Failed> {
    match microsoft {
        PersonalMicrosoft::Accepted => Ok(presets::microsoft_for(
            MicrosoftAccount::Personal,
            address,
            now,
        )),
        PersonalMicrosoft::Refused => Err(Failed::no_servers(
            address,
            Gap::PersonalMicrosoft,
            PERSONAL_MICROSOFT,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{AuthPlan, Incoming};

    fn now() -> Timestamp {
        "2026-09-24T12:00:00Z".parse().unwrap()
    }

    /// What an address alone proves, and no more: Gmail's domains and a Microsoft 365 tenant's
    /// fallback domain. The preset keeps the address as typed.
    #[test]
    fn the_built_in_table_is_what_the_address_alone_proves() {
        for (address, issuer) in [
            ("someone@gmail.com", OAuthIssuer::Google),
            ("someone@GMAIL.com", OAuthIssuer::Google),
            ("someone@googlemail.com", OAuthIssuer::Google),
            ("Someone@GoogleMail.COM", OAuthIssuer::Google),
            ("me@onmicrosoft.com", OAuthIssuer::Microsoft),
            ("me@contoso.onmicrosoft.com", OAuthIssuer::Microsoft),
            // A quoted local part may contain an `@`; the domain is what follows the last one.
            ("\"odd@name\"@gmail.com", OAuthIssuer::Google),
        ] {
            let preset = known(address, now()).unwrap_or_else(|| panic!("{address}"));
            assert!(
                matches!(preset.plan.auth, AuthPlan::OAuth { issuer: got, .. } if got == issuer),
                "{address}: {:?}",
                preset.plan.auth
            );
            assert_eq!(preset.plan.address, address);
            // A tenant's account reads through Graph, whose capabilities are asked for before
            // the first fetch; Gmail's preset starts from what it expects.
            match issuer {
                OAuthIssuer::Microsoft => {
                    assert_eq!(preset.plan.incoming, Incoming::Graph, "{address}");
                }
                _ => assert_eq!(preset.expected_caps.observed_at, now(), "{address}"),
            }
        }
    }

    #[test]
    fn the_built_in_table_leaves_the_rest_to_discovery() {
        for address in [
            "someone@example.com",
            "someone@sub.gmail.com",
            "someone@gmail.com.evil.test",
            "me@notonmicrosoft.com",
            "me@onmicrosoft.com.evil.test",
            // A domain with an MX at a provider is not proved by its address.
            "me@firm.example",
            // A provider that signs in with a password shows its hosts for a yes first.
            "me@fastmail.com",
            "me@icloud.com",
            // A personal Microsoft mailbox is refused, with the reason, by discovery.
            "me@outlook.com",
            "me@Hotmail.com",
            "not-an-address",
            "",
            "@gmail.com",
            "someone@",
            "@",
        ] {
            assert_eq!(known(address, now()), None, "{address:?}");
        }
    }
}
