mod folder_act;
mod folder_parts;
mod folder_row;
mod folder_tree;
mod folders;
mod foot;
mod join;
mod label_editor;
mod lit;
mod pager;
mod panes;
mod swipe;
mod sync;
mod tile_menu;
mod tiles;

pub(super) use self::folder_act::{folder_places, known_labels, learn};
use self::folder_tree::{Show, arrange, scope};
use self::folders::FolderList;
pub(in crate::ui) use self::panes::place_icon;
use self::panes::{Favourites, PlaceList, counted_of, pins_of};
use self::tiles::{AccountTiles, tile_counts, tile_rows};
use crate::ui::style::css;
use dioxus::prelude::*;
use mail_ui_kit::live::use_live;
use mail_ui_kit::space::Handle;
use mail_ui_kit::spaces::{SpaceHead, SpacesFoot};
use mail_ui_kit::style as shared;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use ui_components::components::app::edge_peek::EdgePeek;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;
use ui_components::style::scope::use_scope;

/// Go to the place at `index`, from the first page of its list: the one way a click, a ⌘K pick
/// or a drop of the sidebar's own rows turns the window to another place.
pub(in crate::ui) fn go_to(mut shell: Signal<Shell>, mut pages: Signal<u32>, index: usize) {
    shell.write().select(index);
    pages.set(1);
}

/// The sidebar's work is done with what was just clicked in it: one open over the content closes,
/// even on the place the window is at already.
pub(super) fn chosen() {
    if let Some(side) = try_consume_context::<mail_ui_kit::side::Side>() {
        side.close_over();
    }
}

/// `common`, with the class that quietens a folder the person does not follow.
pub(super) fn dimmed(common: Common) -> Common {
    Common {
        extra_class: ExtraClass::parse(shared::dim).ok(),
        ..common
    }
}

/// The coloured sidebar.
#[component]
pub(super) fn Places(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    badges: Memo<Vec<Option<u64>>>,
    handle: Handle,
    side: mail_ui_kit::side::Side,
) -> Element {
    let spaces = handle.spaces();
    let space = spaces.read().current().clone();
    // Every account with its folders and labels, kept read by the client.
    let accounts = use_live(|| mail_core::client::query::Accounts);
    // The accounts Favourites, Folders and Labels are for. A memo, so a keystroke in the search
    // box — a shell change — lays out none of them again.
    let in_scope = use_memo(move || scope(&shell.read()));
    // The Space's pins counted and its pinned conversations, kept read: nothing here reads the
    // store while a frame is drawn.
    let pinned = use_live(move || {
        let accounts = accounts.read();
        let accounts = accounts
            .value()
            .map_or(&[][..], |accounts| accounts.as_slice());
        let labels = folder_act::known_labels(accounts);
        let named: Vec<(String, mail_domain::AccountId)> = accounts
            .iter()
            .map(|account| (account.address.clone(), account.id.clone()))
            .collect();
        pins_of(spaces.read().current(), in_scope(), &labels, &named)
    });
    let counted = use_memo(move || {
        pinned
            .read()
            .value()
            .map(|found| counted_of(found))
            .unwrap_or_default()
    });
    // Each tile's unread, counted as the client counts anything: read again as mail arrives.
    let tile_unread = use_live(move || {
        mail_core::client::query::Counts(
            spaces
                .read()
                .current()
                .payload
                .accounts
                .iter()
                .cloned()
                .map(tile_counts)
                .collect(),
        )
    });
    // The Space's account tiles, as the Space's accounts change or their counts do.
    let tiled = use_memo(move || {
        let accounts = accounts.read();
        let counts = tile_unread.read();
        tile_rows(
            accounts
                .value()
                .map_or(&[][..], |accounts| accounts.as_slice()),
            counts.value().map(|counted| counted.as_ref()),
            spaces.read().current(),
        )
    });
    // The labels drawn: only those of the accounts in scope.
    let drawn = use_memo(move || {
        accounts
            .read()
            .value()
            .map(|accounts| folder_act::labels_in(accounts, &in_scope()))
            .unwrap_or_default()
    });
    // Whether a message is waiting for its time on this Space's accounts: the Scheduled place is
    // drawn only then. Read again as a send is scheduled or taken back.
    let desk = try_use_context::<crate::compose::composer::Desk>();
    let held = use_live(move || mail_core::client::query::DraftsOf(in_scope()));
    let scheduled = use_memo(move || {
        // A send just held for later is a place before the client has read it back.
        if let Some(desk) = desk
            && desk
                .outbox
                .read()
                .as_ref()
                .is_some_and(|sent| sent.when != crate::compose::composer::When::Now)
        {
            return true;
        }
        held.read().value().is_some_and(|drafts| {
            !crate::compose::composer::scheduled_in(drafts.to_vec()).is_empty()
        })
    });
    // What the Drafts place says of a send in scope: that one failed and needs the person, else
    // that one keeps failing.
    let sends = use_live(move || mail_core::client::query::Unsent(in_scope()));
    let not_sent = use_memo(move || {
        let needs_person = held
            .read()
            .value()
            .is_some_and(|drafts| drafts.iter().any(|draft| draft.state.not_sent()));
        if needs_person {
            return Some(copy::aria::NOT_SENT);
        }
        sends
            .read()
            .value()
            .is_some_and(|sends| {
                sends
                    .iter()
                    .any(|send| matches!(send.what, mail_core::client::query::Held::Draft { .. }))
            })
            .then_some(copy::aria::NOT_SENT_YET)
    });
    // Which profile this window is of, said only where there are several.
    let profiles = mail_ui_kit::profiles::use_profiles();
    let profile = mail_ui_kit::profiles::named_apart(&profiles.read());
    let show = use_signal(|| Show::Followed);
    let folders = use_memo(move || {
        let accounts = accounts.read();
        let accounts = accounts
            .value()
            .map_or(&[][..], |accounts| accounts.as_slice());
        arrange(&folder_act::load(accounts, &in_scope()), show())
    });
    let folded = folders
        .read()
        .as_ref()
        .map(|section| section.labels.clone())
        .unwrap_or_default();
    let space_id = space.id;
    let counts_now = counted.read().clone();
    let pinned = side.in_column();
    use_context_provider(|| side);
    // A sideways swipe over the sidebar goes to the Space beside this one (`pager`): the
    // Space's name and its lists follow the fingers (`--space-dx`), and every switch slides
    // them in from the side the new Space stands on.
    let pager = pager::use_pager(handle);
    let carried = pager.offset(use_scope().resolved.motion);
    let swiping = carried.as_ref().map(|_| "live");
    let (slide_in, pulse) = pager
        .arrival()
        .map_or((None, None), |(class, pulse)| (Some(class), Some(pulse)));
    let moved = |base: &str| match &slide_in {
        Some(class) => format!("{base} {class}"),
        None => base.to_owned(),
    };
    // The current Space's name heads the sidebar, one Space or several: it says where you are.
    // The dots stand in the foot only once there are several to tell apart (the UI kit's `SpacesFoot`
    // draws none for one).
    //
    // A right click anywhere in the sidebar is the Space's menu, unless what it landed on has a
    // menu of its own: an account tile, a folder, a Space's dot. Each of those takes the click
    // (its `prevent_default`) before it reaches the head, the list or the foot.
    let space_menu = move |event: MouseEvent| {
        if !event.default_action_enabled() {
            return;
        }
        event.prevent_default();
        let at = event.client_coordinates();
        handle.open_menu(
            space_id,
            Point {
                x: Px(at.x as f32),
                y: Px(at.y as f32),
            },
        );
    };
    rsx! {
        // Hidden, the sidebar floats over the card from the edge while the pointer is there
        // (the UI kit's `EdgePeek`), and a click on the edge pins it again.
        EdgePeek {
            label: copy::aria::SIDEBAR,
            pinned,
            onpin: move |()| side.show(),
            open: side.over(),
            on_close: move |()| side.close_over(),
            common: Common {
                extra_class: ExtraClass::parse(css::side).ok(),
                mounted: Some(EventHandler::new(move |event: MountedEvent| pager.on_mounted(event))),
                ..Common::default()
            },
            // The current Space's name heads the sidebar, as a browser's does; a plain press on it
            // does nothing. Downloads stands at the row's right end, its list opening below it.
            div { class: css::side_head, oncontextmenu: space_menu,
                div { class: moved(css::side_title),
                    "data-swipe": swiping,
                    "data-pulse": pulse,
                    style: carried.clone(),
                    SpaceHead { handle }
                }
                mail_ui_kit::downloads::DownloadsButton { shell }
            }
            if let Some(name) = profile {
                div {
                    class: css::side_profile,
                    "aria-label": copy::aria::profile_shown(&name),
                    "{name}"
                }
            }
            div { class: moved(css::slide), oncontextmenu: space_menu,
                "data-swipe": swiping,
                "data-pulse": pulse,
                style: carried,
                AccountTiles { shell, pages, handle, rows: tiled() }
                Favourites { shell, pages, space: space.clone(), counted: counts_now }
                PlaceList { shell, pages, badges, folded, drawn: drawn(), scheduled: scheduled(), not_sent: not_sent() }
                if let Some(section) = folders() {
                    FolderList { shell, pages, badges, section, show }
                }
            }
            // Sync on the left, the Space dots once there are several, and one chevron on the
            // right that opens Tidy Up…, Settings and the sidebar's toggle (`foot::MoreMenu`). The foot's
            // own `+` is left out: the Space's menu holds New Space. Sync's mark says how fresh
            // the mail is, and warns when it is not (`sync`); beside it, a moon while a vacation
            // reply is on, and an arrow while a newer mailo is ready (`update`). Each end is a hold of mailo's own,
            // as wide as the other (`style/shell.css`), so the dots stand at the foot's centre
            // while each end fits its half; with every mark up in a narrow sidebar they give way.
            div { oncontextmenu: space_menu,
                SpacesFoot {
                    handle,
                    leading: rsx! {
                        div { class: css::foot_lead,
                            sync::SyncMark { shell }
                            mail_ui_kit::vacation_mark::VacationMark { shell }
                            crate::ui::update::UpdateMark {}
                        }
                    },
                    trailing: rsx! {
                        div { class: css::foot_end,
                            foot::MoreMenu { shell, pages, side }
                        }
                    },
                }
            }
        }
    }
}
#[cfg(test)]
mod client_tests;
#[cfg(test)]
mod folder_place_tests;
#[cfg(test)]
mod folder_store_tests;
#[cfg(test)]
mod folder_tests;
#[cfg(test)]
mod swipe_tests;
#[cfg(test)]
pub(in crate::ui) mod tests;
