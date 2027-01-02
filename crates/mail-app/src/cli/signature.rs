//! `mailo signature …`: the named signatures an address has, several to each.

use super::{Consent, remedy};
use mail_core::Store;
use mail_core::signature;
use mail_domain::{IsDefault, Signature, SignatureId, SignatureUse};
use mail_logic::compose::media_type_of;
use mail_logic::editor::{Doc, ImageRef, Node, Object, ParaKind};
use mail_logic::signature::{Picture, over_budget};
use std::path::{Path, PathBuf};

/// `mailo signature …`, when it does not set the one an account signs with.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum SignatureCommand {
    /// Every signature, by the address it signs for
    List,
    /// Keep the text on stdin as another signature of an address
    Add {
        /// The account, or one of its aliases
        address: String,
        /// What to call it
        name: Vec<String>,
        /// A PNG, JPEG, GIF or WebP picture under the text; may be given more than once
        #[arg(long = "picture", value_name = "PATH")]
        pictures: Vec<PathBuf>,
        /// What stdin held, read by [`super::exec::prepare`].
        #[arg(skip)]
        text: String,
    },
    /// Give a signature another name
    Rename {
        /// Its id, as `signature list` prints it
        signature: SignatureId,
        #[arg(required = true)]
        name: Vec<String>,
    },
    /// Sign new messages, replies, or both, with a signature
    Use {
        /// Its id, as `signature list` prints it
        signature: SignatureId,
        /// Only for this
        #[arg(long = "for", value_enum, value_name = "WHAT")]
        purpose: Option<SignsFor>,
    },
    /// Delete a signature
    Delete {
        /// Its id, as `signature list` prints it
        signature: SignatureId,
        /// Delete it
        #[arg(long = "yes", action = clap::ArgAction::SetTrue,
              value_parser = super::flag(Consent::Ask, Consent::Given))]
        consent: Consent,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum SignsFor {
    /// New messages.
    New,
    /// Replies and forwards.
    Replies,
}

pub(super) async fn run(store: &Store, command: &SignatureCommand) -> Result<String, String> {
    match command {
        SignatureCommand::List => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let every = signature::every(&mut read).await.map_err(remedy::error)?;
            let mut out = String::new();
            for (identity, signatures) in every {
                if signatures.is_empty() {
                    continue;
                }
                putln!(out, "{}", identity.from);
                for signature in &signatures {
                    putln!(
                        out,
                        "  {}  {}{}",
                        signature.id,
                        signature.name,
                        uses(signature)
                    );
                }
            }
            if out.is_empty() {
                out.push_str("no signatures. Set one with: mailo signature <address>\n");
            }
            Ok(out)
        }
        SignatureCommand::Add {
            address,
            name,
            pictures,
            text,
        } => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let identity = signature::every(&mut read)
                .await
                .map_err(remedy::error)?
                .into_iter()
                .map(|(identity, _)| identity)
                .find(|identity| identity.from.email.as_str().eq_ignore_ascii_case(address))
                .ok_or_else(|| {
                    format!("no account sends as {address:?}; `mailo account list` shows them")
                })?;
            drop(read);
            if text.trim().is_empty() && pictures.is_empty() {
                return Err("there is no signature on stdin".to_owned());
            }
            let pictures = pictures
                .iter()
                .map(|path| picture(path))
                .collect::<Result<Vec<_>, _>>()?;
            // Before anything is made, so a refusal leaves no empty signature behind.
            if over_budget(&pictures) {
                return Err("those pictures are more than a message's body may carry".to_owned());
            }
            let made = signature::create(store, identity.id, &name.join(" "))
                .await
                .map_err(remedy::error)?;
            let mut doc = lines(text);
            doc.nodes.extend(pictures.iter().map(|picture| {
                Node::Object(Object::Image {
                    src: ImageRef::of_cid(&picture.cid),
                    alt: String::new(),
                })
            }));
            let kept = signature::write(store, made.id, &doc, &pictures)
                .await
                .map_err(remedy::error)?;
            Ok(format!(
                "signature {}\n  {}{}\n",
                kept.id,
                kept.name,
                uses(&kept)
            ))
        }
        SignatureCommand::Rename { signature, name } => {
            let kept = signature::rename(store, *signature, &name.join(" "))
                .await
                .map_err(remedy::error)?;
            Ok(format!("it is called {} now\n", kept.name))
        }
        SignatureCommand::Use { signature, purpose } => {
            let purposes: &[SignatureUse] = match purpose {
                Some(SignsFor::New) => &[SignatureUse::NewMail],
                Some(SignsFor::Replies) => &[SignatureUse::Replies],
                None => &[SignatureUse::NewMail, SignatureUse::Replies],
            };
            let mut out = String::new();
            for purpose in purposes {
                let kept = signature::make_default(store, *signature, *purpose, IsDefault::Default)
                    .await
                    .map_err(remedy::error)?;
                out = format!("{}{}\n", kept.name, uses(&kept));
            }
            Ok(out)
        }
        SignatureCommand::Delete { signature, consent } => {
            if *consent == Consent::Ask {
                return Err("this deletes the signature; run it again with --yes".to_owned());
            }
            let had = signature::delete(store, *signature)
                .await
                .map_err(remedy::error)?;
            Ok(format!("deleted signature {}\n", had.name))
        }
    }
}

/// What it signs without being picked.
fn uses(signature: &Signature) -> &'static str {
    match (signature.new_mail, signature.replies) {
        (IsDefault::Default, IsDefault::Default) => "  (new messages and replies)",
        (IsDefault::Default, IsDefault::Alternate) => "  (new messages)",
        (IsDefault::Alternate, IsDefault::Default) => "  (replies)",
        (IsDefault::Alternate, IsDefault::Alternate) => "",
    }
}

/// The picture at `path`, typed by its name as everything that attaches a file types it.
fn picture(path: &Path) -> Result<Picture, String> {
    let name = path.to_string_lossy();
    let mime = mail_domain::embeddable(&media_type_of(&name)).ok_or_else(|| {
        format!("{name} is not a picture the body can show. PNG, JPEG, GIF and WebP can")
    })?;
    let bytes = std::fs::read(path).map_err(|why| format!("{name}: {why}"))?;
    Ok(Picture::new(mime, bytes))
}

/// `text` as the editor holds it, a paragraph to a line.
fn lines(text: &str) -> Doc {
    Doc {
        nodes: text
            .trim_end()
            .lines()
            .map(|line| Node::plain(ParaKind::Paragraph, line))
            .collect(),
    }
}
