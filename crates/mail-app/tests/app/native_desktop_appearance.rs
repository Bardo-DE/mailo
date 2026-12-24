//! mailo follows the one desktop appearance, live: the launched window's root over a scratch
//! `bardo/appearance.toml`, changed while the window runs, as Settings or the control centre changes
//! it. The window is the real one (`mail_ui::ui::native::live_root`, with its watch on the
//! settings directory); the store it watches is a `TempDir` standing in for `$XDG_CONFIG_HOME`
//! and the desktop's preferences are fixed, so nothing here reads or watches the real
//! `~/.config`, and nothing reaches the session bus.

use crate::settle::settle_until;
use appearance_settings::AppearanceFile;
use mail_core::Store as MailStore;
use mail_ui::ui::native::DesktopSettings;
use settings_store_fs::{ConfigRoot, Store};
use settings_types::AppName;
use std::sync::Arc;
use ui_blitz::NetPolicy;
use ui_components::prelude::*;
use ui_harness::{Clock, Harness, HarnessConfig, Viewport};
use ui_settings::SystemSettingsSource;

const VIEW: Viewport = Viewport {
    width: 1200,
    height: 800,
    scale_percent: 100,
};

fn desktop(root: &std::path::Path) -> Store {
    Store::new(ConfigRoot::Scratch(root.to_path_buf()), AppName::BARDO)
}

fn saved(store: &Store, theme: Theme, accent: Accent, motion: Motion) {
    let mut file = AppearanceFile::default();
    file.appearance.theme = theme;
    file.appearance.accent = accent;
    file.appearance.motion_level = motion;
    store.save(&file).unwrap_or_else(|e| panic!("{e}"));
}

/// The window's `div.ds` root tag, which stamps the resolved theme, accent and motion.
fn stamps(harness: &Harness) -> (String, String, String) {
    let html = harness.html();
    let attr = |name: &str| {
        let key = format!("{name}=\"");
        html.split(&key)
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap_or_default()
            .to_owned()
    };
    (attr("data-theme"), attr("data-accent"), attr("data-motion"))
}

#[test]
fn a_change_to_the_desktops_appearance_restyles_the_running_window() {
    crate::lane(async move {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap_or_else(|e| panic!("{e}"));
        let mail = MailStore::open(&data.join("mail.db"))
            .await
            .unwrap_or_else(|e| panic!("{e}"));

        let store = desktop(&config);
        saved(&store, Theme::Light, Accent::Blue, Motion::Standard);

        let contexts = mail_ui::ui::native::contexts(
            mail_core::client::Client::open(
                Arc::new(mail),
                mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
            ),
            mail_ui_kit::view::Appearance::default(),
            None,
            None,
            mail_ui_model::ask::Open::raise(),
        )
        .with(DesktopSettings {
            root: ConfigRoot::Scratch(config.clone()),
            prefs: SystemSettingsSource::Fixed(SystemSettings::default()),
        });
        let config = HarnessConfig::new(VIEW)
            .with_net(NetPolicy::Local)
            .with_clock(Clock::Virtual)
            .with_contexts(contexts);
        let mut harness = Harness::new(mail_ui::ui::native::live_root, config);

        settle_until(&mut harness, |h| stamps(h).0 == "light");
        assert_eq!(
            stamps(&harness),
            (
                "light".into(),
                Accent::Blue.slug().into(),
                "standard".into()
            ),
            "the file's look, on the first frame it can be read"
        );

        // The dark-mode switch: another program saves the one file.
        saved(&store, Theme::Dark, Accent::Blue, Motion::Standard);
        settle_until(&mut harness, |h| stamps(h).0 == "dark");

        // The accent and motion follow the same way, with the theme kept.
        saved(&store, Theme::Dark, Accent::Green, Motion::Reduced);
        settle_until(&mut harness, |h| stamps(h).1 == Accent::Green.slug());
        assert_eq!(
            stamps(&harness),
            ("dark".into(), Accent::Green.slug().into(), "reduced".into())
        );
    });
}
