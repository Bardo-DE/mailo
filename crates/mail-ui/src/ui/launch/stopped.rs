//! The window that says why mailo cannot start: no store, no client, no settings. One button,
//! Quit.

use crate::ui::style::{STYLE, css};
use dioxus::prelude::*;
use mail_ui_kit::frame::Frame;
use mail_ui_kit::space;
use mail_ui_model::copy;
use ui_blitz::{AppConfig, AppId};
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;

/// Why mailo cannot start, as the program words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopped {
    pub title: &'static str,
    /// What is wrong and what to do.
    pub message: &'static str,
    /// The file or the reason, on lines of its own.
    pub detail: Option<String>,
}

/// Open a window that says `stopped`. Returns when it is closed, or at once when it could not
/// open.
pub fn run_stopped(stopped: Stopped) -> Result<(), ui_blitz::LaunchError> {
    let config = AppConfig::new(
        super::native::TITLE,
        ui_blitz::WindowSize::new(560, 360).with_least(480, 320),
    )
    .with_app_id(AppId(mail_domain::app::BUNDLE_ID.to_owned()))
    .with_context(stopped);
    ui_blitz::launch(StoppedRoot, config)
}

#[component]
fn StoppedRoot() -> Element {
    // There is nothing stored to wear: the first-run look.
    let spaces = use_signal(|| space::first_run(&[]));
    let stopped = use_context::<Stopped>();
    let quit = move |()| {
        if let Some(app) = try_consume_context::<ui_blitz::AppHandle>() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the window is already closing if the quit is refused"
            )]
            let _ = app.quit();
        }
    };
    rsx! {
        Frame { spaces,
            style { {*STYLE} }
            Alert {
                title: stopped.title.to_owned(),
                message: Some(TextLine::from(stopped.message.to_owned())),
                style: AlertStyle::Warning,
                buttons: vec![
                    AlertButton::new(copy::controls::QUIT, AlertRole::Cancel, EventHandler::new(quit)),
                ],
                if let Some(detail) = stopped.detail {
                    div { class: css::damaged_files,
                        div { class: css::damaged_why, "{detail}" }
                    }
                }
            }
        }
    }
}
