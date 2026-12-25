//! MIGRATION ONLY: bardo's secrets as oo7 kept them, read and deleted, never written.
//!
//! bardo's accounts layer kept Linux secrets through oo7, which picks its own backend: inside a
//! sandbox (the Flatpak) a file keyring unlocked through the Secret portal, anywhere else the
//! user's Secret Service collection. keyring-core cannot read the file one, so a person whose
//! secrets are in it would be signed out by the move to the vault. This reads both exactly as
//! the old writer chose, by the old attributes (`service` = `bardo`, or `porter` before
//! it, `account`, `purpose`).
//!
//! Remove this module, the `oo7` dependency and the `legacy` reads in `vault.rs` together with
//! the rest of the move from bardo's names, once no supported release wrote them (the release
//! after the one that moves every account is the earliest).
//!
//! oo7 is async on tokio, so these are `async` and run on the caller's runtime: the vault's own
//! `async` methods await them, and its blocking forms (tests' only) never reach oo7. A look is made
//! only when a secret is not in the vault yet, and one that found nothing is not repeated in this
//! process.

use super::Slot;
use keyring_core::Result;
use mail_domain::AccountId;

#[cfg(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
// oo7's own error is passed through unchanged from these migration-only functions.
#[expect(
    clippy::result_large_err,
    reason = "oo7::Error is oo7's type, returned as it comes; this module goes with the migration"
)]
mod real {
    use super::super::legacy;
    use super::*;
    use keyring_core::Error;
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    /// Entries a look has found nothing for: not looked for again.
    static EMPTY: Mutex<Option<HashSet<(String, &'static str)>>> = Mutex::new(None);

    /// The slot as a key of the looked-for set.
    fn name(slot: Slot) -> &'static str {
        legacy::purposes(slot)[0]
    }

    fn attributes(
        name: &legacy::Name,
        account: &AccountId,
        purpose: &str,
    ) -> HashMap<&'static str, String> {
        HashMap::from([
            ("service", name.service.to_owned()),
            ("account", account.to_string()),
            ("purpose", purpose.to_owned()),
        ])
    }

    /// A keyring that is locked, or whose unlock was declined, holds what may be there.
    fn locked(error: &oo7::Error) -> bool {
        use oo7::dbus::Error as Bus;
        use oo7::file::Error as File;
        matches!(
            error,
            oo7::Error::File(File::Locked | File::IncorrectSecret)
                | oo7::Error::DBus(Bus::Dismissed)
        )
    }

    /// oo7's answer as the vault takes it. A keyring that cannot be opened has nothing to read
    /// (the old writer could not have written to it either), unless it is locked.
    fn settled<T: Default>(answer: oo7::Result<T>) -> Result<T> {
        match answer {
            Ok(done) => Ok(done),
            Err(e) if locked(&e) => Err(Error::NoStorageAccess(Box::new(e))),
            // Not there, or not readable: either way nothing of the old writer's is to be had.
            Err(_) => Ok(T::default()),
        }
    }

    pub(in crate::vault) async fn read(account: &AccountId, slot: Slot) -> Result<Option<String>> {
        let key = (account.to_string(), name(slot));
        if EMPTY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|empty| empty.contains(&key))
        {
            return Ok(None);
        }
        let found = settled(
            async {
                let keyring = oo7::Keyring::new().await?;
                read_from(&keyring, account, slot).await
            }
            .await,
        )?;
        if found.is_none() {
            EMPTY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_or_insert_with(HashSet::new)
                .insert(key);
        }
        Ok(found)
    }

    pub(in crate::vault) async fn remove(account: &AccountId, slot: Slot) -> Result<()> {
        settled(
            async {
                let keyring = oo7::Keyring::new().await?;
                remove_from(&keyring, account, slot).await
            }
            .await,
        )
    }

    pub(in crate::vault) async fn remove_account(account: &AccountId) -> Result<()> {
        settled(
            async {
                let keyring = oo7::Keyring::new().await?;
                remove_account_from(&keyring, account).await
            }
            .await,
        )
    }

    pub(super) async fn read_from(
        keyring: &oo7::Keyring,
        account: &AccountId,
        slot: Slot,
    ) -> oo7::Result<Option<String>> {
        for name in &legacy::NAMES {
            for purpose in legacy::purposes(slot) {
                let items = keyring
                    .search_items(&attributes(name, account, purpose))
                    .await?;
                if let Some(item) = items.first() {
                    let secret = item.secret().await?;
                    if let Ok(text) = String::from_utf8(secret.as_bytes().to_vec()) {
                        return Ok(Some(text));
                    }
                }
            }
        }
        Ok(None)
    }

    pub(super) async fn remove_from(
        keyring: &oo7::Keyring,
        account: &AccountId,
        slot: Slot,
    ) -> oo7::Result<()> {
        for name in &legacy::NAMES {
            for purpose in legacy::purposes(slot) {
                keyring.delete(&attributes(name, account, purpose)).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn remove_account_from(
        keyring: &oo7::Keyring,
        account: &AccountId,
    ) -> oo7::Result<()> {
        for name in &legacy::NAMES {
            let all = HashMap::from([
                ("service", name.service.to_owned()),
                ("account", account.to_string()),
            ]);
            keyring.delete(&all).await?;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use mail_domain::id::account_id_from_uuid;
        use std::sync::Arc;

        /// oo7's file backend over a temporary file and a password, with no portal: the keyring a
        /// sandboxed build would have written to.
        async fn file_keyring() -> oo7::Keyring {
            let file = oo7::file::UnlockedKeyring::temporary(oo7::Secret::blob(b"a password"))
                .await
                .expect("a temporary file keyring");
            oo7::Keyring::File(Arc::new(tokio::sync::RwLock::new(Some(
                oo7::file::Keyring::Unlocked(file),
            ))))
        }

        #[tokio::test]
        async fn what_the_old_writer_kept_in_a_file_keyring_is_read_and_removed() {
            {
                let account =
                    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000c0de"));
                let other =
                    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000beef"));
                let keyring = file_keyring().await;
                // As bardo's oo7 store wrote it: the purpose's JSON in the attributes, the
                // credential's JSON as the blob.
                let put = |who: &AccountId, purpose: &str, text: &str| {
                    let attributes = attributes(&legacy::NAMES[0], who, purpose);
                    let secret = oo7::Secret::blob(text.as_bytes());
                    let keyring = &keyring;
                    async move {
                        keyring
                            .create_item("bardo", &attributes, secret, true)
                            .await
                    }
                };
                put(
                    &account,
                    legacy::purposes(Slot::OutgoingPassword)[0],
                    "mine",
                )
                .await
                .unwrap();
                put(
                    &account,
                    legacy::purposes(Slot::IncomingPassword)[1],
                    "refresh",
                )
                .await
                .unwrap();
                put(
                    &other,
                    legacy::purposes(Slot::OutgoingPassword)[0],
                    "theirs",
                )
                .await
                .unwrap();

                assert_eq!(
                    read_from(&keyring, &account, Slot::OutgoingPassword)
                        .await
                        .unwrap()
                        .as_deref(),
                    Some("mine")
                );
                assert_eq!(
                    read_from(&keyring, &account, Slot::IncomingPassword)
                        .await
                        .unwrap()
                        .as_deref(),
                    Some("refresh"),
                    "the refresh entry alone is the incoming credential"
                );
                assert_eq!(
                    read_from(&keyring, &account, Slot::ApiKey).await.unwrap(),
                    None
                );
                remove_from(&keyring, &account, Slot::OutgoingPassword)
                    .await
                    .unwrap();
                assert_eq!(
                    read_from(&keyring, &account, Slot::OutgoingPassword)
                        .await
                        .unwrap(),
                    None
                );
                remove_account_from(&keyring, &account).await.unwrap();
                assert_eq!(
                    read_from(&keyring, &account, Slot::IncomingPassword)
                        .await
                        .unwrap(),
                    None
                );
                assert_eq!(
                    read_from(&keyring, &other, Slot::OutgoingPassword)
                        .await
                        .unwrap()
                        .as_deref(),
                    Some("theirs")
                );
            }
        }
    }
}

#[cfg(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
pub(super) use real::{read, remove, remove_account};

/// Where oo7 was not the old writer (macOS, Windows) or the build has no platform keyring: nothing
/// was kept this way.
#[cfg(not(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
mod none {
    use super::*;
    pub(in crate::vault) async fn read(_: &AccountId, _: Slot) -> Result<Option<String>> {
        Ok(None)
    }
    pub(in crate::vault) async fn remove(_: &AccountId, _: Slot) -> Result<()> {
        Ok(())
    }
    pub(in crate::vault) async fn remove_account(_: &AccountId) -> Result<()> {
        Ok(())
    }
}
#[cfg(not(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
pub(super) use none::{read, remove, remove_account};
