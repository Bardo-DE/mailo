//! A system that says nothing of how windows should look.

use super::Preferences;

pub(super) async fn follow(_told: impl FnMut(Preferences)) {}
