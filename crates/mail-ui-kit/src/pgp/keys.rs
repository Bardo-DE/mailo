//! The work behind the keys and certificates Settings lists ([`super::keys_page`]): OpenPGP keys,
//! then S/MIME certificates, the user's own first in each, and what can be done to each. An
//! account's own are on its page; the composer's "Create a key…" opens Settings there.
//!
//! Every change goes through [`mail_core::client::pgp::keys`] or [`mail_core::client::smime::certs`], the
//! functions `mailo pgp` and `mailo smime` use, and runs on a blocking thread: a key is made,
//! imported, exported or forgotten in the keyring, and a file is read or written, none of which
//! the thread that draws may wait on. The
//! acts that cannot be taken back — writing a secret key to a file, and deleting one — are each
//! asked again by the page, in words, before anything happens.
//!
//! Nothing here clears what the reader found when it opened a message: every change moves the
//! count of key changes, and the reader opens a message again when that has moved.

use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_core::client::Vault;
use mail_domain::{KeyTrust, PgpKey, SecretHeld};
use std::path::{Path, PathBuf};

use super::certs::CertJob;
use super::{Seams, short, who};
use crate::data::AccountRow;
use mail_core::client::pgp::WithSecret;
use mail_core::client::pgp::keys::Imported;

pub use super::keys_page::{KeysPage, Whose};

/// The keys in the order the page lists them: the user's own — those whose secret half the
/// keyring holds — first, then everyone else's, each group as the client orders it.
pub fn ordered(keys: Vec<PgpKey>) -> Vec<PgpKey> {
    let (mut own, others): (Vec<PgpKey>, Vec<PgpKey>) = keys
        .into_iter()
        .partition(|key| key.secret == SecretHeld::Held);
    own.extend(others);
    own
}

/// The addresses of the user's sending accounts that have no key of their own yet: what
/// Generate is offered for.
pub(crate) async fn keyless(client: &Client, rows: &[AccountRow]) -> Vec<String> {
    let mut keyless = Vec::new();
    for address in rows
        .iter()
        .filter(|row| !row.is_local())
        .map(|row| &row.address)
    {
        if matches!(client.pgp().own_key(address).await, Ok(None)) {
            keyless.push(address.clone());
        }
    }
    keyless
}

/// Something the page does off the thread that draws.
#[derive(Debug)]
pub enum Job {
    Generate(String),
    Import,
    SavePublic(PgpKey),
    SaveSecret(PgpKey),
    Delete(PgpKey, WithSecret),
    /// Mark a key as verified, or take that back.
    Verify(Fingerprint, KeyTrust),
    /// Import the keys in what was pasted.
    Paste(String),
    /// Ask the address's domain for its key, keeping nothing.
    Find(String),
    /// Keep the key a [`Job::Find`] found.
    Keep(Box<PgpKey>),
    Cert(CertJob),
}

/// What a job came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    /// What the page says afterwards.
    Said(String),
    /// The file at this path is an identity that needs its password: the page asks for it.
    Password(PathBuf),
    /// What a lookup found, for the page to show before it is kept.
    Found(Box<PgpKey>),
    /// A key or a certificate with no secret half was deleted: what the page says, with an Undo
    /// that puts it back.
    Gone(String, Box<crate::motion::Restore>),
}

/// Run `work`, which blocks (a file dialog, the disk), off the task that awaits it.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| mail_ui_model::copy::errors::stopped_early(&error.to_string()))
}

/// Do `job`. A file dialog and the disk block, so each runs off the task that awaits it.
pub async fn work(client: &Client, seams: &Seams, job: Job) -> Result<Done, String> {
    let secrets = &seams.secrets;
    let said = match job {
        Job::Cert(job) => return super::certs::work(client, seams, job).await,
        Job::Generate(address) => generate(client, secrets, &address).await?,
        Job::Import => {
            let pick = seams.pick.clone();
            let Some(path) = blocking(move || pick()).await? else {
                return Ok(Done::Said("Nothing was imported.".to_owned()));
            };
            import(client, secrets, &path).await?
        }
        Job::SavePublic(key) => {
            let save = seams.save.clone();
            let name = file_name(&key, "public");
            let Some(path) = blocking(move || save(&name)).await? else {
                return Ok(Done::Said("Nothing was saved.".to_owned()));
            };
            let armored =
                mail_core::client::pgp::keys::export_public(&key).map_err(|e| e.to_string())?;
            write_later(path.clone(), armored).await?;
            format!(
                "Saved the public key of {} to {}",
                who(&key),
                path.display()
            )
        }
        Job::SaveSecret(key) => {
            let save = seams.save.clone();
            let name = file_name(&key, "secret");
            let Some(path) = blocking(move || save(&name)).await? else {
                return Ok(Done::Said("Nothing was saved.".to_owned()));
            };
            let armored = client
                .keys()
                .export_secret(secrets, &key)
                .await
                .map_err(|e| e.to_string())?;
            write_later(path.clone(), armored).await?;
            format!(
                "Saved the secret key of {} to {}",
                who(&key),
                path.display()
            )
        }
        Job::Delete(key, with_secret) => {
            client
                .keys()
                .delete(secrets, &key, with_secret)
                .await
                .map_err(|e| e.to_string())?;
            let said = format!("Deleted the key of {}", who(&key));
            if key.secret == SecretHeld::Absent {
                return Ok(Done::Gone(said, Box::new(crate::motion::Restore::Key(key))));
            }
            said
        }
        Job::Verify(fingerprint, trust) => {
            client
                .keys()
                .set_trust(fingerprint, trust)
                .await
                .map_err(|e| e.to_string())?;
            match trust {
                KeyTrust::Verified => format!("Marked {} as verified", short(fingerprint)),
                KeyTrust::Unverified => {
                    mail_ui_model::copy::toasts::no_longer_verified(&short(fingerprint).to_string())
                }
            }
        }
        Job::Paste(text) => {
            let imported = client
                .keys()
                .import(secrets, text.as_bytes(), Timestamp::now())
                .await
                .map_err(|e| e.to_string())?;
            imported_said(mail_ui_model::copy::fields::PASTED_TEXT, &imported)
        }
        Job::Find(address) => {
            return match (seams.find)(client.clone(), address.clone()).await? {
                Some(found) => Ok(Done::Found(Box::new(found))),
                None => Ok(Done::Said(mail_ui_model::copy::errors::no_published_key(
                    &address,
                ))),
            };
        }
        Job::Keep(found) => {
            let kept = client
                .keys()
                .keep(&found)
                .await
                .map_err(|e| e.to_string())?;
            mail_ui_model::copy::toasts::added_key(&who(&kept))
        }
    };
    Ok(Done::Said(said))
}

async fn generate(client: &Client, secrets: &Vault, address: &str) -> Result<String, String> {
    let key = client
        .keys()
        .generate(secrets, address, Timestamp::now())
        .await
        .map_err(|e| e.to_string())?;
    Ok(format!(
        "Made a key for {address}, {}",
        short(key.fingerprint)
    ))
}

async fn import(client: &Client, secrets: &Vault, path: &Path) -> Result<String, String> {
    let bytes = read_later(path.to_owned()).await?;
    let imported = client
        .keys()
        .import(secrets, &bytes, Timestamp::now())
        .await
        .map_err(|e| e.to_string())?;
    Ok(imported_said(&path.display().to_string(), &imported))
}

/// What importing came to, `from` naming where the keys were read.
fn imported_said(from: &str, imported: &[Imported]) -> String {
    let names: Vec<String> = imported.iter().map(|one| who(&one.key)).collect();
    let secret = imported.iter().filter(|one| one.secret.is_some()).count();
    match (names.len(), secret) {
        (0, _) => format!("{from} holds no OpenPGP key."),
        (_, 0) => format!("Imported {}", names.join(", ")),
        _ => format!(
            "Imported {}, with {secret} secret key{}",
            names.join(", "),
            if secret == 1 { "" } else { "s" }
        ),
    }
}

/// The name a key's file is offered under.
fn file_name(key: &PgpKey, half: &str) -> String {
    format!("{}-{half}.asc", key.fingerprint.key_id())
}

/// The bytes of the file at `path`, read off the task that awaits.
pub(super) async fn read_later(path: PathBuf) -> Result<Vec<u8>, String> {
    blocking(move || std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))).await?
}

/// [`write`], off the task that awaits.
pub(super) async fn write_later(path: PathBuf, text: String) -> Result<(), String> {
    blocking(move || write(&path, &text)).await?
}

/// Write `text` to `path`. A secret key is readable by its owner only, and so is every file the
/// page writes.
pub(super) fn write(path: &Path, text: &str) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // Windows has no mode bits: a new file takes the access list of the folder it is put in,
    // which under the user's profile admits only them, SYSTEM and Administrators. Setting one of
    // its own needs the Win32 security API, which is `unsafe` this workspace forbids; the page
    // says to keep a secret key offline either way.
    use std::io::Write as _;
    options
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .map_err(|e| format!("{}: {e}", path.display()))
}
