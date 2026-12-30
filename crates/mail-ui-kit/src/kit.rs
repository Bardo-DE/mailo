//! The kits mailo's windows are drawn with: the design system's and the
//! window's own controls (`widgets`, `spaces`), and the one stylesheet they come to.

use std::sync::LazyLock;

use ui_components::motion;
use ui_components::style::kit::{Kit, KitRank, Kits, STYLE_KIT, Sheet, Vocabulary};

/// The window's own controls' sheets, each after the sheet of the design system's it builds on.
pub static KIT: Kit = Kit {
    rank: KitRank::Shell,
    tokens: &[],
    sections: &[],
    sheets: &[
        Sheet {
            name: "mail_alert",
            css: include_str!("widgets/alert.css"),
            after: "alert",
        },
        Sheet {
            name: "link_pill",
            css: include_str!("widgets/link_pill.css"),
            after: "level_indicator",
        },
        Sheet {
            name: "file_tile",
            css: include_str!("widgets/file_tile.css"),
            after: "link_pill",
        },
        Sheet {
            name: "pin_tile",
            css: include_str!("widgets/pin_tile.css"),
            after: "peek",
        },
        Sheet {
            name: "pick_list",
            css: include_str!("widgets/pick_list.css"),
            after: "pin_tile",
        },
        Sheet {
            name: "spaces",
            css: include_str!("spaces/spaces.css"),
            after: "scrubber",
        },
        Sheet {
            name: "send_pill",
            css: include_str!("widgets/send_pill.css"),
            after: "segmented",
        },
        Sheet {
            name: "thread_row",
            css: include_str!("widgets/thread_row.css"),
            after: "text_runs",
        },
        Sheet {
            name: "when_picker",
            css: include_str!("widgets/when_picker.css"),
            after: "thread_row",
        },
    ],
    vocabulary: Vocabulary::NONE,
};

/// Every kit a window of mailo's is drawn with.
pub fn kits() -> Kits {
    Kits::of(&[&STYLE_KIT, &motion::kit::KIT, &ui_components::KIT, &KIT])
}

/// Every rule of [`kits`], in cascade order. Built once, on first use.
pub fn stylesheet() -> &'static str {
    static SHEET: LazyLock<String> = LazyLock::new(|| kits().stylesheet());
    SHEET.as_str()
}
