//! What importing contacts did, in words: the command line prints it, the window shows it.

use mail_core::client::contacts::Imported;

/// What reading a `.vcf` file says.
pub fn imported(done: &Imported) -> String {
    if done.cards == 0 && done.groups == 0 {
        return "No contacts were found in the file\n".to_owned();
    }
    let counted =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let mut out = format!(
        "Imported {} from {}\n",
        counted(done.addresses, "address", "addresses"),
        counted(done.cards, "card", "cards")
    );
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
