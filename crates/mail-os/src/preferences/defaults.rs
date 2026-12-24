//! The person's defaults on macOS. Dark is the global domain's `AppleInterfaceStyle`, which the
//! system sets to `Dark` while the Mac is dark (Auto included) and removes while it is light. Less
//! motion and more contrast are `com.apple.universalaccess`'s `reduceMotion` and
//! `increaseContrast`.
//!
//! The system announces a change only as a distributed notification, which arrives on a run loop.
//! This has none, so it looks again every [`EVERY`]: three lookups in `cfprefsd`'s cache.

use super::{Contrast, Motion, Preferences, Scheme};
use objc2_core_foundation::{
    CFBoolean, CFNumber, CFPreferencesAppSynchronize, CFPreferencesCopyAppValue, CFString,
};
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(1);

/// The global domain: `kCFPreferencesAnyApplication`, whose value is its own name. The constant is
/// an extern static, which would need `unsafe` to read.
const GLOBAL: &str = "kCFPreferencesAnyApplication";
const ACCESSIBILITY: &str = "com.apple.universalaccess";

pub(super) async fn follow(mut told: impl FnMut(Preferences)) {
    let mut last = None;
    loop {
        let now = read();
        if last != Some(now) {
            told(now);
            last = Some(now);
        }
        tokio::time::sleep(EVERY).await;
    }
}

fn read() -> Preferences {
    let global = CFString::from_static_str(GLOBAL);
    let accessibility = CFString::from_static_str(ACCESSIBILITY);
    // What another process wrote since the last look is read afresh.
    CFPreferencesAppSynchronize(&global);
    CFPreferencesAppSynchronize(&accessibility);
    let style = CFPreferencesCopyAppValue(&CFString::from_str("AppleInterfaceStyle"), &global)
        .and_then(|value| value.downcast_ref::<CFString>().map(ToString::to_string));
    preferences(
        style.as_deref(),
        is_on("reduceMotion", &accessibility),
        is_on("increaseContrast", &accessibility),
    )
}

/// A switch in `domain`: a boolean, or a number that is not zero. Missing is off.
fn is_on(key: &str, domain: &CFString) -> bool {
    let Some(value) = CFPreferencesCopyAppValue(&CFString::from_str(key), domain) else {
        return false;
    };
    match value.downcast_ref::<CFBoolean>() {
        Some(switch) => switch.as_bool(),
        None => value
            .downcast_ref::<CFNumber>()
            .and_then(CFNumber::as_i64)
            .is_some_and(|number| number != 0),
    }
}

fn preferences(style: Option<&str>, less_motion: bool, more_contrast: bool) -> Preferences {
    Preferences {
        scheme: match style {
            Some(style) if style.eq_ignore_ascii_case("dark") => Scheme::Dark,
            _ => Scheme::Light,
        },
        motion: match less_motion {
            true => Motion::Reduced,
            false => Motion::Full,
        },
        contrast: match more_contrast {
            true => Contrast::High,
            false => Contrast::Normal,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_style_and_the_switches_are_read_as_the_system_writes_them() {
        let none = Preferences::default();
        assert_eq!(preferences(None, false, false), none);
        assert_eq!(preferences(Some("Graphite"), false, false), none);
        assert_eq!(preferences(Some("Dark"), false, false).scheme, Scheme::Dark);
        assert_eq!(preferences(None, true, false).motion, Motion::Reduced);
        assert_eq!(preferences(None, false, true).contrast, Contrast::High);
    }
}
