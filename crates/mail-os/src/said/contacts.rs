//! What importing contacts did, in words: the command line prints it, the window shows it.

use mail_core::client::contacts::Imported;

/// What importing a file of contacts says.
pub fn imported(done: &Imported) -> String {
    if done.cards == 0 && done.groups == 0 && done.skipped == 0 {
        return "No contacts were found in the file\n".to_owned();
    }
    let counted =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut out = format!(
        "Imported {} from {}\n",
        counted(done.addresses, "address", "addresses"),
        counted(done.cards, "card", "cards")
    );
    out.push_str(&format!(
        "Added {}\n",
        counted(done.added, "contact", "contacts")
    ));
    if done.updated > 0 {
        out.push_str(&format!(
            "Updated {}\n",
            counted(done.updated, "contact", "contacts")
        ));
    }
    if done.skipped > 0 {
        out.push_str(&format!(
            "Skipped {}: already here, or nothing to import\n",
            done.skipped
        ));
    }
    if done.groups > 0 {
        out.push_str(&format!(
            "Imported {}\n",
            counted(done.groups, "group", "groups")
        ));
    }
    if done.empty > 0 {
        out.push_str(&format!(
            "{} had no email address\n",
            counted(done.empty, "card", "cards")
        ));
    }
    out
}
