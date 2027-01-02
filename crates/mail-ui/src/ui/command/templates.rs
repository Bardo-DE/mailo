//! The search bar's "New from template": the same panel, listing every template. Picking one
//! starts a draft from it and opens that draft as a composer page, or, after "Edit a Template…",
//! opens its sheet. A template is deleted from the composer's own list of them, whose rows carry
//! the ×; a menu row has none.

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::{Draft, Template};

use mail_ui_kit::menu::MenuItem;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::template_list::{every, named, template_rows};
use mail_ui_kit::view::Shell;

/// Start a draft from the template `key` names, addressed as the template is.
pub(in crate::ui) async fn start(client: &Client, key: &str) -> Result<Draft, String> {
    let id = named(&every(client).await, key).ok_or_else(|| "that template is gone".to_owned())?;
    client
        .template()
        .start(id, &[], jiff::Timestamp::now())
        .await
        .map_err(mail_ui_kit::remedy::told)
}

/// The panel's rows while it lists the templates `all` (read by [`every`]), narrowed by `typed`.
pub(in crate::ui) fn rows(all: &[(String, Template)], typed: &str) -> Vec<MenuItem> {
    template_rows(all, typed)
}

/// Start a draft from the template `key` names and open it as a composer page.
pub(super) fn run(shell: Signal<Shell>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        match start(&client, &key).await {
            Ok(draft) => {
                let mut shell = shell;
                shell.write().compose(draft.id);
                super::close(shell);
            }
            Err(why) => tell(why, Follow::Nothing),
        }
    });
}

/// Open the sheet of the template `key` names, to change it.
pub(super) fn edit(shell: Signal<Shell>, key: &str) {
    let key = key.to_owned();
    spawn(async move {
        let client = mail_ui_kit::live::client();
        if let Some(id) = named(&every(&client).await, &key) {
            let mut shell = shell;
            shell.write().editing_template = Some(id);
            super::close(shell);
        }
    });
}
