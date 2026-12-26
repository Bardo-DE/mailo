//! What the per-switch files said before `settings.toml`: read once, to start the new file from
//! them, and never written.
//!
//! `notify.json`, `spelling.json`, `bimi.json` and `server-search.json` held one switch each. Each
//! is read leniently: a missing or damaged file is that switch's default.

use super::{BrandLogos, MailSettings, NewMail, ServerSearch, Spelling};
use mail_core::client::config::read_json;
use serde::Deserialize;
use std::path::Path;

/// `spelling.json`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Spelt {
    spelling: Spelling,
}

/// The settings the old files in `dir` held.
pub(super) fn read(dir: &Path) -> MailSettings {
    let mut settings = MailSettings::default();
    settings.notifications.new_mail = NewMail::from(mail_core::client::notify::load(dir));
    settings.compose.spelling = read_json::<Spelt>(dir, "spelling.json").spelling;
    settings.reading.brand_logos = BrandLogos::from(mail_core::client::bimi::load(dir));
    settings.search.server_automatically =
        ServerSearch::from(mail_core::client::server_search::load(dir));
    settings
}
