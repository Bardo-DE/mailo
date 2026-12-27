//! Settings › Signatures over the reference fixture: the accounts that send listed first, an
//! account's signatures pushed from its row, a signature's page pushed from its row,
//! Delete Signature said in a toast whose Undo puts it back, and a change the store refuses said
//! under the words.

use crate::ui::fixtures::{
    Seen, Work, click, dispatching, drain_seen, identify, rebuild_into, settle_quiet, type_into,
    work,
};
use crate::ui::settings::settings_root;
use crate::ui::settings_tests::window::{opened_on, settled};
use crate::ui::signatures::row_id;
use dioxus::core::VirtualDom;
use mail_core::client::testing::core::signature;
use mail_domain::Signature;
use mail_ui_kit::settings_at::{SettingsAsked, SettingsAt};
use mail_ui_kit::view::PageId;
use mail_ui_model::copy;

/// A signature called "Work" on the fixture's first address that sends, made before the window
/// opens.
async fn work_signature(built: &Work) -> Signature {
    // The reference fixture's accounts are plans without identities, as an account is stored.
    let (address, account) = crate::ui::fixtures::client(&built.store)
        .compose()
        .sending_accounts()
        .await
        .into_iter()
        .next()
        .expect("the fixture has an account that sends");
    identify(&built.store, account, &address).await;
    let (identity, _) =
        mail_core::client::testing::in_read!(built.store, |read| signature::every(&mut read)
            .await
            .unwrap())
        .into_iter()
        .next()
        .expect("the fixture sends from an address");
    signature::create(&built.store, identity.id, "Work")
        .await
        .unwrap()
}

/// The Settings window on Signatures, on `made`'s account by its tile and then on
/// its page from its row.
async fn pushed(built: &Work, made: &Signature) -> (VirtualDom, Seen) {
    let opened = opened_on(built, PageId::SIGNATURES).await;
    pushed_in(opened, built, made).await
}

/// [`pushed`], in a window already on Signatures.
async fn pushed_in(
    (mut dom, seen): (VirtualDom, Seen),
    built: &Work,
    made: &Signature,
) -> (VirtualDom, Seen) {
    let account = crate::ui::fixtures::client(&built.store)
        .stored()
        .identity(made.identity)
        .await
        .unwrap()
        .expect("the signature's identity")
        .account;
    let tile = mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(&built.store))
        .await
        .into_iter()
        .find(|row| row.id == account)
        .expect("the account's tile")
        .shown();
    // The last drawn is the one there: the tiles are drawn again as the accounts are read.
    let tile = *seen.all("aria-label", &tile).last().expect("the tile");
    let picked = click(&mut dom, tile);
    // The account's signatures are read once its page is up.
    let seen = seen.merge(picked).merge(settled(&mut dom).await);
    let seen = click(&mut dom, seen.one("id", &row_id(made.id))).merge(settled(&mut dom).await);
    (dom, seen)
}

/// A name typed is kept even when the page is left before it could have been written.
#[tokio::test]
async fn a_name_typed_as_the_page_is_left_is_kept() {
    let built = work().await;
    let made = work_signature(&built).await;
    let asked = SettingsAsked::default();
    asked.ask(SettingsAt::Page(PageId::SIGNATURES));
    dispatching();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(asked.clone());
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let (mut dom, seen) = pushed_in((dom, seen), &built, &made).await;

    let name = seen.one("aria-placeholder", mail_domain::UNNAMED_SIGNATURE);
    type_into(&mut dom, name, "Home");
    asked.ask(SettingsAt::Page(PageId::VIEWING));
    settle_quiet(&mut dom).await;
    assert!(
        dioxus_ssr::render(&dom).contains("data-page=\"Viewing\""),
        "still on Signatures"
    );
    let client = crate::ui::fixtures::client(&built.store);
    let kept = client.stored().signature(made.id).await.unwrap();
    assert_eq!(kept.name, "Home");
}

/// Delete Signature deletes at once and says so in a toast that offers Undo, which puts the
/// signature back as it was.
#[tokio::test]
async fn a_deleted_signature_is_said_with_an_undo_that_puts_it_back() {
    let built = work().await;
    let made = work_signature(&built).await;
    let (mut dom, seen) = pushed(&built, &made).await;
    click(
        &mut dom,
        seen.one("aria-label", &copy::aria::delete_signature("Work")),
    );
    let _ = drain_seen(&mut dom);
    let client = crate::ui::fixtures::client(&built.store);
    crate::ui::fixtures::settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(150),
        std::time::Duration::from_secs(30),
        async |_| client.stored().signature(made.id).await.is_err(),
    )
    .await;

    // The toast is the UI kit's, laid out a frame after the push.
    let mut page = String::new();
    for _ in 0..8 {
        settle_quiet(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains("class=\"ds-toast-action") {
            break;
        }
    }
    assert!(
        page.contains(&copy::toasts::signature_deleted("Work"))
            && page.contains("class=\"ds-toast-action\""),
        "the delete put up no toast with an Undo:\n{page}"
    );

    // What the Undo puts back.
    mail_ui_kit::motion::Restore::Signature(made.clone())
        .put_back(&client)
        .await
        .unwrap();
    assert_eq!(client.stored().signature(made.id).await.unwrap(), made);
}

/// A name the store will not keep (the signature went from under the page) is said under the
/// words, rather than lost in silence.
#[tokio::test]
async fn a_name_the_store_refuses_is_said_on_the_page() {
    let built = work().await;
    let made = work_signature(&built).await;
    let (mut dom, seen) = pushed(&built, &made).await;
    assert!(!dioxus_ssr::render(&dom).contains(copy::errors::NOT_KEPT_HERE));

    signature::delete(&built.store, made.id).await.unwrap();
    let name = seen.one("aria-placeholder", mail_domain::UNNAMED_SIGNATURE);
    type_into(&mut dom, name, "Home");
    let _ = drain_seen(&mut dom);
    // The refusal comes from the write the typing started.
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(50),
        crate::ui::fixtures::WAIT_BOUND,
        |dom| dioxus_ssr::render(dom).contains(copy::errors::NOT_KEPT_HERE),
    )
    .await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(copy::errors::NOT_KEPT_HERE), "{page}");
    // And it outlasts the redraw the store moving causes, which finds the signature gone.
    settle_quiet(&mut dom).await;
    let page = dioxus_ssr::render(&dom);
    assert!(page.contains(copy::errors::NOT_KEPT_HERE), "{page}");
}
