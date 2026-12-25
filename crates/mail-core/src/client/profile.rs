//! The Profiles, as a front-end that only has the client reaches them: which there are, which one
//! it is over, and making, naming and removing them. The rules are [`crate::profile`]'s.
//!
//! None of it is over the client's store. [`Profiles::leaving`] and [`Profiles::remove`] open the
//! other Profile's database and wait on the keyring, so they are run on the client's runtime
//! ([`super::Client::on_runtime`]); the rest reads or writes `profiles.json` alone.

pub use crate::profile::ProfileError;
pub use crate::profile::remove::{Leaving, LocalMail, Stage};
pub use mail_logic::profile::{Profile, ProfileId};

use crate::client::CallError;
use crate::error::CoreError;
use crate::profile::Registry;
use crate::profile::remove;
use mail_logic::profile::Roots;
use std::sync::Arc;
use tokio::sync::watch;

/// Why something about a Profile was not done.
#[derive(Debug, thiserror::Error)]
pub enum Failed {
    /// A rule about Profiles refused it: the front-end words it.
    #[error(transparent)]
    Refused(ProfileError),
    /// Anything else, in its own words.
    #[error(transparent)]
    Other(CallError),
}

impl From<CoreError> for Failed {
    fn from(error: CoreError) -> Self {
        match error {
            CoreError::Profile(why) => Failed::Refused(why),
            other => Failed::Other(other.into()),
        }
    }
}

/// One Profile, as it is listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub profile: Profile,
    /// The one these [`Profiles`] were made over.
    pub current: bool,
    /// Its removal began and has not finished.
    pub removing: bool,
}

/// The Profiles under one set of directories, seen from the one a run is over. Clones share word
/// of what they change ([`Profiles::heard`]).
#[derive(Debug, Clone)]
pub struct Profiles {
    roots: Roots,
    current: ProfileId,
    changed: Arc<watch::Sender<()>>,
}

impl Profiles {
    pub fn new(roots: Roots, current: ProfileId) -> Self {
        Self {
            roots,
            current,
            changed: Arc::new(watch::channel(()).0),
        }
    }

    /// The Profile the run is over.
    pub fn current(&self) -> &ProfileId {
        &self.current
    }

    /// Every Profile, the default first.
    pub fn list(&self) -> Result<Vec<Listed>, Failed> {
        let registry = Registry::load(&self.roots.data)?;
        Ok(registry
            .profiles()
            .iter()
            .map(|profile| Listed {
                profile: profile.clone(),
                current: *profile.id() == self.current,
                removing: registry.is_removing(profile.id()),
            })
            .collect())
    }

    /// Hears each change made through these or a clone of them.
    pub fn heard(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    /// Add a Profile called `name` ([`Registry::add`]).
    pub fn add(&self, name: &str) -> Result<Profile, Failed> {
        let made = Registry::add(&self.roots.data, name)?;
        self.changed.send_replace(());
        Ok(made)
    }

    /// Call the Profile `id` `name` ([`Registry::rename`]).
    pub fn rename(&self, id: &ProfileId, name: &str) -> Result<(), Failed> {
        Registry::rename(&self.roots.data, id, name)?;
        self.changed.send_replace(());
        Ok(())
    }

    /// What removing the Profile `id` would delete, or why it may not be ([`remove::leaving`]).
    pub async fn leaving(&self, id: &ProfileId) -> Result<Leaving, Failed> {
        Ok(remove::leaving(&self.roots, id, &self.current).await?)
    }

    /// Remove the Profile `id` ([`remove::remove`]).
    pub async fn remove(&self, id: &ProfileId) -> Result<(), Failed> {
        let registry = Registry::load(&self.roots.data)?;
        let target = registry
            .get(id)
            .ok_or_else(|| Failed::Refused(ProfileError::Unknown(id.to_string())))?;
        let secrets = crate::Vault::new(target.signing_service());
        let removed = remove::remove(&self.roots, id, &self.current, &secrets).await;
        // Told either way: a removal that stopped half way changed what is listed.
        self.changed.send_replace(());
        removed?;
        Ok(())
    }
}
