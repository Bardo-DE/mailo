//! `mailo mcp`: the person's mail for their own assistant ([`mail_mcp`]), over stdin and stdout.
//! Nothing else may be printed on stdout while it runs.

use mail_core::Mail;
use mail_domain::DraftId;
use mail_logic::compose::Writing;
use mail_ui_model::ask::{Ask as _, Draft};
use mail_ui_model::settings::{SettingsFile, load};
use std::path::Path;

/// How the person writes, read from their settings each time it is asked.
#[derive(Debug)]
struct Person {
    settings: Option<SettingsFile>,
}

impl mail_mcp::Host for Person {
    fn writing(&self) -> Writing {
        let settings = self.settings.as_ref().map(load);
        settings.unwrap_or_default().compose.writing() // no settings are the defaults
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
