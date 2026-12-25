//! The Profiles as the window's parts read them: the list, kept in step with what any window of
//! this process changes, and the seam that opens another Profile's window.

use dioxus::prelude::*;
use mail_core::client::profile::{Listed, ProfileId, Profiles};
use mail_ui_model::copy;
use std::sync::Arc;

/// What opens a Profile's window, or brings it forward.
pub type Opens = dyn Fn(&ProfileId) -> std::io::Result<()> + Send + Sync;

/// Opening another Profile's window, handed to the launched window as a root context. A window
/// without one, as a test's is unless it lends a recorder, starts nothing.
#[derive(Clone)]
pub struct OpenProfile(pub Arc<Opens>);

impl std::fmt::Debug for OpenProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OpenProfile")
    }
}

fn read(held: Option<&Profiles>) -> Vec<Listed> {
    let Some(held) = held else {
        return Vec::new();
    };
    held.list().unwrap_or_else(|why| {
        log::warn!("the profiles could not be read: {why}");
        Vec::new()
    })
}

/// Every Profile, the default first; empty in a window handed no [`Profiles`].
pub fn use_profiles() -> Signal<Vec<Listed>> {
    let held = use_hook(try_consume_context::<Profiles>);
    let mut listed = use_signal({
        let held = held.clone();
        move || read(held.as_ref())
    });
    use_future(move || {
        let held = held.clone();
        async move {
            let Some(held) = held else { return };
            let mut heard = held.heard();
            while heard.changed().await.is_ok() {
                listed.set(read(Some(&held)));
            }
        }
    });
    listed
}

/// The name of the Profile the window is of, where there are several to tell apart.
pub fn named_apart(listed: &[Listed]) -> Option<String> {
    if listed.len() < 2 {
        return None;
    }
    listed
        .iter()
        .find(|one| one.current)
        .map(|one| copy::status::profile_name(one.profile.name()))
}
