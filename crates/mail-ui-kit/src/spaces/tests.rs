use super::chord::{space_pressed, space_shortcut};
use super::menu::{SpacePick, rows};
use dioxus::prelude::{Key, Modifiers, NamedKey};
use keymap::{Desktop, Platform};
use ui_components::components::menus::item::item::MenuItem;
use ui_components::style::space::look::SpaceLook;

fn key(text: &str) -> Key {
    Key::Character(text.to_string())
}

#[test]
fn only_the_platforms_primary_modifier_and_a_digit_from_one_to_nine_switches() {
    let kde = Platform::Linux {
        desktop: Desktop::Kde,
    };
    let ours = Platform::Linux {
        desktop: Desktop::Ours,
    };
    // (platform, key, modifiers, the number asked for)
    let enter = Key::Named(NamedKey::Enter);
    let (none, ctrl, meta) = (Modifiers::empty(), Modifiers::CONTROL, Modifiers::META);
    // (platform, key, modifiers, the number asked for)
    let cases = [
        (ours, key("1"), meta, Some(1)),
        (ours, key("9"), meta, Some(9)),
        (ours, key("0"), meta, None),
        (ours, key("1"), ctrl, None),
        (ours, key("1"), meta | Modifiers::SHIFT, None),
        (ours, key("1"), none, None),
        (ours, key("a"), meta, None),
        (ours, key("12"), meta, None),
        (ours, enter, meta, None),
        (kde, key("3"), ctrl, Some(3)),
        (kde, key("3"), meta, None),
        (Platform::Windows, key("5"), ctrl, Some(5)),
    ];
    for (platform, pressed, modifiers, want) in cases {
        let got = space_pressed(platform, &pressed, modifiers).map(keymap::SpaceNumber::get);
        assert_eq!(got, want, "{platform:?} {pressed:?} {modifiers:?}");
    }
}

#[test]
fn the_hint_beside_a_dot_is_the_chord_and_its_place() {
    for (index, glyphs) in [(0, "\u{2318}1"), (8, "\u{2318}9"), (9, "")] {
        assert_eq!(space_shortcut(index).glyphs(), glyphs, "{index}");
    }
}

fn titles(items: &[MenuItem<SpacePick<u8>>]) -> Vec<String> {
    items
        .iter()
        .map(|item| match item {
            MenuItem::Item { title, .. }
            | MenuItem::Submenu { title, .. }
            | MenuItem::Header(title)
            | MenuItem::Info { title, .. } => title.clone(),
            MenuItem::Separator => "-".to_owned(),
            MenuItem::Swatches(row) => row.title.clone(),
        })
        .collect()
}

#[test]
fn the_menu_lists_the_rows_in_the_agreed_order_and_delete_only_beside_another_space() {
    let extra = vec![MenuItem::new(7u8, "Mine")];
    let look = SpaceLook::default();
    let many = rows(&look, 2, extra.clone());
    assert_eq!(
        titles(&many),
        [
            "Edit Space\u{2026}",
            "Appearance",
            "Mine",
            "-",
            "New Space",
            "Delete Space\u{2026}"
        ]
    );
    assert_eq!(
        many[2],
        MenuItem::new(SpacePick::Extra(7u8), "Mine"),
        "a pick of the window's own row keeps its value"
    );
    let one = titles(&rows(&look, 1, extra));
    assert_eq!(one.last().map(String::as_str), Some("New Space"));
}
