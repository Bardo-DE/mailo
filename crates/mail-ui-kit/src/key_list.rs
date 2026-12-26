//! A grouped list whose rows are reached by the keyboard: the arrows, Home, End and typed letters
//! move among the rows, and Return or Space opens the one they rest on.

use dioxus::prelude::*;
use ui_components::components::lists::list::model::{ListItem, ListStyle};
use ui_components::prelude::*;

/// The UI kit's grouped `List` of `items`, keeping the row the keys rest on. `onpick` hears Return
/// or Space on it, and does what a click on that row does; a row's own clicks are the row's.
/// `onreorder` is the `List`'s.
#[component]
pub fn KeyList(
    label: String,
    items: Vec<ListItem<String>>,
    onpick: EventHandler<String>,
    #[props(default)] onreorder: Option<EventHandler<Vec<String>>>,
) -> Element {
    let mut cursor = use_signal(|| None::<String>);
    // A row that has gone is no cursor: Return on it would act on what is not there.
    let at = cursor().filter(|key| items.iter().any(|item| item.key == *key));
    rsx! {
        List::<String> {
            label,
            items,
            style: ListStyle::Grouped,
            cursor: at,
            onselect: move |next: String| cursor.set(Some(next)),
            onpick,
            onreorder,
        }
    }
}
