//! A keyring-core store that asks a hook before every call: to refuse it, or to watch it.
//!
//! For the tests of what the vault does when a keyring says no, here and in the crates above.

use super::{SERVICE, Vault};
use keyring_core::api::{CredentialApi, CredentialStoreApi};
use keyring_core::mock::Store as Mock;
use std::collections::HashMap;
use std::sync::Arc;

// A keyring-core store that asks a hook before every call, to refuse it or to watch it.

type Hook = Arc<dyn Fn(&str, &str, &str) -> Option<keyring_core::Error> + Send + Sync>;

struct Hooked {
    inner: Arc<Mock>,
    hook: Hook,
}

struct HookedEntry {
    inner: keyring_core::Entry,
    service: String,
    user: String,
    hook: Hook,
}

impl HookedEntry {
    fn asked(&self, call: &str) -> keyring_core::Result<()> {
        match (self.hook)(call, &self.service, &self.user) {
            Some(refusal) => Err(refusal),
            None => Ok(()),
        }
    }
}

impl CredentialApi for HookedEntry {
    fn set_secret(&self, secret: &[u8]) -> keyring_core::Result<()> {
        self.asked("set")?;
        self.inner.set_secret(secret)
    }
    fn get_secret(&self) -> keyring_core::Result<Vec<u8>> {
        self.asked("get")?;
        self.inner.get_secret()
    }
    fn delete_credential(&self) -> keyring_core::Result<()> {
        self.asked("delete")?;
        self.inner.delete_credential()
    }
    fn get_credential(&self) -> keyring_core::Result<Option<Arc<keyring_core::Credential>>> {
        Ok(None)
    }
    fn get_specifiers(&self) -> Option<(String, String)> {
        Some((self.service.clone(), self.user.clone()))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

impl CredentialStoreApi for Hooked {
    fn vendor(&self) -> String {
        "a mock that asks a hook".into()
    }
    fn id(&self) -> String {
        "hooked".into()
    }
    fn build(
        &self,
        service: &str,
        user: &str,
        modifiers: Option<&HashMap<&str, &str>>,
    ) -> keyring_core::Result<keyring_core::Entry> {
        Ok(keyring_core::Entry::new_with_credential(Arc::new(
            HookedEntry {
                inner: self.inner.build(service, user, modifiers)?,
                service: service.to_owned(),
                user: user.to_owned(),
                hook: self.hook.clone(),
            },
        )))
    }
    fn search(&self, spec: &HashMap<&str, &str>) -> keyring_core::Result<Vec<keyring_core::Entry>> {
        self.inner.search(spec)
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A vault over an in-memory keyring that asks `hook(call, service, user)` before each call
/// (`"get"`, `"set"` or `"delete"`), and fails the call with what it answers. The memory is
/// handed back to read what the vault wrote.
pub(super) fn hooked(
    hook: impl Fn(&str, &str, &str) -> Option<keyring_core::Error> + Send + Sync + 'static,
) -> (Vault, Arc<Mock>) {
    let inner = Mock::new().unwrap_or_else(|_| unreachable!("a mock opens"));
    let store = Arc::new(Hooked {
        inner: inner.clone(),
        hook: Arc::new(hook),
    });
    (Vault::over(store, SERVICE), inner)
}

impl Vault {
    /// A vault in memory that calls `watch(call, service, user)` before each keyring call
    /// (`"get"`, `"set"` or `"delete"`), for a test that counts what was asked of the keyring.
    #[cfg(any(test, feature = "testing"))]
    pub fn watched(watch: impl Fn(&str, &str, &str) + Send + Sync + 'static) -> Vault {
        hooked(move |call, service, user| {
            watch(call, service, user);
            None
        })
        .0
    }

    /// A vault in memory whose keyring is locked when something is removed: it reads and writes,
    /// and refuses to forget anything.
    #[cfg(any(test, feature = "testing"))]
    pub fn locked_on_delete() -> Vault {
        hooked(|call, _, _| {
            (call == "delete").then(|| {
                keyring_core::Error::NoStorageAccess(Box::new(std::io::Error::other("locked")))
            })
        })
        .0
    }
}
