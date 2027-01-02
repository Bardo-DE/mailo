//! What each command does once `main` has chosen it: the steps around the store.
//!
//! [`run`](super::run) is tested without a network or a person at a terminal. Everything that
//! needs one of those lives here instead: [`prepare`] before the store is opened (discovery, which
//! asks a person; the body read from stdin), and [`execute`] after (sync and watch, the commands
//! that wait on the network). `main` waits for [`execute`] once, on the process's runtime. Both return what went
//! wrong rather than ending the process: `main` prints it, once, and exits with a failing status.

use super::{AccountCommand, Command, Compose, Export, PrintTo};
use mail_core::Store;
use mail_core::sync::report::{Hooks, Look};
use std::sync::Arc;
use std::time::Duration;

/// How many attached files `mailo sync` reads for search before it ends.
const ATTACHMENTS_A_SYNC: usize = 200;

/// How long a watch waits before asking for the lock again, and before starting again after it
/// ended on an error: `mailo watch --wait`'s, and the app's own watch (`mail-app`'s `background`)
/// keeps the same pace.
pub const AGAIN: Duration = Duration::from_secs(60);

/// What [`prepare`] leaves to be done.
#[derive(Debug)]
pub enum Prepared {
    /// The command was answered before any store was opened.
    Finished,
    /// Go on with this command, or with the window when there is none.
    Run(Option<Command>),
}

/// What [`prepare`] asks of the network. `main` hands it in, since waiting on the network is
/// its own to do; a test's stand-ins reach nothing.
#[derive(Debug, Clone, Copy)]
pub struct Network {
    /// The servers of an address: [`super::discover::lookup`], waited for.
    pub lookup: fn(&str) -> Result<mail_discover::Found, String>,
    /// The JMAP session of a domain: `mail_core::discover::find_jmap`, waited for.
    pub find_jmap: fn(&str) -> Result<String, String>,
}

/// The steps that come before the store is opened.
pub fn prepare(command: Option<Command>, network: Network) -> Result<Prepared, String> {
    // The script a shell completes from needs nothing at all.
    if let Some(Command::Completions { shell }) = &command {
        print!("{}", super::completions(*shell));
        return Ok(Prepared::Finished);
    }

    // Discovery needs the network and, unless `--yes` was given, a person at a terminal to say
    // yes to what it found; both are here rather than in `cli::run`, which is synchronous and
    // tested without either. Nothing is stored and nothing is sent to a found server before
    // the yes.
    if let Some(Command::Account {
        verb: Some(AccountCommand::Discover { address }),
    }) = &command
    {
        print!("{}", super::discover::show(address, network.lookup)?);
        return Ok(Prepared::Finished);
    }
    let mut command = command;
    if let Some(Command::Account {
        verb: Some(AccountCommand::Add(add)),
    }) = &mut command
    {
        super::discover::before_add(
            add,
            network.lookup,
            super::discover::Terminal::of_stdin(),
            say,
            ask,
        )?;
        // `--jmap` with no URL: the domain's well-known session, found and confirmed the same way.
        super::discover::before_add_jmap(
            add,
            network.find_jmap,
            super::discover::Terminal::of_stdin(),
            say,
            ask,
        )?;
    }

    // What a command is given on stdin is read here, once, before anything opens the database.
    match &mut command {
        Some(Command::Reply { body, .. } | Command::Compose(Compose { body, .. })) => {
            *body = stdin("the message body")?;
        }
        Some(Command::Forward { body, .. }) => *body = stdin("the covering note")?,
        Some(Command::Template { verb }) => {
            if let Some(super::command::TemplateCommand::Edit { text, .. }) = verb.as_mut() {
                *text = stdin("the template's words")?;
            }
        }
        Some(
            Command::Signature {
                verb: None,
                clear: false,
                text,
                ..
            }
            | Command::Signature {
                verb: Some(super::signature::SignatureCommand::Add { text, .. }),
                ..
            },
        ) => *text = stdin("the signature")?,
        Some(Command::Edit(super::edit::Edit {
            read_text: true,
            text,
            ..
        })) => *text = stdin("the message's text")?,
        // `print` with no `--out` goes to stdout when that is a pipe or a file, and to a new file
        // here when it is a terminal, where a page of HTML would only scroll past.
        Some(Command::Print {
            out: out @ None, ..
        }) => {
            use std::io::IsTerminal as _;
            *out = Some(if std::io::stdout().is_terminal() {
                PrintTo::Into(".".into())
            } else {
                PrintTo::Stdout
            });
        }
        _ => {}
    }
    Ok(Prepared::Run(command))
}

/// All of stdin, which is `what` the command was given there.
fn stdin(what: &str) -> Result<String, String> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
        .map_err(|e| format!("can't read {what}: {e}"))?;
    Ok(text)
}

/// Print what discovery found, before it asks about it.
fn say(text: &str) {
    use std::io::Write as _;
    print!("{text}");
    // A terminal that cannot be flushed shows the words late; the question still waits.
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a terminal that cannot be flushed shows the words late; the watch carries on"
    )]
    let _ = std::io::stdout().flush();
}

/// Ask `question` and read the answer, or `None` when stdin has ended or cannot be read.
fn ask(question: &str) -> Option<String> {
    say(question);
    let mut line = String::new();
    match std::io::stdin().read_line(&mut line) {
        Ok(0) | Err(_) => None,
        Ok(_) => Some(line),
    }
}

/// Whether `command` reads `settings.toml` or `offline.json`: a sync keeps what `offline.json`
/// says, `watch` and `notify` read the notifications, what a message starts with and what Delete
/// means are the person's choices, and adding or removing an account writes
/// `offline.json`.
fn reads_settings(command: &Command) -> bool {
    matches!(
        command,
        Command::Sync { .. }
            | Command::Trash(_)
            | Command::Reply { .. }
            | Command::Forward { .. }
            | Command::Compose(_)
            | Command::Again { .. }
            | Command::Watch { .. }
            | Command::Notify { .. }
            | Command::Mcp
            | Command::Settings { .. }
            | Command::Account {
                verb: Some(
                    AccountCommand::Add(_)
                        | AccountCommand::Remove { .. }
                        | AccountCommand::Check(_)
                )
            }
    )
}

/// Do `command`, or say what went wrong.
///
/// A command that reads a settings file that is there and cannot be used says which and why, and
/// stops: running on the defaults in its place would hide it, and a write would replace it.
pub async fn execute(
    store: Arc<Store>,
    command: Command,
    config: Option<&std::path::Path>,
) -> Result<(), String> {
    if reads_settings(&command)
        && let Some(config) = config
    {
        let found = mail_ui_model::damage::of_config(config);
        if !found.is_empty() {
            let mut said: Vec<String> = found.iter().map(ToString::to_string).collect();
            said.push("fix or move the file aside, then run the command again".to_owned());
            return Err(said.join("\n"));
        }
    }
    // Sync needs the store by Arc, so it is dispatched here rather than inside super::run, which
    // is tested without a network.
    if let Command::Sync { folder } = &command {
        // clap reads two words after `--folder` or none.
        if let Some([account, path]) = folder.as_deref() {
            print!(
                "{}",
                super::sync_folder(store, account, path, config).await?
            );
            return Ok(());
        }
        let mail = crate::reach::mail(&store, config);
        let ends = mail
            .sync()
            .run(Hooks {
                look: Look::Everything,
                ..Hooks::default()
            })
            .await
            .map_err(super::remedy::error)?;
        let accounts = mail.roster().await.map_err(super::remedy::error)?;
        print!("{}", super::sync::run_text(&accounts, &ends));
        // This process ends with the command, so what the pass brought is read for search before
        // it does, a bounded number of files at a time; the next run takes up where this stopped.
        if let Err(why) = mail_core::attachment_words::read_held(
            mail.store(),
            &Default::default(),
            ATTACHMENTS_A_SYNC,
            &Default::default(),
        )
        .await
        {
            log::warn!("the words of attached files could not be read: {why}");
        }
        // Reading headers is cheap beside a file's words, so all of them are read.
        if let Err(why) =
            mail_core::list_mail::read_held(mail.store(), usize::MAX, &Default::default()).await
        {
            log::warn!("which mail came through a list could not be read: {why}");
        }
        if let Err(why) = mail_core::reread::read_again(mail.store(), &Default::default()).await {
            log::warn!("mail an older reading got wrong could not be read again: {why}");
        }
        return super::sync::run_outcome(&ends);
    }
    // Saving an attachment may have to download it first — a large IMAP message's attachments
    // stay on the server until asked for — and that needs the store by `Arc`, like sync.
    if let Command::Save {
        message,
        index,
        dir,
    } = &command
    {
        let mail = crate::reach::mail(&store, config);
        let download =
            async |section: &mail_domain::Section| mail.sync().fetch_part(*message, section).await;
        let path = mail_core::attach::fetch_and_save(&store, *message, *index, dir, download)
            .await
            .map_err(super::remedy::error)?;
        println!("{}", super::attach::saved(&path));
        return Ok(());
    }
    // A Web Key Directory lookup needs the network: dispatched here with the other commands that
    // do, so `super::run` stays something a test can call without one.
    if let Command::Pgp(super::pgp::PgpCommand::Lookup { address, keep }) = &command {
        let found = crate::reach::mail(&store, config)
            .crypto()
            .find_address(address)
            .await
            .map_err(|message| message.to_string())?;
        let looked = match (keep, &found) {
            (None, _) | (Some(_), None) => super::pgp::Looked::Shown,
            (Some(wanted), Some(key)) if *wanted == key.fingerprint => {
                mail_core::pgp::keys::keep(&store, key.clone())
                    .await
                    .map_err(|message| message.to_string())?;
                super::pgp::Looked::Kept
            }
            (Some(wanted), Some(key)) => {
                return Err(format!(
                    "nothing kept: the domain gives {}, not {wanted}",
                    key.fingerprint
                ));
            }
        };
        print!("{}", super::pgp::lookup(found.as_ref(), address, looked));
        return Ok(());
    }
    // An encrypted message to someone with no key yet: their domain is asked, once, as the
    // draft is made, the one moment besides an explicit lookup that asks.
    if let Command::Compose(Compose {
        to, cc, openpgp, ..
    }) = &command
        && openpgp.is_some_and(mail_domain::Mode::encrypts)
    {
        let mut named = super::groups::everyone(&store, to).await?;
        named.extend(super::groups::everyone(&store, cc).await?);
        let addresses: Vec<String> = named.iter().map(|a| a.email.to_string()).collect();
        let found = crate::reach::mail(&store, config)
            .crypto()
            .discover(&addresses)
            .await;
        eprint!("{}", super::pgp::discovered(&found));
    }

    // Import and export print progress as they go, to stderr, and an upload needs the network:
    // dispatched here for the same reasons as `sync`.
    if let Command::Import { path, to_mailbox } = &command {
        // clap reads two words after `--to-mailbox` or none.
        let into = match to_mailbox.as_deref() {
            Some([account, folder]) => mail_logic::transfer::Destination::Mailbox {
                account: account.clone(),
                folder: folder.clone(),
            },
            _ => mail_logic::transfer::Destination::Local,
        };
        print!("{}", super::import::run(&store, path, &into, config).await?);
        return Ok(());
    }
    if let Command::Export(Export { query, target }) = &command {
        let said = super::export::run(&store, query, target)
            .await
            .map_err(super::remedy::error)?;
        print!("{said}");
        return Ok(());
    }

    if let Command::Notify { set } = &command {
        let said = super::settings::notify(
            config
                .map(mail_ui_model::settings::SettingsFile::in_dir)
                .as_ref(),
            set.map(Into::into),
        )?;
        print!("{said}");
        return Ok(());
    }
    if let Command::Settings {
        key,
        value,
        default,
    } = &command
    {
        let file = config.map(mail_ui_model::settings::SettingsFile::in_dir);
        let set = match (value, default) {
            (Some(value), _) => super::settings::Set::To(value),
            (None, true) => super::settings::Set::Default,
            (None, false) => super::settings::Set::Nothing,
        };
        let said = super::settings::settings(file.as_ref(), key.as_deref(), set)?;
        print!("{said}");
        if let Some(file) = &file
            && set != super::settings::Set::Nothing
            && key.as_deref() == Some(mail_ui_model::settings::WHILE_QUIT)
        {
            follow_login_item(file)?;
        }
        return Ok(());
    }
    if let Command::Mcp = &command {
        let mail = crate::reach::mail(&store, config);
        return super::mcp::serve(mail, config).await;
    }
    if let Command::Offline { account, set } = &command {
        let accounts = crate::reach::mail(&store, config)
            .roster()
            .await
            .map_err(super::remedy::error)?
            .addresses();
        let said = super::offline::command(
            config,
            store.as_ref(),
            &accounts,
            account.as_deref(),
            set.map(Into::into),
        )
        .await
        .map_err(super::remedy::error)?;
        print!("{said}");
        return Ok(());
    }
    // `watch` is `sync` that does not stop. It prints as it goes rather than at the end, because
    // "at the end" is when the user presses Ctrl-C.
    if let Command::Watch { notify, wait } = &command {
        // One watch per user: a second would announce every message twice. A unit that starts
        // while one runs by hand ends quietly (exit 0), so systemd does not restart it in a loop.
        // One told to wait (the login item's, which launchd would not start again after a clean
        // exit) asks again every [`AGAIN`] and takes over once that one ends, as at ⌘Q
        // of mailo.app. The settings are read once it watches, not before it waited.
        let _watching = loop {
            match mail_core::agent::watching::claim(
                mail_os::process::profile().id(),
                &mail_os::process::environment(),
            )
            .await
            {
                Ok(held) => break held,
                Err(mail_core::agent::watching::Refused::AlreadyWatching) if *wait => {
                    tokio::time::sleep(AGAIN).await;
                }
                Err(mail_core::agent::watching::Refused::AlreadyWatching) => {
                    println!("a mailo watch is already running; leaving it to it");
                    return Ok(());
                }
                Err(mail_core::agent::watching::Refused::Failed(why)) => {
                    return Err(format!(
                        "can't tell whether a mailo watch is running: {why}"
                    ));
                }
            }
        };
        // The unread count on the launcher, kept up whether or not a window is open. (Not on
        // macOS, where the Dock tile is mailo.app's, which keeps it itself.)
        crate::cli::session::keep_the_launchers_badge(store.clone(), config);
        println!("watching. Ctrl-C to stop.");
        // Said as it happens, and flushed: a watch is read by someone waiting on it.
        let mail = crate::reach::mail(&store, config);
        let roster = mail.clone();
        let say = move |watched: mail_core::sync::report::Watched| {
            print!("{}", super::sync::watched_text(&watched));
            flush();
            // The accounts are read where the pass is told of, which is not async: the hint
            // follows on the runtime, when they have been read.
            if let mail_core::sync::report::Watched::Pass(end) = watched {
                let roster = roster.clone();
                mail_os::process::runtime().spawn(async move {
                    if let Ok(accounts) = roster.roster().await {
                        print!("{}", super::sync::sign_in_hint(&accounts, &end));
                        flush();
                    }
                });
            }
        };
        // The desktop's notification service unless the watch was told to say nothing. With no
        // service to reach it says nothing, and the watch goes on fetching.
        let notices = match notify {
            super::WatchNotify::Never => None,
            super::WatchNotify::AsSet => Some(crate::watch::notices(
                mail_os::desktop::connect(
                    mail_os::process::runtime().handle(),
                    mail_os::process::profile().id().clone(),
                ),
                config,
            )),
        };
        // The accounts as they change: one added, or one signed in by a window, is fetched
        // from then on.
        let accounts = crate::watch::follow_accounts(&store, config);
        // Never ends for an account that cannot sync (none signed in yet, a credential the
        // server refused): that is said once, and the watch idles until the accounts change.
        // Ended by its unit, by Ctrl-C, or by an error the watch itself cannot run past.
        return crate::watch::run(
            &mail,
            config,
            notices,
            std::sync::Arc::new(say),
            accounts,
            // No window here to say what is about to be read.
            Default::default(),
        )
        .await
        .map_err(super::remedy::error);
    }

    print!(
        "{}",
        super::run(&crate::reach::mail(&store, config), &command).await?
    );
    Ok(())
}

/// Flush what was printed, as a watch is read by someone waiting on it.
fn flush() {
    use std::io::Write as _;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a terminal that cannot be flushed shows the words late; the watch carries on"
    )]
    let _ = std::io::stdout().flush();
}

/// Make the login item what "Check for mail when quit" now says, as the window's switch does: on
/// the default profile, where the system has login items. One the system would not register
/// turns the setting off again.
fn follow_login_item(file: &mail_ui_model::settings::SettingsFile) -> Result<(), String> {
    use mail_os::login_item::{Registered, apply, platform};
    use mail_ui_model::copy::errors;
    use mail_ui_model::settings::{WhileQuit, change, load};
    if !mail_os::process::profile().id().is_default() {
        return Ok(());
    }
    let Some(items) = platform() else {
        return Ok(());
    };
    let wanted = load(file).sync.while_quit;
    match (apply(&*items.0, wanted == WhileQuit::On), wanted) {
        (Ok(Some(Registered::NeedsApproval)), _) => {
            println!("{}", errors::ALLOW_LOGIN_ITEM);
            Ok(())
        }
        (Ok(_), _) => Ok(()),
        (Err(why), WhileQuit::On) => {
            change(file, |now| now.sync.while_quit = WhileQuit::Off)?;
            Err(errors::login_item_not_registered(&why))
        }
        (Err(why), WhileQuit::Off) => Err(errors::login_item_not_removed(&why)),
    }
}
