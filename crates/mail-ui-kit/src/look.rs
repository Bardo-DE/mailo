//! What a window draws by: the person's own settings (`appearance.*`), and what the system prefers.
//!
//! The settings are [`crate::prefs`]'s, followed as `settings.toml` changes. The system's
//! preferences (dark or light, less motion, more contrast) are `mundy`'s, followed as the system
//! changes them: the desktop portal on Linux, AppKit on macOS, the Windows settings. Only a
//! launched window follows either; one without them, a test's, draws the first run's look.

use dioxus::prelude::*;
use futures_util::StreamExt as _;
use mail_ui_model::settings::{self, AppearanceSettings, CustomStyles, Reduce, SettingsFile};
use mail_ui_model::watched;
use mundy::{ColorScheme, Interest, Preferences, ReducedMotion};
use std::path::{Path, PathBuf};
use std::time::Duration;
use ui_components::prelude::{
    Accent, Appearance, Motion, Scheme, SystemSettings, Theme, Transparency,
};
use ui_components::style::appearance::system::Contrast;
use ui_components::style::kit::{StyleHomes, Styles, UserStyle};

/// Where a launched window hears what the system prefers. A root context; a window without one
/// follows the system.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum System {
    #[default]
    Followed,
    /// These, whatever the system says: a test's.
    Fixed(SystemSettings),
}

/// The longest a window's first frame waits to hear the system: a desktop portal that is still
/// starting answers late, and is followed from when it does.
const PATIENCE: Duration = Duration::from_millis(250);

fn asked() -> Interest {
    Interest::ColorScheme | Interest::ReducedMotion | Interest::Contrast
}

/// Follow what the system prefers, and provide it to everything under the caller.
pub(crate) fn use_system() {
    let source = use_hook(|| try_consume_context::<System>().unwrap_or_default());
    let heard = use_signal(|| match source {
        // Read before the first frame, which it dresses.
        System::Followed => Preferences::once_blocking(asked(), PATIENCE)
            .map(system_settings)
            .unwrap_or_default(), // The system has not said yet.
        System::Fixed(fixed) => fixed,
    });
    use_context_provider(|| ReadSignal::new(heard));
    use_future(move || async move {
        if source == System::Followed {
            follow(heard).await;
        }
    });
}

/// Set `heard` to what the system prefers, and again each time that changes. On macOS the stream
/// must be made on the main thread, which is where a window's futures are polled.
async fn follow(mut heard: Signal<SystemSettings>) {
    let mut said = Preferences::stream(asked());
    while let Some(preferences) = said.next().await {
        let next = system_settings(preferences);
        if *heard.peek() != next {
            heard.set(next);
        }
    }
}

/// What the system prefers, as the window last heard: nothing in a window that does not follow it.
pub fn system() -> SystemSettings {
    try_consume_context::<ReadSignal<SystemSettings>>()
        .map(|heard| heard())
        .unwrap_or_default()
}

fn system_settings(said: Preferences) -> SystemSettings {
    SystemSettings::default()
        .with_scheme(match said.color_scheme {
            ColorScheme::Dark => Scheme::Dark,
            ColorScheme::Light | ColorScheme::NoPreference => Scheme::Light,
        })
        .with_reduced_motion(said.reduced_motion == ReducedMotion::Reduce)
        .with_contrast(match said.contrast {
            mundy::Contrast::More => Contrast::High,
            mundy::Contrast::NoPreference | mundy::Contrast::Less | mundy::Contrast::Custom => {
                Contrast::Normal
            }
        })
}

/// The accent as the UI kit names it.
pub fn accent(accent: settings::Accent) -> Accent {
    match accent {
        settings::Accent::Blue => Accent::Blue,
        settings::Accent::Purple => Accent::Purple,
        settings::Accent::Pink => Accent::Pink,
        settings::Accent::Red => Accent::Red,
        settings::Accent::Orange => Accent::Orange,
        settings::Accent::Yellow => Accent::Yellow,
        settings::Accent::Green => Accent::Green,
        settings::Accent::Graphite => Accent::Graphite,
    }
}

/// The person's settings as the UI kit takes them.
pub fn appearance(settings: &AppearanceSettings) -> Appearance {
    Appearance {
        theme: match settings.theme {
            settings::Theme::System => Theme::System,
            settings::Theme::Light => Theme::Light,
            settings::Theme::Dark => Theme::Dark,
        },
        accent: accent(settings.accent),
        motion: match settings.reduce_motion {
            Reduce::Off => Motion::Standard,
            Reduce::On => Motion::Reduced,
        },
        transparency: match settings.reduce_transparency {
            Reduce::Off => Transparency::System,
            Reduce::On => Transparency::Reduced,
        },
    }
}

/// Whether the person's own stylesheet is drawn.
pub fn draws_styles(settings: &AppearanceSettings) -> bool {
    settings.custom_styles == CustomStyles::On
}

/// Follow the person's own `style.css`, beside `settings.toml`, and provide it to everything under
/// the caller. It may name files in its own folder.
pub fn use_styles() {
    let file = use_hook(crate::prefs::window_file);
    let mut styles = use_signal(|| Styles {
        // Read before the first frame, which it dresses.
        app: file
            .as_ref()
            .and_then(|file| style_at(&style_path(file)))
            .unwrap_or_default(),
        homes: StyleHomes {
            app: file.as_ref().map(|file| file.dir().to_path_buf()),
            ..StyleHomes::default()
        },
        ..Styles::default()
    });
    use_context_provider(|| ReadSignal::new(styles));
    use_future(move || {
        let file = file.clone();
        async move {
            let Some(file) = file else { return };
            let path = style_path(&file);
            let followed =
                watched::watch(&path.clone(), UserStyle::default(), move || style_at(&path));
            let mut followed = match followed {
                Ok(followed) => followed,
                Err(why) => return log::warn!("a change to style.css is not followed: {why}"),
            };
            let mut now = Some(followed.current());
            while let Some(style) = now {
                if styles.peek().app != style {
                    styles.write().app = style;
                }
                now = followed.changed().await;
            }
        }
    });
}

fn style_path(file: &SettingsFile) -> PathBuf {
    file.dir().join("style.css")
}

/// The stylesheet at `path`: an empty one when there is none, `None` when it cannot be read.
fn style_at(path: &Path) -> Option<UserStyle> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(UserStyle(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(UserStyle::default()),
        Err(e) => {
            log::warn!("{}: {e}; the style stays as it was", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ui_components::words::Word;

    /// What the system says in `mundy`'s words, in the kit's: only "more" contrast is more, and
    /// one that says nothing has the first run's look.
    #[test]
    fn what_the_system_prefers_is_the_kits_look() {
        assert_eq!(
            system_settings(Preferences::default()),
            SystemSettings::default()
        );
        let mut said = Preferences::default();
        said.color_scheme = ColorScheme::Dark;
        said.reduced_motion = ReducedMotion::Reduce;
        said.contrast = mundy::Contrast::More;
        assert_eq!(
            system_settings(said),
            SystemSettings::default()
                .with_scheme(Scheme::Dark)
                .with_reduced_motion(true)
                .with_contrast(Contrast::High)
        );
        for other in [mundy::Contrast::Less, mundy::Contrast::Custom] {
            said.contrast = other;
            let look = system_settings(said);
            assert_eq!(look, look.with_contrast(Contrast::Normal), "{other:?}");
        }
    }

    /// The words mailo stores are the kit's own, so a look brought over keeps its meaning.
    #[test]
    fn every_stored_word_is_the_kits_of_the_same_name() {
        fn slugs<T: Word>() -> Vec<&'static str> {
            T::ALL.iter().map(|word| word.slug()).collect()
        }
        assert_eq!(slugs::<settings::Accent>(), slugs::<Accent>());
        assert_eq!(slugs::<settings::Theme>(), slugs::<Theme>());
        for accent in <settings::Accent as Word>::ALL {
            let look = appearance(&AppearanceSettings {
                accent: *accent,
                ..AppearanceSettings::default()
            });
            assert_eq!(look.accent.slug(), Word::slug(*accent));
        }
    }

    #[test]
    fn less_motion_and_transparency_reach_the_kit() {
        let look = appearance(&AppearanceSettings::default());
        assert_eq!(look, Appearance::default());
        let look = appearance(&AppearanceSettings {
            reduce_motion: Reduce::On,
            reduce_transparency: Reduce::On,
            ..AppearanceSettings::default()
        });
        assert_eq!(
            (look.motion, look.transparency),
            (Motion::Reduced, Transparency::Reduced)
        );
    }
}
