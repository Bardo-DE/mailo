//! What importing contacts did, in words: the command line prints it, the window shows it.

use mail_core::client::contacts::Imported;

/// What reading a `.vcf` file says.
pub fn imported(done: &Imported) -> String {
    let mut out = format!(
        "imported {} addresses from {} cards\n",
        done.addresses, done.cards
    );
    if done.groups > 0 {
        out.push_str(&format!(
            "imported {} {}\n",
            done.groups,
            if done.groups == 1 { "group" } else { "groups" }
        ));
    }
    if done.empty > 0 {
        out.push_str(&format!("{} cards had no email address\n", done.empty));
    }
    out
}
