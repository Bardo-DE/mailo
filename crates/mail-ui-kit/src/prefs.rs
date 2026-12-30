//! The window's half of `mail_ui_model::settings`: `mailo/settings.toml` in one signal, which everything
//! that follows a setting reads, and the one way the window changes it.
//!
//! The launched window loads it and watches the file (`launch::ShellRoot`), so a change made by
//! another program reaches the open window. A window drawn without that (a test)
//! loads it from the config directory it was handed, or keeps the defaults in memory when it was
//! handed none.

use crate::appearance::WindowDirs;
use dioxus::prelude::*;
use mail_ui_model::settings::{self, MailSettings, SettingsFile};

/// Where the window's settings are written: `None` keeps them in memory only.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Kept(pub Option<SettingsFile>);

/// The settings file in the window's config directory.
pub fn file_in(dirs: &WindowDirs) -> SettingsFile {
    SettingsFile::in_dir(&dirs.config)
}

/// Provide the settings to everything under the caller: the launched window's, when its root
/// already provided them, else loaded from `dirs`.
pub fn use_prefs(dirs: Option<&WindowDirs>) -> Signal<MailSettings> {
    let given = try_consume_context::<Signal<MailSettings>>();
    let file = try_consume_context::<Kept>().unwrap_or_else(|| Kept(dirs.map(file_in)));
    let loaded = use_hook({
        let file = file.clone();
        move || {
            given.unwrap_or_else(|| {
                Signal::new(file.0.as_ref().map(settings::load).unwrap_or_default())
            })
        }
    });
    use_context_provider(|| file);
    use_context_provider(|| loaded)
}

/// The file a window keeps its settings in: its config directory's, the same `settings.toml`
/// the command line and `watch` read over its Profile. `None` in a window handed no directory.
pub(crate) fn window_file() -> Option<SettingsFile> {
    try_consume_context::<WindowDirs>().as_ref().map(file_in)
}

/// What every window's root does first: load the settings, provide them, and follow
/// `settings.toml` as it changes, so a change made in another window, another program
/// or `mailo notify` reaches it. And follow what the system prefers of the look, which is drawn
/// over them. A window with nowhere to keep them holds the defaults.
pub fn use_window_settings() {
    let file = use_hook(window_file);
    let mut values = use_signal({
        let file = file.clone();
        move || file.as_ref().map(settings::load).unwrap_or_default()
    });
    use_context_provider({
        let file = file.clone();
        move || Kept(file)
    });
    use_context_provider(|| values);
    crate::look::use_system();
    use_context_provider(|| crate::clock::TimeLocale(crate::clock::time_locale()));
    // The window's images are fetched the way `privacy.*` says, and follow it as it changes.
    // The relay's key comes from the keyring, not the settings file, and is read again when the
    // file says it changed (`privacy.relay_key_changed`). Off the thread that draws: a keyring
    // answers when it likes.
    // `None` until the keyring has answered, then the key or its absence.
    let mut relay_key = use_signal(|| None::<Option<String>>);
    let _reading = use_resource(move || {
        let _changed = values.read().privacy.relay_key_changed;
        async move {
            let Some(client) = crate::live::try_client() else {
                return;
            };
            let read =
                mail_core::client::survive("reading the relay key", client.net().relay_key())
                    .await
                    .and_then(Result::ok)
                    .flatten();
            relay_key.set(Some(read));
        }
    });
    // Why images cannot be fetched the way `privacy.*` says, if they cannot: what the Privacy page
    // and the reader tell the person ([`route_problem`]). Not a missing key before the keyring
    // has answered.
    let problem = use_memo(move || {
        let answered: Option<Option<String>> = relay_key();
        let known = answered.is_some();
        values
            .read()
            .privacy
            .route(answered.as_ref().and_then(|key| key.as_deref()))
            .err()
            .filter(|problem| known || *problem != mail_ui_model::settings::RouteProblem::RelayKey)
    });
    use_context_provider(|| problem);
    // A `settings.toml` whose privacy settings cannot be read is the defaults, which would fetch
    // straight whatever was chosen: then nothing is fetched (`settings::privacy_in_doubt`).
    let watched = file.clone();
    use_effect(move || {
        let privacy = values.read().privacy.clone();
        let answered: Option<Option<String>> = relay_key();
        let doubt = watched.as_ref().is_some_and(settings::privacy_in_doubt);
        crate::original::follow_privacy(
            (!doubt).then_some(&privacy),
            answered.as_ref().and_then(|key| key.as_deref()),
        );
    });
    use_future(move || {
        let file = file.clone();
        async move {
            let Some(file) = file else { return };
            let mut watch = match file.watch() {
                Ok(watch) => watch,
                Err(why) => {
                    return log::warn!("a change to settings.toml is not followed: {why}");
                }
            };
            let mut now = Some(watch.current());
            while let Some(held) = now {
                if *values.peek() != held {
                    values.set(held);
                }
                now = watch.changed().await;
            }
        }
    });
}

/// Why images cannot be fetched the way `privacy.*` says, if they cannot: the relay's or the
/// proxy's address is not one to use, or the relay has no key. `None` while they can, and where
/// no window provided it.
pub fn route_problem() -> Option<settings::RouteProblem> {
    try_consume_context::<Memo<Option<settings::RouteProblem>>>().and_then(|problem| problem())
}

/// The settings in force, as a signal to read in a render or a resource: the window root's.
/// A component drawn under no window root (a unit test's lone component) reads them from its
/// config directory once, so it never shows defaults over what the file says.
pub fn use_settings() -> Signal<MailSettings> {
    use_hook(|| {
        try_consume_context::<Signal<MailSettings>>().unwrap_or_else(|| {
            Signal::new(
                window_file()
                    .as_ref()
                    .map(settings::load)
                    .unwrap_or_default(),
            )
        })
    })
}

/// The settings in force, or the defaults where nothing provided them.
pub fn current() -> MailSettings {
    try_consume_context::<Signal<MailSettings>>()
        .map(|values| values.read().clone())
        .unwrap_or_default()
}

/// Read `settings.toml` again into the window's settings, when another window said it wrote it
/// (`configured::Configured`). Unchanged settings are left alone, so nothing that reads them runs
/// again.
pub fn reread() {
    let (Some(mut values), Some(Kept(Some(file)))) = (
        try_consume_context::<Signal<MailSettings>>(),
        try_consume_context::<Kept>(),
    ) else {
        return;
    };
    let loaded = settings::load(&file);
    if *values.peek() != loaded {
        values.set(loaded);
    }
}

/// Change the settings with `edit`: written to `settings.toml` where the window has somewhere
/// to write it, and shown at once either way. A write that fails changes nothing on screen.
pub fn change(edit: impl FnOnce(&mut MailSettings)) -> Result<(), String> {
    let Some(mut values) = try_consume_context::<Signal<MailSettings>>() else {
        return Err(mail_ui_model::copy::errors::NO_SETTINGS_TO_CHANGE.to_owned());
    };
    let next = match try_consume_context::<Kept>().and_then(|file| file.0) {
        Some(file) => {
            let next = settings::change(&file, edit)?;
            // The other windows read it again now, rather than when their watch next settles
            // (and where a watch cannot run at all): the configuration counter, not the store's,
            // so no window's mail queries run again for a setting.
            crate::configured::told_configuration();
            next
        }
        None => {
            let mut next = values.peek().clone();
            edit(&mut next);
            next
        }
    };
    values.set(next);
    Ok(())
}

/// [`change`], for a choice the window makes itself rather than Settings: one that could not be
/// written is said in the toast.
pub fn remember(edit: impl FnOnce(&mut MailSettings)) {
    if let Err(why) = change(edit) {
        not_remembered(&why);
    }
}

/// Say that a choice could not be written.
pub fn not_remembered(why: &str) {
    crate::motion::tell(
        mail_ui_model::copy::toasts::not_remembered(why),
        crate::motion::Follow::Nothing,
    );
}

/// Which request of a series is the newest: a write that lands after a newer one was asked for
/// must not show its (older) settings over the newer.
#[derive(Debug, Default)]
pub struct Latest(std::sync::atomic::AtomicU64);

impl Latest {
    /// No request yet.
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicU64::new(0))
    }

    /// A request has come; its number.
    pub fn press(&self) -> u64 {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1
    }

    /// Whether no request has come since request number `n`.
    pub fn is_last(&self, n: u64) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst) == n
    }
}

/// The requests [`change_later`] has been given, in the order they were asked for.
static REQUESTS: Latest = Latest::new();

/// [`change`] with the file written off the drawing thread: the window's contexts are taken now,
/// the write runs on a blocking thread, and the other windows are told when it has landed. A write
/// that fails changes nothing on screen.
///
/// The settings it read back are shown only if no newer request has been asked for meanwhile: a
/// write that lands late holds an older value than what the window already shows (and what the
/// newer request will write), and showing it would put the old value back for a moment or for good.
pub fn change_later(
    edit: impl FnOnce(&mut MailSettings) + Send + 'static,
) -> impl std::future::Future<Output = Result<(), String>> + 'static {
    let values = try_consume_context::<Signal<MailSettings>>();
    let file = try_consume_context::<Kept>().and_then(|file| file.0);
    let mine = REQUESTS.press();
    async move {
        let Some(mut values) = values else {
            return Err(mail_ui_model::copy::errors::NO_SETTINGS_TO_CHANGE.to_owned());
        };
        let next = match file {
            Some(file) => {
                let next = tokio::task::spawn_blocking(move || settings::change(&file, edit))
                    .await
                    .map_err(|e| e.to_string())??;
                crate::configured::told_configuration();
                next
            }
            None => {
                let mut next = values.peek().clone();
                edit(&mut next);
                next
            }
        };
        if REQUESTS.is_last(mine) {
            values.set(next);
        }
        Ok(())
    }
}

/// Change one key by its schema path (`compose.spelling`) to `value`, as the Settings sheet's
/// rows hand it back. A value the settings cannot hold changes nothing.
///
/// The key is set on the settings as `change` loads them from `settings.toml`, not on the
/// window's copy, so an edit made meanwhile elsewhere (Settings, `mailo notify`) is kept.
pub fn change_key(path: &str, value: toml::Value) -> Result<(), String> {
    let mut refused = None;
    change(
        |settings| match mail_ui_model::settings::with_key(settings, path, value) {
            Ok(next) => *settings = next,
            Err(why) => refused = Some(why),
        },
    )?;
    refused.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::Latest;
    use crate::appearance::WindowDirs;
    use dioxus::prelude::*;
    use mail_ui_model::settings::{self, BrandLogos, MailSettings, NewMail, Spelling};

    /// A config directory whose `settings.toml` has brand logos on.
    fn dirs_with_logos_on() -> (tempfile::TempDir, WindowDirs) {
        let dir = tempfile::tempdir().unwrap();
        let dirs = WindowDirs {
            config: dir.path().join("config"),
            state: dir.path().join("state"),
        };
        settings::change(&settings::SettingsFile::in_dir(&dirs.config), |s| {
            s.reading.brand_logos = BrandLogos::On;
        })
        .unwrap();
        (dir, dirs)
    }

    #[component]
    fn ReadsLogos() -> Element {
        let settings = super::use_settings();
        let on = settings.read().reading.brand_logos == BrandLogos::On;
        rsx! { p { "{on}" } }
    }

    /// A component drawn under no window file (as a conversation's own window drew brand logos
    /// before it had one) reads the file, not the defaults.
    #[test]
    fn use_settings_reads_the_file_where_no_root_provided_them() {
        let (_dir, dirs) = dirs_with_logos_on();
        let mut dom = VirtualDom::new(ReadsLogos).with_root_context(dirs);
        dom.rebuild_in_place();
        assert_eq!(dioxus_ssr::render(&dom), "<p>true</p>");
    }

    #[component]
    fn ChangesSpelling() -> Element {
        let _ = super::use_prefs(try_consume_context::<WindowDirs>().as_ref());
        use_hook(|| {
            // Another program turns notifications off after this window loaded its copy.
            let dirs = consume_context::<WindowDirs>();
            settings::change(&settings::SettingsFile::in_dir(&dirs.config), |s| {
                s.notifications.new_mail = NewMail::Off;
            })
            .unwrap();
            super::change_key("compose.spelling", toml::Value::String("off".to_owned())).unwrap();
        });
        rsx! {}
    }

    /// A key set from the Settings window lands on what `settings.toml` says now, so an edit made
    /// meanwhile by another program is kept.
    #[test]
    fn change_key_keeps_an_edit_made_elsewhere_meanwhile() {
        let (_dir, dirs) = dirs_with_logos_on();
        let file = settings::SettingsFile::in_dir(&dirs.config);
        let mut dom = VirtualDom::new(ChangesSpelling).with_root_context(dirs);
        dom.rebuild_in_place();
        let stored: MailSettings = settings::load(&file);
        assert_eq!(stored.compose.spelling, Spelling::Off);
        assert_eq!(stored.notifications.new_mail, NewMail::Off);
        assert_eq!(stored.reading.brand_logos, BrandLogos::On);
    }

    /// A write that lands after a newer request was asked for is not the latest, so it does not
    /// show its older settings over the newer ones.
    #[test]
    fn a_stale_write_is_not_the_latest_request() {
        let requests = Latest::default();
        let first = requests.press();
        assert!(requests.is_last(first));
        let (second, third) = (requests.press(), requests.press());
        assert!(!requests.is_last(first) && !requests.is_last(second));
        assert!(requests.is_last(third));
    }
}
