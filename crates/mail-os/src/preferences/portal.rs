//! The desktop portal's `org.freedesktop.appearance` settings.

use super::{Contrast, Motion, Preferences, Scheme};
use ashpd::desktop::settings::{
    APPEARANCE_NAMESPACE, COLOR_SCHEME_KEY, CONTRAST_KEY, REDUCED_MOTION_KEY, Settings,
};
use ashpd::zvariant::OwnedValue;
use futures_util::StreamExt as _;
use std::time::Duration;

/// The longest the portal is waited for. One that is stuck says nothing.
const PATIENCE: Duration = Duration::from_secs(5);

pub(super) async fn follow(mut told: impl FnMut(Preferences)) {
    let Some(portal) = in_time(Settings::new()).await else {
        return;
    };
    // Heard before it is asked, so a change in between is not lost.
    let Some(changes) = in_time(portal.receive_setting_changed()).await else {
        return;
    };
    let Some(all) = in_time(portal.read_all(&[APPEARANCE_NAMESPACE])).await else {
        return;
    };
    let now = all.get(APPEARANCE_NAMESPACE).into_iter().flatten();
    let mut preferences = now.fold(Preferences::default(), |so_far, (key, value)| {
        with(so_far, key, value)
    });
    told(preferences);
    let mut changes = std::pin::pin!(changes);
    while let Some(change) = changes.next().await {
        if change.namespace() == APPEARANCE_NAMESPACE {
            preferences = with(preferences, change.key(), change.value());
            told(preferences);
        }
    }
}

/// What `asked` answers, or `None` when the portal refuses or does not answer in time.
async fn in_time<T>(asked: impl Future<Output = Result<T, ashpd::Error>>) -> Option<T> {
    match tokio::time::timeout(PATIENCE, asked).await {
        Ok(Ok(answer)) => Some(answer),
        Ok(Err(why)) => {
            log::debug!("the desktop says nothing of its look: {why}");
            None
        }
        Err(_) => {
            log::debug!("the desktop did not say its look in time");
            None
        }
    }
}

/// `preferences` with `key` as the portal gave it. A key that is no look of a window's, and a
/// value that is not a number, change nothing; a number the portal's specification does not name
/// is no preference.
fn with(preferences: Preferences, key: &str, value: &OwnedValue) -> Preferences {
    let Ok(said) = value.downcast_ref::<u32>() else {
        return preferences;
    };
    match key {
        COLOR_SCHEME_KEY => Preferences {
            // 2 asks for light, which is also what no preference is.
            scheme: match said {
                1 => Scheme::Dark,
                _ => Scheme::Light,
            },
            ..preferences
        },
        REDUCED_MOTION_KEY => Preferences {
            motion: match said {
                1 => Motion::Reduced,
                _ => Motion::Full,
            },
            ..preferences
        },
        CONTRAST_KEY => Preferences {
            contrast: match said {
                1 => Contrast::High,
                _ => Contrast::Normal,
            },
            ..preferences
        },
        _ => preferences,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_key_is_read_as_the_portals_specification_numbers_it() {
        let none = Preferences::default();
        let dark = Preferences {
            scheme: Scheme::Dark,
            ..none
        };
        let cases = [
            (none, COLOR_SCHEME_KEY, 1_u32, dark),
            (dark, COLOR_SCHEME_KEY, 0, none),
            (dark, COLOR_SCHEME_KEY, 2, none),
            (dark, COLOR_SCHEME_KEY, 99, none),
            (
                dark,
                REDUCED_MOTION_KEY,
                1,
                Preferences {
                    motion: Motion::Reduced,
                    ..dark
                },
            ),
            (dark, REDUCED_MOTION_KEY, 0, dark),
            (
                none,
                CONTRAST_KEY,
                1,
                Preferences {
                    contrast: Contrast::High,
                    ..none
                },
            ),
            (none, CONTRAST_KEY, 0, none),
            (dark, "accent-color", 1, dark),
        ];
        for (before, key, said, after) in cases {
            assert_eq!(
                with(before, key, &OwnedValue::from(said)),
                after,
                "{key} {said}"
            );
        }
        // Not a number: as if it had not been said.
        assert_eq!(with(dark, COLOR_SCHEME_KEY, &OwnedValue::from(true)), dark);
    }
}
