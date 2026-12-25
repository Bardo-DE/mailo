//! Settings › Profiles over a scratch set of profile folders: a profile added, renamed and removed
//! from the page, what the default's page says instead of Remove, and a window with one profile
//! saying nothing of profiles.

use crate::ui::app::App;
use crate::ui::fixtures::{Seen, Work, click, dispatching, rebuild_into, type_into, work};
use crate::ui::settings::settings_root;
use crate::ui::settings_tests::window::settled;
use dioxus::core::VirtualDom;
use mail_core::client::profile::{ProfileId, Profiles};
use mail_logic::profile::Roots;
use mail_ui_kit::profiles::OpenProfile;
use mail_ui_model::copy;
use std::sync::{Arc, Mutex};

/// The default profile's window over profile folders of its own, under `root`.
fn profiles(root: &tempfile::TempDir) -> Profiles {
    let dir = |name: &str| root.path().join(name);
    let roots = Roots {
        data: dir("data"),
        config: dir("config"),
        state: dir("state"),
    };
    Profiles::new(roots, ProfileId::default())
}

fn names(held: &Profiles) -> Vec<String> {
    held.list()
        .expect("the registry reads")
        .iter()
        .map(|one| copy::status::profile_name(one.profile.name()))
        .collect()
}

/// The Settings window on the Profiles page, and the profiles it asked to have opened.
async fn page(built: &Work, held: &Profiles) -> (VirtualDom, Seen, Arc<Mutex<Vec<ProfileId>>>) {
    dispatching();
    let opened = Arc::new(Mutex::new(Vec::new()));
    let record = opened.clone();
    let mut dom = VirtualDom::new(settings_root)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(held.clone())
        .with_root_context(OpenProfile(Arc::new(move |id: &ProfileId| {
            record.lock().expect("the record").push(id.clone());
            Ok(())
        })));
    let seen = rebuild_into(&mut dom).merge(settled(&mut dom).await);
    let seen = click(&mut dom, seen.one("aria-label", copy::titles::PROFILES))
        .merge(settled(&mut dom).await);
    (dom, seen, opened)
}

#[tokio::test]
async fn a_profile_is_added_renamed_and_removed_from_the_page() {
    let built = work().await;
    let root = tempfile::tempdir().expect("a scratch folder");
    let held = profiles(&root);
    let (mut dom, seen, opened) = page(&built, &held).await;

    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::ADD_PROFILE),
    )
    .merge(settled(&mut dom).await);
    let seen = type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::PROFILE_NAME),
        "Work",
    )
    .merge(seen);
    let seen = click(
        &mut dom,
        seen.one("aria-label", copy::controls::CREATE_PROFILE),
    )
    .merge(settled(&mut dom).await);
    assert_eq!(names(&held), ["Default", "Work"]);
    let made = held.list().expect("the registry reads")[1]
        .profile
        .id()
        .clone();
    assert_eq!(*opened.lock().expect("the record"), [made]);

    let seen = click(
        &mut dom,
        seen.one("aria-label", &copy::aria::details_for("Work")),
    )
    .merge(settled(&mut dom).await);
    let seen = type_into(
        &mut dom,
        seen.one("aria-label", copy::fields::PROFILE_NAME),
        "Office",
    )
    .merge(seen);
    let rename = seen.one("aria-label", copy::controls::RENAME);
    let seen = seen
        .merge(click(&mut dom, rename))
        .merge(settled(&mut dom).await);
    assert_eq!(names(&held), ["Default", "Office"]);

    let seen = click(
        &mut dom,
        seen.one("aria-label", &copy::aria::remove_profile("Office")),
    )
    .merge(settled(&mut dom).await);
    let asked = dioxus_ssr::render(&dom);
    assert!(asked.contains("It holds no accounts."), "{asked}");
    assert_eq!(names(&held).len(), 2, "removed before asking");
    let confirm = *seen
        .all("data-role", "destructive")
        .last()
        .expect("the alert's Remove");
    click(&mut dom, confirm);
    let _ = settled(&mut dom).await;
    assert_eq!(names(&held), ["Default"]);
}

#[tokio::test]
async fn the_default_profile_s_page_says_it_stays_and_offers_no_remove() {
    let built = work().await;
    let root = tempfile::tempdir().expect("a scratch folder");
    let held = profiles(&root);
    let (mut dom, seen, _) = page(&built, &held).await;
    click(
        &mut dom,
        seen.one("aria-label", &copy::aria::details_for("Default")),
    );
    let _ = settled(&mut dom).await;
    let drawn = dioxus_ssr::render(&dom);
    assert!(
        drawn.contains(copy::status::DEFAULT_PROFILE_STAYS),
        "{drawn}"
    );
    assert!(!drawn.contains(copy::controls::REMOVE_PROFILE), "{drawn}");
}

/// The main window over `held`, as drawn once quiet.
async fn main_window(built: &Work, held: Profiles) -> String {
    dispatching();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(held);
    let _ = crate::ui::fixtures::rebuild_settled(&mut dom).await;
    dioxus_ssr::render(&dom)
}

#[tokio::test]
async fn a_window_says_its_profile_only_when_there_are_several() {
    let built = work().await;
    let root = tempfile::tempdir().expect("a scratch folder");
    let held = profiles(&root);
    let alone = main_window(&built, held.clone()).await;
    assert!(
        !alone.contains(&copy::aria::profile_shown("Default")),
        "{alone}"
    );

    held.add("Work").expect("a second profile");
    let several = main_window(&built, held).await;
    assert!(
        several.contains(&copy::aria::profile_shown("Default")),
        "{several}"
    );
}
