//! The pages that draw mailo's settings: General, Composing, Viewing, Notifications, Privacy and Junk Mail.
//!
//! The blocked senders' page is [`super::senders`]'s.
//!
//! Each page is a list of groups of [`Line`]s ([`super::page::Page::sections`]): a key of the
//! schema, drawn by its kind ([`super::keys`]) as Settings draws it, the row that opens the trusted senders, or the row
//! that sets the default mail application. A key is on a page once it is named there, and the
//! tests hold every key of the schema to being named or left to Settings on purpose (the
//! calendar's id, which the pop-up sets). The help the schema gives each key is Settings'; the pages draw no captions.
//!
//! The trusted senders are a page of Privacy's own, as System Settings pushes a list it keeps: a
//! row per sender with its Remove. The pages are the UI kit's `PaneStack`, its path each page's own.

use super::keys::{KeyRow, shown as shown_as, word_label};
use super::rows::link_row;
use crate::settings::field::leave_field;
use dioxus::prelude::*;
use mail_domain::SenderPattern;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::common::Problem;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::press::{available, on_primary};
use mail_ui_kit::style as shared;
use mail_ui_model::copy;
use mail_ui_model::settings::{Accent, TextZoom, ZoomStep, value_of};
use settings_types::schema::{Help, KeySpec};
use std::rc::Rc;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::controls::radio_group::Arrangement;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::spell::service::SpellService;
use ui_components::style::css::accents_css::swatch_var;
use ui_components::words::Word;

/// One row of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// The schema's key at this path.
    Key(&'static str),
    /// The row that opens the trusted senders' page.
    TrustedSenders,
    /// The row that opens the blocked senders' page ([`super::senders`]).
    BlockedSenders,
    /// The row that opens the VIPs' page ([`super::vips`]).
    Vips,
    /// Which application opens email links, with Make Default (`crate::settings::ui::default_mail`).
    DefaultMail,
    /// The row that opens the keys and certificates no account here owns.
    OtherKeys,
    /// The privacy relay's key: a field that keeps what is typed in the keyring, never in the
    /// settings file ([`RelayKey`]).
    RelayKey,
    /// The schema's text key at this path, holding an address: a field that says what is wrong
    /// with it while the way it names cannot be used, and shows an example while empty
    /// ([`AddressRow`]).
    Address(&'static str),
    /// The schema's text key at this path, holding a folder: drawn as the folder, with Choose…
    /// to pick another in the system's dialog, and Use Downloads to go back to the default.
    Folder(&'static str),
    /// The schema's colour at this path, a dot for each ([`AccentRow`]).
    Accent(&'static str),
    /// The schema's text size at this path, a step smaller or bigger at a time ([`TextSizeRow`]).
    TextSize(&'static str),
    /// Whether misspelt words are underlined (`compose.spelling`), saying so when there is no
    /// dictionary to check against ([`SpellingRow`]).
    Spelling(&'static str),
    /// Which account a new message leaves from (`compose.send_from`): Automatic, or one that sends.
    SendFrom,
    /// Which calendar Add to Calendar uses (`calendar.default`), listed on request.
    Calendar,
}

/// A group of a page: its header, when it has one, and its rows in the order drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    pub title: Option<&'static str>,
    pub lines: &'static [Line],
}

/// A page of a settings page's pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageAt {
    Root,
    TrustedSenders,
    BlockedSenders,
    Vips,
    OtherKeys,
}

/// The stack's element id: its back button is `<id>-back-detail`, as `general-pane-back-detail`.
fn stack(name: &str) -> String {
    format!("{}-pane", name.to_lowercase())
}

/// The element id of the row that opens the trusted senders, where the keyboard goes back to.
fn trusted_row(name: &str) -> String {
    format!("{}-open-trusted", stack(name))
}

/// The element id of the row that opens the blocked senders, where the keyboard goes back to.
fn blocked_row(name: &str) -> String {
    format!("{}-open-blocked", stack(name))
}

/// The element id of the row that opens the VIPs, where the keyboard goes back to.
pub fn vips_row(name: &str) -> String {
    format!("{}-open-vips", stack(name))
}

/// The element id of the row that opens the other keys, where the keyboard goes back to.
fn keys_row(name: &str) -> String {
    format!("{}-open-keys", stack(name))
}

/// One of the pages that draw the schema: its groups at the root, the trusted senders and
/// the keys no account owns (on Privacy) or the VIPs (on Notifications) pushed over them.
#[component]
pub fn Page(name: &'static str, sections: &'static [Section]) -> Element {
    let mut path = use_signal(|| PanePath::new(PageAt::Root));
    let title = use_callback(move |at: PageAt| {
        match at {
            PageAt::Root => name,
            PageAt::TrustedSenders => copy::titles::TRUSTED_SENDERS,
            PageAt::BlockedSenders => copy::titles::BLOCKED_SENDERS,
            PageAt::Vips => copy::titles::VIPS,
            PageAt::OtherKeys => copy::titles::OTHER_KEYS,
        }
        .to_owned()
    });
    let shown = use_callback(move |at: PageAt| match at {
        PageAt::Root => rsx! {
            Groups {
                name,
                sections,
                on_trusted: move |()| {
                    let next = path.peek().pushed(PageAt::TrustedSenders);
                    path.set(next);
                },
                on_blocked: move |()| {
                    let next = path.peek().pushed(PageAt::BlockedSenders);
                    path.set(next);
                },
                on_vips: move |()| {
                    let next = path.peek().pushed(PageAt::Vips);
                    path.set(next);
                },
                on_keys: move |()| {
                    let next = path.peek().pushed(PageAt::OtherKeys);
                    path.set(next);
                },
            }
        },
        PageAt::TrustedSenders => rsx! { TrustedSenders {} },
        PageAt::BlockedSenders => rsx! { super::senders::BlockedSenders {} },
        PageAt::Vips => rsx! { super::vips::VipsPage {} },
        PageAt::OtherKeys => rsx! {
            Form {
                mail_ui_kit::pgp::keys::KeysPage { whose: mail_ui_kit::pgp::keys::Whose::Others }
            }
        },
    });
    let opener = use_callback(move |at: PageAt| match at {
        PageAt::Root => None,
        PageAt::TrustedSenders => Some(trusted_row(name)),
        PageAt::BlockedSenders => Some(blocked_row(name)),
        PageAt::Vips => Some(vips_row(name)),
        PageAt::OtherKeys => Some(keys_row(name)),
    });
    rsx! {
        PaneStack::<PageAt> {
            path: path(),
            title,
            page: shown,
            opener: Some(opener),
            on_back: move |()| {
                let back = path.peek().popped();
                path.set(back);
            },
            common: Common { id: Some(stack(name)), ..Common::default() },
        }
    }
}

/// The schema's key at `path`, its help left to Settings.
fn key_at(path: &str) -> Option<KeySpec> {
    mail_ui_model::settings::schema()
        .key
        .into_iter()
        .find(|key| key.path.0 == path)
        .map(|key| KeySpec {
            help: Help(String::new()),
            ..key
        })
}

/// Whether `line` is drawn while images are protected as `protect` says: the relay's rows only
/// for a relay, the proxy's only for a proxy, since a row for the way not chosen sets nothing.
pub fn drawn(line: Line, protect: mail_ui_model::settings::Protect) -> bool {
    use mail_ui_model::settings::Protect;
    match line {
        Line::Key("privacy.relay_kind") | Line::Address("privacy.relay") | Line::RelayKey => {
            protect == Protect::Relay
        }
        Line::Address("privacy.proxy") => protect == Protect::Proxy,
        _ => true,
    }
}

/// Whether `line` is drawn under `settings`: the rows of the way images are protected
/// ([`drawn`]), and the wait before a conversation is marked read only while marking it read is
/// "After a Delay", since a wait under any other choice sets nothing.
pub fn shown(line: Line, settings: &mail_ui_model::settings::MailSettings) -> bool {
    match line {
        Line::Key("reading.mark_read_delay") => {
            settings.reading.mark_read == mail_ui_model::settings::MarkRead::AfterDelay
        }
        _ => drawn(line, settings.privacy.protect),
    }
}

/// The root: each group's rows.
#[component]
fn Groups(
    name: &'static str,
    sections: &'static [Section],
    on_trusted: EventHandler<()>,
    on_blocked: EventHandler<()>,
    on_vips: EventHandler<()>,
    on_keys: EventHandler<()>,
) -> Element {
    let settings = mail_ui_kit::prefs::current();
    let values =
        toml::Value::try_from(&settings).unwrap_or_else(|_| toml::Value::Table(toml::Table::new()));
    let mut failed = use_signal(|| None::<String>);
    let mut login = use_signal(|| None::<(&'static str, String)>);
    // "Check for mail when quit" is drawn only where the window has a login item to keep it:
    // the launched app's on macOS and Windows (`login_item::platform`). Elsewhere the switch
    // would say what nothing does.
    let keeps = try_consume_context::<mail_os::login_item::LoginItems>().is_some();
    // And the update channel only where the window updates mailo.
    let updates = try_consume_context::<mail_os::update::Running>().is_some();
    // And brand logos only where there is a root to check a logo against: none is shipped, so
    // without the person's `bimi-roots.pem` the switch would do nothing.
    let logos = use_hook(|| {
        try_consume_context::<WindowDirs>()
            .is_some_and(|dirs| mail_core::client::bimi::has_roots(&dirs.config))
    });
    let follows = try_consume_context::<mail_ui_kit::calendar::Calendars>()
        .is_some_and(|desk| desk.0.answers());
    let drawn = |line: Line| match line {
        Line::Key(mail_ui_model::settings::WHILE_QUIT) => keeps,
        Line::Key(mail_ui_model::settings::UPDATE_CHANNEL) => updates,
        Line::Key("reading.brand_logos") => logos,
        // Changing an event already in the calendar needs one that can be asked for it.
        Line::Key("calendar.keep_in_step") => follows,
        _ => shown(line, &settings),
    };
    let onedit = move |(path, value): (String, toml::Value)| {
        let changed = mail_ui_kit::prefs::change_key(&path, value);
        if changed.is_ok() && path == mail_ui_model::settings::WHILE_QUIT {
            follow_login_item(login);
        }
        failed.set(changed.err());
    };
    rsx! {
        Form {
            for (at, section) in sections.iter().enumerate().filter(|(_, section)| section.lines.iter().any(|line| drawn(*line))) {
                FormSection { key: "{at}", title: section.title.map(str::to_owned),
                    for line in section.lines.iter().copied().filter(|line| drawn(*line)) {
                        match line {
                            Line::Key(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    KeyRow { key: "{path}", value: value_of(&values, &spec), spec, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::DefaultMail => rsx! { crate::settings::default_mail::DefaultMailRow {} },
                            Line::OtherKeys => rsx! {
                                KeyList {
                                    label: copy::titles::OTHER_KEYS,
                                    onpick: move |_| on_keys.call(()),
                                    items: vec![link_row(
                                        "other-keys",
                                        copy::titles::OTHER_KEYS,
                                        RowLeading::None,
                                        move |_| on_keys.call(()),
                                        Common { id: Some(keys_row(name)), ..Common::default() },
                                    )],
                                }
                            },
                            Line::Spelling(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    SpellingRow { key: "{path}", value: value_of(&values, &spec), spec, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::SendFrom => rsx! { SendFrom { failed } },
                            Line::Calendar => rsx! { super::calendar::CalendarRow {} },
                            Line::RelayKey => rsx! { RelayKey { failed } },
                            Line::Address(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    AddressRow { key: "{path}", value: value_of(&values, &spec), spec, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::Folder(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    FolderRow { key: "{path}", value: value_of(&values, &spec), spec, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::Accent(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    AccentRow { key: "{path}", spec, chosen: settings.appearance.accent, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::TextSize(path) => match key_at(path) {
                                Some(spec) => rsx! {
                                    TextSizeRow { key: "{path}", spec, size: settings.reading.text_zoom, onedit }
                                },
                                None => rsx! {},
                            },
                            Line::Vips => rsx! {
                                KeyList {
                                    label: copy::titles::VIPS,
                                    onpick: move |_| on_vips.call(()),
                                    items: vec![link_row(
                                        "vips",
                                        copy::titles::VIPS,
                                        RowLeading::None,
                                        move |_| on_vips.call(()),
                                        Common { id: Some(vips_row(name)), ..Common::default() },
                                    )],
                                }
                            },
                            Line::BlockedSenders => rsx! {
                                KeyList {
                                    label: copy::titles::BLOCKED_SENDERS,
                                    onpick: move |_| on_blocked.call(()),
                                    items: vec![link_row(
                                        "blocked",
                                        copy::titles::BLOCKED_SENDERS,
                                        RowLeading::None,
                                        move |_| on_blocked.call(()),
                                        Common { id: Some(blocked_row(name)), ..Common::default() },
                                    )],
                                }
                            },
                            Line::TrustedSenders => rsx! {
                                KeyList {
                                    label: copy::titles::TRUSTED_SENDERS,
                                    onpick: move |_| on_trusted.call(()),
                                    items: vec![link_row(
                                        "trusted",
                                        copy::titles::TRUSTED_SENDERS,
                                        RowLeading::None,
                                        move |_| on_trusted.call(()),
                                        Common { id: Some(trusted_row(name)), ..Common::default() },
                                    )],
                                }
                            },
                        }
                    }
                }
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| failed.set(None) }
        }
        if let Some((title, why)) = login() {
            Problem { title, why, onclose: move |()| login.set(None) }
        }
    }
}

/// Hand "Check for mail when quit", as it now stands, to the login item (`mail_os::login_item`)
/// off the thread that draws, since `launchctl`, SMAppService and `reg` take their time, and put
/// in `login` what came of it when there is something to say. A window with no login item
/// changes the setting alone.
fn follow_login_item(mut login: Signal<Option<(&'static str, String)>>) {
    use mail_os::login_item::{LoginItems, apply};
    let Some(items) = try_consume_context::<LoginItems>() else {
        return;
    };
    let wanted = mail_ui_kit::prefs::current().sync.while_quit;
    spawn(async move {
        let applied = tokio::task::spawn_blocking(move || {
            apply(&*items.0, wanted == mail_ui_model::settings::WhileQuit::On)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        login.set(said_of(applied, wanted));
    });
}

/// What to say of the login item asked for `wanted`, which answered `applied`: a title and its
/// message, or nothing.
///
/// A switch turned on that the system would not keep is turned off again, so it never says mail
/// is checked when it is not. One turned off that the system would not let go of stays off: the
/// person said off, and the message says the login item may still run.
fn said_of(
    applied: Result<Option<mail_os::login_item::Registered>, String>,
    wanted: mail_ui_model::settings::WhileQuit,
) -> Option<(&'static str, String)> {
    use mail_os::login_item::Registered;
    use mail_ui_model::settings::WhileQuit;
    match (applied, wanted) {
        (Ok(Some(Registered::NeedsApproval)), _) => Some((
            copy::titles::ALLOW_LOGIN_ITEM,
            copy::errors::ALLOW_LOGIN_ITEM.to_owned(),
        )),
        (Ok(_), _) => None,
        (Err(why), WhileQuit::On) => {
            let mut said = copy::errors::login_item_not_registered(&why);
            if let Err(also) =
                mail_ui_kit::prefs::change(|settings| settings.sync.while_quit = WhileQuit::Off)
            {
                said = format!("{said} {also}");
            }
            Some((copy::titles::LOGIN_ITEM_NOT_CHANGED, said))
        }
        (Err(why), WhileQuit::Off) => Some((
            copy::titles::LOGIN_ITEM_NOT_CHANGED,
            copy::errors::login_item_not_removed(&why),
        )),
    }
}

/// Check spelling: its switch, and under its name that no dictionary is installed while there is
/// none, as the switch would then do nothing.
#[component]
fn SpellingRow(
    spec: KeySpec,
    value: toml::Value,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    let checker = use_hook(try_consume_context::<Rc<dyn SpellService>>);
    let languages = use_resource(move || {
        let checker = checker.clone();
        async move {
            match checker {
                Some(checker) => Some(checker.available().await),
                // A window with no checker at all has nothing to say of its dictionaries.
                None => None,
            }
        }
    });
    let none = matches!(&*languages.read(), Some(Some(found)) if found.is_empty());
    let spec = if none {
        KeySpec {
            help: Help(copy::status::NO_DICTIONARY.to_owned()),
            ..spec
        }
    } else {
        spec
    };
    rsx! { KeyRow { spec, value, onedit } }
}

/// The accent: a dot in each colour, the one in force ringed.
#[component]
fn AccentRow(
    spec: KeySpec,
    chosen: Accent,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    let path = spec.path.0.clone();
    rsx! {
        FieldRow { label: TextLine::from(spec.label.0.clone()),
            RadioGroup::<Accent> {
                label: spec.label.0.clone(),
                arrangement: Arrangement::Swatches,
                choices: Accent::ALL
                    .iter()
                    .map(|&accent| {
                        Choice::new(accent, word_label(&spec, accent.slug()))
                            .with_swatch(swatch_var(mail_ui_kit::look::accent(accent)))
                    })
                    .collect::<Vec<_>>(),
                value: chosen,
                onchange: move |accent: Accent| {
                    onedit.call((path.clone(), toml::Value::String(accent.slug().to_owned())));
                },
            }
        }
    }
}

/// The size of a message's text between a minus and a plus, each a step of the reader's own
/// Smaller and Bigger; greyed at its end.
#[component]
fn TextSizeRow(
    spec: KeySpec,
    size: TextZoom,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    // A file's value past either end is held at it, as the reader holds it.
    let size = TextZoom(size.0.clamp(TextZoom::LEAST, TextZoom::MOST));
    let button = |step: ZoomStep, label: &'static str, icon: Icon| {
        let path = spec.path.0.clone();
        let next = size.stepped(step);
        rsx! {
            Button {
                bezel: Bezel::Toolbar,
                image: ImagePosition::Only,
                icon,
                label,
                title: label.to_owned(),
                availability: available(next != size),
                common: Common { aria_label: Some(label.to_owned()), ..Common::default() },
                onclick: on_primary(move || {
                    onedit.call((path.clone(), toml::Value::Integer(next.0.into())));
                }),
            }
        }
    };
    rsx! {
        FieldRow { label: TextLine::from(spec.label.0.clone()),
            {button(ZoomStep::Smaller, copy::controls::SMALLER, Icon::Minus)}
            Label { text: shown_as(&spec.kind, &toml::Value::Integer(size.0.into())) }
            {button(ZoomStep::Bigger, copy::controls::BIGGER, Icon::Plus)}
        }
    }
}

/// A text key that holds an address: a field, written when it is left, that says what is wrong
/// with it while the way it names cannot be used ([`mail_ui_kit::prefs::route_problem`]). Images
/// wait on it, and the field is where the person is told. An empty one shows an example.
#[component]
fn AddressRow(
    spec: KeySpec,
    value: toml::Value,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    let path = spec.path.0.clone();
    let mut typed = use_signal(|| value.as_str().unwrap_or_default().to_owned());
    let (ours, example) = match path.as_str() {
        "privacy.relay" => (
            Some(mail_ui_model::settings::RouteProblem::Relay),
            copy::fields::RELAY_EXAMPLE,
        ),
        "privacy.proxy" => (
            Some(mail_ui_model::settings::RouteProblem::Proxy),
            copy::fields::PROXY_EXAMPLE,
        ),
        _ => (None, ""),
    };
    // What the file holds as far as this field knows: what it was drawn with, then what it wrote.
    let mut written = use_hook(|| CopyValue::new(typed.peek().trim().to_owned()));
    let keep = use_callback(move |()| {
        let text = typed.peek().trim().to_owned();
        written.set(text.clone());
        onedit.call((path.clone(), toml::Value::String(text)));
    });
    // Closing Settings takes the field away with the keyboard still in it, which is no blur.
    let held = spec.path.0.clone();
    use_drop(move || {
        let now = typed.peek().trim().to_owned();
        if now != *written.peek() {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the page that would say why is gone"
            )]
            let _ = mail_ui_kit::prefs::change_key(&held, toml::Value::String(now));
        }
    });
    // An address is wrong whatever the relay's key is, so it is judged from the settings alone: the
    // window's, which this row follows as they change, with or without the keyring having answered.
    let problem = mail_ui_kit::prefs::current().privacy.route(None).err();
    // An empty field shows its example instead: nothing typed is not yet a mistake.
    let empty = typed.read().trim().is_empty();
    let validity = match problem.filter(|problem| Some(*problem) == ours && !empty) {
        None => Validity::Valid,
        Some(problem) => {
            let why = copy::fields::route_problem(problem);
            Validity::Invalid(Invalid {
                message: why.to_owned().into(),
                stamp: EventStamp(u32::try_from(why.len()).unwrap_or(0)),
            })
        }
    };
    rsx! {
        FieldRow { label: TextLine::from(spec.label.0.clone()),
            TextField {
                label: spec.label.0.clone(),
                value: typed(),
                placeholder: example,
                validity,
                onkey: leave_field,
                oninput: move |text: String| typed.set(text),
                onsubmit: move |_| keep.call(()),
                onblur: move |()| keep.call(()),
            }
        }
    }
}

/// A folder key's row: the folder Save writes into now (the default's when the key is empty),
/// Choose… to pick another, and Use Downloads while one is chosen.
#[component]
fn FolderRow(
    spec: KeySpec,
    value: toml::Value,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    // A value that is not text is no folder: the default's.
    let chosen = value.as_str().unwrap_or_default().trim().to_owned();
    let shown = mail_ui_kit::files::save_dir();
    let path = spec.path.0.clone();
    let reset = path.clone();
    rsx! {
        FieldRow { label: TextLine::from(spec.label.0.clone()),
            Label { text: shown.display().to_string(), common: mail_ui_kit::common::classed(shared::truncate) }
            Button {
                label: copy::controls::CHOOSE_FOLDER,
                common: Common {
                    aria_label: Some(copy::aria::CHOOSE_DOWNLOADS_FOLDER.to_owned()),
                    id: Some(CHOOSE_FOLDER_ID.to_owned()),
                    ..Common::default()
                },
                onclick: on_primary(move || {
                    let path = path.clone();
                    mail_ui_kit::pick::choose(mail_ui_kit::pick::Ask::Folder, Some(shown.clone()), move |folders| {
                        if let Some(folder) = folders.into_iter().next() {
                            onedit.call((path, toml::Value::String(folder.display().to_string())));
                        }
                    });
                }),
            }
            if !chosen.is_empty() {
                Button {
                    label: copy::controls::USE_DOWNLOADS,
                    common: Common { id: Some(USE_DOWNLOADS_ID.to_owned()), ..Common::default() },
                    onclick: on_primary(move || onedit.call((reset.clone(), toml::Value::String(String::new())))),
                }
            }
        }
    }
}

/// The Choose… of the folder Save writes into.
pub const CHOOSE_FOLDER_ID: &str = "general-choose-downloads";

/// The Use Downloads of the folder Save writes into.
pub const USE_DOWNLOADS_ID: &str = "general-use-downloads";

/// Which address a new message leaves from: Automatic, or one the accounts that send have, each
/// account's own and then its aliases. Not drawn while there is one, which every message leaves
/// from. An address kept that no account has any more is Automatic, as composing takes it.
#[component]
fn SendFrom(mut failed: Signal<Option<String>>) -> Element {
    let accounts = mail_ui_kit::data::use_account_rows()();
    let sending: Vec<&mail_ui_kit::data::AccountRow> =
        accounts.iter().filter(|row| !row.is_local()).collect();
    let icons = mail_ui_kit::provider_chip::current();
    // Read again when an alias is added or removed.
    let identities = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        async move { client.compose().sending_identities().await }
    });
    let identities = identities.read().clone().unwrap_or_default(); // not read yet: no aliases
    let addresses: Vec<(String, &mail_ui_kit::data::AccountRow)> = sending
        .iter()
        .flat_map(|row| {
            let aliases = identities
                .iter()
                .filter(|identity| {
                    identity.account == row.id
                        && identity.default == mail_domain::IsDefault::Alternate
                })
                .map(|identity| identity.from.email.to_string());
            std::iter::once(row.address.clone())
                .chain(aliases)
                .map(move |address| (address, *row))
        })
        .collect();
    if addresses.len() < 2 {
        return rsx! {};
    }
    let kept = mail_ui_kit::prefs::current().compose.send_from;
    let chosen = addresses
        .iter()
        .map(|(address, _)| address.clone())
        .find(|address| address.eq_ignore_ascii_case(&kept))
        .unwrap_or_default();
    let items: Vec<MenuItem<String>> =
        std::iter::once(MenuItem::new(String::new(), copy::fields::AUTOMATIC))
            .chain(addresses.iter().map(|(address, row)| {
                MenuItem::new(address.clone(), address.clone())
                    .with_image(mail_ui_kit::provider_chip::account_image(&icons, row))
            }))
            .collect();
    rsx! {
        FieldRow {
            label: copy::fields::SEND_FROM,
            PopUpButton::<String> {
                items,
                value: Some(chosen),
                common: Common { aria_label: Some(copy::fields::SEND_FROM.to_owned()), ..Common::default() },
                onpick: move |address: String| {
                    let changed = mail_ui_kit::prefs::change(move |settings| {
                        settings.compose.send_from = address.to_lowercase();
                    });
                    failed.set(changed.err());
                },
            }
        }
    }
}

/// The privacy relay's key. It is typed here and goes to the keyring, which holds it from then
/// on; the settings file is told only that it changed, so the windows that fetch images read it
/// again. The field never shows a kept key, only that one is kept.
#[component]
fn RelayKey(mut failed: Signal<Option<String>>) -> Element {
    let mut typed = use_signal(String::new);
    let mut kept = use_resource(|| async {
        let Some(client) = mail_ui_kit::live::try_client() else {
            return false;
        };
        mail_core::client::survive("reading the relay key", client.net().relay_key())
            .await
            .is_some_and(|read| read.ok().flatten().is_some())
    });
    let is_kept = (*kept.read()).unwrap_or(false);
    let keep = move |key: String| {
        let Some(client) = mail_ui_kit::live::try_client() else {
            return;
        };
        spawn(async move {
            let net = client.net();
            let done = mail_core::client::survive("keeping the relay key", net.set_relay_key(&key))
                .await
                .unwrap_or_else(|| Err(copy::errors::BROKE_OFF.to_owned()));
            match done {
                Ok(()) => {
                    typed.set(String::new());
                    let bumped = mail_ui_kit::prefs::change(|settings| {
                        settings.privacy.relay_key_changed =
                            settings.privacy.relay_key_changed.wrapping_add(1);
                    });
                    failed.set(bumped.err());
                    kept.restart();
                }
                Err(why) => failed.set(Some(mail_ui_kit::remedy::plainly(
                    copy::errors::RELAY_KEY_NOT_KEPT,
                    why,
                ))),
            }
        });
    };
    let keep_typed = move || {
        let key = typed.peek().trim().to_owned();
        if !key.is_empty() {
            keep(key);
        }
    };
    rsx! {
        FieldRow {
            label: copy::fields::RELAY_KEY,
            TextField {
                label: copy::fields::RELAY_KEY,
                kind: FieldKind::Secure,
                value: typed(),
                placeholder: if is_kept { copy::fields::RELAY_KEY_PLACEHOLDER_KEPT } else { copy::fields::RELAY_KEY_PLACEHOLDER },
                onkey: leave_field,
                oninput: move |text: String| typed.set(text),
                onsubmit: move |_| keep_typed(),
                onblur: move |()| keep_typed(),
            }
            if is_kept {
                Button {
                    label: copy::controls::FORGET_KEY,
                    onclick: on_primary(move || keep(String::new())),
                }
            }
        }
    }
}

/// The senders whose images load and those not warned about, a row each with its Remove, and a
/// field under each list that adds one.
#[component]
fn TrustedSenders() -> Element {
    let settings = mail_ui_kit::prefs::current();
    let senders = settings.reading.trusted_image_senders.clone();
    let mut failed = use_signal(|| None::<String>);
    let none = senders.is_empty();
    let fine = settings.reading.senders_not_warned.clone();
    let none_fine = fine.is_empty();
    let mut trusted_typed = use_signal(String::new);
    let trusted_refused = use_signal(|| None::<String>);
    let mut fine_typed = use_signal(String::new);
    let fine_refused = use_signal(|| None::<String>);
    let trust = move |sender: SenderPattern| {
        let changed = mail_ui_kit::prefs::change(move |settings| {
            settings.reading.trust_images_from(&sender.to_string());
        });
        if changed.is_ok() {
            trusted_typed.set(String::new());
        }
        failed.set(changed.err());
    };
    let excuse = move |sender: SenderPattern| {
        let changed = mail_ui_kit::prefs::change(move |settings| {
            settings.reading.stop_warning_about(&sender.to_string());
        });
        if changed.is_ok() {
            fine_typed.set(String::new());
        }
        failed.set(changed.err());
    };
    rsx! {
        Form {
            FormSection {
                if none {
                    FieldRow { label: copy::empty::NO_TRUSTED_SENDERS }
                }
                for sender in senders {
                    FieldRow {
                        key: "{sender}",
                        label: sender.clone(),
                        Button {
                            label: copy::controls::REMOVE,
                            common: Common {
                                aria_label: Some(copy::aria::stop_loading_images(&sender)),
                                ..Common::default()
                            },
                            onclick: {
                                let sender = sender.clone();
                                on_primary(move || {
                                    let gone = sender.clone();
                                    let changed = mail_ui_kit::prefs::change(move |settings| {
                                        settings.reading.trusted_image_senders.retain(|kept| *kept != gone);
                                    });
                                    failed.set(changed.err());
                                })
                            },
                        }
                    }
                }
                super::senders::AddSender {
                    label: copy::aria::ADD_TRUSTED_SENDER,
                    back: "#privacy-pane-back-detail",
                    typed: trusted_typed,
                    refused: trusted_refused,
                    onadd: trust,
                }
            }
            FormSection { title: Some(copy::titles::NOT_WARNED_ABOUT.to_owned()),
                if none_fine {
                    FieldRow { label: copy::empty::NO_SENDERS_FINE }
                }
                for sender in fine {
                    FieldRow {
                        key: "{sender}",
                        label: sender.clone(),
                        Button {
                            label: copy::controls::REMOVE,
                            common: Common {
                                aria_label: Some(copy::aria::warn_about_again(&sender)),
                                ..Common::default()
                            },
                            onclick: {
                                let sender = sender.clone();
                                on_primary(move || {
                                    let gone = sender.clone();
                                    let changed = mail_ui_kit::prefs::change(move |settings| {
                                        settings.reading.senders_not_warned.retain(|kept| *kept != gone);
                                    });
                                    failed.set(changed.err());
                                })
                            },
                        }
                    }
                }
                super::senders::AddSender {
                    label: copy::aria::ADD_NOT_WARNED,
                    back: "#privacy-pane-back-detail",
                    typed: fine_typed,
                    refused: fine_refused,
                    onadd: excuse,
                }
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| failed.set(None) }
        }
    }
}
