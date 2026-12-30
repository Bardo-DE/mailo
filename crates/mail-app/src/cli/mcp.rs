//! `mailo mcp`: the person's mail for their own assistant ([`mail_mcp`]), over stdin and stdout,
//! as their settings allow. Nothing else may be printed on stdout while it runs.

use mail_core::Mail;
use mail_domain::DraftId;
use mail_logic::compose::Writing;
use mail_ui_model::ask::{Ask as _, Draft};
use mail_ui_model::settings::{Assisted, MailSettings, SettingsFile, load};
use std::path::Path;

/// The person's say, read from their settings each time it is asked.
#[derive(Debug)]
struct Person {
    settings: Option<SettingsFile>,
}

impl Person {
    /// What the settings say now. A file that cannot be read allows nothing, as none does.
    fn chosen(&self) -> MailSettings {
        self.settings.as_ref().map(load).unwrap_or_default() // no settings are the defaults
    }
}

impl mail_mcp::Host for Person {
    fn allowed(&self, mut addresses: Vec<String>) -> Vec<String> {
        let assistants = self.chosen().assistants;
        addresses.retain(|address| assistants.of(address) == Assisted::Open);
        addresses
    }

    fn writing(&self) -> Writing {
        self.chosen().compose.writing()
    }

    async fn open(&self, draft: DraftId) -> Result<(), String> {
        let ask = Draft(draft);
        let profile = mail_os::process::profile();
        if mail_os::handoff::deliver(profile.id(), &ask.uri(), None).await {
            return Ok(());
        }
        mail_os::profile_window::open_on(profile.id(), &ask.args()).map_err(|why| why.to_string())
    }
}

/// Serve until the assistant hangs up.
pub(super) async fn serve(mail: Mail, config: Option<&Path>) -> Result<(), String> {
    let person = Person {
        settings: config.map(SettingsFile::in_dir),
    };
    mail_mcp::serve(mail, person, tokio::io::stdin(), tokio::io::stdout())
        .await
        .map_err(|why| why.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_mcp::Host as _;

    /// Nobody is allowed anything until the person says so, a choice counts at once, and a
    /// settings file that cannot be read allows nothing.
    #[test]
    fn what_is_allowed_is_what_the_settings_say_now() {
        let dir = tempfile::tempdir().unwrap();
        let settings = SettingsFile::in_dir(dir.path());
        let path = settings.path().to_owned();
        let person = Person {
            settings: Some(settings),
        };
        let allowed = || {
            person.allowed(vec![
                "me@example.test".to_owned(),
                "b@example.test".to_owned(),
            ])
        };
        assert_eq!(allowed(), Vec::<String>::new());
        std::fs::write(&path, "[assistants]\naccounts = [\"Me@example.test\"]\n").unwrap();
        assert_eq!(allowed(), ["me@example.test"]);
        std::fs::write(&path, "[assistants\naccounts = [\"me@example.test\"]\n").unwrap();
        assert_eq!(allowed(), Vec::<String>::new());
    }
}
