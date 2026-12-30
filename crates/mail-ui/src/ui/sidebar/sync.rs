//! The sync mark at the foot's left: what the accounts in view are doing, said where it does not
//! crowd the list.
//!
//! One quiet icon, Sync's arrows. A press fetches what the window shows, and the arrows turn
//! while it works, as Get Mail's do. Its tip says how fresh the mail is, "Sync · 3 min ago",
//! or what is happening or wrong: "Sync · Downloading 3 of 40", "Sync · Not updated since 14:05".
//! A warning also puts a dot on the icon, in the warning's colour, so a stale or broken account
//! is seen without a line of words over the list. With only local folders in view there is
//! nothing to sync, and no mark.
//!
//! While an account in view waits for the person to sign in again, and was put off with Later,
//! the mark is the way back: its tip says Sign In Again, and a press asks about it again in the
//! sign-in prompt instead of syncing.
//!
//! While the person has paused every account listed, the arrows are struck through, as a
//! muted conversation's bell is, and a press opens where syncing is turned on again.

use crate::ui::reauth::Reauth;
use crate::ui::style::css;
use dioxus::prelude::*;
use mail_core::client::Syncing;
use mail_core::client::fetch::Link;
use mail_domain::AccountId;
use mail_ui_kit::data::{AccountRow, syncs_nothing};
use mail_ui_kit::fetching::{Fetching, sync_availability, use_status};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::space::Scope;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;
use mail_ui_model::fetching::status::{StatusLine, Tone};
use ui_components::components::controls::button_model::{Bezel, BusyLook, ImagePosition};
use ui_components::prelude::*;

/// The mark's tip: its name, then the line when there is one, in the line's own fewer words
/// for a tip ([`StatusLine::tip`]): "Sync · 3 min ago".
pub(super) fn sync_tip(line: &StatusLine) -> String {
    if line.tip.is_empty() {
        return copy::tooltips::SYNC.to_owned();
    }
    copy::tooltips::sync_saying(&line.tip)
}

/// What a press on the mark would ask about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Asks {
    Nothing,
    /// A sign-in, with why it is wanted when one account wants it and says why.
    SignIn(Option<String>),
}

/// The mark's whole tip: Sign In Again while a press would ask about a sign-in (`asks`), else
/// what the line says.
pub(super) fn mark_tip(line: Option<&StatusLine>, asks: &Asks) -> String {
    match (asks, line) {
        (Asks::SignIn(Some(why)), _) => copy::tooltips::sign_in_again_because(why),
        (Asks::SignIn(None), _) => copy::tooltips::SIGN_IN_AGAIN.to_owned(),
        (Asks::Nothing, Some(line)) => sync_tip(line),
        (Asks::Nothing, None) => copy::tooltips::SYNC.to_owned(),
    }
}

/// The accounts the arrows are struck through for: those listed in `scope` that have a server,
/// when the person has paused every one of them; none while any is synced.
pub(super) fn paused_listed(rows: &[AccountRow], scope: &Scope) -> Vec<AccountId> {
    let served = || {
        rows.iter()
            .filter(|row| !row.is_local() && scope.shows(row.id.clone()))
    };
    if served().all(|row| row.syncing == Syncing::Paused) {
        served().map(|row| row.id.clone()).collect()
    } else {
        Vec::new()
    }
}

/// The class of the dot a line puts on the mark: none when all is well or busy, else the
/// warning's.
pub(super) fn dot(line: &StatusLine) -> Option<String> {
    match line.tone {
        Tone::Plain => None,
        Tone::Warn => Some(css::sync_dot.to_owned()),
        Tone::Danger => Some(format!("{} {}", css::sync_dot, css::bad)),
    }
}

/// The foot's sync mark, for the accounts `shell` shows.
#[component]
pub(super) fn SyncMark(shell: Signal<Shell>) -> Element {
    let every = mail_ui_kit::live::use_live(|| mail_core::client::query::Accounts);
    let rows = use_memo(move || {
        every
            .read()
            .value()
            .map(|accounts| mail_ui_kit::data::rows_of(accounts))
            .unwrap_or_default()
    });
    let line = use_status(shell);
    // Local folders are never synced: with only them in view there is no Sync, and no word of one.
    if syncs_nothing(&rows(), shell.read().shown.space()) {
        return rsx! {};
    }
    let links: Vec<Link> = try_consume_context::<Fetching>()
        .map(|fetching| {
            fetching
                .links_in_view(&shell.read())
                .into_iter()
                .map(|(_, link)| link)
                .collect()
        })
        .unwrap_or_default();
    // The accounts in view waiting for a sign-in: a press asks about them again.
    let needing: Vec<AccountId> = try_consume_context::<Fetching>()
        .map(|fetching| fetching.needs_in_view(&shell.read()))
        .unwrap_or_default()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let asks = !needing.is_empty();
    let asked = match needing.as_slice() {
        [] => Asks::Nothing,
        [one] => Asks::SignIn(
            try_consume_context::<Fetching>()
                .and_then(|fetching| fetching.link(one.clone()))
                .and_then(|link| link.reason()),
        ),
        _ => Asks::SignIn(None),
    };
    let availability = if asks {
        Availability::Enabled
    } else {
        sync_availability(&links.iter().collect::<Vec<&Link>>())
    };
    // Said while nothing else has to be: a sign-in to make, a pass under way and a warning of any
    // account in the Space come first.
    let calm = line.as_ref().is_none_or(|line| line.tone == Tone::Plain);
    let paused = if availability == Availability::Enabled && !asks && calm {
        paused_listed(&rows(), &shell.read().listed_scope())
    } else {
        Vec::new()
    };
    let struck = !paused.is_empty();
    let tip = if struck {
        copy::tooltips::PAUSED.to_owned()
    } else {
        mark_tip(line.as_ref(), &asked)
    };
    let warned = line.as_ref().and_then(dot);
    rsx! {
        span { class: css::sync_hold,
            // The foot's right click is the Space's menu; here it is nobody's.
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                event.stop_propagation();
            },
            Button {
                bezel: Bezel::Toolbar,
                image: ImagePosition::Only,
                label: match (asks, struck) {
                    (true, _) => copy::aria::SIGN_IN_AGAIN,
                    (_, true) => copy::tooltips::PAUSED,
                    _ => copy::aria::SYNC_NOW,
                },
                icon: Some(IconSource::Glyph(Icon::Refresh)),
                title: Some(tip),
                availability,
                busy: BusyLook::TurnIcon,
                onclick: on_primary(move || {
                    match paused.as_slice() {
                        [] => {}
                        [one] => return mail_ui_kit::settings_at::open_account(one.clone()),
                        _ => return mail_ui_kit::settings_at::open(),
                    }
                    let asked = try_consume_context::<Reauth>()
                        .is_some_and(|reauth| reauth.ask_again(&needing));
                    if !asked {
                        mail_ui_kit::fetching::sync_now(&shell.read());
                    }
                }),
            }
            if struck {
                span { class: css::sync_struck, aria_hidden: "true" }
            } else if let Some(class) = warned {
                span { class, aria_hidden: "true" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, tone: Tone, progress: Option<(u32, u32)>) -> StatusLine {
        StatusLine {
            text: text.to_owned(),
            tip: text.to_owned(),
            progress,
            tone,
        }
    }

    #[test]
    fn the_mark_says_the_line_in_its_tip_and_a_warning_with_a_dot() {
        let cases = [
            (line("", Tone::Plain, None), "Sync", None),
            (
                StatusLine {
                    tip: "3 min ago".to_owned(),
                    ..line("Updated 3 minutes ago", Tone::Plain, None)
                },
                "Sync \u{b7} 3 min ago",
                None,
            ),
            (
                line("Downloading 3 of 40", Tone::Plain, Some((3, 40))),
                "Sync \u{b7} Downloading 3 of 40",
                None,
            ),
            (
                line("Not updated since 14:05", Tone::Warn, None),
                "Sync \u{b7} Not updated since 14:05",
                Some(css::sync_dot.to_owned()),
            ),
            (
                line("Offline \u{b7} trying again at 14:05", Tone::Warn, None),
                "Sync \u{b7} Offline \u{b7} trying again at 14:05",
                Some(css::sync_dot.to_owned()),
            ),
            (
                line("Can\u{2019}t fetch mail", Tone::Danger, None),
                "Sync \u{b7} Can\u{2019}t fetch mail",
                Some(format!("{} {}", css::sync_dot, css::bad)),
            ),
        ];
        for (line, tip, warned) in cases {
            assert_eq!(sync_tip(&line), tip, "{:?}", line.text);
            assert_eq!(
                mark_tip(Some(&line), &Asks::Nothing),
                tip,
                "{:?}",
                line.text
            );
            assert_eq!(dot(&line), warned, "{:?}", line.text);
        }
    }

    /// While an account in view waits for its sign-in, the tip says what a press does.
    #[test]
    fn the_mark_says_sign_in_again_while_a_press_would_ask() {
        let failing = line("Can\u{2019}t fetch mail", Tone::Danger, None);
        assert_eq!(
            mark_tip(Some(&failing), &Asks::SignIn(None)),
            mail_ui_model::copy::tooltips::SIGN_IN_AGAIN
        );
        assert_eq!(
            mark_tip(None, &Asks::SignIn(None)),
            mail_ui_model::copy::tooltips::SIGN_IN_AGAIN
        );
        assert_eq!(
            mark_tip(None, &Asks::SignIn(Some("Token expired".to_owned()))),
            "Sign In Again \u{b7} Token expired"
        );
        assert_eq!(mark_tip(None, &Asks::Nothing), "Sync");
    }

    /// The arrows are struck through only when nothing listed with a server is synced.
    #[test]
    fn the_mark_is_struck_through_when_every_account_listed_is_paused() {
        let id = |n: u128| mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(n));
        let now = jiff::Timestamp::UNIX_EPOCH;
        let plan = mail_domain::presets::gmail("me@gmail.com", now).plan;
        let row = |n, syncing| AccountRow {
            id: id(n),
            address: format!("me{n}@example.test"),
            plan: plan.clone(),
            description: None,
            syncing,
        };
        let rows = [
            row(1, Syncing::Paused),
            row(2, Syncing::On),
            row(3, Syncing::Paused),
        ];
        // (the accounts listed, those the mark is struck through for)
        let cases: [(&[u128], &[u128]); 5] = [
            (&[1], &[1]),
            (&[1, 3], &[1, 3]),
            (&[2], &[]),
            (&[1, 2, 3], &[]),
            (&[], &[]),
        ];
        for (listed, want) in cases {
            let ids = |of: &[u128]| of.iter().map(|n| id(*n)).collect::<Vec<_>>();
            let got = paused_listed(&rows, &Scope::Accounts(ids(listed)));
            assert_eq!(got, ids(want), "{listed:?}");
        }
    }
}
