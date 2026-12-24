//! Asking for a read receipt: Send ▾'s item, the row it shows while on, and the draft it saves.

use super::*;
use crate::compose::composer::foot::pick_send;
use crate::compose::composer::page::{Float, Saved};
use crate::compose::composer::receipt::{ASK, KEY, OFF_KEY};
use crate::ui::fixtures::{click, seeded};

/// Let the page's autosave run until the stored draft asks as `want`, or give up after ten
/// seconds of the machine's time, which the store answers on whatever the test's clock says.
async fn saved_as(window: &mut Window, client: &Client, draft: DraftId, want: ReceiptRequest) {
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < give_up {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            window.dom.wait_for_work(),
        )
        .await;
        window.dom.render_immediate(&mut NoOpMutations);
        let stored = client
            .stored()
            .draft(draft)
            .await
            .unwrap_or_else(|why| panic!("{why}"));
        if stored.receipt == want {
            return;
        }
    }
    panic!("autosave never stored {want:?}");
}

#[test]
fn send_menu_item_turns_the_request_on_and_off() {
    let mut page = page_of("");
    assert_eq!(page.receipt, ReceiptRequest::Unrequested);
    page.float = Float::SendMenu;

    pick_send(&mut page, KEY);
    assert_eq!(page.receipt, ReceiptRequest::Requested);
    assert_eq!(page.saved, Saved::Dirty, "a change the autosave would miss");
    assert_eq!(page.float, Float::Closed);

    pick_send(&mut page, KEY);
    assert_eq!(page.receipt, ReceiptRequest::Unrequested);
    // A when is still a when: the receipt item does not shadow one.
    pick_send(&mut page, "later:tomorrow");
    assert_eq!(page.receipt, ReceiptRequest::Unrequested);
    assert_eq!(page.when, crate::compose::composer::page::When::Tomorrow);
}

#[tokio::test]
async fn asking_is_autosaved_shown_as_a_row_and_can_be_set_back_to_off() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let markup = window.render();
    assert!(!markup.contains("data-row=\"receipt\""), "{markup}");

    let mut page = window.page();
    window
        .dom
        .in_runtime(|| page.write().float = Float::SendMenu);
    let markup = window.render();
    assert!(
        markup.contains(ASK),
        "Send ▾ has no receipt item:\n{markup}"
    );

    window.dom.in_runtime(|| pick_send(&mut page.write(), KEY));
    let markup = window.render();
    assert!(markup.contains("data-row=\"receipt\""), "{markup}");
    saved_as(&mut window, &client, draft.id, ReceiptRequest::Requested).await;

    // Closed first: its autosave may still hold the draft's write, and nothing runs it from here.
    drop(window);

    // Opened again from the store, the page still asks, and the row's menu sets it Off.
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    let (mut window, seen) = Window::open(client.clone(), stored, None).await;
    let markup = window.render();
    assert!(markup.contains("data-row=\"receipt\""), "{markup}");
    click(
        &mut window.dom,
        seen.one("aria-label", "Receipt: Requested"),
    );
    let markup = window.settled().await;
    assert!(
        markup.contains(">Off<"),
        "the row's menu has no Off:\n{markup}"
    );
    let mut page = window.page();
    window
        .dom
        .in_runtime(|| crate::compose::composer::receipt::pick_row(&mut page.write(), OFF_KEY));
    let markup = window.render();
    assert!(!markup.contains("data-row=\"receipt\""), "{markup}");
    saved_as(&mut window, &client, draft.id, ReceiptRequest::Unrequested).await;
}
