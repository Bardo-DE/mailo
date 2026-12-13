use super::{recall_of, restore};
use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Scripts, Work, chord, dispatching, rebuild_settled, root_attr, work,
};
use dioxus::prelude::*;
use dioxus_core::{ElementId, VirtualDom};
use mail_domain::AccountId;
use mail_domain::ThreadId;
use mail_domain::id::account_id_from_uuid;
use mail_ui_kit::space::{self, Mail, Scope, SpaceId};
use mail_ui_kit::view::Shell;
use ui_components::prelude::{Scheme, SpaceLook, Theme, Word};
use ui_components::style::space::frame_vars::FrameVars;
use ui_components::style::space::palette::{Dot, derive, gradient};
use ui_components::style::space::presets::PRESETS;
use uuid::Uuid;

fn account(n: u128) -> AccountId {
    account_id_from_uuid(Uuid::from_u128(n))
}

fn thread(n: u128) -> ThreadId {
    ThreadId::from_uuid(Uuid::from_u128(n))
}

fn place(shell: &Shell) -> &str {
    mail_ui_kit::view::place_name(&shell.places[shell.selected])
}

fn select(shell: &mut Shell, name: &str) {
    let index = shell
        .places
        .iter()
        .position(|place| mail_ui_kit::view::place_name(place) == name)
        .unwrap_or_else(|| panic!("no place {name}"));
    shell.select(index);
}

/// The neutral look with `dots`.
fn dotted(dots: &[Dot]) -> SpaceLook {
    SpaceLook {
        dots: dots.to_vec(),
        ..SpaceLook::default()
    }
}

/// the UI kit's kit hands back what [`recall_of`] took when the Space was left; [`restore`] shows it
/// again, and what belonged to the Space left (a search, a selection) does not follow.
#[test]
fn a_space_gets_its_place_and_thread_back_and_nothing_else() {
    let mut shell = Shell::default();
    select(&mut shell, "Archive");
    shell.open(thread(7));
    let left = recall_of(&shell);

    let mut elsewhere = Shell::default();
    select(&mut elsewhere, "Sent");
    elsewhere.open(thread(9));
    elsewhere.search = "from:dana".to_owned();
    // Every further menu, Move To's included, is put away with the Space it was opened in.
    elsewhere.further = Some(mail_ui_kit::view::FurtherMenu {
        thread: thread(9),
        further: mail_ui_kit::view::Further::Move,
        opened: mail_ui_kit::view::Opened::Reader,
    });
    restore(&mut elsewhere, &left);
    assert_eq!(elsewhere.further, None, "a menu followed into the Space");
    assert_eq!(place(&elsewhere), "Archive");
    assert_eq!(elsewhere.open, Some(thread(7)));
    assert!(
        elsewhere.search.is_empty(),
        "the search followed into the Space"
    );

    // A Space never left opens on the first place, with nothing open.
    restore(&mut elsewhere, &space::Recall::default());
    assert_eq!(place(&elsewhere), "Inbox");
    assert_eq!(elsewhere.open, None);
}

/// A Space left while accounts had tiles stored the tile left pressed. It still reads, and
/// arriving shows the whole Space: a Space is the only narrowing of accounts.
#[test]
fn a_space_left_on_an_account_tile_comes_back_whole() {
    let scope = Scope::Accounts(vec![account(1), account(2)]);
    let stored = format!(
        r#"{{"place":"archive","open":"{}","account":"{}"}}"#,
        thread(7),
        account(1)
    );
    let recall: space::Recall =
        serde_json::from_str(&stored).unwrap_or_else(|e| panic!("an old recall failed: {e}"));
    let mut shell = Shell {
        scope: scope.clone(),
        ..Shell::default()
    };
    restore(&mut shell, &recall);
    assert_eq!(place(&shell), "Archive");
    assert_eq!(shell.open, Some(thread(7)));
    assert_eq!(
        shell.account_filter(),
        scope.filter(),
        "the list is narrower than the Space"
    );
}

fn rows(page: &str) -> usize {
    page.matches("aria-label=\"Open ").count()
}

/// Render `dom` as work lands until `done` holds of the page, for at most the UI kit's settle bound
/// of wall clock; the page `done` last saw.
async fn drawn_when(dom: &mut VirtualDom, done: impl Fn(&str) -> bool) -> String {
    let until = tokio::time::Instant::now() + ui_harness::harness::SETTLE_BOUND;
    loop {
        dom.render_immediate(&mut dioxus_core::NoOpMutations);
        let page = dioxus_ssr::render(dom);
        let now = tokio::time::Instant::now();
        if done(&page) || now >= until {
            return page;
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(until - now, dom.wait_for_work()).await;
    }
}

#[tokio::test]
async fn ctrl_2_repaints_the_frame_and_scopes_the_list() {
    dispatching();
    let built = work().await;
    let ids = mail_ui_kit::data::accounts(&crate::ui::fixtures::client(&built.store)).await;
    let home = SpaceLook {
        theme: Theme::Light,
        ..dotted(PRESETS[4].dots)
    };
    let solo = with_second(&built, "Solo", home.clone(), Mail::of(vec![ids[0].clone()]));

    let scripts = Scripts::default();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone())
        .with_root_context(scripts.document());
    let _ = rebuild_settled(&mut dom).await;
    let before = rows(&dioxus_ssr::render(&dom));

    let _ = chord(
        &mut dom,
        "2",
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    // The list keeps what it drew until the new Space's query, on its blocking thread, lands:
    // wait for that rather than reading the page once, which raced the thread.
    let page = drawn_when(&mut dom, |page| rows(page) < before).await;

    // The frame is the root's own to paint now: no script, the Space's gradient on `.ds`.
    let gradient = gradient(&derive(&home.dots, Scheme::Light));
    let style = root_attr(&page, "style").unwrap_or_default();
    assert!(
        style.contains(&format!("--f-grad:{gradient};")),
        "the frame does not wear Solo's gradient: {style}"
    );
    assert!(
        scripts
            .all()
            .iter()
            .all(|script| !script.contains("--f-grad")),
        "a script still paints the frame: {:#?}",
        scripts.all()
    );
    let after = rows(&page);
    assert!(
        after < before && after > 0,
        "the list did not narrow to Solo's account: {before} rows before, {after} after"
    );
    assert!(
        page.contains("aria-label=\"Solo Space\"") && page.contains("The Solo Space"),
        "the foot does not show Solo: {page}"
    );
    assert_eq!(
        space::load(&built.dirs).current().id,
        solo,
        "the switch was not written to spaces.json"
    );
}

/// `built`'s Work Space, then one called `name` with `look` over `mail`, written to its
/// `spaces.json`, with Work current. The new Space's id is returned.
fn with_second(built: &Work, name: &str, look: SpaceLook, mail: Mail) -> SpaceId {
    let mut stored = space::load(&built.dirs);
    let first = stored.current().id;
    let made = stored.add(mail);
    stored.edit(made, |space| {
        space.name = name.to_owned();
        space.look = look;
    });
    stored.select(first);
    space::save(Some(&built.dirs), &stored).unwrap_or_else(|e| panic!("{e}"));
    made
}

/// `App` on `built`, first frame rendered.
async fn app_on(built: &Work) -> VirtualDom {
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone());
    let _ = rebuild_settled(&mut dom).await;
    dom
}

/// ⌘`digit`, as a person switches Space.
fn switch_to(dom: &mut VirtualDom, digit: &'static str) -> String {
    let _ = chord(
        dom,
        digit,
        crate::ui::fixtures::PRIMARY,
        ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    dioxus_ssr::render(dom)
}

/// Each `div.ds-layer`'s `data-layer` (`None` for the front one) and `--f-grad`, in order.
fn layers(page: &str) -> Vec<(Option<String>, String)> {
    page.split("<div class=\"ds-layer\"")
        .skip(1)
        .map(|rest| {
            let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
            let attr = |name: &str| {
                let needle = format!(" {name}=\"");
                tag.find(&needle).map(|at| {
                    let value = &tag[at + needle.len()..];
                    value[..value.find('"').unwrap_or(value.len())].to_owned()
                })
            };
            let style = attr("style").unwrap_or_default();
            let gradient = style
                .strip_prefix("--f-grad:")
                .unwrap_or(&style)
                .trim_end_matches(';')
                .to_owned();
            (attr("data-layer"), gradient)
        })
        .collect()
}

/// What `paint.rs` guaranteed, carried to the `Ds` root: the first frame and a switch paint a
/// Space from the same values. There they were the same `setProperty` pairs in the head script
/// and the switch script; here they are `ui_components::FrameVars` of the Space in the resolved scheme,
/// whether the window opened on the Space or switched to it.
#[tokio::test]
async fn the_first_frame_and_a_switch_paint_a_space_the_same() {
    dispatching();
    let cases = [
        (
            "dark, a preset's dots",
            SpaceLook {
                grain: ui_components::prelude::Grain(35),
                dots: PRESETS[1].dots.to_vec(),
                theme: Theme::Dark,
            },
            Scheme::Dark,
        ),
        (
            "light, the chosen accent",
            SpaceLook {
                theme: Theme::Light,
                ..dotted(PRESETS[3].dots)
            },
            Scheme::Light,
        ),
        (
            "system, a hand-made dot",
            SpaceLook {
                grain: ui_components::prelude::Grain(35),
                ..dotted(&[Dot {
                    hue: 164.066_35,
                    chroma: 0.7,
                }])
            },
            // No desktop preference in a test: System is light.
            Scheme::Light,
        ),
    ];
    for (name, look, scheme) in cases {
        let want = FrameVars::of(&look, scheme).style_attr();
        let built = work().await;
        with_second(&built, "Other", look.clone(), Mail::default());
        let mut dom = app_on(&built).await;
        let switched = switch_to(&mut dom, "2");

        let opened = work().await;
        let other = with_second(&opened, "Other", look.clone(), Mail::default());
        let mut stored = space::load(&opened.dirs);
        stored.select(other);
        space::save(Some(&opened.dirs), &stored).unwrap_or_else(|e| panic!("{e}"));
        let first = dioxus_ssr::render(&app_on(&opened).await);

        for (how, page) in [("switched to", &switched), ("opened on", &first)] {
            let style = root_attr(page, "style").unwrap_or_default();
            assert!(
                style.starts_with(&want),
                "{name}, {how}: {style}\nwant {want}"
            );
            assert_eq!(
                root_attr(page, "data-theme").as_deref(),
                Some(scheme.slug()),
                "{name}, {how}"
            );
        }
    }
}

/// `a_crossfade_freezes_the_old_layer_and_fades_the_other_in`, carried to `Ds`: after a
/// switch the old gradient is still on a layer, now the hidden one the stylesheet fades out,
/// and the new one is on the front layer, which fades in. the UI kit's own `FrameLayers` tests
/// cover the swap itself; this is the window doing it on a real switch.
#[tokio::test]
async fn a_switch_keeps_the_old_gradient_behind_the_new_one() {
    dispatching();
    let built = work().await;
    let work_look = space::load(&built.dirs).current().look.clone();
    let home = dotted(PRESETS[2].dots);
    with_second(&built, "Home", home.clone(), Mail::default());
    let mut dom = app_on(&built).await;
    let old = gradient(&derive(&work_look.dots, Scheme::Light));
    let new = gradient(&derive(&home.dots, Scheme::Light));
    let before = layers(&dioxus_ssr::render(&dom));
    assert!(
        before.iter().any(|(slot, g)| slot.is_none() && *g == old),
        "Work is not on the front layer: {before:?}"
    );

    let after = layers(&switch_to(&mut dom, "2"));
    assert_eq!(after.len(), 2, "{after:?}");
    assert!(
        after.iter().any(|(slot, g)| slot.is_none() && *g == new),
        "Home is not on the front layer: {after:?}"
    );
    assert!(
        after
            .iter()
            .any(|(slot, g)| slot.as_deref() == Some("back") && *g == old),
        "Work's gradient is not held on the hidden layer to fade from: {after:?}"
    );
}

/// No Space writes `--accent` on the root: the card wears the desktop's accent, before a switch
/// and after it.
#[tokio::test]
async fn no_space_writes_an_accent_before_or_after_a_switch() {
    dispatching();
    let built = work().await;
    let dotted = SpaceLook {
        theme: Theme::Dark,
        ..dotted(PRESETS[1].dots)
    };
    with_second(&built, "Plain", dotted, Mail::default());
    let mut dom = app_on(&built).await;
    let first = root_attr(&dioxus_ssr::render(&dom), "style").unwrap_or_default();
    assert!(!first.contains("--accent"), "Work wrote an accent: {first}");
    let switched = root_attr(&switch_to(&mut dom, "2"), "style").unwrap_or_default();
    assert!(
        !switched.contains("--accent"),
        "the switch wrote an accent: {switched}"
    );
}
