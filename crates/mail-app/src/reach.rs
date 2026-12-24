//! The handle every command and the window work through: the process's ([`mail_os::process::mail`])
//! with the person's settings that decide what is done with new mail. Made in one place, so mail is
//! treated the same whoever fetched it.

use mail_core::client::junk::Policy;
use mail_core::{Mail, Store};
use mail_ui_model::settings::{SettingsFile, junk_policy};
use std::path::Path;
use std::sync::Arc;

/// The handle over `store`, with what `config`'s settings say now.
pub fn mail(store: &Arc<Store>, config: Option<&Path>) -> Mail {
    mail_os::process::mail(store, config).with_junk(junk(config))
}

/// What is done with mail judged junk, as `config`'s settings say now.
pub fn junk(config: Option<&Path>) -> Policy {
    junk_policy(config.map(SettingsFile::in_dir).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::client::junk::Filtering;

    #[tokio::test]
    async fn a_command_filters_junk_as_the_settings_say_and_by_default_does() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&dir.path().join("mail.db")).await.unwrap());
        assert_eq!(mail(&store, None).junk().filtering, Filtering::On);
        assert_eq!(
            mail(&store, Some(dir.path())).junk().filtering,
            Filtering::On
        );
        std::fs::write(
            dir.path().join("settings.toml"),
            "[junk]\nfilter = \"off\"\n",
        )
        .unwrap();
        assert_eq!(
            mail(&store, Some(dir.path())).junk().filtering,
            Filtering::Off
        );
    }
}
