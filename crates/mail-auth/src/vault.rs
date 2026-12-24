//! The vault: where mailo keeps what must not be in SQLite or a settings file, in the platform's
//! keyring. An account's passwords and tokens, and the keys that sign and decrypt.
//!
//! One concrete type over keyring-core's common API. The platform's store is the Secret Service
//! on Linux and the BSDs (GNOME Keyring, KWallet, KeePassXC, over zbus), the login keychain on
//! macOS and the Credential Manager on Windows; which is chosen by target in `Cargo.toml` and in
//! [`open`] below, and nowhere else. A test hands it keyring-core's mock ([`Vault::over`],
//! [`Vault::in_memory`]) and no test reaches a person's keyring.
//!
//! # Names
//!
//! Every entry is under the keyring service `mailo` (a Profile other than the default has a
//! service of its own, [`Vault::new`]), and the user is
//!
//! - `{account}/{slot}` for what an account holds (`incoming`, `outgoing`, `contacts`,
//!   `api-key`: [`Slot`]), and
//! - `openpgp:{fingerprint}`, `smime:{fingerprint}` and `privacy-relay` for the keys, which no
//!   account owns.
//!
//! A value too long for the Credential Manager's entry is kept in parts ([`parts`]), under the
//! marker `mailo-parts:`.
//!
//! # Blocking
//!
//! Keyring-core is blocking, and on Linux a call may start a runtime of its own. So every call
//! runs on a thread of its own, whichever executor, or none, the caller is on: the `async`
//! methods wait for that thread, the `blocking_*` methods and the signing keys' (sync) ones join
//! it. Nothing here needs a runtime.
//!
//! # From bardo's names
//!
//! Account secrets were kept by bardo's accounts layer under other names ([`legacy`]). Reading
//! one that is not here yet moves it: see [`Vault::get`].

#[cfg(any(test, feature = "testing"))]
mod hooked;
mod legacy;
mod oo7_source;
mod parts;
#[cfg(debug_assertions)]
mod scenario;
mod signing;

use crate::Credential;
use keyring_core::CredentialStore;
use mail_domain::AccountId;
use mail_domain::signing::{SigningKeyRef, SigningSecret};
use signing::Stored;
use std::sync::{Arc, Mutex, MutexGuard};
use zeroize::Zeroizing;

/// The keyring service mailo's entries are filed under when nothing says otherwise.
pub const SERVICE: &str = "mailo";

/// What the head of a value in parts begins with. Frozen: a Windows keyring written by an earlier
/// build is read by it.
const MARKER: &str = "mailo-parts:";

/// How much one entry holds: 2560 bytes of UTF-16 in the Credential Manager, 1280 code units. The
/// Secret Service and the Keychain have no limit a secret meets, so there every value is one entry.
#[cfg(windows)]
const LIMIT: Option<usize> = Some(1280);
#[cfg(not(windows))]
const LIMIT: Option<usize> = None;

/// What an account's secret is for. One account may hold several: an IMAP and an SMTP password
/// can differ, and so can the one for its contacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Slot {
    /// The incoming server's password, or the OAuth credential an account signs in with.
    IncomingPassword,
    /// The outgoing server's password, or the Graph token an account sends with.
    OutgoingPassword,
    /// The contacts server's password, where it differs.
    ContactsPassword,
    /// The key the Graph push client state is signed with.
    ApiKey,
}

impl Slot {
    /// Every slot.
    pub const ALL: [Slot; 4] = [
        Slot::IncomingPassword,
        Slot::OutgoingPassword,
        Slot::ContactsPassword,
        Slot::ApiKey,
    ];

    /// The slot as it is part of an entry's name. Frozen.
    fn name(self) -> &'static str {
        match self {
            Slot::IncomingPassword => "incoming",
            Slot::OutgoingPassword => "outgoing",
            Slot::ContactsPassword => "contacts",
            Slot::ApiKey => "api-key",
        }
    }
}

/// One secret of an account: which account, and what it is for.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    account: AccountId,
    slot: Slot,
}

impl Entry {
    /// The `slot` secret of `account`.
    pub fn new(account: &AccountId, slot: Slot) -> Self {
        Self {
            account: account.clone(),
            slot,
        }
    }

    /// The account it belongs to.
    pub fn account(&self) -> &AccountId {
        &self.account
    }

    /// What it is for.
    pub fn slot(&self) -> Slot {
        self.slot
    }

    /// The keyring user.
    fn user(&self) -> String {
        format!("{}/{}", self.account, self.slot.name())
    }
}

type Cause = Box<dyn std::error::Error + Send + Sync>;

/// Why the vault could not answer.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Nothing is kept under that name.
    #[error("no such secret")]
    NotFound,
    /// The keyring is locked and the person did not unlock it.
    #[error("The keyring is locked and was not unlocked.")]
    Locked,
    /// No keyring answers (a headless session without a Secret Service). The text is what a
    /// person may read, so it names what to install, not the protocol.
    #[error(
        "No keyring is running. Install GNOME Keyring (the gnome-keyring package) or KDE Wallet, then sign out and back in."
    )]
    Unavailable(#[source] Option<Cause>),
    /// An entry exists but does not decode: signing in again replaces it.
    #[error("The stored secret cannot be read.")]
    Unreadable(#[source] Option<Cause>),
}

/// An answer about an entry, or a keyring that is not there.
fn refused(error: keyring_core::Error) -> Error {
    use keyring_core::Error as Core;
    if matches!(error, Core::NoEntry) {
        Error::NotFound
    } else if matches!(error, Core::NoStorageAccess(_)) {
        Error::Locked
    } else if matches!(
        error,
        Core::BadEncoding(_) | Core::BadDataFormat(..) | Core::BadStoreFormat(_)
    ) {
        Error::Unreadable(Some(Box::new(error)))
    } else {
        Error::Unavailable(Some(Box::new(error)))
    }
}

/// Whether `error` is the keyring not answering, rather than an answer about an entry.
fn unreachable(error: &keyring_core::Error) -> bool {
    matches!(
        error,
        keyring_core::Error::PlatformFailure(_) | keyring_core::Error::NoStorageAccess(_)
    )
}

/// Where the secrets are.
enum Source {
    /// The platform's keyring, opened on first use ([`platform`]).
    Platform,
    /// One keyring-core store, and how long an entry of it may be.
    Store(Arc<CredentialStore>, Option<usize>),
    /// A directory of files (`scenario`), in debug builds.
    #[cfg(debug_assertions)]
    Directory(std::path::PathBuf),
    /// No keyring: every read and write fails as unavailable and removing succeeds, as removing a
    /// secret that is not there does.
    Absent,
}

struct Inner {
    source: Source,
    service: String,
    /// Held while an entry is moved in, set or removed, so a move that read the old value does
    /// not write it over one that was set in between. Within this process; another process is not
    /// held back.
    writing: Mutex<()>,
}

/// The place mailo keeps its secrets: cheap to clone, one keyring behind every clone.
#[derive(Clone)]
pub struct Vault {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Vault")
    }
}

impl Default for Vault {
    /// The platform's keyring, under the service `mailo`.
    fn default() -> Self {
        Self::new(SERVICE)
    }
}

impl Vault {
    /// The platform's keyring, with entries filed under `service`: `mailo`, or a Profile's own
    /// (`mail_logic::profile::Profile::signing_service`).
    ///
    /// In a debug build a test harness, or `MAILO_TEST_SECRETS_DIR`, makes it a directory of files
    /// instead: see `scenario`.
    pub fn new(service: impl Into<String>) -> Self {
        #[cfg(debug_assertions)]
        if let Some(dir) = scenario::dir() {
            return Self::with(Source::Directory(dir), service);
        }
        Self::with(Source::Platform, service)
    }

    /// Entries in `store`, each in one entry of it, under `service`.
    pub fn over(store: Arc<CredentialStore>, service: impl Into<String>) -> Self {
        Self::with(Source::Store(store, None), service)
    }

    /// A vault with no keyring, which is what a window or handle gets when its root handed it no
    /// real one. Every read and write fails as unavailable; removing succeeds, so a removal
    /// touches no keyring of the person's.
    pub fn unavailable() -> Self {
        Self::with(Source::Absent, SERVICE)
    }

    /// A vault that lives in memory and is gone with its last clone: for tests, which never reach
    /// the person's keyring.
    #[cfg(any(test, feature = "testing"))]
    pub fn in_memory() -> Self {
        let store =
            keyring_core::mock::Store::new().unwrap_or_else(|_| unreachable!("a mock opens"));
        Self::over(store, SERVICE)
    }

    /// `store`, cutting a value over `units` UTF-16 code units into parts, as the Credential
    /// Manager needs, on any platform.
    #[cfg(test)]
    fn chunked(store: Arc<CredentialStore>, units: usize) -> Self {
        Self::with(Source::Store(store, Some(units)), SERVICE)
    }

    fn with(source: Source, service: impl Into<String>) -> Self {
        Self {
            inner: Arc::new(Inner {
                source,
                service: service.into(),
                writing: Mutex::new(()),
            }),
        }
    }

    /// The secret in `entry`.
    ///
    /// An entry that is not here yet, and that bardo's accounts layer kept under its own name
    /// ([`legacy`]), is moved: read there, written here, read back here, and only when it reads
    /// back the same is the old one removed. Whatever goes wrong on the way leaves the old one
    /// where it was, and the value is returned all the same, so the next read tries again:
    ///
    /// - the write fails, or does not read back: what was written is removed, and the old entry
    ///   stays;
    /// - the old entry cannot be removed: the new one stands and is read from now on, and the old
    ///   one is left behind until the entry or its account is deleted, which removes both.
    ///
    /// # Errors
    ///
    /// [`Error::NotFound`] when neither name holds one; [`Error::Locked`] or
    /// [`Error::Unavailable`] when a keyring that may hold it did not answer, which is not
    /// "nothing is kept".
    pub async fn get(&self, entry: &Entry) -> Result<Credential, Error> {
        let (vault, at) = (self.clone(), entry.clone());
        match on_thread(move || vault.get_now(&at)).await {
            Err(Error::NotFound) if self.has_oo7() => self.move_from_oo7(entry).await,
            other => other,
        }
    }

    /// What bardo kept through oo7 for `entry`, moved here as [`Vault::get`] moves the rest. oo7
    /// runs on the caller's runtime; the vault's part on a thread of its own.
    async fn move_from_oo7(&self, entry: &Entry) -> Result<Credential, Error> {
        let old = oo7_source::read(&entry.account, entry.slot)
            .await
            .map_err(refused)?
            .ok_or(Error::NotFound)?;
        let (vault, at, old) = (self.clone(), entry.clone(), Zeroizing::new(old));
        let (text, copied) = on_thread(move || vault.keep_moved(&at, old)).await?;
        if copied {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "failing here leaves oo7's copy behind: the new name wins from now on, and `delete` or `delete_account` remove both"
            )]
            let _ = oo7_source::remove(&entry.account, entry.slot).await;
        }
        serde_json::from_str(&text).map_err(unreadable)
    }

    /// [`Vault::get`], waiting on a thread of its own: for tests, whose vaults are in memory. It
    /// never looks in oo7, which only [`Vault::get`] reaches.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_get(&self, entry: &Entry) -> Result<Credential, Error> {
        off_runtime(|| self.get_now(entry))
    }

    /// Keeps `secret` in `entry`, replacing what was there.
    pub async fn set(&self, entry: &Entry, secret: &Credential) -> Result<(), Error> {
        let (vault, entry, secret) = (self.clone(), entry.clone(), secret.clone());
        on_thread(move || vault.set_now(&entry, &secret)).await
    }

    /// [`Vault::set`], waiting on a thread of its own: for tests, whose vaults are in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_set(&self, entry: &Entry, secret: &Credential) -> Result<(), Error> {
        off_runtime(|| self.set_now(entry, secret))
    }

    /// Removes `entry`, and bardo's copy of it if there is one. Removing one that is not there
    /// succeeds: the state asked for is the state it is in.
    pub async fn delete(&self, entry: &Entry) -> Result<(), Error> {
        let (vault, at) = (self.clone(), entry.clone());
        let here = on_thread(move || vault.delete_now(&at)).await;
        here.and(
            self.in_oo7(oo7_source::remove(&entry.account, entry.slot))
                .await,
        )
    }

    /// [`Vault::delete`], waiting on a thread of its own: for tests, whose vaults are in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_delete(&self, entry: &Entry) -> Result<(), Error> {
        off_runtime(|| self.delete_now(entry))
    }

    /// Removes everything `account` holds, here and under bardo's names, when the account is
    /// removed.
    pub async fn delete_account(&self, account: &AccountId) -> Result<(), Error> {
        let (vault, at) = (self.clone(), account.clone());
        let here = on_thread(move || vault.delete_account_now(&at)).await;
        here.and(self.in_oo7(oo7_source::remove_account(account)).await)
    }

    /// [`Vault::delete_account`], waiting on a thread of its own: for tests, whose vaults are in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_delete_account(&self, account: &AccountId) -> Result<(), Error> {
        off_runtime(|| self.delete_account_now(account))
    }

    /// The signing key `key` names.
    pub async fn signing_key(&self, key: &SigningKeyRef) -> Result<SigningSecret, Error> {
        let (vault, key) = (self.clone(), key.clone());
        on_thread(move || vault.signing_key_now(&key)).await
    }

    /// [`Vault::signing_key`], waiting on a thread of its own: for tests, whose vaults are in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_signing_key(&self, key: &SigningKeyRef) -> Result<SigningSecret, Error> {
        off_runtime(|| self.signing_key_now(key))
    }

    /// Keeps `secret` as the signing key `key` names, replacing what was there.
    pub async fn set_signing_key(
        &self,
        key: &SigningKeyRef,
        secret: &SigningSecret,
    ) -> Result<(), Error> {
        let (vault, key, secret) = (self.clone(), key.clone(), secret.clone());
        on_thread(move || vault.set_signing_key_now(&key, &secret)).await
    }

    /// [`Vault::set_signing_key`], waiting on a thread of its own: for tests, whose vaults are in
    /// memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_set_signing_key(
        &self,
        key: &SigningKeyRef,
        secret: &SigningSecret,
    ) -> Result<(), Error> {
        off_runtime(|| self.set_signing_key_now(key, secret))
    }

    /// Removes the signing key `key` names; removing one that is not there succeeds.
    pub async fn delete_signing_key(&self, key: &SigningKeyRef) -> Result<(), Error> {
        let (vault, key) = (self.clone(), key.clone());
        on_thread(move || vault.delete_signing_key_now(&key)).await
    }

    /// [`Vault::delete_signing_key`], waiting on a thread of its own: for tests, whose vaults are
    /// in memory.
    #[cfg(any(test, feature = "testing"))]
    pub fn blocking_delete_signing_key(&self, key: &SigningKeyRef) -> Result<(), Error> {
        off_runtime(|| self.delete_signing_key_now(key))
    }

    fn signing_key_now(&self, key: &SigningKeyRef) -> Result<SigningSecret, Error> {
        let text = self.read(&signing::user(key))?.ok_or(Error::NotFound)?;
        serde_json::from_str::<Stored>(&text)
            .map(SigningSecret::from)
            .map_err(unreadable)
    }

    fn set_signing_key_now(
        &self,
        key: &SigningKeyRef,
        secret: &SigningSecret,
    ) -> Result<(), Error> {
        let text =
            Zeroizing::new(serde_json::to_string(&Stored::from(secret)).map_err(unreadable)?);
        let _held = self.hold();
        self.write(&signing::user(key), &text)
    }

    fn delete_signing_key_now(&self, key: &SigningKeyRef) -> Result<(), Error> {
        let _held = self.hold();
        self.remove(&signing::user(key))
    }

    fn hold(&self) -> MutexGuard<'_, ()> {
        // Nothing the lock guards is left half-done by a panic: each step is a keyring call.
        self.inner
            .writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn get_now(&self, entry: &Entry) -> Result<Credential, Error> {
        let user = entry.user();
        let text = match self.read(&user)? {
            Some(text) => text,
            None => self.move_in(entry, &user)?,
        };
        serde_json::from_str(&text).map_err(unreadable)
    }

    /// The old entry of `entry`, put where it belongs.
    fn move_in(&self, entry: &Entry, user: &str) -> Result<Zeroizing<String>, Error> {
        let _held = self.hold();
        // Another thread may have moved it, or set it, since the read that found nothing.
        if let Some(text) = self.read(user)? {
            return Ok(text);
        }
        let old = self
            .legacy(|store| legacy::read(store, &entry.account, entry.slot))?
            .ok_or(Error::NotFound)?;
        let old = Zeroizing::new(old);
        if self.copied(user, &old) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "failing here leaves the old one behind: see `get`. The new name wins from now on, and `delete` or `delete_account` remove both"
            )]
            let _ = self.legacy(|store| legacy::remove(store, &entry.account, entry.slot));
        }
        Ok(old)
    }

    /// `old`, found in oo7, put where `entry` belongs, and whether it was copied there (so oo7's
    /// copy may go). Another thread may have moved it, or set it, since the read that found
    /// nothing: then what is here is returned, and oo7's copy is left to `delete`.
    fn keep_moved(
        &self,
        entry: &Entry,
        old: Zeroizing<String>,
    ) -> Result<(Zeroizing<String>, bool), Error> {
        let user = entry.user();
        let _held = self.hold();
        if let Some(text) = self.read(&user)? {
            return Ok((text, false));
        }
        let copied = self.copied(&user, &old);
        Ok((old, copied))
    }

    /// Writes `old` under `user` and reads it back: whether it is there now. A copy that cannot be
    /// written, or read back the same, is not a copy: it is removed, the old entry stays, and the
    /// next read tries the move again.
    fn copied(&self, user: &str, old: &str) -> bool {
        let kept = self.write(user, old).is_ok()
            && self
                .read(user)
                .ok() // an unreadable copy counts as not kept, as above
                .flatten()
                .is_some_and(|back| back.as_str() == old);
        if !kept {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a half-made copy goes; failing that, the next move overwrites it"
            )]
            let _ = self.remove(user);
        }
        kept
    }

    fn set_now(&self, entry: &Entry, secret: &Credential) -> Result<(), Error> {
        let text = Zeroizing::new(serde_json::to_string(secret).map_err(unreadable)?);
        let _held = self.hold();
        self.write(&entry.user(), &text)
    }

    fn delete_now(&self, entry: &Entry) -> Result<(), Error> {
        let _held = self.hold();
        let here = self.remove(&entry.user());
        let there = self.legacy(|store| legacy::remove(store, &entry.account, entry.slot));
        here.and(there)
    }

    fn delete_account_now(&self, account: &AccountId) -> Result<(), Error> {
        let _held = self.hold();
        let mut outcome = Ok(());
        for slot in Slot::ALL {
            let removed = self.remove(&Entry::new(account, slot).user());
            outcome = outcome.and(removed);
        }
        outcome.and(self.legacy(|store| legacy::remove_account(store, account)))
    }

    /// The text in `user`, or `None` when there is none.
    fn read(&self, user: &str) -> Result<Option<Zeroizing<String>>, Error> {
        #[cfg(debug_assertions)]
        if let Source::Directory(dir) = &self.inner.source {
            return scenario::read(dir, &self.inner.service, user)
                .map(|text| text.map(Zeroizing::new))
                .map_err(unavailable);
        }
        let service = &self.inner.service;
        self.on_store(|store, _| parts::read(store, service, user, MARKER))
            .map(|text| text.map(Zeroizing::new))
    }

    fn write(&self, user: &str, text: &str) -> Result<(), Error> {
        #[cfg(debug_assertions)]
        if let Source::Directory(dir) = &self.inner.source {
            return scenario::write(dir, &self.inner.service, user, text).map_err(unavailable);
        }
        let service = &self.inner.service;
        self.on_store(|store, limit| parts::write(store, service, user, MARKER, limit, text))
    }

    /// Removes `user`; one that is not there is removed.
    fn remove(&self, user: &str) -> Result<(), Error> {
        #[cfg(debug_assertions)]
        if let Source::Directory(dir) = &self.inner.source {
            return scenario::delete(dir, &self.inner.service, user).map_err(unavailable);
        }
        if matches!(self.inner.source, Source::Absent) {
            return Ok(());
        }
        let service = &self.inner.service;
        self.on_store(|store, _| parts::remove(store, service, user, MARKER))
    }

    /// `call` on bardo's side of the keyring: the same store, under the old names. A vault that
    /// is not over a keyring (files, none) has no old names.
    fn legacy<T: Default>(
        &self,
        call: impl Fn(&CredentialStore) -> keyring_core::Result<T>,
    ) -> Result<T, Error> {
        match &self.inner.source {
            Source::Platform | Source::Store(..) => self.on_store(|store, _| call(store)),
            #[cfg(debug_assertions)]
            Source::Directory(_) => Ok(T::default()),
            Source::Absent => Ok(T::default()),
        }
    }

    /// Whether bardo may have kept something through oo7 (`oo7_source`) for this vault: only a
    /// vault over the platform's keyring has an oo7 side.
    fn has_oo7(&self) -> bool {
        matches!(self.inner.source, Source::Platform)
    }

    /// `call` on oo7's side, awaited only when there is one.
    async fn in_oo7(
        &self,
        call: impl Future<Output = keyring_core::Result<()>>,
    ) -> Result<(), Error> {
        if self.has_oo7() {
            call.await.map_err(refused)
        } else {
            Ok(())
        }
    }

    fn on_store<T>(
        &self,
        call: impl Fn(&CredentialStore, Option<usize>) -> keyring_core::Result<T>,
    ) -> Result<T, Error> {
        match &self.inner.source {
            Source::Store(store, limit) => call(&**store, *limit).map_err(refused),
            Source::Platform => platform(|store| call(store, LIMIT)),
            #[cfg(debug_assertions)]
            Source::Directory(_) => Err(Error::Unavailable(None)),
            Source::Absent => Err(Error::Unavailable(None)),
        }
    }
}

fn unreadable(error: impl std::error::Error + Send + Sync + 'static) -> Error {
    Error::Unreadable(Some(Box::new(error)))
}

#[cfg(debug_assertions)]
fn unavailable(error: std::io::Error) -> Error {
    Error::Unavailable(Some(Box::new(error)))
}

/// `call` on the platform's store, opened on first use and kept.
///
/// A store that could not be opened is tried again on the next use, not remembered as missing:
/// a Secret Service that was not up when the first sync ran (a session whose keyring daemon
/// starts late) is up for the second. A kept store that stops answering is opened again, as
/// [`Kept`] says.
fn platform<T>(call: impl Fn(&CredentialStore) -> keyring_core::Result<T>) -> Result<T, Error> {
    static OPENED: Kept<CredentialStore> = Kept::new();
    OPENED.run(open, |store| call(&*store)).map_err(refused)
}

/// A store opened on first use and kept until it stops answering.
///
/// The Secret Service store holds a connection, and a session, with the daemon that was running
/// when it opened. When that daemon goes (the desktop session ends, and the next one starts a
/// daemon of its own), every call on the kept store fails, and a process that outlives the
/// session, `mailo watch`, would never reach the new daemon. So a call that finds the store
/// unreachable forgets it, and a call that used a kept store is tried once more on a fresh one.
struct Kept<S: ?Sized> {
    slot: Mutex<Option<Arc<S>>>,
}

impl<S: ?Sized> Kept<S> {
    const fn new() -> Self {
        Self {
            slot: Mutex::new(None),
        }
    }

    fn slot(&self) -> MutexGuard<'_, Option<Arc<S>>> {
        self.slot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn open(
        &self,
        open: &impl Fn() -> keyring_core::Result<Arc<S>>,
    ) -> keyring_core::Result<Arc<S>> {
        let store = open()?;
        *self.slot() = Some(store.clone());
        Ok(store)
    }

    /// Forgets `store`, unless another call has already put a newer one in its place.
    fn forget(&self, store: &Arc<S>) {
        let mut slot = self.slot();
        if slot.as_ref().is_some_and(|held| Arc::ptr_eq(held, store)) {
            *slot = None;
        }
    }

    fn run<T>(
        &self,
        open: impl Fn() -> keyring_core::Result<Arc<S>>,
        call: impl Fn(Arc<S>) -> keyring_core::Result<T>,
    ) -> keyring_core::Result<T> {
        let held = self.slot().clone();
        let kept = held.is_some();
        let store = match held {
            Some(store) => store,
            None => self.open(&open)?,
        };
        let answer = call(store.clone());
        if !answer.as_ref().is_err_and(unreachable) {
            return answer;
        }
        self.forget(&store);
        if !kept {
            return answer;
        }
        let fresh = self.open(&open)?;
        let answer = call(fresh.clone());
        if answer.as_ref().is_err_and(unreachable) {
            self.forget(&fresh);
        }
        answer
    }
}

/// Linux and the BSDs: the Secret Service, which GNOME Keyring, KWallet and KeePassXC provide.
#[cfg(all(
    feature = "keyring",
    unix,
    not(any(target_os = "macos", target_os = "ios", target_os = "android"))
))]
fn open() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(zbus_secret_service_keyring_store::Store::new()?)
}

/// macOS: the user's login keychain.
#[cfg(all(feature = "keyring", target_os = "macos"))]
fn open() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(apple_native_keyring_store::keychain::Store::new()?)
}

/// Windows: the Credential Manager, as generic credentials named `<entry>.mailo`.
#[cfg(all(feature = "keyring", windows))]
fn open() -> keyring_core::Result<Arc<CredentialStore>> {
    Ok(windows_native_keyring_store::Store::new()?)
}

#[cfg(all(
    feature = "keyring",
    not(any(
        windows,
        target_os = "macos",
        all(
            unix,
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        )
    ))
))]
compile_error!("mailo keeps its secrets in the platform keyring, and knows none for this target");

/// A build without the `keyring` feature has no platform keyring to open: secrets are kept in
/// whatever store the caller hands in ([`Vault::over`]), or not at all.
#[cfg(not(feature = "keyring"))]
fn open() -> keyring_core::Result<Arc<CredentialStore>> {
    Err(keyring_core::Error::NotSupportedByStore(
        "this build has no platform keyring".to_owned(),
    ))
}

/// Run `work` on a thread of its own and wait for it.
///
/// On Linux the keyring reaches the Secret Service through zbus's blocking API, and a build that
/// turns on zbus's `tokio` feature anywhere (the UI kit's settings crate does) makes that API start a
/// Tokio runtime of its own for each call. Starting one on a thread already driving a runtime
/// panics, and the keyring is read from inside every sync's runtime. A plain thread drives none,
/// whichever executor zbus was built for. The Keychain and the Credential Manager are plain
/// blocking calls, which a thread of their own keeps off the runtime's workers as well.
pub fn off_runtime<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| match scope.spawn(work).join() {
        Ok(done) => done,
        Err(panic) => std::panic::resume_unwind(panic),
    })
}

/// [`off_runtime`] for a caller that must not block: `work` runs on a thread of its own and the
/// answer is awaited. It needs no runtime, so it is safe under any executor. A thread that
/// panics is a keyring that did not answer.
async fn on_thread<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("vault".to_owned())
        .spawn(move || {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the caller may have stopped waiting; the work is done either way"
            )]
            let _ = send.send(work());
        });
    match spawned {
        Ok(_) => receive.await.unwrap_or(Err(Error::Unavailable(None))),
        Err(e) => Err(Error::Unavailable(Some(Box::new(e)))),
    }
}

#[cfg(test)]
mod tests;
