use mail_app::startup::{self, Failure};
use mail_core::Store;
use std::sync::{Arc, Mutex, PoisonError};

/// The last lines of the log, cleaned, for Report a Problem. In memory alone: no file is written.
static RECENT: Mutex<mail_logic::report::Recent> = Mutex::new(mail_logic::report::Recent::new());

/// The lines [`RECENT`] holds now.
fn recent_log() -> Vec<String> {
    // A push that panicked left whole lines behind it, so a poisoned list is still the list.
    RECENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .lines()
}

/// The one logger. What the libraries warn of (`log::warn!`) goes to stderr as a line, the way
/// they printed it before they logged: no level, no target, the text is the whole message. Which
/// records it writes is [`mail_app::edge::logged`]'s, and which it keeps for a problem report
/// [`mail_app::edge::kept`]'s.
struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        mail_app::edge::logged(metadata.level(), metadata.target())
    }

    fn log(&self, record: &log::Record<'_>) {
        if mail_app::edge::kept(record.level(), record.target()) {
            RECENT.lock().unwrap_or_else(PoisonError::into_inner).push(
                record.level().as_str(),
                record.target(),
                &record.args().to_string(),
            );
        }
        if self.enabled(record.metadata()) {
            eprintln!("{}", record.args());
        }
    }

    fn flush(&self) {}
}

fn main() {
    // Already set means a harness got there first; its logger stands.
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Prints what was wrong, or the help or the version that was asked for, and ends.
    let mail_app::cli::Cli {
        profile,
        write_schema,
        command,
    } = mail_app::cli::read(&args).unwrap_or_else(|said| said.exit());
    // The schema needs nothing but somewhere to write it: no store, no config directory.
    if let Some(dir) = write_schema {
        match mail_ui_model::settings::write_schema(&dir) {
            Ok(said) => print!("{said}"),
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        return;
    }
    // What the process was started with, read here and nowhere in the libraries: they are handed
    // it (`mail_app::edge`).
    let mut environment = mail_core::Environment::from_lookup(|name| std::env::var_os(name));
    if let Ok(exe) = std::env::current_exe() {
        environment.program = mail_core::Program::of_executable(&exe);
    }
    // The mail providers it knows, with any the person's own file adds. That file and the OAuth
    // clients' describe this installation, so every Profile reads the same ones.
    if let Some(config) = mail_core::config::config_dir() {
        mail_os::process::install_providers(mail_core::config::providers(&config));
    }
    // And the OAuth clients it signs in as, from this installation's file and that one. Chosen
    // here and handed down, so no library and no test reads them for itself.
    let clients = mail_core::OAuthClients::here(&mail_os::process::providers());
    mail_os::process::install_clients(clients);

    // No command opens the window, and `open` opens it on what follows; anything else is the CLI.
    // One binary because they are one application over one store, and a separate CLI would drift
    // from what the UI does.
    // What the window is asked, which a second `mailo` would hand the window of its Profile that
    // is running, once the Profile is known (below). The window makes the draft a `mailto:` link
    // asks for once it is open.
    let words: Option<Vec<String>> = match &command {
        None => Some(Vec::new()),
        Some(mail_app::cli::Command::Open { what }) => Some(
            std::iter::once("open".to_owned())
                .chain(what.iter().cloned())
                .collect(),
        ),
        Some(_) => None,
    };
    let start = match words.and_then(|words| mail_ui_model::ask::parse_args(&words)) {
        Some(Ok(ask)) => Some(mail_ui_model::ask::Open { ask, token: None }),
        Some(Err(message)) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
        None => None,
    };
    let command = if start.is_some() { None } else { command };

    // Discovery waits on the network between the questions it puts to a person, so the waiting
    // is handed to it from here.
    let network = mail_app::cli::exec::Network {
        lookup: |address| mail_os::process::block_on(mail_app::cli::discover::lookup(address)),
        find_jmap: |domain| {
            mail_os::process::block_on(mail_core::discover::find_jmap(domain))
                .map_err(mail_app::cli::remedy::error)
        },
    };
    let command = match mail_app::cli::exec::prepare(command, network) {
        Ok(mail_app::cli::exec::Prepared::Finished) => return,
        Ok(mail_app::cli::exec::Prepared::Run(command)) => command,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    };

    // Opened from an icon there is no terminal: what stops the run is also said on screen.
    let windowed = start.is_some();

    let Some(roots) = roots() else {
        stop(
            windowed,
            "cannot determine a data directory for this user (on Linux, set HOME or XDG_DATA_HOME)",
            &Failure::NoFolder,
            1,
        );
    };
    // Every folder mailo keeps is its owner's alone, a folder an earlier version made included.
    // One that cannot be narrowed is said, and the run goes on: the mail is still the person's.
    make_private(places_kept(&roots));
    // Whose mail this run is over: the default Profile's, which is the store as it was before
    // Profiles, unless `--profile` names another. A registry that cannot be read stops the run,
    // since going on over the default would hide the others. Held to the end of the run, which
    // is what keeps another from removing the Profile.
    let (chosen, _in_use) =
        match mail_core::profile::enter(&roots.data, profile.as_deref().unwrap_or("default")) {
            Ok(entered) => entered,
            Err(e) => stop(
                windowed,
                &mail_app::cli::remedy::told(&e),
                &startup::of_profiles(&e, &roots.data),
                2,
            ),
        };
    // Every setting and every file the window keeps is the chosen Profile's own.
    let config = chosen.config_dir(&roots);
    let settings = mail_ui_model::settings::SettingsFile::in_dir(&config);
    environment.hours = mail_app::edge::hour_cycle(Some(&settings));
    mail_os::process::install_environment(environment);
    // The Profiles themselves are no one Profile's mail: done before any store is opened.
    if let Some(mail_app::cli::Command::Profile { verb }) = &command {
        let work = verb
            .as_ref()
            .unwrap_or(&mail_app::cli::profile::ProfileCommand::List);
        let done =
            mail_os::process::block_on(mail_app::cli::profile::run(work, &roots, chosen.id()));
        match done {
            Ok(said) => print!("{said}"),
            Err(message) => {
                eprintln!("{message}");
                std::process::exit(1);
            }
        }
        return;
    }
    let state = chosen.state_dir(&roots);
    let dirs = Paths {
        db: chosen.db(&roots),
        blobs: chosen.blobs(&roots),
    };
    // A second `mailo` hands what it was asked to its Profile's window that is running and ends,
    // with the click's activation token: `mailo open <thread>` (a banner's click, or the person at
    // a terminal) opens the conversation there, `mailo open --inbox <account>` (a summary's click)
    // shows that account's inbox there, `mailo mailto:…` composes there, and a bare
    // `mailo` raises it, as macOS's launcher does for the app bundle. A window of another Profile
    // is never handed to. No window running (or no bus) is the ordinary start below.
    let token = std::env::var("XDG_ACTIVATION_TOKEN").ok();
    if let Some(start) = &start
        && mail_os::process::block_on(mail_os::handoff::deliver(
            chosen.id(),
            &mail_ui_model::ask::Ask::uri(&*start.ask),
            token.as_deref(),
        ))
    {
        return;
    }
    // Another Profile's folders are made as private as the default's, which already are.
    make_private([chosen.data_dir(&roots), config.clone(), state.clone()]);
    let current = chosen.id().clone();
    mail_os::process::install_profile(chosen);
    if let Err(e) = std::fs::create_dir_all(&dirs.blobs) {
        stop(
            windowed,
            &format!("cannot create {}: {e}", dirs.blobs.display()),
            &startup::of_folder(&e, &dirs.blobs),
            1,
        );
    }

    // Opened once, on the process's runtime, before the handle over it is built.
    let store = match mail_os::process::block_on(Store::open(&dirs.db)) {
        Ok(store) => store,
        Err(e) => stop(
            windowed,
            &format!("cannot open {}: {e}", dirs.db.display()),
            &startup::of_store(&e, &dirs.db),
            1,
        ),
    };

    // OpenPGP keys kept before their dates were recorded have them read from their bytes, once.
    if let Err(e) = mail_os::process::block_on(mail_core::upkeep::date_keys(&store)) {
        eprintln!("could not read the dates of stored OpenPGP keys: {e}");
    }

    let store = std::sync::Arc::new(store);
    // The steps that wait on the network or end the process live in `mail_app::cli::exec`. No
    // command is the window.
    if let Some(command) = command {
        let done = mail_os::process::block_on(mail_app::cli::exec::execute(
            store,
            command,
            Some(config.as_path()),
        ));
        if let Err(message) = done {
            eprintln!("{message}");
            std::process::exit(1);
        }
        return;
    }
    {
        // What mailo wrote before the UI kit: read only, for Spaces made before theme and motion
        // were theirs.
        let legacy = mail_ui_kit::appearance::legacy(&config);
        let ids = mail_os::process::block_on(account_ids(&store));
        let dirs = Some(mail_ui_kit::appearance::WindowDirs { config, state });
        // The stored Spaces, or a first run over the accounts, written where the window
        // keeps them.
        let spaces = mail_ui_kit::space::boot(dirs.as_ref(), &ids, &legacy);
        let window = opening(move || {
            mail_app::window::open(
                store,
                spaces,
                dirs,
                start.unwrap_or_else(mail_ui_model::ask::Open::raise),
                mail_core::client::profile::Profiles::new(roots, current),
                Arc::new(recent_log),
            )
        });
        if let Err(why) = window {
            eprintln!("mailo: the window could not open: {why}");
            // No window of its own can say so: the system's dialog.
            say_in_dialog(&startup::words(&Failure::NoWindow(why)));
            std::process::exit(1);
        }
    }
}

/// End the run over `failure`: `line` on stderr, and, where the window was asked for, the reason on
/// screen too.
fn stop(windowed: bool, line: &str, failure: &Failure, code: i32) -> ! {
    eprintln!("{line}");
    if windowed {
        let said = startup::words(failure);
        if let Err(why) = opening(|| mail_ui::ui::run_stopped(said.clone())) {
            eprintln!("mailo: the window could not open: {why}");
            say_in_dialog(&said);
        }
    }
    std::process::exit(code)
}

/// Run `window`, which opens a window and returns when it is closed, and say why when it failed.
///
/// The toolkit panics rather than returning where it cannot start at all (no display), so an
/// unwind is caught here, at the one boundary around it, and is that same failure.
fn opening<E: std::fmt::Display>(window: impl FnOnce() -> Result<(), E>) -> Result<(), String> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(window)) {
        Ok(done) => done.map_err(|why| why.to_string()),
        Err(panic) => Err(panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            // A panic with some other payload says nothing to repeat.
            .unwrap_or("the window system stopped")
            .to_owned()),
    }
}

fn say_in_dialog(said: &mail_ui::ui::Stopped) {
    let message = match &said.detail {
        Some(detail) => format!("{}\n\n{detail}", said.message),
        None => said.message.to_owned(),
    };
    mail_ui_kit::pick::say_and_quit(said.title, &message);
}

/// Account ids in the order they were added, for the first-run Spaces.
async fn account_ids(store: &Store) -> Vec<mail_domain::AccountId> {
    match mail_core::gather::accounts(store, &mail_logic::accounts::Settings::default()).await {
        Ok(accounts) => accounts.iter().map(|account| account.id.clone()).collect(),
        Err(why) => {
            log::warn!("the accounts could not be read for the first-run Spaces: {why}");
            Vec::new()
        }
    }
}

struct Paths {
    db: std::path::PathBuf,
    blobs: std::path::PathBuf,
}

/// Make each of `dirs` its owner's alone. One that cannot be narrowed is said, and the run goes
/// on.
fn make_private(dirs: impl IntoIterator<Item = std::path::PathBuf>) {
    for dir in dirs {
        if let Err(e) = mail_core::config::make_private(&dir) {
            eprintln!("cannot make {} private: {e}", dir.display());
        }
    }
}

/// The folders mailo keeps: the data and config roots, and the state and cache folders where they
/// are elsewhere (on Linux each place is its own folder).
fn places_kept(roots: &mail_logic::profile::Roots) -> Vec<std::path::PathBuf> {
    let mut kept = vec![roots.data.clone(), roots.config.clone()];
    for path in [Some(roots.state.clone()), mail_core::config::cache_dir()]
        .into_iter()
        .flatten()
    {
        if !kept.contains(&path) {
            kept.push(path);
        }
    }
    kept
}

/// The directories Profiles' paths are under: mailo's data, config and state directories
/// (`mail_core::config`).
fn roots() -> Option<mail_logic::profile::Roots> {
    let data = mail_core::config::data_dir()?;
    Some(mail_logic::profile::Roots {
        config: mail_core::config::config_dir()?,
        // A machine with a data directory and no state directory keeps the state beside the data.
        state: mail_core::config::state_dir().unwrap_or_else(|| data.join("state")),
        data,
    })
}
