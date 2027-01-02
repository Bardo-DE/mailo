//! `mailo contacts`: the address book from the command line.
//!
//! The window asks the store the same question with `mail_core::contacts::find`; this is the
//! CLI's side of it, plus the things only a command line does: importing and exporting `.vcf`
//! files and syncing a CardDAV address book. What the book does is [`mail_core::contacts`]'s;
//! this reads the words and says the result.

use mail_core::Mail;
use mail_core::contacts::merge::MergeError;
use mail_core::contacts::{self, BookSync, ContactError, How, Synced};
use mail_core::error::CoreError;
use mail_os::said::contacts::imported;
use std::path::PathBuf;

/// What `mailo contacts …` asked for.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct Contacts {
    #[command(subcommand)]
    pub verb: Option<ContactsCommand>,
    /// Part of a name or an address; the top of the book without any
    pub words: Vec<String>,
}

/// `mailo contacts …`, when it is not a search.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum ContactsCommand {
    /// Add or rename a contact
    Add { address: String, name: Vec<String> },
    /// Stop suggesting an address, until it is written to again; a contact's card stays
    Remove { address: String },
    /// Make the cards listing these addresses one, keeping what each says
    Merge {
        #[arg(num_args = 2.., required = true)]
        addresses: Vec<String>,
    },
    /// Read contacts into the book: a .vcf file, or the CSV Google Contacts or Outlook exports
    Import { path: PathBuf },
    /// Write the book as vCard 4.0, to standard output when no file is named
    Export { path: Option<PathBuf> },
    /// Sync a CardDAV address book, or every one synced before when no address is given
    Sync {
        url: Option<String>,
        /// The account it belongs to, when there is more than one
        #[arg(long, value_name = "ADDRESS")]
        account: Option<String>,
        /// The address book's own login, with its password in MAILO_PASSWORD; without it the
        /// account's own sign-in is presented
        #[arg(long, value_name = "LOGIN")]
        user: Option<String>,
    },
}

/// How many contacts a search prints.
const MATCHES: usize = 20;

/// Run a contacts command over `mail`, returning what to print.
pub async fn run(mail: &Mail, command: &Contacts) -> Result<String, CoreError> {
    let store = mail.store();
    let Some(verb) = &command.verb else {
        let mut read = store.read().await?;
        let found = contacts::find(&mut read, &command.words.join(" "), MATCHES).await?;
        if found.is_empty() {
            return Ok("no contacts match\n".to_owned());
        }
        return Ok(found
            .iter()
            .map(|c| format!("{}\n", shown(c.name.as_deref(), &c.address)))
            .collect());
    };
    match verb {
        ContactsCommand::Add { address, name } => {
            let name = Some(name.join(" ")).filter(|name| !name.trim().is_empty());
            let mut write = store.write().await?;
            let contact = contacts::add(&mut write, address, name.as_deref()).await?;
            write.commit().await?;
            Ok(format!(
                "added {}\n",
                shown(contact.name.as_deref(), &contact.address)
            ))
        }
        ContactsCommand::Remove { address } => {
            let mut write = store.write().await?;
            contacts::dismiss(&mut write, address).await?;
            write.commit().await?;
            Ok(format!(
                "{address} is no longer suggested, until you write to it again\n"
            ))
        }
        ContactsCommand::Merge { addresses } => {
            let mut write = store.write().await?;
            let mut ids = Vec::new();
            for address in addresses {
                let card = contacts::card_of(&mut write, address)
                    .await?
                    .ok_or_else(|| ContactError::NoContact(address.clone()))?;
                ids.push(card.id);
            }
            let done =
                contacts::merge::merge(&mut write, &ids)
                    .await
                    .map_err(|error| match error {
                        MergeError::Fewer => ContactError::OneCard.into(),
                        MergeError::Gone => ContactError::NoContact(addresses.join(" ")).into(),
                        MergeError::ReadOnly { name } => ContactError::ReadOnlyCard(name).into(),
                        MergeError::Core(error) => error,
                    })?;
            write.commit().await?;
            Ok(format!("merged into {}\n", done.card.name))
        }
        ContactsCommand::Import { path } => {
            let bytes = std::fs::read(path).map_err(CoreError::at(path))?;
            let mut write = store.write().await?;
            let done = contacts::import(&mut write, &bytes).await?;
            write.commit().await?;
            Ok(imported(&done))
        }
        ContactsCommand::Export { path } => {
            let mut read = store.read().await?;
            let text = contacts::export(&mut read).await?;
            drop(read);
            match path {
                None => Ok(text),
                Some(path) => {
                    std::fs::write(path, &text).map_err(CoreError::at(path))?;
                    Ok(format!("wrote {}\n", path.display()))
                }
            }
        }
        ContactsCommand::Sync { url, account, user } => {
            let done = mail
                .contacts()
                .sync(url.as_deref(), account.as_deref(), user.as_deref())
                .await?;
            Ok(synced(&done))
        }
    }
}

/// `Name <address>`, or the address alone.
pub(super) fn shown(name: Option<&str>, address: &str) -> String {
    // An address the book holds that is no address is shown as it stands.
    match address.parse() {
        Ok(email) => mail_domain::Address {
            name: name.map(str::to_owned),
            email,
        }
        .to_string(),
        Err(_) => address.to_owned(),
    }
}

/// What a sync of address books says: a line for each, and what it wrote back.
pub fn synced(done: &Synced) -> String {
    match done {
        Synced::NothingYet => "no address book synced yet: mailo contacts sync <url>\n".to_owned(),
        Synced::Books(books) => books.iter().map(book_synced).collect(),
    }
}

fn book_synced(book: &BookSync) -> String {
    let how = match book.done.how {
        How::Incremental => "changes since last time",
        How::Full => "everything",
        How::Etags => "everything, compared by etag",
    };
    let mut out = format!(
        "{} ({}): {} changed, {} removed — {how}\n",
        book.name.as_deref().unwrap_or("address book"),
        book.url,
        book.done.changed,
        book.done.removed
    );
    if book.done.written > 0 {
        putln!(out, "  {} changes written back", book.done.written);
    }
    for unwritten in &book.done.unwritten {
        putln!(
            out,
            "  {} not written back: {}",
            unwritten.name,
            unwritten.why
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::contacts::Imported;

    use crate::cli::Command;
    use crate::cli::command::tests::typed;

    fn parse(line: &str) -> Result<Contacts, String> {
        match typed(&format!("contacts {line}"))? {
            Command::Contacts(contacts) => Ok(contacts),
            other => panic!("{other:?}"),
        }
    }

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn every_form_parses_to_what_it_says() {
        let find = |line| Contacts {
            verb: None,
            words: words(line),
        };
        let verb = |verb| Contacts {
            verb: Some(verb),
            words: Vec::new(),
        };
        let add = |name| {
            verb(ContactsCommand::Add {
                address: "ada@example.test".into(),
                name: words(name),
            })
        };
        let export = |path: Option<&str>| {
            verb(ContactsCommand::Export {
                path: path.map(PathBuf::from),
            })
        };
        let cases: Vec<(&str, Contacts)> = vec![
            ("", find("")),
            ("ada love", find("ada love")),
            ("add ada@example.test Ada Lovelace", add("Ada Lovelace")),
            ("add ada@example.test", add("")),
            (
                "remove ada@example.test",
                verb(ContactsCommand::Remove {
                    address: "ada@example.test".into(),
                }),
            ),
            (
                "merge ada@example.test grace@example.test",
                verb(ContactsCommand::Merge {
                    addresses: words("ada@example.test grace@example.test"),
                }),
            ),
            (
                "import cards.vcf",
                verb(ContactsCommand::Import {
                    path: "cards.vcf".into(),
                }),
            ),
            ("export", export(None)),
            ("export out.vcf", export(Some("out.vcf"))),
            (
                "sync",
                verb(ContactsCommand::Sync {
                    url: None,
                    account: None,
                    user: None,
                }),
            ),
            (
                "sync https://dav.example.test/ --user ada --account me@example.test",
                verb(ContactsCommand::Sync {
                    url: Some("https://dav.example.test/".into()),
                    account: Some("me@example.test".into()),
                    user: Some("ada".into()),
                }),
            ),
        ];
        for (line, expected) in cases {
            assert_eq!(parse(line), Ok(expected), "{line:?}");
        }
    }

    #[test]
    fn a_malformed_form_says_what_is_missing() {
        for line in [
            "add",
            "remove",
            "import",
            "merge ada@example.test",
            "sync --user",
            "sync a b",
            "sync --bogus",
        ] {
            assert!(parse(line).is_err(), "{line:?}");
        }
    }

    #[test]
    fn an_import_says_how_many_addresses_groups_and_empty_cards() {
        let said = imported(&Imported {
            cards: 2,
            addresses: 1,
            groups: 0,
            people: 2,
            empty: 1,
            added: 1,
            updated: 0,
            skipped: 1,
        });
        assert!(
            said.starts_with("Imported 1 address from 2 cards"),
            "{said}"
        );
        assert!(said.contains("1 card had no email address"), "{said}");
        assert!(said.contains("Added 1 contact"), "{said}");
        assert!(said.contains("Skipped 1"), "{said}");
        let said = imported(&Imported {
            cards: 2,
            addresses: 1,
            groups: 1,
            people: 1,
            empty: 0,
            added: 1,
            updated: 0,
            skipped: 0,
        });
        assert!(said.contains("Imported 1 group"), "{said}");
        assert_eq!(
            imported(&Imported {
                cards: 0,
                addresses: 0,
                groups: 0,
                people: 0,
                empty: 0,
                added: 0,
                updated: 0,
                skipped: 0,
            }),
            "No contacts were found in the file\n"
        );
    }
}
