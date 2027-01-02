//! Favourites, the places and labels.

use super::lit::{Landing, Under, lit};
use crate::ui::style::css;
use dioxus::prelude::*;
use mail_core::client::query::{self};
use mail_domain::*;
use mail_logic::mailbox_filter::{for_role, pending_snooze};
use mail_ui_kit::account_face::initial;
use mail_ui_kit::common::tagged;
use mail_ui_kit::motion::{drag, motion};
use mail_ui_kit::space::{Pinned, Space};
use mail_ui_kit::text::sender;
use mail_ui_kit::view::{
    Place, Shell, SideList, Source, folder_of, is_label_place, is_vips, saved_of,
};
use mail_ui_model::copy;
use ui_components::base::press::{PointerButton, Press};
use ui_components::base::vocab::RowState;
use ui_components::components::content::avatar::{AvatarFace, AvatarShape, AvatarSize, AvatarTone};
use ui_components::components::controls::badge::{Badge, BadgeContent, BadgeTone};
use ui_components::components::lists::list::model::{ListItem, ListStyle};
use ui_components::components::lists::row::row::RowMounted;
use ui_components::components::menus::item::item::{MenuImage, MenuItem};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;
use ui_components::style::tokens::person::PersonSwatch;

/// The most pinned conversations Favourites shows: the most recently pinned. Every pinned
/// conversation is in Pinned.
pub(super) const FAVOURITES_SHOWN: u32 = 8;

/// A pinned conversation as Favourites draws it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Favourite {
    pub thread: ThreadId,
    pub title: String,
    pub initial: char,
    pub unread: bool,
}

#[derive(Clone, PartialEq, Default)]
pub(super) struct Counts {
    /// The Space's pinned people and searches: each one's unread count.
    pub pins: Vec<u64>,
    /// The pinned conversations in the Space's accounts, most recently pinned first.
    pub pinned: Vec<Favourite>,
}

/// What Favourites needs read for `space`: its pins as filters, as the labels and accounts it is
/// told of resolve them, in the accounts of `scope`.
pub(super) fn pins_of(
    space: &Space,
    scope: mail_ui_kit::space::Scope,
    labels: &[(String, LabelId)],
    accounts: &[(String, mail_domain::AccountId)],
) -> query::Pins {
    let known = mail_logic::query::Known { labels, accounts };
    query::Pins {
        scope,
        pins: space
            .payload
            .pins
            .iter()
            .map(|pin| pin_filter(pin, &known))
            .collect(),
        shown: FAVOURITES_SHOWN,
    }
}

/// [`Counts`] as Favourites draws what [`pins_of`] read.
pub(super) fn counted_of(found: &query::Pinned) -> Counts {
    Counts {
        pins: found.unread.clone(),
        pinned: found
            .threads
            .iter()
            .map(|summary| Favourite {
                thread: summary.id,
                title: titled(&summary.subject),
                initial: initial(&sender(summary)),
                unread: summary.read == ReadState::Unread,
            })
            .collect(),
    }
}

/// A conversation's subject as a sidebar row says it.
pub(super) fn titled(subject: &str) -> String {
    mail_domain::subject_or_none(subject).into_owned()
}

fn pin_filter(pin: &Pinned, known: &mail_logic::query::Known<'_>) -> Filter {
    match pin {
        Pinned::Person { email, .. } => Filter::From(TextMatch::Contains(email.clone())),
        Pinned::Search { query, .. } => {
            mail_logic::query::parse_with(query, &jiff::tz::TimeZone::system(), known)
        }
    }
}

/// A sidebar row's face: one letter on the `index`th swatch, the sidebar's rounded square.
pub(super) fn face(initial: char, index: usize) -> AvatarFace {
    AvatarFace {
        initial,
        size: AvatarSize::Size16,
        tone: AvatarTone::Account(PersonSwatch::nth(index).colour()),
        shape: AvatarShape::Square,
    }
}

/// A built-in place's glyph, found by what the place lists rather than by what it is called: the
/// sidebar's and ⌘K's. The VIPs place by its key, since what it lists is whoever they are.
pub(in crate::ui) fn place_icon(place: &Place) -> Icon {
    if is_vips(place) {
        return mail_ui_kit::vip::GLYPH;
    }
    let source = &place.source;
    let role = |role: MailboxRole| *source == Source::Mail(for_role(role));
    match source {
        Source::Drafts => Icon::FilePen,
        Source::Waiting => Icon::Bell,
        Source::History => Icon::RotateLeft,
        // Not Snoozed's clock: what is here is on its way out.
        Source::Scheduled => Icon::ArrowUpRight,
        Source::Mail(Filter::Starred(Star::Starred)) => Icon::Star,
        Source::Mail(Filter::Pinned) => Icon::Pin,
        Source::Mail(filter) if *filter == pending_snooze() => Icon::Clock,
        _ if role(MailboxRole::Inbox) => Icon::Inbox,
        _ if role(MailboxRole::Archive) => Icon::Archive,
        _ if role(MailboxRole::Trash) => Icon::Trash,
        _ if role(MailboxRole::Sent) => Icon::Send,
        _ if role(MailboxRole::Spam) => Icon::OctagonAlert,
        _ => Icon::Tag,
    }
}

/// An unread count as a badge holds it.
fn count_of(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// A place list's keys: its section headings and its places by index.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum PlaceKey {
    Head(&'static str),
    Place(usize),
}

#[component]
pub(super) fn PlaceList(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    badges: Memo<Vec<Option<u64>>>,
    folded: Vec<LabelId>,
    /// The labels of the accounts in scope: no other account's label is drawn.
    drawn: Vec<LabelId>,
    /// Whether a message is waiting for its time in this Space, which is when Scheduled is drawn.
    scheduled: bool,
    /// Whether a send in scope failed and needs the person, which Drafts says.
    not_sent: Option<&'static str>,
) -> Element {
    let places = shell.read().places.clone();
    // Labels, folders and then saved views follow the default places; folders are drawn under
    // Folders.
    let split = places
        .iter()
        .position(|place| {
            is_label_place(place) || folder_of(place).is_some() || saved_of(place).is_some()
        })
        .unwrap_or(places.len());
    let views: Vec<(usize, String)> = places
        .iter()
        .enumerate()
        .filter(|(_, place)| saved_of(place).is_some())
        .map(|(index, place)| (index, place.name.clone()))
        .collect();
    // Only the scope's labels, as Folders draws only the scope's folders. A label that is also a
    // mailbox is drawn once, under Folders. See `folder_tree::arrange`.
    let labels: Vec<(usize, String)> = places
        .iter()
        .enumerate()
        .skip(split)
        .filter(|(_, place)| match &place.source {
            Source::Mail(Filter::HasLabel(id)) => drawn.contains(id) && !folded.contains(id),
            _ => false,
        })
        .map(|(index, place)| (index, place.name.clone()))
        .collect();
    // mailo's own places, History among them. Scheduled only while a message is waiting, and
    // the VIPs only while someone is one, drawn under the Inbox as the Mac draws them.
    let anyone = !shell.read().vips.is_empty();
    let mut own: Vec<usize> = (0..split)
        .filter(|index| scheduled || places[*index].source != Source::Scheduled)
        .filter(|index| !is_vips(&places[*index]))
        .collect();
    if let Some(vips) = (0..split).find(|index| anyone && is_vips(&places[*index])) {
        own.insert(own.len().min(1), vips);
    }
    let selected = shell.read().selected;
    let listed = |index: usize| {
        own.contains(&index)
            || labels.iter().any(|(at, _)| *at == index)
            || views.iter().any(|(at, _)| *at == index)
    };
    let mut items = vec![ListItem::heading(
        PlaceKey::Head("places"),
        rsx! { SectionHeader { title: copy::headers::PLACES } },
    )];
    for index in &own {
        let place = &places[*index];
        items.push(place_item(
            *index,
            mail_ui_kit::view::place_name(place),
            place_icon(place),
            shell,
            pages,
            badges,
            not_sent.filter(|_| place.source == Source::Drafts),
        ));
    }
    if !labels.is_empty() {
        items.push(ListItem::heading(
            PlaceKey::Head("labels"),
            rsx! { SectionHeader { title: copy::headers::LABELS } },
        ));
        for (index, name) in &labels {
            items.push(place_item(
                *index,
                name,
                Icon::Tag,
                shell,
                pages,
                badges,
                None,
            ));
        }
    }
    if !views.is_empty() {
        items.push(ListItem::heading(
            PlaceKey::Head("views"),
            rsx! { SectionHeader { title: copy::headers::VIEWS } },
        ));
        for (index, name) in &views {
            items.push(place_item(
                *index,
                name,
                Icon::Search,
                shell,
                pages,
                badges,
                None,
            ));
        }
    }
    rsx! {
        List::<PlaceKey> {
            label: copy::aria::PLACES,
            items,
            style: ListStyle::SourceList,
            cursor: (listed(selected) && shell.read().from_side().is_none()).then_some(PlaceKey::Place(selected)),
            onselect: move |key: PlaceKey| {
                if let PlaceKey::Place(index) = key {
                    super::go_to(shell, pages, index);
                }
            },
            // Arrows move through the places; Return or Space settles on one.
            onpick: move |key: PlaceKey| {
                if let PlaceKey::Place(index) = key {
                    super::go_to(shell, pages, index);
                    super::chosen();
                }
            },
        }
    }
}

/// One place's row: the UI kit's `Row` in the source list, its unread count a badge, outlined while
/// a dragged row could land on it and lit under the pointer.
fn place_item(
    index: usize,
    name: &str,
    icon: Icon,
    shell: Signal<Shell>,
    pages: Signal<u32>,
    badges: Memo<Vec<Option<u64>>>,
    not_sent: Option<&'static str>,
) -> ListItem<PlaceKey> {
    let content = rsx! {
        PlaceRow { index, name: name.to_owned(), icon, shell, pages, badges, not_sent }
    };
    ListItem::row(PlaceKey::Place(index), name, content)
}

/// What a right click on a place's row offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowPick {
    /// The search panel, on what the place holds.
    Search,
    EditLabel,
    RenameLabel,
    DeleteLabel,
    ClearHistory,
    /// Keep a saved view in this Space's Favourites, or let it go.
    Favourite,
}

#[component]
fn PlaceRow(
    index: usize,
    name: String,
    icon: Icon,
    shell: Signal<Shell>,
    pages: Signal<u32>,
    badges: Memo<Vec<Option<u64>>>,
    not_sent: Option<&'static str>,
) -> Element {
    let on = shell.read().place_selected(index);
    let count = badges().get(index).copied().flatten();
    let state = use_hook(motion);
    let accepts = state.is_some_and(|state| {
        let shell = shell.read();
        let place = shell.places.get(index);
        place.is_some_and(|place| drag::accepts(&state.drag.read(), place))
    });
    let drop = state.map_or(DropState::Idle, |state| drop_of(&state, index, accepts));
    // A label's row wears the label's colour, and its right-click menu edits it.
    let mut editing = use_signal(|| false);
    let mut renaming = use_signal(|| false);
    // Delete Label… asks, once what it would take the label off has been counted.
    let mut deleting = use_signal(|| None::<mail_core::client::label::Carried>);
    let mut menu_at = use_signal(|| None::<Rect>);
    let mut kept = use_signal(|| 0u32);
    let row_ref = use_signal(|| None::<MountedRef>);
    let wanted =
        use_memo(
            move || match shell.read().places.get(index).map(|place| &place.source) {
                Some(Source::Mail(Filter::HasLabel(id))) => Some(*id),
                _ => None,
            },
        );
    // Read again once a colour is kept, or the labels change, so the row wears it.
    let read = use_resource(move || {
        let _kept = kept();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::LABELS);
        let wanted = wanted();
        let client = mail_ui_kit::live::client();
        async move {
            match wanted {
                Some(id) => super::label_editor::label_of(&client, id).await,
                None => None,
            }
        }
    });
    let label = read.read().clone().flatten();
    let hue = label.as_ref().and_then(|label| label.color);
    let leading = match hue {
        Some(hue) => RowLeading::Element(rsx! {
            span { class: css::label_hue, "data-hue": hue.as_str(),
                ui_components::style::icon::render::Glyph { icon, size: IconSize::Compact }
            }
        }),
        None => RowLeading::Icon(icon),
    };
    let accessory = match (not_sent, &label, count) {
        // The triangle of a send that has not gone, before the count.
        (Some(mark), ..) => Accessory::Slot(rsx! {
            mail_ui_kit::kept::NotSentMark { name: mark.to_owned() }
            if let Some(count) = count {
                Badge { content: BadgeContent::Number(count_of(count)), tone: BadgeTone::Quiet, size: ControlSize::Small }
            }
        }),
        (None, Some(_), Some(count)) => Accessory::Slot(rsx! {
            Badge { content: BadgeContent::Number(count_of(count)), tone: BadgeTone::Quiet, size: ControlSize::Small }
        }),
        (None, Some(_), None) => Accessory::None,
        (None, None, count) => {
            count.map_or(Accessory::None, |count| Accessory::Badge(count_of(count)))
        }
    };
    // What a right click offers: the search panel on what the place holds, and a label's editor.
    let term = {
        let shell = shell.read();
        let place = shell.places.get(index);
        place.and_then(|place| mail_ui_kit::quick::search_of(place, &shell.labels))
    };
    let history = shell
        .read()
        .places
        .get(index)
        .is_some_and(|place| place.source == Source::History);
    // A saved view as a Favourite keeps it: its search in words. A view the search words cannot
    // say (a folder, an account) has no such row.
    let spaces = try_use_context::<mail_ui_kit::space::Handle>();
    let pin = {
        let shell = shell.read();
        shell.places.get(index).and_then(saved_of).and_then(|view| {
            let query = mail_ui_kit::saved::written(
                &view.filter,
                &shell.known(),
                &jiff::tz::TimeZone::system(),
            )?;
            Some(Pinned::Search {
                name: view.name.clone(),
                query,
            })
        })
    };
    let favourite = spaces.zip(pin);
    let offers = term.is_some() || label.is_some() || history || favourite.is_some();
    let menu = menu_at().filter(|_| offers).map(|at| {
        let search = term.as_ref().map(|_| {
            MenuItem::new(RowPick::Search, copy::menus::SEARCH_FOR)
                .with_image(MenuImage::Icon(Icon::Search))
        });
        let edit = label.as_ref().map(|_| {
            MenuItem::new(RowPick::EditLabel, copy::menus::EDIT_LABEL)
                .with_image(MenuImage::Icon(Icon::Pen))
        });
        let named = label.as_ref().map(|_| {
            [
                MenuItem::new(RowPick::RenameLabel, copy::menus::RENAME_LABEL)
                    .with_image(MenuImage::Icon(Icon::Pen)),
                MenuItem::new(RowPick::DeleteLabel, copy::menus::DELETE_LABEL)
                    .with_image(MenuImage::Icon(Icon::Trash)),
            ]
        });
        let labelled = label.as_ref().map(|label| (label.id, label.name.clone()));
        let clear = history.then(|| {
            MenuItem::new(RowPick::ClearHistory, copy::menus::CLEAR_HISTORY)
                .with_image(MenuImage::Icon(Icon::Trash))
        });
        let kept = favourite.as_ref().map(|(handle, pin)| {
            let words = if handle.spaces().read().current().payload.holds(pin) {
                copy::menus::REMOVE_FROM_FAVOURITES
            } else {
                copy::menus::ADD_TO_FAVOURITES
            };
            MenuItem::new(RowPick::Favourite, words).with_image(MenuImage::Icon(Icon::Pin))
        });
        let favourite = favourite.clone();
        let term = term.clone();
        rsx! {
            Menu::<RowPick> {
                placement: MenuPlacement::Context,
                anchor: mail_ui_kit::menu::anchor_for(row_ref(), Some(at)),
                items: search
                    .into_iter()
                    .chain(edit)
                    .chain(named.into_iter().flatten())
                    .chain(kept)
                    .chain(clear)
                    .collect::<Vec<_>>(),
                common: Common {
                    aria_label: Some(copy::aria::actions_for(&name)),
                    ..Common::default()
                },
                onpick: move |pick: RowPick| {
                    menu_at.set(None);
                    match pick {
                        RowPick::Search => {
                            if let Some(term) = &term {
                                mail_ui_kit::summon::summon_for(shell, term);
                            }
                        }
                        RowPick::EditLabel => editing.set(true),
                        RowPick::RenameLabel => renaming.set(true),
                        RowPick::DeleteLabel => {
                            if let Some((id, named)) = labelled.clone() {
                                let client = mail_ui_kit::live::client();
                                let motion = mail_ui_kit::motion::motion();
                                spawn(async move {
                                    match client.label().carried(id).await {
                                        Ok(carried) => deleting.set(Some(carried)),
                                        // A label that is a folder is refused before the question.
                                        Err(why) => mail_ui_kit::motion::tell_through(
                                            motion,
                                            super::label_editor::refused(&why, &named),
                                        ),
                                    }
                                });
                            }
                        }
                        RowPick::ClearHistory => mail_ui_kit::history::ask_clear(shell),
                        RowPick::Favourite => {
                            if let Some((handle, pin)) = favourite.clone() {
                                handle.apply(handle.current(), |space| space.payload.toggle(pin));
                            }
                        }
                    }
                },
                onclose: move |()| menu_at.set(None),
            }
        }
    });
    let said = count.map(|count| copy::aria::with_unread(&name, count));
    let said = if let Some(mark) = not_sent {
        let row = said.unwrap_or_else(|| name.clone());
        Some(copy::aria::with_mark(&row, mark))
    } else {
        said
    };
    let editor = match (&label, editing()) {
        (Some(label), true) => rsx! {
            super::label_editor::LabelEditor {
                label: label.clone(),
                anchor: row_ref(),
                on_change: move |_| kept += 1,
                on_close: move |()| editing.set(false),
            }
        },
        _ => rsx! {},
    };
    let rename = match (&label, renaming()) {
        (Some(label), true) => rsx! {
            super::label_editor::LabelRename {
                label: label.clone(),
                anchor: row_ref(),
                on_close: move |()| renaming.set(false),
            }
        },
        _ => rsx! {},
    };
    let delete = match (&label, deleting()) {
        (Some(label), Some(carried)) => rsx! {
            super::label_editor::LabelDelete {
                label: label.clone(),
                carried,
                on_close: move |()| deleting.set(None),
            }
        },
        _ => rsx! {},
    };
    rsx! {
        Row {
            leading,
            title: name.clone(),
            common: Common {
                aria_label: said,
                ..tagged("place", name.clone())
            },
            accessory,
            onmounted: RowMounted::new(move |event: MountedEvent| { let mut at = row_ref; at.set(Some(MountedRef(event.data()))); }),
            state: RowState {
                selection: on,
                drop,
                ..RowState::default()
            },
            onclick: move |press: Press| {
                // A right click is the row's menu, at the pointer, the row having no ⋯ of its own.
                // The row has taken the event's default, so the Space's menu
                // around the sidebar does not open as well.
                if offers && press.button == PointerButton::Secondary {
                    menu_at.set(Some(Rect {
                        origin: press.at,
                        size: Size { width: Px(0.0), height: Px(0.0) },
                    }));
                    return;
                }
                super::go_to(shell, pages, index);
                super::chosen();
            },
            onpointerenter: move |_| {
                if accepts {
                    drag::over(Some(index), index);
                }
            },
            onpointerleave: move |_| drag::over(None, index),
        }
        {menu}
        {editor}
        {rename}
        {delete}
    }
}

/// A place's part in a drag: outlined while a dragged row could land on it, lit under the
/// pointer.
fn drop_of(state: &mail_ui_kit::motion::Motion, index: usize, accepts: bool) -> DropState {
    match &*state.drag.read() {
        drag::Drag::Live { target, .. } if accepts => lit(
            Landing::Possible,
            if *target == Some(index) {
                Under::Yes
            } else {
                Under::No
            },
        ),
        _ => lit(Landing::Impossible, Under::No),
    }
}

/// A Favourites row's key: a pinned conversation, or one of the Space's pinned people and
/// searches by its place in the Space's list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum FavouriteKey {
    Head,
    Thread(ThreadId),
    Pin(usize),
}

/// Favourites, at the top of the sidebar: the conversations pinned most recently, then the
/// Space's pinned people and searches. Drawn only once something is pinned. A conversation with
/// unread mail is drawn heavier, and a person or search is badged only while it holds unread.
#[component]
pub(super) fn Favourites(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    space: Space,
    counted: Counts,
) -> Element {
    // Only which pinned conversation is open is read, so another write to the shell (a key in
    // the search box) does not draw Favourites again.
    let open = use_memo(move || shell.read().selected_in(SideList::Favourites));
    // No pins, no heading: a source list does not show an empty group.
    if counted.pinned.is_empty() && space.payload.pins.is_empty() {
        return rsx! {};
    }
    let mut items = vec![ListItem::heading(
        FavouriteKey::Head,
        rsx! { SectionHeader { title: copy::headers::FAVOURITES } },
    )];
    for (index, pinned) in counted.pinned.iter().enumerate() {
        let thread = pinned.thread;
        let content = rsx! {
            Row {
                leading: RowLeading::Avatar(face(pinned.initial, index)),
                title: pinned.title.clone(),
                common: tagged("favourite", pinned.title.clone()),
                state: RowState {
                    selection: open() == Some(thread),
                    emphasis: pinned.unread,
                    ..RowState::default()
                },
                onclick: move |_| {
                    shell.write().open_from(thread, SideList::Favourites);
                    super::chosen();
                },
            }
        };
        items.push(ListItem::row(
            FavouriteKey::Thread(thread),
            pinned.title.clone(),
            content,
        ));
    }
    let first = counted.pinned.len();
    for (index, pin) in space.payload.pins.iter().enumerate() {
        let name = match pin {
            Pinned::Person { name, .. } | Pinned::Search { name, .. } => name.clone(),
        };
        let query = match pin {
            Pinned::Person { email, .. } => format!("from:{email}"),
            Pinned::Search { query, .. } => query.clone(),
        };
        let n = counted.pins.get(index).copied().unwrap_or(0);
        let content = rsx! {
            PinRow {
                pin: pin.clone(),
                name: name.clone(),
                at: first + index + 3,
                unread: n,
                space: space.id,
                onopen: move |()| {
                    shell.write().search_for(query.clone());
                    pages.set(1);
                    super::chosen();
                },
            }
        };
        items.push(ListItem::row(FavouriteKey::Pin(index), name, content));
    }
    rsx! {
        List::<FavouriteKey> {
            label: copy::aria::FAVOURITES,
            items,
            style: ListStyle::SourceList,
        }
    }
}

/// A pinned person or search: a press searches for it, and a right click offers to let it go.
#[component]
fn PinRow(
    pin: Pinned,
    name: String,
    /// Which swatch its face is drawn on.
    at: usize,
    unread: u64,
    space: mail_ui_kit::space::SpaceId,
    onopen: EventHandler<()>,
) -> Element {
    let spaces = try_use_context::<mail_ui_kit::space::Handle>();
    let mut menu_at = use_signal(|| None::<Rect>);
    let row_ref = use_signal(|| None::<MountedRef>);
    let menu = menu_at().map(|placed| {
        let pin = pin.clone();
        rsx! {
            Menu::<RowPick> {
                placement: MenuPlacement::Context,
                anchor: mail_ui_kit::menu::anchor_for(row_ref(), Some(placed)),
                items: vec![
                    MenuItem::new(RowPick::Favourite, copy::menus::REMOVE_FROM_FAVOURITES)
                        .with_image(MenuImage::Icon(Icon::Pin)),
                ],
                common: Common {
                    aria_label: Some(copy::aria::actions_for(&name)),
                    ..Common::default()
                },
                onpick: move |_: RowPick| {
                    menu_at.set(None);
                    if let Some(handle) = spaces {
                        let pin = pin.clone();
                        handle.apply(space, |space| space.payload.toggle(pin));
                    }
                },
                onclose: move |()| menu_at.set(None),
            }
        }
    });
    rsx! {
        Row {
            leading: RowLeading::Avatar(face(initial(&name), at)),
            title: name.clone(),
            accessory: if unread > 0 { Accessory::Badge(count_of(unread)) } else { Accessory::None },
            onmounted: RowMounted::new(move |event: MountedEvent| {
                let mut row_ref = row_ref;
                row_ref.set(Some(MountedRef(event.data())));
            }),
            onclick: move |press: Press| {
                if press.button == PointerButton::Secondary {
                    menu_at.set(Some(Rect {
                        origin: press.at,
                        size: Size { width: Px(0.0), height: Px(0.0) },
                    }));
                    return;
                }
                onopen.call(());
            },
        }
        {menu}
    }
}
