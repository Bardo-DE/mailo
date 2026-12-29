//! A provider picked in another window while the Add Account window is open.

use super::{Ask, Opened, Wiring, add_account_root, hand_over};
use crate::ui::fixtures::{client, dispatching, empty, rebuild_settled, settle_quiet_seen};
use dioxus::core::VirtualDom;
use mail_ui_model::add_account::run::Seams;
use std::sync::Arc;

/// Each pick is the form of the provider named, the last one's in place of the one before.
#[tokio::test]
async fn a_pick_reaches_the_window_already_open() {
    dispatching();
    let (store, _dir) = empty().await;
    let client = client(&store);
    let wiring = Wiring::new(Seams::real(client.clone()), Arc::new(|_| Ok(())));
    let mut dom = VirtualDom::new(add_account_root)
        .with_root_context(client)
        .with_root_context(Opened::new(wiring, None));
    let _ = rebuild_settled(&mut dom).await;
    settle_quiet_seen(&mut dom).await;
    let list = dioxus_ssr::render(&dom);
    assert!(
        list.contains("iCloud") && list.contains("Fastmail"),
        "{list}"
    );

    for (id, shown, other) in [
        ("icloud", "iCloud", "Fastmail"),
        ("fastmail", "Fastmail", "iCloud"),
    ] {
        hand_over(Ask {
            provider: mail_domain::providers::by_id(id).map(|row| row.id.clone()),
            ..Ask::default()
        });
        settle_quiet_seen(&mut dom).await;
        let form = dioxus_ssr::render(&dom);
        assert!(form.contains(shown), "{form}");
        assert!(!form.contains(other), "{form}");
    }
}
