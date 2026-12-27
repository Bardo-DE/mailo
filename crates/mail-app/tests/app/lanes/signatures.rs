//! Signatures: one made in Settings › Signatures, written in the composer's own body there, signs
//! the next new message in the main window, open all along, which offers it in its Signature row.

use mail_ui_model::copy;

use super::drive::{Drive, Key};
use super::hands::{click, type_text, until};
use super::seed::ME;
use super::window::{Window, account};

/// Every address's signatures, as the store keeps them.
async fn kept(
    store: &mail_core::Store,
) -> Vec<(mail_domain::Identity, Vec<mail_domain::Signature>)> {
    mail_core::fixtures::in_read!(store, |read| mail_core::signature::every(&mut read)
        .await
        .expect("the signatures are read"))
}

/// The editor on a signature's page.
const EDITOR: &str = ".sig-edit .c-body";

/// The account's drafts, as the window's own client reads them.
async fn drafts(window: &Window) -> Vec<mail_domain::Draft> {
    window
        .client
        .stored()
        .drafts(account())
        .await
        .expect("the drafts")
}

#[test]
fn a_signature_made_in_settings_signs_a_new_message() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let store = window.store.clone();
        // Settings is driven on a thread of its own, which waits on the store by this handle.
        let runtime = tokio::runtime::Handle::current();
        let signatures = || runtime.block_on(kept(&store));
        assert!(
            kept(&store).await.iter().all(|(_, kept)| kept.is_empty()),
            "signed before anything was made"
        );

        window.in_settings(copy::titles::SIGNATURES, |settings| {
            let new = format!("[aria-label=\"{}\"]", copy::aria::new_signature_for(ME));
            until(settings, "the address offers New Signature", |h| {
                h.count(&new) == 1
            });
            click(settings, &new);
            until(settings, "the new signature's page is pushed", |h| {
                h.count(EDITOR) == 1
            });
            // A new signature opens in its name: clicked before that, the editor would lose
            // the keyboard to it.
            let name = format!("input[aria-label=\"{}\"]", copy::fields::SIGNATURE_NAME);
            until(settings, "the name has the keyboard", |h| {
                h.is_focused(&name)
            });
            click(settings, EDITOR);
            type_text(settings, "Ada Lovelace");
            until(settings, "the words are kept as they are typed", |_| {
                signatures()
                    .iter()
                    .flat_map(|(_, kept)| kept.iter())
                    .any(|kept| kept.text == "Ada Lovelace")
            });

            // Back at the list, its row says how it begins, and replies are set to start with none.
            click(settings, "#signatures-pane-back-detail");
            let replies = format!(".ds-popup [aria-label=\"{}\"]", copy::fields::SIGN_REPLIES);
            until(settings, "the list says how the signature begins", |h| {
                h.count(&replies) == 1
                    && h.text_of(".settings-page")
                        .is_some_and(|page| page.contains("Ada Lovelace"))
            });
            let starts = || {
                signatures()
                    .iter()
                    .flat_map(|(_, kept)| kept.iter())
                    .map(|kept| (kept.new_mail, kept.replies))
                    .collect::<Vec<_>>()
            };
            use mail_domain::IsDefault::{Alternate, Default};
            assert_eq!(
                starts(),
                [(Default, Default)],
                "an address's first signature is its default"
            );
            click(settings, &replies);
            super::hands::menu_item(settings, copy::fields::NO_SIGNATURE);
            until(settings, "replies start with none", |_| {
                starts() == [(Default, Alternate)]
            });
        });

        let made = kept(&store)
            .await
            .into_iter()
            .flat_map(|(_, kept)| kept)
            .collect::<Vec<_>>();
        assert_eq!(made.len(), 1, "{made:?}");
        assert!(
            made[0].html.is_some(),
            "written in the editor, kept as its HTML too"
        );

        // The main window, open all along: a new message ends with it, under the separator, and
        // its Signature row names it.
        let before = drafts(&window).await.len();
        window.press(&[], Key::Char('c'), 1);
        window.until("c opens a composer signed with it", |h| {
            h.count(".cpage .c-body") == 1
                && h.text_of(".cpage .c-body")
                    .is_some_and(|body| body.contains("Ada Lovelace"))
        });
        window.until("the Signature row names it", |h| {
            h.text_of(".c-props [data-row=signature]")
                .is_some_and(|row| row.contains(mail_domain::UNNAMED_SIGNATURE))
        });
        assert_eq!(drafts(&window).await.len(), before + 1);
        let draft = drafts(&window)
            .await
            .into_iter()
            .max_by_key(|draft| draft.updated)
            .expect("the new message's draft");
        assert!(
            draft.text.ends_with("-- \r\nAda Lovelace\r\n"),
            "{:?}",
            draft.text
        );
    });
}
