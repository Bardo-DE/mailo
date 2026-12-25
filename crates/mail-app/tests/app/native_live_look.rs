//! The window follows its look, live: the launched window's root over a scratch `settings.toml`,
//! changed while the window runs, as another window or a text editor changes it. The window is the
//! real one (`mail_ui::ui::native::live_root`, with its watch on the settings directory); its
//! directories are a `TempDir` and what the system prefers is fixed, so nothing here reads or
//! watches the real `~/.config`, and nothing reaches the session bus.

use crate::drive::Drive;
use crate::native::{ms, thread};
use crate::settle::settle_until;
use crate::store::acct_account;
use mail_core::Store as MailStore;
use mail_core::{Arrival, absorb};
use mail_domain::{MailboxRef, RemoteRef, SyncCursor};
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::look::System;
use mail_ui_model::settings::{Accent, Reduce, SettingsFile, Theme, change};
use std::sync::Arc;
use ui_blitz::NetPolicy;
use ui_components::prelude::{SystemSettings, Word};
use ui_harness::{Clock, Harness, HarnessConfig, Input, Viewport};

const VIEW: Viewport = Viewport {
    width: 1200,
    height: 800,
    scale_percent: 100,
};

fn saved(file: &SettingsFile, theme: Theme, accent: Accent, motion: Reduce) {
    change(file, |settings| {
        settings.appearance.theme = theme;
        settings.appearance.accent = accent;
        settings.appearance.reduce_motion = motion;
    })
    .unwrap_or_else(|e| panic!("{e}"));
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
fn a_change_to_the_look_restyles_the_running_window() {
    crate::lane(async move {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let dirs = WindowDirs {
            config: dir.path().join("config"),
            state: dir.path().join("state"),
        };
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap_or_else(|e| panic!("{e}"));
        let mail = MailStore::open(&data.join("mail.db"))
            .await
            .unwrap_or_else(|e| panic!("{e}"));

        let store = SettingsFile::in_dir(&dirs.config);
        saved(&store, Theme::Light, Accent::Blue, Reduce::Off);

        let contexts = mail_ui::ui::native::contexts(
            mail_core::client::Client::open(
                Arc::new(mail),
                mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
            ),
            mail_ui_kit::view::Appearance::default(),
            None,
            Some(dirs),
            mail_ui_model::ask::Open::raise(),
        )
        .with(System::Fixed(SystemSettings::default()));
        let config = HarnessConfig::new(VIEW)
            .with_net(NetPolicy::Local)
            .with_clock(Clock::Virtual)
            .with_contexts(contexts);
        std::fs::write(dir.path().join("config/style.css"), ".mine { color: red }")
            .unwrap_or_else(|e| panic!("{e}"));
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

        // The person's own sheet is drawn, and follows its file too.
        settle_until(&mut harness, |h| h.html().contains(".mine { color: red }"));
        std::fs::write(dir.path().join("config/style.css"), ".mine { color: teal }")
            .unwrap_or_else(|e| panic!("{e}"));
        settle_until(&mut harness, |h| h.html().contains(".mine { color: teal }"));

        // The dark-mode switch: another program saves the one file.
        saved(&store, Theme::Dark, Accent::Blue, Reduce::Off);
        settle_until(&mut harness, |h| stamps(h).0 == "dark");

        // The accent and motion follow the same way, with the theme kept.
        saved(&store, Theme::Dark, Accent::Green, Reduce::On);
        settle_until(&mut harness, |h| stamps(h).1 == Accent::Green.slug());
        assert_eq!(
            stamps(&harness),
            ("dark".into(), Accent::Green.slug().into(), "reduced".into())
        );
    });
}

/// A store in `dir` with one long formatted message.
async fn one_long_message(dir: &std::path::Path) -> Arc<MailStore> {
    let store = MailStore::open(&dir.join("mail.db"))
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    let now = jiff::Timestamp::now();
    let date = jiff::fmt::rfc2822::to_string(&now.to_zoned(jiff::tz::TimeZone::UTC))
        .unwrap_or_else(|e| panic!("{e}"));
    let lines = "<p>A line of the letter.</p>".repeat(80);
    let raw = format!(
        "From: ada@example.test\r\nTo: me@example.test\r\nSubject: Long\r\nDate: {date}\r\n\
         Message-ID: <long@example.test>\r\nContent-Type: text/html\r\n\r\n\
         <table bgcolor=\"#ffffff\"><tr><td>{lines}<p id=\"far\">Far down</p>{lines}</td></tr></table>\r\n"
    );
    absorb(
        &store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: "long".to_owned(),
            },
            raw: raw.into_bytes(),
        }],
        false,
        now,
    )
    .await
    .unwrap_or_else(|e| panic!("{e}"));
    Arc::new(store)
}

const FRAME: &str = "article.frame iframe.html";

fn tone(harness: &Harness) -> Option<String> {
    harness.frame(FRAME)?.attr("html", "data-mailo-tone")
}

fn far_down(harness: &Harness) -> Option<f32> {
    Some(harness.frame(FRAME)?.centre("#far")?.y.0)
}

/// The window's theme changes under an open message: its page changes tone where it is, the same
/// frame document at the same scroll.
#[test]
fn a_message_changes_tone_with_the_window_and_keeps_its_place() {
    crate::lane(async move {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let dirs = WindowDirs {
            config: dir.path().join("config"),
            state: dir.path().join("state"),
        };
        let data = dir.path().join("data");
        std::fs::create_dir_all(&data).unwrap_or_else(|e| panic!("{e}"));
        let mail = one_long_message(&data).await;
        let store = SettingsFile::in_dir(&dirs.config);
        saved(&store, Theme::Light, Accent::Blue, Reduce::Off);

        let contexts = mail_ui::ui::native::contexts(
            mail_core::client::Client::open(
                mail,
                mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
            ),
            mail_ui_kit::view::Appearance::default(),
            None,
            Some(dirs),
            mail_ui_model::ask::Open::raise(),
        )
        .with(System::Fixed(SystemSettings::default()));
        let config = HarnessConfig::new(VIEW)
            .with_net(NetPolicy::Local)
            .with_clock(Clock::Virtual)
            .with_contexts(contexts);
        let mut harness = Harness::new(mail_ui::ui::native::live_root, config);

        settle_until(&mut harness, |h| h.count(".list .ds-thread") > 0);
        let row = harness
            .centre(&format!("{} .ds-thread-sub", thread(1)))
            .unwrap_or_else(|| panic!("no row:\n{}", harness.html()));
        harness.click(row);
        settle_until(&mut harness, |h| far_down(h).is_some());
        assert_eq!(tone(&harness).as_deref(), Some("light"));

        let top = far_down(&harness).unwrap_or_else(|| panic!("laid out"));
        let over = harness
            .centre(FRAME)
            .unwrap_or_else(|| panic!("no frame:\n{}", harness.html()));
        harness.send(Input::detents(over, 0.0, -3.0));
        harness.advance(ms(1000));
        let scrolled = far_down(&harness).unwrap_or_else(|| panic!("laid out"));
        assert!(scrolled < top, "not scrolled: {top} then {scrolled}");
        let frame = harness.frame(FRAME).map(|frame| frame.id());

        saved(&store, Theme::Dark, Accent::Blue, Reduce::Off);
        settle_until(&mut harness, |h| tone(h).as_deref() == Some("dark"));
        harness.advance(ms(300));
        assert_eq!(far_down(&harness), Some(scrolled), "the place is kept");
        assert_eq!(
            harness.frame(FRAME).map(|frame| frame.id()),
            frame,
            "the same document"
        );
    });
}
