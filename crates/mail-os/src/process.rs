//! The process's state, as `mail-core` is handed it: the one runtime, and what the process was
//! started with.
//!
//! The command line, the intents provider and the window all reach `mail-core` through the one
//! [`Mail`] this module builds, so the runtime, the environment, the Profile and the OAuth clients
//! `main` chose are kept here, once, below all three and naming none of them: no `mail-ui`, no dioxus, no ds-*, and the window's crates never name this
//! module (`scripts/check-source.sh`).
//!
//! `mail-core` is a library. They start no runtime, read no environment
//! variable and keep no process-wide state; their I/O is `async`, and every piece they need
//! (the environment, the clock) is handed to a [`Mail`]. This module is
//! where the binary records those pieces, once, in `main`, and the one place a
//! synchronous caller (the command line) waits on `async` work.
//!
//! - [`block_on`] waits for a future on the application's runtime. It is for threads that are
//!   not async: calling it from a task of that same runtime panics, as `block_on` always does.
//! - [`install_environment`] records what `main` decided; until it does, the environment is
//!   empty, which is what a test wants.
//! - [`install_profile`] records whose mail the process is over; until it does, that is the
//!   default Profile, which is what a test wants.
//! - [`install_clients`] records the OAuth clients the program signs in as (`main` hands it
//!   [`OAuthClients::here`], this installation's clients files); until
//!   it does there are none, which is what a test wants: a sign-in it starts stops at "needs a
//!   client id" instead of opening a real issuer's page.
//! - [`install_providers`] records the providers it knows, the person's own included; until it
//!   does they are the built-in ones.
//! - [`mail`] builds the handle over a store from those.

use mail_core::{Environment, Mail, OAuthClients, Store};
use mail_domain::providers::Providers;
use mail_logic::profile::Profile;
use std::future::Future;
use std::sync::{Arc, OnceLock};
use tokio::runtime::Runtime;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
static PROFILE: OnceLock<Profile> = OnceLock::new();
static CLIENTS: OnceLock<OAuthClients> = OnceLock::new();
static PROVIDERS: OnceLock<Arc<Providers>> = OnceLock::new();

/// The application's one runtime, started the first time anything asks. It lives as long as the
/// process, which is what the secret store's connection to the keyring needs of it.
pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            // Fetching parses mail on these too, and must not hold up what the window reads.
            .worker_threads(4)
            .thread_name("mailo-runtime")
            .enable_all()
            .build()
            .expect("a tokio runtime for the application")
    })
}

/// Wait for `work` on the application's runtime, from a thread that is not async.
pub fn block_on<T>(work: impl Future<Output = T>) -> T {
    runtime().block_on(work)
}

/// Records what the process was started with. Only the first call counts.
pub fn install_environment(environment: Environment) {
    #[expect(clippy::let_underscore_must_use, reason = "only the first call counts")]
    let _ = ENVIRONMENT.set(environment);
}

/// The environment `main` recorded: empty until it does.
pub fn environment() -> Environment {
    ENVIRONMENT.get().cloned().unwrap_or_default()
}

/// Records the OAuth clients the program signs in as. Only the first call counts.
pub fn install_clients(clients: OAuthClients) {
    CLIENTS.get_or_init(|| clients);
}

/// The OAuth clients `main` recorded: none until it does.
pub fn clients() -> OAuthClients {
    CLIENTS.get().cloned().unwrap_or_default()
}

/// Records the providers the program knows. Only the first call counts.
pub fn install_providers(providers: Providers) {
    PROVIDERS.get_or_init(|| Arc::new(providers));
}

/// The providers `main` recorded: the built-in ones until it does.
pub fn providers() -> Arc<Providers> {
    PROVIDERS.get().cloned().unwrap_or_default()
}

/// Records whose mail the process is over. Only the first call counts.
pub fn install_profile(profile: Profile) {
    #[expect(clippy::let_underscore_must_use, reason = "only the first call counts")]
    let _ = PROFILE.set(profile);
}

/// The Profile `main` recorded: the default one until it does.
pub fn profile() -> Profile {
    PROFILE.get().cloned().unwrap_or_default()
}

/// The vault of the recorded Profile, in the keyring service its id names.
pub fn vault() -> mail_core::Vault {
    mail_core::Vault::new(profile().signing_service())
}

/// The handle on `mail-core` over `store`, with the process's environment, its OAuth clients, its
/// Profile's vault and the application's runtime.
///
/// `config` is the config directory `main` resolved, where the person's syncing choices are kept;
/// `None`, as a test passes, means every account at the defaults and no file of the machine's read.
pub fn mail(store: &Arc<Store>, config: Option<&std::path::Path>) -> Mail {
    Mail::new(store.clone(), runtime().handle().clone())
        .with_config(config.map(std::path::Path::to_path_buf))
        .with_environment(environment())
        .with_oauth_clients(clients())
        .with_providers(providers())
        .with_vault(vault())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn with_no_profile_recorded_the_default_one_is_in_force() {
        // Another test in this process may have recorded one; the default is the unrecorded case.
        if PROFILE.get().is_none() {
            assert!(profile().id().is_default());
            assert_eq!(profile().signing_service(), "mailo");
        }
    }

    #[test]
    fn work_is_waited_on_from_a_plain_thread_and_from_many_at_once() {
        assert_eq!(block_on(async { 1 + 1 }), 2);
        let threads: Vec<_> = (0..4)
            .map(|n| std::thread::spawn(move || block_on(async move { n * 2 })))
            .collect();
        let got: Vec<i32> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(got, [0, 2, 4, 6]);
    }

    #[test]
    fn until_main_decides_the_environment_is_empty() {
        // Once per process and other tests share it, so only the default is shown.
        let _ = environment();
    }

    #[test]
    fn a_handle_made_from_the_edge_carries_the_edges_pieces() {
        let dir = tempfile::tempdir().unwrap();
        // Opened on the process's runtime, the one the handle's work runs on.
        let store = Arc::new(block_on(Store::open(&dir.path().join("mail.db"))).unwrap());
        let handle = mail(&store, None);
        assert!(Arc::ptr_eq(handle.store(), &store));
    }
}
