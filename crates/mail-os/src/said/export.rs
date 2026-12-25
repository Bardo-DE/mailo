//! What an export did, in words: the command line prints it, the window shows it.

use mail_core::client::export::Exported;
use std::path::Path;

/// What an export says when it is done.
pub fn said(done: &Exported, to: &Path) -> String {
    let place = to.display();
    let noun = if done.written == 1 {
        "message"
    } else {
        "messages"
    };
    let mut out = format!("{} {noun} written to {place}\n", done.written);
    let skipped = done.absent + done.partial;
    if skipped > 0 {
        out.push_str(&format!(
            "{skipped} skipped: {} with no body downloaded yet, {} with attachments still on \
             the server. `mailo sync` downloads bodies; `mailo save` fetches an attachment.\n",
            done.absent, done.partial
        ));
    }
    out
}
