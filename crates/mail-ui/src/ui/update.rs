//! mailo updating itself ([`mail_os::update`]): a newer release on the channel Settings names is
//! looked for a minute after the window first opens and every six hours after, downloaded and
//! checked in the background, and marked at the sidebar's foot once it is ready. It is put in place
//! as mailo quits ([`at_quit`]): at once by Restart to Update, or at whatever quit comes next.
//!
//! The looking is the process's, not a window's: one worker on the network runtime, started by
//! the first window, which outlives it. Each main window says what the worker staged, and tells
//! it the channel its settings name. A staged mailo of a channel no longer chosen is not put in
//! place, and the worker looks again on the new one.
//!
//! Only a mailo the release workflow built, run from an `.app` it can replace, looks
//! ([`Running::here`]), and over the default Profile: its window is handed that mailo
//! (`launch::native`). A test's window, and a mailo built by hand, are not.

use crate::ui::style::css;
use dioxus::prelude::*;
use mail_os::update::{Channel, Failure, Running, fetch, install, manifest};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use mail_ui_model::settings::{MailSettings, UpdateChannel};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;
use ui_components::style::icon::url::IconUrl;

/// How long after the first window opens the first look waits, so it is not in the launch's way.
const FIRST: Duration = Duration::from_secs(60);

/// How often the worker looks again.
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

/// How often a window asks what is staged, and tells the channel; and how long the worker waits
/// with nothing to look for. A change of channel ends any of the worker's waits but the first.
const GLANCE: Duration = Duration::from_secs(30);

/// A staged mailo, waiting for the quit to put it in place.
struct Pending {
    staged: PathBuf,
    build: u64,
    version: String,
    channel: Channel,
    /// Whether the quit opens it after: Restart to Update was pressed.
    relaunch: bool,
}

/// What the process's updater holds: the mailo running, where downloads go, the channel the
/// settings name, and what is staged.
struct Updater {
    running: Running,
    dir: PathBuf,
    channel: watch::Sender<Option<Channel>>,
    pending: Option<Pending>,
}

static UPDATER: Mutex<Option<Updater>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);

fn updater() -> std::sync::MutexGuard<'static, Option<Updater>> {
    UPDATER.lock().unwrap_or_else(|e| e.into_inner())
}

fn channel_of(channel: UpdateChannel) -> Channel {
    match channel {
        UpdateChannel::Preview => Channel::Preview,
        UpdateChannel::Stable => Channel::Stable,
    }
}

/// The version staged for the channel chosen now, for the foot's mark.
#[derive(Clone, Copy)]
pub(super) struct Ready(Signal<Option<String>>);

/// Start the process's updater once, and keep this window's mark and channel in step with it.
pub(super) fn use_updates() {
    let settings = use_hook(try_consume_context::<Signal<MailSettings>>);
    let running = use_signal(try_consume_context::<Running>);
    let mut ready = use_context_provider(|| Ready(Signal::new(None))).0;
    use_future(move || async move {
        let Some(running) = running() else {
            return;
        };
        if !STARTED.swap(true, Ordering::SeqCst) {
            start(running);
        }
        loop {
            let chosen = channel_of(
                settings
                    .map(|settings| settings.peek().updates.channel)
                    .unwrap_or_default(),
            );
            let staged = updater().as_mut().and_then(|updater| {
                choose(&updater.channel, chosen);
                updater
                    .pending
                    .as_ref()
                    .filter(|pending| pending.channel == chosen)
                    .map(|pending| pending.version.clone())
            });
            if *ready.peek() != staged {
                ready.set(staged);
            }
            tokio::time::sleep(GLANCE).await;
        }
    });
}

/// The worker, on the network runtime, updating `running`.
fn start(running: Running) {
    let Some(dir) = mail_core::client::config::cache_dir().map(|dir| dir.join("update")) else {
        return;
    };
    *updater() = Some(Updater {
        running,
        dir,
        channel: watch::Sender::new(None),
        pending: None,
    });
    mail_ui_kit::live::client().net().runtime().spawn(work());
}

/// Tell the worker the channel the settings name; it is woken only when that changes.
fn choose(channel: &watch::Sender<Option<Channel>>, chosen: Channel) {
    channel.send_if_modified(|was| was.replace(chosen) != Some(chosen));
}

/// Wait `at_most`, or until the channel changes from the one `chosen` last gave.
async fn wait(chosen: &mut watch::Receiver<Option<Channel>>, at_most: Duration) {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "waited out or woken, the worker reads the channel again; a sender gone is an updater taken at quit, which it sees next"
    )]
    let _ = tokio::time::timeout(at_most, chosen.changed()).await;
}

/// Look, download and stage on the channel the windows name, until something is staged for it;
/// look again when the channel changes.
async fn work() {
    let Some(mut chosen) = updater()
        .as_ref()
        .map(|updater| updater.channel.subscribe())
    else {
        return;
    };
    tokio::time::sleep(FIRST).await;
    loop {
        let channel = *chosen.borrow_and_update();
        let (build, dir, staged_for) = {
            let guard = updater();
            let Some(updater) = guard.as_ref() else {
                return;
            };
            (
                updater.running.build,
                updater.dir.clone(),
                updater.pending.as_ref().map(|pending| pending.channel),
            )
        };
        let Some(channel) = channel.filter(|&channel| staged_for != Some(channel)) else {
            wait(&mut chosen, GLANCE).await;
            continue;
        };
        match staged(build, channel, &dir).await {
            Ok(Some(pending)) => {
                log::info!(
                    "mailo {} is staged at {}",
                    pending.version,
                    pending.staged.display()
                );
                // What another channel staged goes once this takes its place.
                let kept = pending.build;
                if let Some(updater) = updater().as_mut() {
                    updater.pending = Some(pending);
                }
                install::tidy(&dir, Some(kept));
                continue;
            }
            Ok(None) => {}
            Err(why) => log::warn!("looking for a newer mailo: {why}"),
        }
        wait(&mut chosen, EVERY).await;
    }
}

/// The newest release on `channel`, when it is above `build`: downloaded into `dir`, unpacked
/// and checked.
async fn staged(build: u64, channel: Channel, dir: &Path) -> Result<Option<Pending>, Failure> {
    let http = mail_core::client::update::client().map_err(|e| Failure::Network(e.to_string()))?;
    let key = manifest::release_key();
    let Some(offer) = fetch::look(&http, &fetch::Source::github(), channel, build, &key).await?
    else {
        return Ok(None);
    };
    let zip = fetch::download(&http, &offer, dir).await?;
    let new = offer.manifest.build;
    let into = dir.to_path_buf();
    let app = tokio::task::spawn_blocking(move || install::stage(&zip, &into, new))
        .await
        .map_err(|e| Failure::Unpack(e.to_string()))??;
    Ok(Some(Pending {
        staged: app,
        build: new,
        version: offer.manifest.version,
        channel,
        relaunch: false,
    }))
}

/// Put a staged mailo in place, as this process ends, when it is of the channel chosen, and open
/// it when Restart to Update asked for that. A swap that fails leaves the running mailo, and the
/// restart opens it again; one that succeeds leaves nothing downloaded behind.
pub(super) fn at_quit() {
    let Some(updater) = updater().take() else {
        return;
    };
    let Some(pending) = updater.pending else {
        return;
    };
    if updater
        .channel
        .borrow()
        .is_some_and(|chosen| chosen != pending.channel)
    {
        return;
    }
    match install::swap(&pending.staged, &updater.running.bundle) {
        Ok(()) => install::tidy(&updater.dir, None),
        Err(why) => log::warn!("putting the new mailo in place: {why}"),
    }
    if pending.relaunch
        && let Err(why) = install::relaunch(&updater.running.bundle)
    {
        log::warn!("opening mailo again: {why}");
    }
}

/// Whether the quit that puts a staged mailo in place opens it again.
fn set_relaunch(relaunch: bool) {
    if let Some(pending) = updater()
        .as_mut()
        .and_then(|updater| updater.pending.as_mut())
    {
        pending.relaunch = relaunch;
    }
}

/// An arrow up in a circle, drawn as the UI kit draws its glyphs: a newer mailo to go up to.
const ARROW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 16V8M8.5 11.5L12 8l3.5 3.5"/></svg>"#;

/// The mark's arrow, in the ink of the marks beside it.
fn arrow() -> IconSource {
    IconSource::Symbolic(ExternalIcon {
        url: IconUrl::svg(ARROW),
        size: IconSize::Base,
    })
}

/// The foot's mark while a newer mailo is ready, beside Sync's: its tip says what a press does and
/// names the version. A press quits, unless mail still to send or a window with unsaved work is
/// asked about first, and the quit puts the newer mailo in place and opens it.
#[component]
pub(super) fn UpdateMark() -> Element {
    let Some(Ready(ready)) = try_use_context::<Ready>() else {
        return rsx! {};
    };
    let Some(version) = ready() else {
        return rsx! {};
    };
    let name = copy::tooltips::restart_to_update(&version);
    rsx! {
        span { class: css::update_mark,
            // The foot's right click is the Space's menu; here it is nobody's.
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                event.stop_propagation();
            },
            Button {
                bezel: Bezel::Toolbar,
                image: ImagePosition::Only,
                label: name.clone(),
                icon: Some(arrow()),
                title: Some(name),
                onclick: on_primary(restart),
            }
        }
    }
}

/// Quit, for the newer mailo to be put in place and opened.
fn restart() {
    set_relaunch(true);
    if let Some(ending) = try_consume_context::<mail_ui_kit::ending::Ending>() {
        // A later plain quit must not open mailo again.
        ending.quit_requested_or(|| set_relaunch(false));
    }
}

#[cfg(test)]
mod tests {
    use super::{Channel, EVERY, Ready, UpdateMark, choose, wait};
    use dioxus::prelude::*;
    use tokio::sync::watch;
    use tokio::time::Instant;

    #[tokio::test(start_paused = true)]
    async fn a_change_of_channel_ends_the_wait_and_the_same_channel_does_not() {
        let channel = watch::Sender::new(None);
        choose(&channel, Channel::Preview);
        let mut chosen = channel.subscribe();

        let from = Instant::now();
        choose(&channel, Channel::Preview);
        wait(&mut chosen, EVERY).await;
        assert!(from.elapsed() >= EVERY, "the same channel wakes nothing");

        let from = Instant::now();
        choose(&channel, Channel::Stable);
        wait(&mut chosen, EVERY).await;
        assert!(from.elapsed() < EVERY, "another channel wakes the worker");
    }

    #[component]
    fn Foot(staged: Option<String>) -> Element {
        use_context_provider(|| Ready(Signal::new(staged)));
        rsx! {
            UpdateMark {}
        }
    }

    #[test]
    fn the_mark_is_there_only_while_a_newer_mailo_is_ready_and_names_it() {
        let drawn = |staged: Option<&str>| {
            let staged = staged.map(ToOwned::to_owned);
            let mut dom = VirtualDom::new_with_props(Foot, FootProps { staged });
            dom.rebuild_in_place();
            dioxus_ssr::render(&dom)
        };
        assert!(!drawn(None).contains("<button"), "{}", drawn(None));
        let ready = drawn(Some("0.2.0"));
        assert!(
            ready.contains(&mail_ui_model::copy::tooltips::restart_to_update("0.2.0")),
            "{ready}"
        );
    }
}
