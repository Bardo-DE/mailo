//! What the window's parts are drawn from: the shell state they read (`view`, `space`,
//! `appearance`, `keymap`), the hooks and seams every one of them reaches the world through
//! (`live`, `host`, `motion`, `ask`), and the controls they share (`menu`, `common`, `press`).
//!
//! It is below every part of the window and names none: a part that needs another's work says
//! so through [`intent`] or is handed what it needs as a prop, and what two parts share lives
//! here. Like `mail-ui` it names no `mail-store`, and of `mail-core` only its client.

pub mod account_face;
pub mod actions;
pub mod add_account;
pub mod appearance;
pub mod avatar;
pub mod banner;
pub mod bin;
pub mod book;
pub mod cache;
pub mod calendar;
pub mod clock;
pub mod comes_back;
pub mod common;
pub mod composing;
pub mod configured;
pub mod data;
pub mod debounce;
pub mod destroy;
pub mod downloads;
pub mod ending;
pub mod escape;
pub mod fetching;
pub mod files;
pub mod frame;
pub mod frame_selection;
pub mod history;
pub mod host;
pub mod hover;
pub mod intent;
pub mod kept;
pub mod key_list;
pub mod keymap;
pub mod kit;
pub mod lines;
pub mod list_query;
pub mod list_search;
pub mod live;
pub mod look;
pub mod menu;
pub mod menus;
pub mod motion;
pub mod move_to;
pub mod need;
pub mod notices;
pub mod ops;
pub mod original;
pub mod pasted_image;
pub mod pending;
pub mod person;
pub mod pgp;
pub mod phishing;
pub mod pick;
pub mod picks;
pub mod prefs;
pub mod press;
pub mod profiles;
pub mod provider_chip;
pub mod queued;
pub mod quick;
pub mod reauth;
pub mod remedy;
pub mod reply_marks;
pub mod row_act;
pub mod row_menu;
pub mod saved;
pub mod sensitive_copy;
pub mod settings_at;
pub mod shortcuts;
pub mod side;
pub mod space;
pub mod spaces;
pub mod style;
pub mod summon;
pub mod template_list;
pub mod text;
pub mod today;
pub mod toolbar;
pub mod vacation_mark;
pub mod view;
pub mod vip;
pub mod widgets;
pub mod window;

/// The log target of the window's few traces of what it was asked from outside (a banner's
/// click, a second launch's hand-off). They go to stderr beside the warnings: a window has no
/// other way to say what a click did.
pub const TRACE: &str = "mailo::trace";
