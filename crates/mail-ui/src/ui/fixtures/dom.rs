use super::super::app::App;
use crate::reader::reading::Reader;
use dioxus::core::{NoOpMutations, VirtualDom};
use dioxus::prelude::*;
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_ui_kit::view::Shell;
use std::sync::Arc;
use ui_components::prelude::*;

/// The shell's markup, rendered from the real components against a real database.
///
/// `rebuild_in_place` proved the components *run*; it never looked at what they produced.
/// This does, which is the difference between "no panic" and "there is a list on the page".
///
/// The client reads asynchronously, so the first frame shows what it has not read yet as empty:
/// the page is drawn once the dom has gone quiet.
pub(in crate::ui) async fn markup(store: Arc<Store>) -> String {
    let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
    dom.rebuild_in_place();
    super::settle_quiet(&mut dom).await;
    dioxus_ssr::render(&dom)
}

/// The value of `name` on the window's the UI kit root (`div.ds`), as the first frame or a later
/// render has it: what the frame is painted as, read the way a browser would.
pub(in crate::ui) fn root_attr(page: &str, name: &str) -> Option<String> {
    let at = page.find("<div class=\"ds\"")?;
    let tag = &page[at..at + page[at..].find('>')?];
    let needle = format!(" {name}=\"");
    let from = tag.find(&needle)? + needle.len();
    let value = &tag[from..];
    Some(value[..value.find('"')?].to_owned())
}

/// Run what a render left queued (effects, woken tasks) and draw again, until nothing is left
/// or a few rounds have passed: a the UI kit menu or toast asked for in one render is placed in the
/// root's overlay by an effect, and only drawn on the render after it.
pub(in crate::ui) fn drain(dom: &mut VirtualDom) {
    for _ in 0..8 {
        dom.process_events();
        dom.render_immediate(&mut NoOpMutations);
    }
}

/// [`drain`], keeping the attributes those renders set: what a the UI kit overlay (a palette, a
/// menu) drew on the renders after the one that asked for it.
pub(in crate::ui) fn drain_seen(dom: &mut VirtualDom) -> Seen {
    let mut seen = Seen::default();
    for _ in 0..8 {
        dom.process_events();
        dom.render_immediate(&mut seen);
    }
    seen
}

/// Renders the reader pane on the first thread in the store.
///
/// `App` owns its own `Shell` signal, so nothing outside it can open a conversation; the
/// reader is reached by rendering it directly, which is also the only way to look at the
/// half of the shell an empty selection never shows.
#[component]
fn ReaderHarness(thread: ThreadId) -> Element {
    let shell = use_signal(Shell::default);
    // The reader draws the UI kit's components, which read the `Ds` root's scope.
    rsx! {
        Ds { appearance: Appearance::default(), material: Material::Window,
            div { class: "app",
                div { class: "places" }
                div { class: "list" }
                div { class: "reader", Reader { thread, shell } }
            }
        }
    }
}

/// The thread whose subject contains `needle`.
pub(in crate::ui) async fn thread_like(store: &Store, needle: &str) -> ThreadId {
    let mut read = store.read().await.unwrap();
    mail_core::client::testing::core::read::threads(
        &mut read,
        &Query {
            filter: Filter::All,
            sort: Sort {
                property: Property::Date,
                dir: SortDir::Desc,
            },
            page: PageReq {
                after: None,
                limit: 50,
            },
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap()
    .items
    .into_iter()
    .find(|t| t.subject.contains(needle))
    .unwrap_or_else(|| panic!("no thread matching {needle:?} in the fixture"))
    .id
}

/// The reader pane's markup for one thread.
pub(in crate::ui) async fn reader_markup(store: Arc<Store>, thread: ThreadId) -> String {
    let mut dom = VirtualDom::new_with_props(ReaderHarness, ReaderHarnessProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store));
    dom.rebuild_in_place();
    super::settle_quiet(&mut dom).await;
    dioxus_ssr::render(&dom)
}

/// A keyboard event that can be handed to `VirtualDom::handle_event`.
///
/// Written by hand rather than through `SerializedKeyboardData`, which is behind a feature
/// flag: six trivial methods is a smaller dependency than a feature.
#[derive(Debug, Clone)]
pub(in crate::ui) struct FakeKey(pub(in crate::ui) &'static str);

impl dioxus::html::point_interaction::ModifiersInteraction for FakeKey {
    fn modifiers(&self) -> dioxus::html::input_data::keyboard_types::Modifiers {
        dioxus::html::input_data::keyboard_types::Modifiers::empty()
    }
}

impl dioxus::html::HasKeyboardData for FakeKey {
    fn key(&self) -> dioxus::html::input_data::keyboard_types::Key {
        self.0
            .parse()
            .unwrap_or(dioxus::html::input_data::keyboard_types::Key::Character(
                self.0.to_owned(),
            ))
    }
    fn code(&self) -> dioxus::html::input_data::keyboard_types::Code {
        dioxus::html::input_data::keyboard_types::Code::Unidentified
    }
    fn location(&self) -> dioxus::html::input_data::keyboard_types::Location {
        dioxus::html::input_data::keyboard_types::Location::Standard
    }
    fn is_auto_repeating(&self) -> bool {
        false
    }
    fn is_composing(&self) -> bool {
        false
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// What a text box contains after someone has typed in it.
///
/// The search box reads `e.value()` and nothing else, so everything below it is the minimum
/// `HasFormData` asks for. Added because the search box is the one control whose behaviour
/// depends on state loaded from the store — `label:` resolves against an index the component
/// fills on mount — and a test that sets `Shell::search` directly would skip exactly that.
#[derive(Debug, Clone)]
pub(in crate::ui) struct Typed(pub(in crate::ui) String);

impl dioxus::html::HasFileData for Typed {
    /// A search box has no files attached to it.
    fn files(&self) -> Vec<dioxus::html::FileData> {
        Vec::new()
    }
}

impl dioxus::html::HasFormData for Typed {
    fn value(&self) -> String {
        self.0.clone()
    }
    fn valid(&self) -> bool {
        true
    }
    fn values(&self) -> Vec<(String, dioxus::html::FormValue)> {
        Vec::new()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// A click with nothing but the primary button. The handlers these tests drive ignore the
/// coordinates; the converter still has to produce a [`dioxus::html::MouseData`].
#[derive(Debug, Clone)]
struct FakeClick(dioxus::html::input_data::MouseButton);

impl dioxus::html::point_interaction::ModifiersInteraction for FakeClick {
    fn modifiers(&self) -> dioxus::html::input_data::keyboard_types::Modifiers {
        dioxus::html::input_data::keyboard_types::Modifiers::empty()
    }
}

impl dioxus::html::point_interaction::InteractionLocation for FakeClick {
    fn client_coordinates(&self) -> dioxus::html::geometry::ClientPoint {
        dioxus::html::geometry::ClientPoint::new(0.0, 0.0)
    }
    fn screen_coordinates(&self) -> dioxus::html::geometry::ScreenPoint {
        dioxus::html::geometry::ScreenPoint::new(0.0, 0.0)
    }
    fn page_coordinates(&self) -> dioxus::html::geometry::PagePoint {
        dioxus::html::geometry::PagePoint::new(0.0, 0.0)
    }
}

impl dioxus::html::point_interaction::InteractionElementOffset for FakeClick {
    fn element_coordinates(&self) -> dioxus::html::geometry::ElementPoint {
        dioxus::html::geometry::ElementPoint::new(0.0, 0.0)
    }
}

impl dioxus::html::point_interaction::PointerInteraction for FakeClick {
    fn trigger_button(&self) -> Option<dioxus::html::input_data::MouseButton> {
        Some(self.0)
    }
    fn held_buttons(&self) -> dioxus::html::input_data::MouseButtonSet {
        dioxus::html::input_data::MouseButtonSet::empty()
    }
}

impl dioxus::html::HasMouseData for FakeClick {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// The renderer's job, done by the tests instead.
///
/// `handle_event` hands a listener a `PlatformEventData` and a global converter turns it
/// into the typed data the handler expects. A renderer installs one; a test has no renderer,
/// so without this every dispatched event panics on a failed downcast. Keyboard, form and
/// click are converted, because those are the events these tests send.
struct TestEvents;

impl dioxus::html::HtmlEventConverter for TestEvents {
    fn convert_keyboard_data(&self, event: &PlatformEventData) -> dioxus::html::KeyboardData {
        if let Some(chord) = event.downcast::<super::events::FakeChord>() {
            return dioxus::html::KeyboardData::new(chord.clone());
        }
        dioxus::html::KeyboardData::new(
            event
                .downcast::<FakeKey>()
                .cloned()
                .expect("these tests only dispatch FakeKey or FakeChord"),
        )
    }

    fn convert_animation_data(&self, _: &PlatformEventData) -> dioxus::html::AnimationData {
        unimplemented!("motion is timed by the UI kit's clock; nothing here hears an animation end")
    }
    fn convert_before_input_data(&self, _: &PlatformEventData) -> dioxus::html::BeforeInputData {
        unimplemented!("convert_before_input_data is not what these tests dispatch")
    }
    fn convert_cancel_data(&self, _: &PlatformEventData) -> dioxus::html::CancelData {
        unimplemented!("convert_cancel_data is not what these tests dispatch")
    }
    fn convert_clipboard_data(&self, _: &PlatformEventData) -> dioxus::html::ClipboardData {
        unimplemented!("convert_clipboard_data is not what these tests dispatch")
    }
    fn convert_composition_data(&self, _: &PlatformEventData) -> dioxus::html::CompositionData {
        unimplemented!("convert_composition_data is not what these tests dispatch")
    }
    fn convert_drag_data(&self, _: &PlatformEventData) -> dioxus::html::DragData {
        unimplemented!("convert_drag_data is not what these tests dispatch")
    }
    fn convert_focus_data(&self, _: &PlatformEventData) -> dioxus::html::FocusData {
        unimplemented!("convert_focus_data is not what these tests dispatch")
    }
    fn convert_form_data(&self, event: &PlatformEventData) -> dioxus::html::FormData {
        dioxus::html::FormData::new(
            event
                .downcast::<Typed>()
                .cloned()
                .expect("these tests only dispatch Typed"),
        )
    }
    fn convert_image_data(&self, _: &PlatformEventData) -> dioxus::html::ImageData {
        unimplemented!("convert_image_data is not what these tests dispatch")
    }
    fn convert_media_data(&self, _: &PlatformEventData) -> dioxus::html::MediaData {
        unimplemented!("convert_media_data is not what these tests dispatch")
    }
    fn convert_mounted_data(&self, _: &PlatformEventData) -> dioxus::html::MountedData {
        unimplemented!("convert_mounted_data is not what these tests dispatch")
    }
    fn convert_mouse_data(&self, event: &PlatformEventData) -> dioxus::html::MouseData {
        dioxus::html::MouseData::new(
            event
                .downcast::<FakeClick>()
                .cloned()
                .expect("these tests only dispatch FakeClick"),
        )
    }
    fn convert_pointer_data(&self, event: &PlatformEventData) -> dioxus::html::PointerData {
        dioxus::html::PointerData::new(
            event
                .downcast::<super::events::FakePointer>()
                .cloned()
                .expect("these tests only dispatch FakePointer"),
        )
    }
    fn convert_resize_data(&self, _: &PlatformEventData) -> dioxus::html::ResizeData {
        unimplemented!("convert_resize_data is not what these tests dispatch")
    }
    fn convert_scroll_data(&self, _: &PlatformEventData) -> dioxus::html::ScrollData {
        unimplemented!("convert_scroll_data is not what these tests dispatch")
    }
    fn convert_selection_data(&self, _: &PlatformEventData) -> dioxus::html::SelectionData {
        unimplemented!("convert_selection_data is not what these tests dispatch")
    }
    fn convert_toggle_data(&self, _: &PlatformEventData) -> dioxus::html::ToggleData {
        unimplemented!("convert_toggle_data is not what these tests dispatch")
    }
    fn convert_touch_data(&self, _: &PlatformEventData) -> dioxus::html::TouchData {
        unimplemented!("convert_touch_data is not what these tests dispatch")
    }
    fn convert_transition_data(&self, _: &PlatformEventData) -> dioxus::html::TransitionData {
        unimplemented!("convert_transition_data is not what these tests dispatch")
    }
    fn convert_visible_data(&self, _: &PlatformEventData) -> dioxus::html::VisibleData {
        unimplemented!("convert_visible_data is not what these tests dispatch")
    }
    fn convert_wheel_data(&self, _: &PlatformEventData) -> dioxus::html::WheelData {
        unimplemented!("convert_wheel_data is not what these tests dispatch")
    }
}

/// Install the converter once for the whole test binary.
pub(in crate::ui) fn dispatching() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        crate::list::pane::mount_every_row();
        dioxus::html::set_event_converter(Box::new(TestEvents));
    });
}

/// The name a listener is kept under among [`Seen`]'s attributes, its event as the value.
const LISTENER: &str = "(listener)";

/// Dynamic attributes set during one render, and which element each landed on.
///
/// The renderer writes a template as a stack machine: a static prototype is built (its fixed
/// attributes set on elements that have no id yet), and an element is given an id only when it
/// carries a listener or a dynamic attribute. Attributes set on an element that already has an id
/// are the dynamic ones, so a control is found by an attribute the component computes, an
/// `aria-label` built from a value, not a literal. A the UI kit component's own controls often
/// carry only fixed attributes (its class, its fixed name); those are kept apart, for the
/// elements the render gave an id, and found with [`Seen::fixed`].
#[derive(Default)]
pub(in crate::ui) struct Seen {
    attrs: Vec<Attr>,
    statics: Vec<Attr>,
    /// Every node the render wrote, by index; the stack and the id table point into it.
    nodes: Vec<Node>,
    stack: Vec<usize>,
    by_id: std::collections::HashMap<dioxus::core::ElementId, usize>,
    /// The ids this render made over or took out of the tree: what an earlier render wrote on
    /// them is not on the page any more (see [`Seen::merge`]).
    renewed: std::collections::HashSet<dioxus::core::ElementId>,
}

/// One attribute of the live tree: what it is set to, on which element and which node.
///
/// Element ids are reused as elements are removed and made again, so the node is what says
/// whether the attribute still belongs to the tree.
#[derive(Clone)]
struct Attr {
    name: String,
    value: String,
    id: dioxus::core::ElementId,
    node: usize,
}

/// One node of the tree the renderer's mutations build.
#[derive(Default, Clone)]
struct Node {
    id: Option<dioxus::core::ElementId>,
    /// Whether the node listens for `keydown`.
    keydown: bool,
    fixed: Vec<(String, String)>,
    children: Vec<usize>,
    parent: Option<usize>,
}

impl Seen {
    /// Every element the render gave an id whose template writes `name="value"`, in paint order.
    pub(in crate::ui) fn fixed(&self, name: &str, value: &str) -> Vec<dioxus::core::ElementId> {
        let mut ids = Vec::new();
        for got in &self.statics {
            if got.name == name && got.value == value && !ids.contains(&got.id) {
                ids.push(got.id);
            }
        }
        ids
    }

    fn ids(&self, name: &str, value: &str) -> Vec<dioxus::core::ElementId> {
        let mut ids = Vec::new();
        for got in &self.attrs {
            if got.name == name && got.value == value && !ids.contains(&got.id) {
                ids.push(got.id);
            }
        }
        ids
    }

    /// The list rows about `subject`, by their names (`copy::aria::row`), in paint order.
    pub(in crate::ui) fn rows_about(&self, subject: &str) -> Vec<dioxus::core::ElementId> {
        let about = format!(", {subject}, ");
        let mut ids = Vec::new();
        for got in &self.attrs {
            if got.name == "aria-label" && got.value.contains(&about) && !ids.contains(&got.id) {
                ids.push(got.id);
            }
        }
        ids
    }

    /// The element whose dynamic `name` attribute equals `value`, when this render set it.
    pub(in crate::ui) fn get(&self, name: &str, value: &str) -> Option<dioxus::core::ElementId> {
        let ids = self.ids(name, value);
        (ids.len() == 1).then(|| ids[0])
    }

    /// Every element whose dynamic `name` attribute equals `value`, in paint order.
    pub(in crate::ui) fn all(&self, name: &str, value: &str) -> Vec<dioxus::core::ElementId> {
        self.ids(name, value)
    }

    /// This render's attributes and then `later`'s: what several renders set between them, for
    /// a list that lands a frame or two after the click that asked for it.
    ///
    /// `later`'s nodes are numbered on from this one's, so what is drawn into the whole afterwards
    /// changes the nodes it means and no others.
    pub(in crate::ui) fn merge(mut self, later: Seen) -> Seen {
        self.attrs.retain(|attr| !later.renewed.contains(&attr.id));
        self.statics
            .retain(|attr| !later.renewed.contains(&attr.id));
        self.by_id.retain(|id, _| !later.renewed.contains(id));
        let base = self.nodes.len();
        self.nodes.extend(later.nodes.into_iter().map(|mut node| {
            node.parent = node.parent.map(|parent| parent + base);
            for child in &mut node.children {
                *child += base;
            }
            node
        }));
        // An element `later` only changed is still the node that drew it.
        for (id, node) in later.by_id {
            self.by_id.entry(id).or_insert(node + base);
        }
        let by_id = &self.by_id;
        let renumbered = |mut attr: Attr| {
            attr.node = by_id.get(&attr.id).copied().unwrap_or(attr.node + base);
            attr
        };
        self.attrs.extend(later.attrs.into_iter().map(renumbered));
        self.statics
            .extend(later.statics.into_iter().map(renumbered));
        self.renewed.extend(later.renewed);
        self
    }

    /// What was drawn before this and then this: [`Seen::merge`] for a draw made from what
    /// `earlier` had, in the order the two happened.
    pub(in crate::ui) fn onto(self, earlier: Seen) -> Seen {
        earlier.merge(self)
    }

    /// The elements carrying a dynamic `then` attribute that were drawn after the element whose
    /// `name` is `value`, in paint order. A the UI kit segmented control computes only its group's
    /// label and each segment's `aria-pressed`, so a segment is found as the nth after its group.
    pub(in crate::ui) fn after(
        &self,
        name: &str,
        value: &str,
        then: &str,
    ) -> Vec<dioxus::core::ElementId> {
        let Some(start) = self
            .attrs
            .iter()
            .position(|got| got.name == name && got.value == value)
        else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for got in &self.attrs[start + 1..] {
            if got.name == then && !ids.contains(&got.id) {
                ids.push(got.id);
            }
        }
        ids
    }

    /// The element a click on the folder row whose path is `path` lands on: the row itself,
    /// which is the UI kit's `Row` carrying `data-place="{path}"`.
    pub(in crate::ui) fn folder(&self, path: &str) -> dioxus::core::ElementId {
        self.one("data-place", path)
    }

    /// The one element whose dynamic `name` attribute is `value`, alone or followed by ", " and
    /// more, and whose `also` attribute equals `also_value`: an account tile (`data-face="account"`) rather than a list row's mark
    /// that names the same account.
    pub(in crate::ui) fn one_with(
        &self,
        (name, value): (&str, &str),
        (also, also_value): (&str, &str),
    ) -> dioxus::core::ElementId {
        let marked = self.ids(also, also_value);
        let counted = format!("{value}, ");
        let mut both: Vec<dioxus::core::ElementId> = self
            .attrs
            .iter()
            .filter(|got| {
                got.name == name && (got.value == value || got.value.starts_with(&counted))
            })
            .map(|got| got.id)
            .filter(|id| marked.contains(id))
            .collect();
        both.dedup();
        assert_eq!(
            both.len(),
            1,
            "{name}={value:?} with {also}={also_value:?}: {both:?}"
        );
        both[0]
    }

    /// The one element whose dynamic `name` attribute equals `value`.
    pub(in crate::ui) fn one(&self, name: &str, value: &str) -> dioxus::core::ElementId {
        let ids = self.ids(name, value);
        assert_eq!(
            ids.len(),
            1,
            "attribute {name}={value:?} on {} elements; saw {:?}",
            ids.len(),
            self.attrs
                .iter()
                .filter(|got| got.name == name)
                .map(|got| (&got.name, &got.value, got.id))
                .collect::<Vec<_>>()
        );
        ids[0]
    }
}

impl Seen {
    fn add(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn top(&self) -> Option<usize> {
        self.stack.last().copied()
    }

    /// The top `m` nodes of the stack, taken off it, in the order they were pushed.
    fn take(&mut self, m: usize) -> Vec<usize> {
        let at = self.stack.len().saturating_sub(m);
        self.stack.split_off(at)
    }

    fn detach(&mut self, node: usize) {
        if let Some(parent) = self.nodes[node].parent.take() {
            self.nodes[parent].children.retain(|child| *child != node);
        }
    }

    /// `nodes` made the children of `parent` from position `at`.
    fn adopt(&mut self, parent: usize, at: usize, nodes: Vec<usize>) {
        for node in &nodes {
            self.detach(*node);
            self.nodes[*node].parent = Some(parent);
        }
        let at = at.min(self.nodes[parent].children.len());
        self.nodes[parent].children.splice(at..at, nodes);
    }

    fn position(&self, node: usize) -> Option<(usize, usize)> {
        let parent = self.nodes[node].parent?;
        let at = self.nodes[parent]
            .children
            .iter()
            .position(|c| *c == node)?;
        Some((parent, at))
    }

    /// `node` and every node under it.
    fn subtree(&self, node: usize) -> std::collections::HashSet<usize> {
        let mut found = std::collections::HashSet::new();
        let mut open = vec![node];
        while let Some(next) = open.pop() {
            if found.insert(next) {
                open.extend(self.nodes[next].children.iter().copied());
            }
        }
        found
    }

    /// `node` has left the document: it and what is under it are no longer on the page, and
    /// what they wrote and the ids they held go with them.
    fn forget(&mut self, node: usize) {
        self.detach(node);
        let gone = self.subtree(node);
        self.renewed
            .extend(gone.iter().filter_map(|gone| self.nodes[*gone].id));
        self.attrs.retain(|attr| !gone.contains(&attr.node));
        self.statics.retain(|attr| !gone.contains(&attr.node));
        self.by_id.retain(|_, held| !gone.contains(held));
    }

    /// `name` taken off `node`, as an attribute set to nothing does.
    fn unset(&mut self, node: usize, name: &str) {
        self.nodes[node].fixed.retain(|(fixed, _)| fixed != name);
        self.attrs
            .retain(|attr| attr.node != node || attr.name != name);
        self.statics
            .retain(|attr| attr.node != node || attr.name != name);
    }

    /// The first element in the document, in paint order, that has an id and listens for keys,
    /// past the UI kit's root (`data-material`): a key sent there reaches nothing of the window's.
    fn first_key_listener(&self) -> Option<dioxus::core::ElementId> {
        let mut open: Vec<usize> = (0..self.nodes.len())
            .rev()
            .filter(|node| self.nodes[*node].parent.is_none())
            .collect();
        while let Some(next) = open.pop() {
            let node = &self.nodes[next];
            if let Some(id) = node.id
                && node.keydown
                && !self
                    .attrs
                    .iter()
                    .any(|attr| attr.node == next && attr.name == "data-material")
                && self.by_id.get(&id) == Some(&next)
            {
                return Some(id);
            }
            open.extend(node.children.iter().rev().copied());
        }
        None
    }

    fn deep_clone(&mut self, node: usize) -> usize {
        let mut copy = self.nodes[node].clone();
        copy.id = None;
        copy.parent = None;
        let children = std::mem::take(&mut copy.children);
        let made = self.add(copy);
        let children: Vec<usize> = children.into_iter().map(|c| self.deep_clone(c)).collect();
        self.adopt(made, 0, children);
        made
    }
}

impl dioxus::core::WriteMutations for Seen {
    /// The prototype is written afresh for every element, so a fixed attribute is recorded
    /// against the element that carries it, never a cached copy.
    fn can_cache_template_roots(&mut self) -> bool {
        false
    }

    /// An element this render did not make (an update to one drawn on an earlier render) is
    /// stood in for by a node that holds the id, so what the render sets on it is kept.
    fn push_id(&mut self, id: dioxus::core::ElementId) {
        let node = match self.by_id.get(&id) {
            Some(node) => *node,
            None => {
                let node = self.add(Node {
                    id: Some(id),
                    ..Node::default()
                });
                self.by_id.insert(id, node);
                node
            }
        };
        self.stack.push(node);
    }

    fn child(&mut self, index: usize) {
        if let Some(top) = self.stack.pop() {
            let child = match self.nodes[top].children.get(index) {
                Some(child) => *child,
                None => self.add(Node::default()),
            };
            self.stack.push(child);
        }
    }

    fn pop(&mut self) {
        self.stack.pop();
    }

    fn create_element(&mut self, _: &str, _: Option<&str>) {
        let node = self.add(Node::default());
        self.stack.push(node);
    }

    fn create_text(&mut self, _: &str) {
        let node = self.add(Node::default());
        self.stack.push(node);
    }

    fn clone(&mut self) {
        if let Some(top) = self.stack.pop() {
            let copy = self.deep_clone(top);
            self.stack.push(copy);
        }
    }

    fn append_children(&mut self, m: usize) {
        let nodes = self.take(m);
        if let Some(parent) = self.top() {
            let at = self.nodes[parent].children.len();
            self.adopt(parent, at, nodes);
        }
    }

    fn replace_with(&mut self, m: usize) {
        let nodes = self.take(m);
        if let Some(target) = self.stack.pop()
            && let Some((parent, at)) = self.position(target)
        {
            self.forget(target);
            self.adopt(parent, at, nodes);
        }
    }

    fn insert_after(&mut self, m: usize) {
        let nodes = self.take(m);
        if let Some((parent, at)) = self.top().and_then(|anchor| self.position(anchor)) {
            self.adopt(parent, at + 1, nodes);
        }
    }

    fn insert_before(&mut self, m: usize) {
        let nodes = self.take(m);
        if let Some((parent, at)) = self.top().and_then(|anchor| self.position(anchor)) {
            self.adopt(parent, at, nodes);
        }
    }

    fn set_attribute(
        &mut self,
        name: &str,
        _ns: Option<&str>,
        value: dioxus::core::BorrowedAttributeValue<'_>,
    ) {
        use dioxus::core::BorrowedAttributeValue as Value;
        let rendered = match value {
            Value::Text(text) => text.to_owned(),
            Value::Float(n) => n.to_string(),
            Value::Int(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            other => format!("{other:?}"),
        };
        let Some(top) = self.top() else { return };
        if matches!(value, Value::None) {
            self.unset(top, name);
            return;
        }
        match self.nodes[top].id {
            Some(id) => {
                if name == "data-peek" {
                    SHELL.with(|shell| shell.set(Some(id)));
                }
                self.attrs.push(Attr {
                    name: name.to_owned(),
                    value: rendered,
                    id,
                    node: top,
                });
            }
            None => {
                let fixed = &mut self.nodes[top].fixed;
                match fixed.iter_mut().find(|(fixed, _)| fixed == name) {
                    Some((_, was)) => *was = rendered,
                    None => fixed.push((name.to_owned(), rendered)),
                }
            }
        }
    }

    fn set_text(&mut self, _: &str) {}

    fn add_event_listener(&mut self, name: &str) {
        // Kept beside the attributes, in order, so an element with a handler and no attribute
        // of its own (a the UI kit tree item's name) can be found after one that has them.
        if let Some(top) = self.top() {
            if name == "keydown" {
                self.nodes[top].keydown = true;
            }
            if let Some(id) = self.nodes[top].id {
                self.attrs.push(Attr {
                    name: LISTENER.to_owned(),
                    value: name.to_owned(),
                    id,
                    node: top,
                });
            }
        }
    }

    fn remove_event_listener(&mut self, _: &str) {}

    fn remove(&mut self) {
        if let Some(top) = self.stack.pop() {
            self.forget(top);
        }
    }

    fn set_id(&mut self, id: dioxus::core::ElementId) {
        let Some(top) = self.top() else { return };
        // Ids are reused: from here the id is this element's, and what an element that held it
        // before wrote is not on the page.
        self.attrs.retain(|attr| attr.id != id || attr.node == top);
        self.statics
            .retain(|attr| attr.node != top && (attr.id != id || attr.node == top));
        self.renewed.insert(id);
        self.nodes[top].id = Some(id);
        self.by_id.insert(id, top);
        let fixed = self.nodes[top].fixed.clone();
        self.statics
            .extend(fixed.into_iter().map(|(name, value)| Attr {
                name,
                value,
                id,
                node: top,
            }));
    }
}

/// Render `dom` from scratch, recording the dynamic attributes of that first paint, and which
/// element the window's keys go to (the one that carries `data-peek`, or the first that listens).
pub(in crate::ui) fn rebuild_into(dom: &mut VirtualDom) -> Seen {
    SHELL.with(|shell| shell.set(None));
    let mut seen = Seen::default();
    dom.rebuild(&mut seen);
    // A window with no peek (the settings window) takes its keys on the first element that
    // listens for them.
    if SHELL.with(std::cell::Cell::get).is_none() {
        SHELL.with(|shell| shell.set(seen.first_key_listener()));
    }
    seen
}

fn paint(dom: &mut VirtualDom) -> Seen {
    let mut seen = Seen::default();
    dom.render_immediate(&mut seen);
    seen
}

/// Hand `event` to `element` of the running component tree, as the platform would.
pub(in crate::ui) fn deliver(
    dom: &VirtualDom,
    name: &str,
    event: std::rc::Rc<dyn std::any::Any>,
    element: dioxus::core::ElementId,
) {
    dom.runtime().handle_event(
        name,
        dioxus::core::Event::new(event, true),
        resolved(element),
    );
}

/// Click `element` and return the attributes the resulting render set.
pub(in crate::ui) fn click(dom: &mut VirtualDom, element: dioxus::core::ElementId) -> Seen {
    deliver(
        dom,
        "click",
        std::rc::Rc::new(PlatformEventData::new(Box::new(FakeClick(
            dioxus::html::input_data::MouseButton::Primary,
        )))),
        element,
    );
    paint(dom)
}

/// Right-click `element` (the platform's `contextmenu`) and return what the render set.
pub(in crate::ui) fn right_click(dom: &mut VirtualDom, element: dioxus::core::ElementId) -> Seen {
    deliver(
        dom,
        "contextmenu",
        std::rc::Rc::new(PlatformEventData::new(Box::new(FakeClick(
            dioxus::html::input_data::MouseButton::Secondary,
        )))),
        element,
    );
    paint(dom)
}

/// Press a key and return the attributes the resulting render set.
pub(in crate::ui) fn key(dom: &mut VirtualDom, key_name: &'static str) -> Seen {
    deliver(
        dom,
        "keydown",
        std::rc::Rc::new(PlatformEventData::new(Box::new(FakeKey(key_name)))),
        dioxus::core::ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    paint(dom)
}

/// Press a key on the running component tree.
///
/// `bubbling: true`, so it does not matter which element inside the shell receives it — the
/// handler is on the root and the event climbs to it, exactly as it does in a browser.
pub(in crate::ui) fn press(dom: &mut VirtualDom, key: &'static str, element: u32) {
    deliver(
        dom,
        "keydown",
        std::rc::Rc::new(PlatformEventData::new(Box::new(FakeKey(key)))),
        dioxus::core::ElementId::from_raw(element as usize),
    );
    dom.render_immediate(&mut NoOpMutations);
}

/// Stands for an element inside the shell, to deliver key presses to.
///
/// The exact element does not matter (`bubbling: true` means the event climbs to the handler on
/// the window's root, as it does in a browser) but it has to be *inside* it: the elements the
/// document draws before `.app` (the UI kit root, its stylesheet and frame layers) hear nothing.
/// The renderer numbers elements as it creates them, so the number is not written down here:
/// [`deliver`] swaps this for `.app` (the element that carries `data-peek`), as the render that
/// built the document recorded it.
pub(in crate::ui) const INSIDE_THE_SHELL: u32 = u32::MAX;

thread_local! {
    /// The element `.app` was given in the document most lately built on this thread.
    static SHELL: std::cell::Cell<Option<dioxus::core::ElementId>> =
        const { std::cell::Cell::new(None) };
}

/// `element`, or `.app` when it is [`INSIDE_THE_SHELL`].
pub(in crate::ui) fn resolved(element: dioxus::core::ElementId) -> dioxus::core::ElementId {
    if element.raw() != INSIDE_THE_SHELL as usize {
        return element;
    }
    SHELL
        .with(std::cell::Cell::get)
        .expect("a document is built with `rebuild_into` before a key goes to the shell")
}

/// What the window draws over the next moments: a picked menu item blinks, then closes, then
/// acts, on the UI kit's clock.
///
/// The blink is about 140 ms and then the field is drawn. Counting out a fixed number of
/// renders stops before that when every wait returns at once: ten of them are over in a few
/// milliseconds and the field was never there. Wait the blink out on the wall clock, and yield
/// between renders so a document that always has work cannot spin the timer out of the slice.
pub(in crate::ui) async fn later(dom: &mut VirtualDom) -> Seen {
    let mut seen = Seen::default();
    let until = tokio::time::Instant::now() + std::time::Duration::from_millis(1000);
    let frame = std::time::Duration::from_millis(16);
    while tokio::time::Instant::now() < until {
        let left = until.saturating_duration_since(tokio::time::Instant::now());
        let slice = left.min(std::time::Duration::from_millis(50));
        let started = tokio::time::Instant::now();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(slice, dom.wait_for_work()).await;
        let mut more = Seen::default();
        dom.render_immediate(&mut more);
        seen = seen.merge(more);
        let spent = started.elapsed();
        if spent < frame {
            tokio::time::sleep(frame - spent).await;
        }
    }
    seen
}

#[cfg(test)]
mod recorded {
    use super::Seen;
    use dioxus::core::{BorrowedAttributeValue, ElementId, WriteMutations};

    /// Draw an element with `id` that says `label`.
    fn made(seen: &mut Seen, id: usize, label: &str) {
        seen.create_element("div", None);
        seen.set_id(ElementId::from_raw(id));
        seen.set_attribute("aria-label", None, BorrowedAttributeValue::Text(label));
        seen.pop();
    }

    #[test]
    fn a_removal_after_two_draws_were_joined_takes_only_what_it_names() {
        let (mut first, mut second) = (Seen::default(), Seen::default());
        made(&mut first, 1, "one");
        made(&mut second, 2, "two");
        let mut both = first.merge(second);
        both.push_id(ElementId::from_raw(1));
        both.remove();
        assert!(both.all("aria-label", "one").is_empty());
        assert_eq!(both.all("aria-label", "two"), [ElementId::from_raw(2)]);
    }

    #[test]
    fn an_id_drawn_again_is_the_later_draw_s_whichever_is_joined_to_which() {
        let draws = || {
            let (mut was, mut now) = (Seen::default(), Seen::default());
            made(&mut was, 1, "was");
            made(&mut now, 1, "now");
            (was, now)
        };
        let ((was, now), (before, after)) = (draws(), draws());
        for seen in [was.merge(now), after.onto(before)] {
            assert!(seen.all("aria-label", "was").is_empty());
            assert_eq!(seen.all("aria-label", "now"), [ElementId::from_raw(1)]);
        }
    }
}
