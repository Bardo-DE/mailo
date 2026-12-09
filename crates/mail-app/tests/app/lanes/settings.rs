//! The Settings window beside the lane's main window: the same store, the same file dialog and
//! save directory, and the same `Configured`, so what it changes the main window hears.

use ui_blitz::{PrintOutcome, RootContexts};
use ui_harness::{Clock, Harness, HarnessConfig, Viewport};
use ui_host_hooks::FocusFallback;

use super::hands::{click, until};

/// The size the Settings window opens at.
const VIEW: Viewport = Viewport {
    width: 780,
    height: 720,
    scale_percent: 100,
};

/// The Settings window over `contexts`, on `page` (a sidebar entry's name).
pub fn open_at(contexts: RootContexts, page: &str) -> Harness {
    let printer = mail_ui::reader::print::Printer::with_dialog(|_, _| Ok(PrintOutcome::Cancelled));
    let config = HarnessConfig::new(VIEW)
        .with_focus_fallback(FocusFallback::Ancestor)
        .with_net(ui_blitz::NetPolicy::Local)
        .with_clock(Clock::Virtual)
        .with_contexts(contexts.with(printer));
    let mut harness = Harness::new(mail_ui::ui::native::settings_root, config);
    let entry = format!(".ds-sidebar [*|aria-label=\"{page}\"]");
    until(&mut harness, "Settings draws its sidebar", |h| {
        h.count(&entry) == 1
    });
    click(&mut harness, &entry);
    let shown = format!(".settings-page[*|data-page=\"{page}\"]");
    let what = format!("Settings shows {page}");
    until(&mut harness, &what, |h| h.count(&shown) == 1);
    harness
}
