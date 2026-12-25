//! The File and Window menus of the menu bar. winit makes the application's own menu alone, and
//! on macOS ⌘W and ⌘M are the key equivalents of items in these two: without them neither key
//! does anything. Each item sends AppKit's own message to the window in front, so Close is the
//! red button's and the window is asked first in the same way.
#![allow(
    unsafe_code,
    reason = "objc2 marks a menu item's selector as unsafe to pass: AppKit sends it unchecked"
)]

use objc2::rc::Retained;
use objc2::runtime::Sel;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
use objc2_foundation::NSString;

/// What the two menus and their items say.
#[derive(Debug, Clone, Copy)]
pub struct Words {
    pub file: &'static str,
    pub close: &'static str,
    pub window: &'static str,
    pub minimize: &'static str,
    pub zoom: &'static str,
    pub all_to_front: &'static str,
}

/// Adds File and Window to the menu bar, where they are not in it yet; AppKit lists the open
/// windows under Window itself. False, changing nothing, off the main thread or before the event
/// loop has made the menu bar.
pub fn add(words: Words) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    let app = NSApplication::sharedApplication(mtm);
    if app.windowsMenu().is_some() {
        return true;
    }
    let Some(bar) = app.mainMenu() else {
        return false;
    };
    bar.addItem(&holding(&menu(
        mtm,
        words.file,
        &[(words.close, sel!(performClose:), "w")],
    )));
    let window = menu(
        mtm,
        words.window,
        &[
            (words.minimize, sel!(performMiniaturize:), "m"),
            (words.zoom, sel!(performZoom:), ""),
            (words.all_to_front, sel!(arrangeInFront:), ""),
        ],
    );
    bar.addItem(&holding(&window));
    app.setWindowsMenu(Some(&window));
    true
}

/// A menu of `items`: each its title, the message it sends to the first responder that takes it,
/// and the key that does the same with ⌘ held (none when empty).
fn menu(mtm: MainThreadMarker, title: &str, items: &[(&str, Sel, &str)]) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    for (title, action, key) in items {
        // SAFETY: each selector passed is one AppKit's windows or application implement as an
        // action, taking the sender alone.
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &NSString::from_str(title),
                Some(*action),
                &NSString::from_str(key),
            )
        };
        menu.addItem(&item);
    }
    menu
}

/// The menu bar's item that opens `menu`.
fn holding(menu: &NSMenu) -> Retained<NSMenuItem> {
    let item = NSMenuItem::new(menu.mtm());
    item.setSubmenu(Some(menu));
    item
}
