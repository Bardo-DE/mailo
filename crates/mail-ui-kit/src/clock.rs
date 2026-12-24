//! The wall clock the window measures reminders against.
//!
//! A root context rather than `Timestamp::now()` where it is read, so a test can hand the window a
//! clock that follows the UI kit's virtual one and see a reminder come due without waiting a day. The
//! launched window has none and reads the system's.
//!
//! And the clock the person reads, twelve hours or twenty-four, which every time of day the
//! window writes follows: `region.hours`, from the settings every window's root already follows.

use dioxus::prelude::*;
use jiff::Timestamp;
use mail_logic::when::HourCycle;
use mail_ui_model::settings::MailSettings;
use std::sync::{Arc, OnceLock};

/// Now, as the window's reminders read it.
#[derive(Clone)]
pub struct WallClock(Arc<dyn Fn() -> Timestamp + Send + Sync>);

impl std::fmt::Debug for WallClock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WallClock(..)")
    }
}

impl WallClock {
    /// A clock that reads `now` each time it is asked.
    pub fn new(now: impl Fn() -> Timestamp + Send + Sync + 'static) -> Self {
        WallClock(Arc::new(now))
    }

    pub fn now(&self) -> Timestamp {
        (self.0)()
    }
}

/// Now, from the window's [`WallClock`] when it has one, else the system's.
pub fn now() -> Timestamp {
    try_consume_context::<WallClock>().map_or_else(Timestamp::now, |clock| clock.now())
}

/// The locale a launched window settles an Automatic clock by. A window without one, a test's,
/// never asks the machine's, and an Automatic clock there is twenty-four hours.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TimeLocale(pub &'static str);

/// How the person keeps the hours of the day: `region.hours`, Automatic
/// settled by the session's locale. Read in a component it subscribes it, so the window redraws
/// its times when the setting changes.
pub fn hours() -> HourCycle {
    let set = try_consume_context::<Signal<MailSettings>>()
        .map(|settings| settings.read().region.hours)
        .unwrap_or_default();
    let locale = try_consume_context::<TimeLocale>().map_or("C", |TimeLocale(name)| name);
    hour_cycle_from(set.resolve(locale))
}

/// The locale name the session writes times in: `LC_ALL`, then `LC_TIME`, then `LANG`, the first
/// set and not empty, else `C` (`settings_types::time_locale`). Read from the process once; a
/// session does not change its locale under a running program.
pub fn time_locale() -> &'static str {
    static LOCALE: OnceLock<String> = OnceLock::new();
    LOCALE.get_or_init(|| {
        let get = |name: &str| std::env::var(name).ok();
        let (all, time, lang) = (get("LC_ALL"), get("LC_TIME"), get("LANG"));
        settings_types::time_locale(all.as_deref(), time.as_deref(), lang.as_deref()).to_owned()
    })
}

/// The settled clock as `mail-logic`'s.
pub fn hour_cycle_from(hours: settings_types::ResolvedHours) -> HourCycle {
    match hours {
        settings_types::ResolvedHours::H12 => HourCycle::H12,
        settings_types::ResolvedHours::H24 => HourCycle::H23,
    }
}
