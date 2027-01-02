//! The book in and out: contacts imported from vCard or CSV files, from Settings › Contacts' Import…
//! and ⌘K's Import Contacts…, and exported as vCard by ⌘K's Export Contacts….
//!
//! Import takes files through the native dialog Attach uses (`ui::pick`), each read on a blocking
//! thread; export writes `contacts.vcf` into the downloads directory the way Save writes an
//! attachment, never over a file already there. Each says what it came to once, in a toast.

use dioxus::prelude::*;

use mail_ui_kit::book;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::pick::{Ask, choose, file_name};
use mail_ui_model::copy;

/// Ask for vCard or CSV files and read each into the book, in order, saying what the last one did.
pub fn import_cards() {
    choose(Ask::Cards, None, |paths| {
        spawn(async move {
            let mut said = None;
            for path in paths {
                let name = file_name(&path);
                let read = tokio::task::spawn_blocking(move || std::fs::read(path)).await;
                said = Some(match read {
                    Ok(Ok(bytes)) => {
                        let client = mail_ui_kit::live::client();
                        book::import(&client, &bytes).await
                    }
                    _ => Err(copy::errors::cannot_read(&name)),
                });
            }
            if let Some(said) = said {
                match said {
                    Ok(said) => tell(said, Follow::Nothing),
                    Err(why) => crate::settings::refused::say(copy::titles::NOT_READ, why),
                }
            }
        });
    });
}

/// Write the whole book into the downloads directory and say where it went.
pub fn export_cards() {
    let client = mail_ui_kit::live::client();
    let dir = mail_ui_kit::files::save_dir();
    spawn(async move {
        match book::export(&client, &dir).await {
            Ok(path) => {
                mail_ui_kit::downloads::Saving::quick().end(Some(&path), None);
                tell(copy::toasts::saved_to(&path), Follow::Nothing);
            }
            Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
        }
    });
}
