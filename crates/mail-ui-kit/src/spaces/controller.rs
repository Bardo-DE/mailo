//! The controller: the Spaces as a signal, switching, editing, and writing.

use super::asker::Asker;
use super::open_menu::OpenMenu;
use crate::space::{Mail, Recall, Space, Spaces};
use dioxus::prelude::*;
use mail_domain::AccountId;
use std::cell::RefCell;
use std::rc::Rc;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use ui_components::style::space::list::{Refused, Removed, SlideIn, SpaceId, Switched};
use ui_components::style::space::look::SpaceLook;

/// The Spaces of one window, and what drives them. `Copy`: hand it to any handler or view.
///
/// Make one with [`use_spaces`] and pass `handle.look()` to the root's `Ds { look }`, which
/// cross-fades the frame to it over `--t-big`.
#[derive(Clone, Copy)]
pub struct SpacesHandle {
    pub(super) spaces: Signal<Spaces>,
    pub(super) editing: Signal<Option<SpaceId>>,
    pub(super) slide: Signal<Option<SlideIn>>,
    pub(super) menu: Signal<Option<OpenMenu>>,
    /// A new Space being named, not in the list until its name is kept ([`Self::begin_new`]).
    pub(super) pending: Signal<Option<Space>>,
    pub(super) keep: Callback<Spaces>,
    pub(super) here: Callback<(), Recall>,
    pub(super) arrived: Callback<Switched<Recall>>,
    /// The accounts the Spaces asked for, as they are given ([`Asker`]).
    given: CopyValue<UnboundedSender<(SpaceId, AccountId)>>,
}

impl std::fmt::Debug for SpacesHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SpacesHandle").finish_non_exhaustive()
    }
}

impl PartialEq for SpacesHandle {
    fn eq(&self, other: &Self) -> bool {
        self.spaces == other.spaces
    }
}

/// The window's Spaces.
///
/// - `init` builds the list once, at the first render: the stored Spaces
///   (`space::boot`).
/// - `keep` writes the list whenever a change is final: a switch, a pick, a closed part.
/// - `here` is where the app is now, remembered for the Space being left.
/// - `arrived` shows the place a switch restores, and is where the app slides its content
///   (`handle.slide()`).
pub fn use_spaces(
    init: impl FnOnce() -> Spaces,
    mut keep: impl FnMut(&Spaces) + 'static,
    mut here: impl FnMut() -> Recall + 'static,
    arrived: impl FnMut(Switched<Recall>) + 'static,
) -> SpacesHandle {
    let spaces = use_signal(init);
    let keep = use_callback(move |spaces: Spaces| keep(&spaces));
    let (given, arriving) = use_hook(|| {
        let (to, arriving) = unbounded_channel();
        (CopyValue::new(to), Rc::new(RefCell::new(Some(arriving))))
    });
    use_future(move || {
        let arriving = arriving.borrow_mut().take();
        async move {
            let Some(mut arriving) = arriving else {
                return;
            };
            while let Some((space, account)) = arriving.recv().await {
                take_in(spaces, keep, space, account);
            }
        }
    });
    SpacesHandle {
        spaces,
        editing: use_signal(|| None),
        slide: use_signal(|| None),
        menu: use_signal(|| None),
        pending: use_signal(|| None),
        keep,
        here: use_callback(move |()| here()),
        arrived: use_callback(arrived),
        given,
    }
}

/// Put `account` in `space` and write the list; nothing when it is there already, or the Space is
/// gone.
fn take_in(mut spaces: Signal<Spaces>, keep: Callback<Spaces>, space: SpaceId, account: AccountId) {
    let mut widened = false;
    spaces
        .write()
        .edit(space, |space| widened = space.payload.widen(account));
    if widened {
        keep.call(spaces.peek().clone());
    }
}

impl SpacesHandle {
    /// The list, as a signal to read in a view.
    #[must_use]
    pub fn spaces(&self) -> Signal<Spaces> {
        self.spaces
    }

    /// The look of the Space on screen: the root's `Ds { look }`.
    #[must_use]
    pub fn look(&self) -> SpaceLook {
        self.spaces.read().current().look.clone()
    }

    /// The Space on screen.
    #[must_use]
    pub fn current(&self) -> SpaceId {
        self.spaces.read().current().id
    }

    /// The Space on screen, asking for an account to be added.
    #[must_use]
    pub fn asker(&self) -> Asker {
        self.asker_of(self.spaces.peek().current().id)
    }

    /// `space`, asking for an account to be added.
    #[must_use]
    pub fn asker_of(&self, space: SpaceId) -> Asker {
        Asker {
            space,
            to: self.given.peek().clone(),
        }
    }

    /// Put `account`, which mailo has already, in the Space on screen.
    pub fn bring_in(&self, account: AccountId) {
        let current = self.spaces.peek().current().id;
        take_in(self.spaces, self.keep, current, account);
    }

    /// The edge the content slides in from after the last switch, for the app's `data-slide`.
    #[must_use]
    pub fn slide(&self) -> Option<SlideIn> {
        *self.slide.read()
    }

    /// The Space whose part is open, if any. A switch is refused meanwhile.
    #[must_use]
    pub fn editing(&self) -> Option<SpaceId> {
        *self.editing.read()
    }

    /// Switch to `id`: remember where the app is, show the Space, write the list, and tell the
    /// app to show the place it was left at. `None` while a part is open, for the current
    /// Space, or for none.
    #[must_use]
    pub fn switch(&self, id: SpaceId) -> Option<Switched<Recall>> {
        if self.editing().is_some() {
            return None;
        }
        let here = self.here.call(());
        let switched = self.spaces.write_unchecked().switch_to(id, here)?;
        self.arrive(&switched);
        Some(switched)
    }

    /// [`Self::switch`] to the Space at `index`.
    #[must_use]
    pub fn switch_index(&self, index: usize) -> Option<Switched<Recall>> {
        let id = self.spaces.read().at(index)?.id;
        self.switch(id)
    }

    /// "+" and New Space: name a Space over `payload` at `at` before there is one. The name field
    /// opens on a pending Space, "Space N" and tinted as [`Self::add`] would make it, which is in
    /// no list: Return with a name adds it, switches to it and writes; Escape or a click outside
    /// drops it, and nothing was added. Nothing happens while a part is open.
    pub fn begin_new(&self, payload: Mail, at: ui_components::base::geometry::units::Point) {
        if self.editing.peek().is_some() {
            return;
        }
        let mut probe = self.spaces.peek().clone();
        let id = probe.add(payload);
        let Some(draft) = probe.get(id).cloned() else {
            return;
        };
        let mut pending = self.pending;
        pending.set(Some(draft));
        self.show(id, at, super::open_menu::Showing::Name);
    }

    /// The new Space being named, if `id` is it.
    pub(super) fn pending_as(&self, id: SpaceId) -> Option<Space> {
        self.pending.read().clone().filter(|space| space.id == id)
    }

    /// Name the pending Space `name`.
    pub(super) fn rename_pending(&self, name: String) {
        let mut pending = self.pending;
        if let Some(space) = pending.write().as_mut() {
            space.name = name;
        }
    }

    /// Add the pending Space as it was named, switch to it and write; `None` when there is none,
    /// or its name is blank.
    pub(super) fn keep_pending(&self) -> Option<SpaceId> {
        let mut pending = self.pending;
        let draft = pending.peek().clone()?;
        if draft.name.trim().is_empty() {
            return None;
        }
        pending.set(None);
        let id = {
            let mut spaces = self.spaces.write_unchecked();
            let id = spaces.add(draft.payload);
            spaces.edit(id, |space| {
                space.name = draft.name;
                space.look = draft.look;
            });
            id
        };
        // Named, the field closes; then the switch, which a part held open refuses.
        let (mut menu, mut editing) = (self.menu, self.editing);
        editing.set(None);
        menu.set(None);
        if self.switch(id).is_none() {
            self.commit();
        }
        Some(id)
    }

    /// Add a Space over `payload` at once, switch to it and write. [`Self::begin_new`] is "+":
    /// it adds the Space only once it is named.
    pub fn add(&self, payload: Mail) -> SpaceId {
        let id = self.spaces.write_unchecked().add(payload);
        if self.switch(id).is_none() {
            self.commit();
        }
        id
    }

    /// Change `id` as it is edited: the frame follows, nothing is written until [`Self::commit`].
    pub fn change(&self, id: SpaceId, edit: impl FnOnce(&mut Space)) {
        self.spaces.write_unchecked().edit(id, edit);
    }

    /// Write the list.
    pub fn commit(&self) {
        self.keep.call(self.spaces.read().clone());
    }

    /// [`Self::change`] and [`Self::commit`]: one pick.
    pub fn apply(&self, id: SpaceId, edit: impl FnOnce(&mut Space)) {
        self.change(id, edit);
        self.commit();
    }

    /// Delete `id` (never the last) and write the list. When it was the Space on screen, the one
    /// that takes its place is shown as a switch would: `arrived` hears it, sliding in from the
    /// left. The window also drops the Space's Today.
    ///
    /// # Errors
    /// [`Refused`] when `id` is the last Space or is not one of them.
    pub fn delete(&self, id: SpaceId) -> Result<Removed<Mail>, Refused> {
        let was = self.current();
        let removed = self.spaces.write_unchecked().remove(id)?;
        if removed.now_current != was {
            let restore = self.spaces.read().recall().of(removed.now_current);
            let mut slide = self.slide;
            slide.set(Some(SlideIn::Left));
            self.arrived.call(Switched {
                from: id,
                to: removed.now_current,
                slide: SlideIn::Left,
                restore,
            });
        }
        self.commit();
        Ok(removed)
    }

    /// Another window wrote the file: take its list, unless a part is being edited, whose
    /// close writes over it.
    pub fn reload(&self, stored: Spaces) {
        if self.editing().is_none() && *self.spaces.peek() != stored {
            let mut spaces = self.spaces;
            spaces.set(stored);
        }
    }

    fn arrive(&self, switched: &Switched<Recall>) {
        let mut slide = self.slide;
        slide.set(Some(switched.slide));
        self.arrived.call(switched.clone());
        self.commit();
    }
}
