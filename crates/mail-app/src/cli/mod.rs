//! The command line over the store.
//!
//! A CLI can be driven from a test where a window cannot. The window reaches the same core
//! functions through its client.

use jiff::tz::TimeZone;
use mail_core::account::Syncing;
use mail_core::{Mail, Store};
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::when::Stamp;
use mail_ui_model::settings::SettingsFile;

// Appends formatted text to a `String`, as `write!` would. A `String` takes every write, so
// there is no error to carry.
macro_rules! put {
    ($out:expr, $($arg:tt)*) => {
        $out.push_str(&::std::format!($($arg)*))
    };
}

// `put!` and then a newline, as `writeln!` would.
macro_rules! putln {
    ($out:expr, $($arg:tt)*) => {{
        $out.push_str(&::std::format!($($arg)*));
        $out.push('\n');
    }};
}

mod account;
pub mod account_settings;
pub mod attach;
mod command;
pub mod compose;
pub mod contacts;
pub mod conversation;
pub mod discover;
pub mod edit;
pub mod exec;
pub mod export;
mod folder;
pub mod groups;
mod icons;
pub mod import;
pub mod invite;
mod mcp;
pub mod offline;
pub mod people;
pub mod pgp;
pub mod profile;
pub mod receipt;
pub mod remedy;
pub mod rules;
mod search;
mod send;
pub mod session;
pub mod settings;
pub mod signature;
pub mod smime;
pub mod snooze;
pub mod sync;
pub mod template;
pub mod unsubscribe;
pub mod view;

pub use command::*;
use command::{ROWS, flag};
use conversation::Plain;

/// Run a command over `mail`, returning what to print.
///
/// Returns a `String` rather than printing, so tests assert on output instead of capturing
/// stdout. The handle carries what the commands read besides the store: the environment (a
/// password or a passphrase given there), the secrets, the OAuth clients and the time. The binary
/// builds it with [`mail_os::process::mail`], whose clients are the ones `main` installed
/// ([`mail_core::OAuthClients::here`], this installation's files); a test's handle has the ones the
/// test hands it, and none when it hands none, so no test opens a real sign-in and waits.
pub async fn run(mail: &Mail, command: &Command) -> Result<String, String> {
    let store: &Store = mail.store();
    let now = mail.now();
    // What the process was started with: the commands that take a password or a passphrase from
    // the environment read it here, and the library reads nothing itself.
    let env = mail.environment().clone();
    // The person's clock, which every time of day this writes follows: `main` decided it.
    let clock = env.hours;
    // The Profile's own keys: the handle was built over its keyring service.
    let signing = mail.vault();
    // What the person chose, which decides the same here as in the window.
    let chosen = mail
        .config_dir()
        .map(|dir| mail_ui_model::settings::load(&SettingsFile::in_dir(dir)))
        .unwrap_or_default();
    let writing = chosen.compose.writing();
    let doing = conversation::Doing {
        store,
        delete: chosen.mailboxes.delete.into(),
        now,
    };
    match command {
        Command::List { place, limit } => {
            // `mailbox_filter::for_role`, not `Filter::InMailbox`: the shell and the command list the
            // same mailbox, and two spellings of "the inbox" is how one of them keeps showing
            // what the other has put away.
            let mailbox = |role| {
                (
                    mail_logic::mailbox_filter::for_role(role),
                    format!("no threads in {role}\n"),
                )
            };
            let (filter, empty) = match place {
                Place::Inbox => mailbox(MailboxRole::Inbox),
                Place::Archive => mailbox(MailboxRole::Archive),
                Place::Sent => mailbox(MailboxRole::Sent),
                Place::Drafts => mailbox(MailboxRole::Drafts),
                Place::Trash => mailbox(MailboxRole::Trash),
                Place::Spam => mailbox(MailboxRole::Spam),
                Place::Snoozed => (
                    mail_logic::mailbox_filter::pending_snooze(),
                    "nothing is snoozed\n".to_owned(),
                ),
                Place::Pinned => (Filter::Pinned, "nothing is pinned\n".to_owned()),
            };
            let page = listed(store, &list_query(filter, *limit), now).await?;
            if page.items.is_empty() {
                return Ok(empty);
            }
            Ok(render_list(&page.items, clock))
        }
        Command::Show { thread } => {
            let loaded = stored_thread(store, *thread)
                .await
                .map_err(|e| e.to_string())?;
            let mut out = format!("{}\n", loaded.summary.subject);
            putln!(
                out,
                "{} message(s), {}",
                loaded.summary.message_count,
                if loaded.summary.read == ReadState::Unread {
                    "unread"
                } else {
                    "read"
                }
            );
            for id in &loaded.messages {
                let message = stored_message(store, *id)
                    .await
                    .map_err(|e| e.to_string())?;
                // The id is here because `reply` needs one and nothing else prints it: the
                // sequence `list` → `show` → `reply` was unusable without opening the database
                // by hand. Found by running the three in order rather than each on its own.
                let sender = match &message.from {
                    Some(from) => {
                        format!("{} <{}>", from.name.as_deref().unwrap_or(""), from.email)
                    }
                    None => mail_ui_model::copy::empty::NO_SENDER.to_owned(),
                };
                putln!(
                    out,
                    "\n--- {}  {}\n    {}",
                    sender,
                    mail_logic::when::stamp(message.date, &TimeZone::system(), Stamp::Full, clock),
                    message.id
                );
                {
                    let mut read = store.read().await.map_err(|e| e.to_string())?;
                    // Asked here rather than only in a window, so a request is never answered by
                    // default: whoever reads the message is told it asks and how to answer.
                    if let Ok(state) = mail_core::receipt::state(&mut read, &message).await {
                        out.push_str(&receipt::describe(&state, message.id));
                    }
                    // Likewise an invitation: said, with how to answer, and never answered for them.
                    if let Ok(state) = mail_core::invite::state(&mut read, &message).await {
                        out.push_str(&invite::describe(&state, message.id, clock));
                    }
                }
                // OpenPGP: the signature checked and the encryption opened now, as it is shown,
                // never before. The decrypted text is printed and kept nowhere.
                let protected = mail_core::pgp::open_message(
                    store,
                    &signing,
                    &message,
                    &|fingerprint| pgp::terminal_passphrase(&env, fingerprint),
                    now,
                )
                .await;
                let opened_text = match protected {
                    Ok(Some(protected)) => {
                        out.push_str(&pgp::describe(&protected));
                        protected.shown.and_then(|parsed| parsed.text)
                    }
                    Ok(None) => None,
                    Err(e) => {
                        putln!(out, "    OpenPGP: {e}");
                        None
                    }
                };
                // S/MIME likewise, when OpenPGP found nothing to open.
                let opened_text = match opened_text {
                    Some(text) => Some(text),
                    None => {
                        match mail_core::smime::open_message(store, &signing, &message, now).await {
                            Ok(Some(protected)) => {
                                out.push_str(&smime::describe(&protected));
                                protected.shown.and_then(|parsed| parsed.text)
                            }
                            Ok(None) => None,
                            Err(e) => {
                                putln!(out, "    S/MIME: {e}");
                                None
                            }
                        }
                    }
                };
                if let Some(text) = opened_text {
                    putln!(out, "{}", text.trim_end());
                    continue;
                }
                match message.body.text() {
                    Some(text) => {
                        putln!(out, "{}", text.trim_end());
                    }
                    // Normal during a first sync, not an error: headers arrive before bodies.
                    None => {
                        putln!(out, "(body not fetched yet)");
                    }
                }
            }
            Ok(out)
        }
        Command::Search { words, limit } => {
            // Shared with the window's search box, which is the point: the two had separate
            // answers to "which label is called this", and one of them was "none, ever".
            let (labels, accounts) = {
                let mut read = store.read().await.map_err(|e| e.to_string())?;
                (
                    mail_core::query::known_labels(&mut read).await,
                    mail_core::query::known_accounts(&mut read).await,
                )
            };
            let known = mail_logic::query::Known {
                labels: &labels,
                accounts: &accounts,
            };
            Ok(search::search(store, &words.join(" "), *limit, &known, now, clock).await)
        }
        // `exec` has done these: each needs the network, a terminal, the store by `Arc`, a place to
        // say what it did as it goes, or no store at all.
        Command::Open { .. }
        | Command::Sync { .. }
        | Command::Import { .. }
        | Command::Export(_)
        | Command::Watch { .. }
        | Command::Notify { .. }
        | Command::Mcp
        | Command::Settings { .. }
        | Command::Offline { .. }
        | Command::Profile { .. }
        | Command::Completions { .. }
        | Command::Pgp(pgp::PgpCommand::Lookup { .. }) => {
            Err("this command is dispatched before this point".to_owned())
        }
        Command::Reply {
            message,
            scope,
            body,
        } => {
            // Before the write: the download writes too. One that fails leaves the message as it
            // was, and the reply below refuses it, naming what to do.
            if let Err((_, why)) = mail.sync().ensure_body(*message).await {
                log::warn!("the message could not be downloaded: {why}");
            }
            let mut write = store.write().await.map_err(remedy::error)?;
            let draft =
                mail_core::compose::draft_reply(&mut write, *message, *scope, body, now, &writing)
                    .await
                    .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(compose::replied(&draft))
        }
        Command::Send {
            draft,
            at,
            without_encryption,
        } => {
            let sending = send::Sending {
                draft: *draft,
                at,
                without_encryption: *without_encryption,
            };
            send::send(store, &signing, &env, sending, now, clock).await
        }
        Command::Unsend { draft } => {
            let mut write = store.write().await.map_err(remedy::error)?;
            let back = mail_core::compose::unsend(&mut write, *draft, now)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(compose::unsent(&back))
        }
        Command::Template { verb } => match verb.as_ref().unwrap_or(&TemplateCommand::List) {
            TemplateCommand::Save { draft, name } => {
                let mut write = store.write().await.map_err(remedy::error)?;
                let kept = mail_core::template::save(&mut write, *draft, &name.join(" "), now)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok(template::saved(&kept))
            }
            TemplateCommand::List => {
                let mut read = store.read().await.map_err(remedy::error)?;
                mail_core::template::all(&mut read)
                    .await
                    .map(|all| template::listed(&all))
                    .map_err(remedy::error)
            }
            TemplateCommand::Use { template, to } => {
                let to = groups::everyone(store, to).await?;
                let mut write = store.write().await.map_err(remedy::error)?;
                let draft = mail_core::template::start(&mut write, *template, &to, now)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok(template::started(&draft))
            }
            TemplateCommand::Rename { template, name } => {
                let mut write = store.write().await.map_err(remedy::error)?;
                mail_core::template::rename(&mut write, *template, &name.join(" "), now)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok(format!("it is called {:?} now\n", name.join(" ").trim()))
            }
            TemplateCommand::Edit {
                template,
                subject,
                text,
            } => {
                let mut write = store.write().await.map_err(remedy::error)?;
                mail_core::template::reword(&mut write, *template, subject.as_deref(), text, now)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok("the template is changed\n".to_owned())
            }
            TemplateCommand::Insert { template, draft } => {
                let mut write = store.write().await.map_err(remedy::error)?;
                mail_core::template::insert_into(&mut write, *template, *draft, now)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok(format!("it is in draft {draft} now\n"))
            }
            TemplateCommand::Delete { template } => {
                let mut write = store.write().await.map_err(remedy::error)?;
                let had = mail_core::template::delete(&mut write, *template)
                    .await
                    .map_err(remedy::error)?;
                write.commit().await.map_err(remedy::error)?;
                Ok(format!("deleted template {:?}\n", had.template.name))
            }
        },
        Command::Again { message } => edit::again(store, *message, now, &writing)
            .await
            .map_err(remedy::error),
        Command::Redirect { message, to } => edit::redirect(store, *message, to, now).await,
        Command::Edit(change) => edit::edit(store, change, now).await,
        Command::Drafts { draft: Some(draft) } => {
            edit::show(store, *draft).await.map_err(remedy::error)
        }
        Command::Drafts { draft: None } => {
            let mut read = store.read().await.map_err(remedy::error)?;
            mail_core::compose::drafts(&mut read)
                .await
                .map(|all| compose::drafts(&all, now, clock))
                .map_err(remedy::error)
        }
        Command::Pin { thread } => mail_core::snooze::pin(store, *thread, now)
            .await
            .map(snooze::pinned)
            .map_err(remedy::error),
        Command::Snooze { thread, when } => {
            mail_core::snooze::snooze(store, *thread, &when.join(" "), now)
                .await
                .map(|at| snooze::snoozed(at, clock))
                .map_err(remedy::error)
        }
        Command::Archive(on) => conversation::plain(doing, Plain::Archive, on).await,
        Command::Trash(on) => conversation::plain(doing, Plain::Trash, on).await,
        Command::Restore(on) => conversation::plain(doing, Plain::Restore, on).await,
        Command::Spam(on) => conversation::plain(doing, Plain::Spam, on).await,
        Command::Read(on) => conversation::plain(doing, Plain::Read, on).await,
        Command::Unread(on) => conversation::plain(doing, Plain::Unread, on).await,
        Command::Star(on) => conversation::plain(doing, Plain::Star, on).await,
        Command::Unstar(on) => conversation::plain(doing, Plain::Unstar, on).await,
        Command::Mute(on) => conversation::plain(doing, Plain::Mute, on).await,
        Command::Unmute(on) => conversation::plain(doing, Plain::Unmute, on).await,
        Command::Erase { on, consent } => conversation::erase(store, on, *consent).await,
        Command::Flag { colour, on } => conversation::flag(doing, *colour, on).await,
        Command::Label { verb } => {
            let verb = verb.as_ref().unwrap_or(&conversation::LabelCommand::List);
            conversation::labels(doing, verb).await
        }
        Command::Move { folder, on } => conversation::move_to(doing, folder, on).await,
        Command::Copy { folder, on } => conversation::copy_to(doing, folder, on).await,
        Command::Remind { thread, when } => {
            conversation::remind(doing, *thread, &when.join(" "), clock).await
        }
        Command::View { verb } => {
            let verb = verb.as_ref().unwrap_or(&view::ViewCommand::List);
            view::run(store, verb, now, clock).await
        }
        Command::Vip { verb } => {
            let verb = verb.as_ref().unwrap_or(&people::VipCommand::List);
            people::vip(store, verb).await
        }
        Command::Block { sender } => match sender {
            Some(sender) => people::block(store, sender).await,
            None => people::blocked(store).await,
        },
        Command::Unblock { sender } => people::unblock(store, sender).await,
        Command::Phishing { thread } => people::phishing(store, *thread).await,
        Command::NotPhishing { thread } => people::not_phishing(store, *thread).await,
        Command::Group { verb } => {
            let verb = verb.as_ref().unwrap_or(&groups::GroupCommand::List);
            groups::run(store, verb).await
        }
        Command::Wake { thread } => mail_core::snooze::wake(store, *thread, now)
            .await
            .map(|()| snooze::woke())
            .map_err(remedy::error),
        Command::Attachments { message } => mail_core::attach::list(store, *message)
            .await
            .map(|listed| attach::listing(&listed))
            .map_err(remedy::error),
        Command::Save {
            message,
            index,
            dir,
        } => mail_core::attach::save(store, *message, *index, dir)
            .await
            .map(|path| format!("wrote {}\n", path.display()))
            .map_err(remedy::error),
        Command::Forward {
            message,
            to,
            body,
            carry,
        } => {
            let to = groups::everyone(store, to).await?;
            // Before the write, as for a reply. A message attached goes as its stored bytes, which
            // the body's download gives; one forwarded inline takes its files one by one.
            let fetched = match carry {
                mail_core::compose::Carry::Inline => mail.sync().ensure_to_forward(*message).await,
                mail_core::compose::Carry::Attached => mail.sync().ensure_body(*message).await,
            };
            if let Err((_, why)) = fetched {
                log::warn!("the message could not be downloaded: {why}");
            }
            let mut write = store.write().await.map_err(remedy::error)?;
            let draft =
                mail_core::compose::forward(&mut write, *message, &to, body, *carry, now, &writing)
                    .await
                    .map_err(remedy::error)?;
            let left = match carry {
                mail_core::compose::Carry::Inline => {
                    mail_core::compose::left_behind(&mut write, &draft)
                        .await
                        .map_err(remedy::error)?
                }
                // The message goes whole.
                mail_core::compose::Carry::Attached => Vec::new(),
            };
            write.commit().await.map_err(remedy::error)?;
            Ok(compose::forwarded(&draft, &left))
        }
        Command::Attach { draft, path } => {
            let mut write = store.write().await.map_err(remedy::error)?;
            let draft = mail_core::compose::attach_file(&mut write, *draft, path, now)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!(
                "attached {}; {} now carries {} file(s)\n",
                path.display(),
                draft.id,
                draft.attachments.len()
            ))
        }
        Command::Detach { draft, index } => {
            let mut write = store.write().await.map_err(remedy::error)?;
            let draft = mail_core::compose::detach(&mut write, *draft, *index, now)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!(
                "{} now carries {} file(s)\n",
                draft.id,
                draft.attachments.len()
            ))
        }
        Command::Attached { draft } => {
            let mut read = store.read().await.map_err(remedy::error)?;
            mail_core::compose::attachments_of(&mut read, *draft)
                .await
                .map(|files| compose::attached(&files))
                .map_err(remedy::error)
        }
        Command::Compose(Compose {
            from,
            to,
            cc,
            bcc,
            subject,
            body,
            receipt,
            openpgp,
            smime,
            priority,
            delivery,
        }) => {
            let to = groups::everyone(store, to).await?;
            let cc = groups::everyone(store, cc).await?;
            let bcc = groups::everyone(store, bcc).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let made = mail_core::compose::new_message(
                &mut write,
                from.as_deref(),
                &mail_core::compose::NewMessage {
                    to: &to,
                    cc: &cc,
                    bcc: &bcc,
                    subject,
                    body,
                    receipt: *receipt,
                    openpgp: *openpgp,
                    smime: *smime,
                    priority: *priority,
                    delivery: *delivery,
                },
                now,
                &writing,
            )
            .await
            .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(compose::composed(&made))
        }
        Command::Smime(command) => smime::run(
            store,
            &signing,
            &|| smime::terminal_password(&env),
            command,
            now,
        )
        .await
        .map_err(remedy::error),
        Command::Pgp(command) => pgp::run(store, &signing, command, now)
            .await
            .map_err(remedy::error),
        Command::Receipt { message, answer } => {
            let mut write = store.write().await.map_err(remedy::error)?;
            let settled = mail_core::receipt::answer(&mut write, *message, *answer, now)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(receipt::answered(&settled))
        }
        Command::Unsubscribe { target, step } => {
            let found = {
                let mut read = store.read().await.map_err(remedy::error)?;
                mail_core::unsubscribe::find(&mut read, *target)
                    .await
                    .map_err(remedy::error)?
            };
            let described = unsubscribe::describe(&found);
            if *step == UnsubscribeStep::Show {
                return Ok(described);
            }
            let http = mail_core::unsubscribe::client().map_err(|e| e.to_string())?;
            let outcome = mail_core::unsubscribe::perform(store, &found, &http, now)
                .await
                .map_err(remedy::error)?;
            Ok(format!("{described}\n{}", unsubscribe::report(&outcome)))
        }
        Command::Contacts(command) => contacts::run(mail, command).await.map_err(remedy::error),
        Command::Print { target, out, pages } => {
            let printed = mail_core::html_document::document(
                store,
                *target,
                &TimeZone::system(),
                now,
                *pages,
                clock,
            )
            .await
            .map_err(remedy::error)?;
            match out {
                None | Some(PrintTo::Stdout) => Ok(printed.html),
                Some(PrintTo::File(path)) => std::fs::write(path, &printed.html)
                    .map(|()| format!("wrote {}\n", path.display()))
                    .map_err(|e| format!("{}: {e}", path.display())),
                Some(PrintTo::Into(dir)) => mail_core::html_document::write_into(dir, &printed)
                    .map(|path| format!("wrote {}\n", path.display()))
                    .map_err(remedy::error),
            }
        }
        Command::Invite(command) => invite::run(store, command, now, clock)
            .await
            .map_err(remedy::error),
        Command::Rules(rules) => {
            let accounts = mail.roster().await.map_err(remedy::error)?;
            rules::run(store, &accounts, rules, now)
                .await
                .map_err(remedy::error)
        }
        Command::Vacation(vacation) => rules::run_vacation(mail, vacation)
            .await
            .map_err(remedy::error),
        Command::Sieve(sieve) => rules::run_sieve(mail, sieve).await.map_err(remedy::error),
        Command::Discard { draft } => {
            let mut write = store.write().await.map_err(remedy::error)?;
            let subject = mail_core::compose::discard(&mut write, *draft)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!("discarded {subject:?}\n"))
        }
        Command::Account { verb } => match verb.as_ref().unwrap_or(&AccountCommand::List) {
            AccountCommand::Discover { .. } => {
                Err("this command is dispatched before this point".to_owned())
            }
            AccountCommand::Add(AccountAdd {
                address,
                manual,
                microsoft,
                graph,
                receive,
                consent: _,
            }) => mail
                .accounts()
                .add(
                    mail_core::account::Requested {
                        address,
                        manual: manual.as_ref(),
                        microsoft: *microsoft,
                        graph: *graph,
                        receive: *receive,
                    },
                    &account::announce_sign_in,
                )
                .await
                .map(|added| account::added(&added))
                .map_err(remedy::error),
            AccountCommand::List => mail
                .accounts()
                .list()
                .await
                .map(|accounts| account::listed(&accounts))
                .map_err(remedy::error),
            AccountCommand::Remove { address, consent } => {
                account::remove(mail, address, *consent).await
            }
            AccountCommand::Pause { address } => {
                account_settings::sync(store, address, Syncing::Paused).await
            }
            AccountCommand::Resume { address } => {
                account_settings::sync(store, address, Syncing::On).await
            }
            AccountCommand::Name { address, name } => {
                account_settings::describe(store, address, &name.join(" ")).await
            }
            AccountCommand::Sender { address, name } => {
                account_settings::sender(store, address, &name.join(" ")).await
            }
            AccountCommand::Alias(alias) => account_settings::alias(store, alias).await,
            AccountCommand::Check(check) => account_settings::check(mail, check).await,
            AccountCommand::Contacts { address, set } => {
                account_settings::contacts(mail, address, *set).await
            }
            AccountCommand::Labels { address, set } => {
                account_settings::keep_labels(store, address, *set).await
            }
            AccountCommand::Relay { address, url } => {
                account_settings::relay(mail, address, url.as_deref()).await
            }
        },
        Command::Folder { verb } => folders(mail, verb.as_ref(), now).await,
        Command::Icons(IconsCommand::Refresh) => {
            let Some(root) = mail_core::config::cache_dir() else {
                return Err("no home directory, so there is nowhere to keep an icon".to_owned());
            };
            let providers = {
                let mut read = store.read().await.map_err(remedy::error)?;
                mail_core::provider::icon::providers_of(&mut read)
                    .await
                    .map_err(remedy::error)?
            };
            if providers.is_empty() {
                return Ok("no accounts. Add one with: mailo account add <address>\n".to_owned());
            }
            let results =
                mail_core::provider::icon::refresh(&root.join("providers"), &providers).await;
            for (provider, result) in &results {
                if let Err(err) = result
                    && !matches!(err, mail_core::provider::icon::IconError::Unmapped)
                {
                    log::warn!(
                        "provider icon: {}: {err}",
                        mail_core::provider::icon::file_stem(*provider)
                    );
                }
            }
            Ok(icons::report(&results))
        }
        Command::Signature {
            verb: Some(verb), ..
        } => signature::run(store, verb).await,
        Command::Signature {
            verb: None,
            address,
            clear,
            text,
        } => {
            let address = address.as_deref().ok_or("name the account it signs for")?;
            let account = account_named(store, address).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let change = mail_core::compose::set_signature(
                &mut write,
                account,
                if *clear { None } else { Some(text.as_str()) },
            )
            .await
            .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(compose::signature(&change))
        }
        Command::Status => {
            use mail_core::client::Query as _;
            use mail_core::client::query::Counts;
            // What the window's place lists: Archive is what is not in the inbox too.
            let places: Vec<(MailboxRole, Filter)> = MailboxRole::ALL
                .into_iter()
                .map(|role| (role, mail_logic::mailbox_filter::for_role(role)))
                .collect();
            let every = |place: &Filter| (mail_logic::scope::Scope::All, place.clone());
            let asked = places
                .iter()
                .flat_map(|(_, place)| {
                    [
                        every(place),
                        every(&mail_logic::mailbox_filter::unread_in(place.clone())),
                    ]
                })
                .collect();
            let counted = {
                let mut read = store.read().await.map_err(|e| e.to_string())?;
                Counts(asked)
                    .run(&mut read, now)
                    .await
                    .map_err(|e| e.to_string())?
            };
            let counting = || "a count could not be made".to_owned();
            let mut out = String::new();
            for (role, place) in &places {
                let total = Counts::of(&counted, &every(place)).ok_or_else(counting)?;
                let unread = Counts::of(
                    &counted,
                    &every(&mail_logic::mailbox_filter::unread_in(place.clone())),
                )
                .ok_or_else(counting)?;
                if total > 0 {
                    putln!(out, "{:<8} {:>5} total  {:>5} unread", role, total, unread);
                }
            }
            if out.is_empty() {
                out.push_str("no mail yet\n");
            }
            Ok(out)
        }
    }
}

/// `mailo folder …`.
async fn folders(
    mail: &Mail,
    verb: Option<&FolderCommand>,
    now: jiff::Timestamp,
) -> Result<String, String> {
    let store = mail.store();
    let subscribe = |name: &String, subscription| FolderWork::Subscribe {
        path: name.clone(),
        subscription,
    };
    let (account, work) = match verb {
        None => return folder_list(mail, None).await,
        Some(FolderCommand::List { account }) => {
            return folder_list(mail, account.as_deref()).await;
        }
        Some(FolderCommand::New { account, name }) => {
            (account, FolderWork::Create { path: name.clone() })
        }
        Some(FolderCommand::Rename { account, old, new }) => (
            account,
            FolderWork::Rename {
                from: old.clone(),
                to: new.clone(),
            },
        ),
        Some(FolderCommand::Delete {
            account,
            name,
            non_empty,
        }) => (
            account,
            FolderWork::Delete {
                path: name.clone(),
                non_empty: *non_empty,
            },
        ),
        Some(FolderCommand::Subscribe { account, name }) => {
            (account, subscribe(name, Subscription::Subscribed))
        }
        Some(FolderCommand::Use {
            account,
            role,
            name,
        }) => return folder_use(store, account, (*role).into(), name.as_deref()).await,
        Some(FolderCommand::Unsubscribe { account, name }) => {
            (account, subscribe(name, Subscription::Unsubscribed))
        }
    };
    let id = account_named(store, account).await?;
    let accounts = mail.roster().await.map_err(remedy::error)?;
    mail_core::folder::change(store, &accounts, id, work.clone(), now)
        .await
        .map(|_| folder::said(&work, account))
        .map_err(|e| e.to_string())
}

/// `mailo folder use`: the folder at `path` plays `role`, or whichever the server says.
async fn folder_use(
    store: &Store,
    address: &str,
    role: MailboxRole,
    path: Option<&str>,
) -> Result<String, String> {
    let account = account_named(store, address).await?;
    let mut write = store.write().await.map_err(remedy::error)?;
    mail_core::folder::pick_role(&mut write, &account, role, path)
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(match path {
        Some(path) => format!("{path} is {role} on {address}\n"),
        None => format!("{role} on {address} is the folder its server says\n"),
    })
}

/// `mailo folder list [account]`.
async fn folder_list(mail: &Mail, account: Option<&str>) -> Result<String, String> {
    let store = mail.store();
    let id = match account {
        Some(address) => Some(account_named(store, address).await?),
        None => None,
    };
    let accounts = mail.roster().await.map_err(remedy::error)?;
    let mut read = store.read().await.map_err(remedy::error)?;
    mail_core::folder::list(&mut read, &accounts, id)
        .await
        .map(|accounts| folder::listing(&accounts))
        .map_err(remedy::error)
}

fn list_query(filter: Filter, limit: u32) -> Query {
    Query {
        filter,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq { after: None, limit },
    }
}

/// The page of threads `query` lists, read in a snapshot of its own.
async fn listed(
    store: &Store,
    query: &Query,
    now: jiff::Timestamp,
) -> Result<Page<ThreadSummary>, String> {
    let mut read = store.read().await.map_err(|e| e.to_string())?;
    mail_core::read::threads(&mut read, query, now)
        .await
        .map_err(|e| e.to_string())
}

/// The message `id`, or the store's `NotFound` when there is none.
pub(super) async fn stored_message(
    store: &Store,
    id: MessageId,
) -> Result<Message, mail_core::StoreError> {
    let mut read = store.read().await?;
    mail_core::read::message(&mut read, id)
        .await?
        .ok_or(mail_core::StoreError::NotFound { what: "message" })
}

/// The conversation `id` with its messages, or the store's `NotFound` when there is none.
async fn stored_thread(
    store: &Store,
    id: ThreadId,
) -> Result<mail_domain::Thread, mail_core::StoreError> {
    let mut read = store.read().await?;
    mail_core::read::thread(&mut read, id)
        .await?
        .ok_or(mail_core::StoreError::NotFound { what: "thread" })
}

/// `mailo sync --folder <account> <path>`: fetch one folder now, by the account's address.
pub async fn sync_folder(
    store: std::sync::Arc<Store>,
    account: &str,
    path: &str,
    config: Option<&std::path::Path>,
) -> Result<String, String> {
    let id = account_named(&store, account).await?;
    let mail = crate::reach::mail(&store, config);
    let end = mail
        .sync()
        .folder_now(id, path, Default::default())
        .await
        .map_err(remedy::error)?;
    sync::folder_text(&end, path)
}

/// Every account as the store holds it, read now; none when they cannot be read.
async fn accounts_of(store: &Store) -> Option<mail_logic::accounts::Accounts> {
    mail_core::gather::accounts(store, &mail_logic::accounts::Settings::default())
        .await
        .inspect_err(|why| log::warn!("the accounts could not be read: {why}"))
        // Said above; an account that cannot be read is one that cannot be named.
        .ok()
}

/// The account whose address is `address`.
///
/// By address because that is what the user knows: an account id is a uuid nothing prints except
/// `account list`, and asking someone to copy one to set a signature is asking them not to.
async fn account_named(store: &Store, address: &str) -> Result<AccountId, String> {
    accounts_of(store)
        .await
        .and_then(|accounts| {
            accounts
                .by_address(&address.to_lowercase())
                .map(|account| account.id.clone())
        })
        .ok_or_else(|| {
            format!("no account for {address:?}. `mailo account list` says which there are.")
        })
}

fn render_list(items: &[ThreadSummary], clock: mail_logic::when::HourCycle) -> String {
    let mut out = String::new();
    for summary in items {
        putln!(
            out,
            "{} {} {:<28.28} {:<40.40} {}",
            if summary.read == ReadState::Unread {
                "*"
            } else {
                " "
            },
            mail_logic::when::stamp(summary.last_date, &TimeZone::system(), Stamp::Row, clock),
            summary
                .from
                .as_ref()
                .map_or(mail_ui_model::copy::empty::NO_SENDER, |from| from.shown()),
            summary.subject,
            summary.id
        );
    }
    out
}
