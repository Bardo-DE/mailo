//! MIGRATION ONLY: bardo's secrets as oo7 kept them, read and deleted, never written.
//!
//! bardo's accounts layer kept Linux secrets through oo7, which picks its own backend: inside a
//! sandbox (the Flatpak) a file keyring unlocked through the Secret portal, anywhere else the
//! user's Secret Service collection. keyring-core cannot read the file one, so a person whose
//! secrets are in it would be signed out by the move to the vault. This reads both exactly as
//! the old writer chose, by the old attributes (`service` = `bardo`, `account`, `purpose`).
//!
//! Remove this module, the `oo7` dependency and the `legacy` reads in `vault.rs` together with
//! the rest of the move from bardo's names, once no supported release wrote them (the release
//! after the one that moves every account is the earliest).
//!
//! oo7 is async on tokio and the vault's calls are plain threads, so each call builds a
//! current-thread runtime for the length of one look. It is made only when a secret is not in the
//! vault yet, and a look that found nothing is not repeated in this process.

use super::{Slot, legacy};
use keyring_core::{Error, Result};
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
    use super::*;
    use std::collections::{HashMap, HashSet};
    use std::future::Future;
    use std::sync::Mutex;

    /// Entries a look has found nothing for: not looked for again.
    static EMPTY: Mutex<Option<HashSet<(String, &'static str)>>> = Mutex::new(None);

    fn attributes(account: &AccountId, purpose: &str) -> HashMap<&'static str, String> {
        HashMap::from([
            ("service", legacy::SERVICE.to_owned()),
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

    /// Runs `look` over oo7's own keyring. A keyring that cannot be opened has nothing to read
    /// (the old writer could not have written to it either), unless it is locked.
    fn with_keyring<T: Default>(
        look: impl for<'k> FnOnce(
            &'k oo7::Keyring,
        )
            -> std::pin::Pin<Box<dyn Future<Output = oo7::Result<T>> + 'k>>,
    ) -> Result<T> {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return Ok(T::default());
        };
        let answer = runtime.block_on(async {
            let keyring = oo7::Keyring::new().await?;
            look(&keyring).await
        });
        match answer {
            Ok(done) => Ok(done),
            Err(e) if locked(&e) => Err(Error::NoStorageAccess(Box::new(e))),
            Err(_) => Ok(T::default()),
        }
    }

    pub(in crate::vault) fn read(account: &AccountId, slot: Slot) -> Result<Option<String>> {
        let key = (account.to_string(), super::name(slot));
        if EMPTY
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .is_some_and(|empty| empty.contains(&key))
        {
            return Ok(None);
        }
        let account = account.clone();
        let found = with_keyring(move |keyring| {
            Box::pin(async move { read_from(keyring, &account, slot).await })
        })?;
        if found.is_none() {
            EMPTY
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get_or_insert_with(HashSet::new)
                .insert(key);
        }
        Ok(found)
    }

    pub(in crate::vault) fn remove(account: &AccountId, slot: Slot) -> Result<()> {
        let account = account.clone();
        with_keyring(move |keyring| {
            Box::pin(async move { remove_from(keyring, &account, slot).await })
        })
    }

    pub(in crate::vault) fn remove_account(account: &AccountId) -> Result<()> {
        let account = account.clone();
        with_keyring(move |keyring| {
            Box::pin(async move { remove_account_from(keyring, &account).await })
        })
    }

    pub(super) async fn read_from(
        keyring: &oo7::Keyring,
        account: &AccountId,
        slot: Slot,
    ) -> oo7::Result<Option<String>> {
        for purpose in legacy::purposes(slot) {
            let items = keyring.search_items(&attributes(account, purpose)).await?;
            if let Some(item) = items.first() {
                let secret = item.secret().await?;
                if let Ok(text) = String::from_utf8(secret.as_bytes().to_vec()) {
                    return Ok(Some(text));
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
        for purpose in legacy::purposes(slot) {
            keyring.delete(&attributes(account, purpose)).await?;
        }
        Ok(())
    }

    pub(super) async fn remove_account_from(
        keyring: &oo7::Keyring,
        account: &AccountId,
    ) -> oo7::Result<()> {
        let all = HashMap::from([
            ("service", legacy::SERVICE.to_owned()),
            ("account", account.to_string()),
        ]);
        keyring.delete(&all).await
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

        #[test]
        fn what_the_old_writer_kept_in_a_file_keyring_is_read_and_removed() {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let account =
                    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000c0de"));
                let other =
                    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-00000000beef"));
                let keyring = file_keyring().await;
                // As bardo's oo7 store wrote it: the purpose's JSON in the attributes, the
                // credential's JSON as the blob.
                let put = |who: &AccountId, purpose: &str, text: &str| {
                    let attributes = attributes(who, purpose);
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
            });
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
    pub(in crate::vault) fn read(_: &AccountId, _: Slot) -> Result<Option<String>> {
        Ok(None)
    }
    pub(in crate::vault) fn remove(_: &AccountId, _: Slot) -> Result<()> {
        Ok(())
    }
    pub(in crate::vault) fn remove_account(_: &AccountId) -> Result<()> {
        Ok(())
    }
}
#[cfg(not(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
)))]
pub(super) use none::{read, remove, remove_account};

/// The slot as a key of the looked-for set.
fn name(slot: Slot) -> &'static str {
    legacy::purposes(slot)[0]
}
