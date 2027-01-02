//! ⌘K, the one way in: a small affordance in the list's toolbar, and a panel at the top centre of
//! the window (Spotlight's) with one field. Empty, it lists Recent, the places and the verbs with
//! their keys; typed, it is the list's search, and the mail it finds fills the list while the
//! panel keeps the places, people and commands the text names.
//!
//! The rows are built in [`items`], regrouped into the panel's sections in [`sections`] and
//! drawn as the UI kit's result rows by [`suggest`]; the toolbar's affordance is [`bar`], the panel
//! [`spotlight`], its keys [`keys`]; the commands are [`commands`], one type each; this file is
//! what a pick does.

mod commands;
mod items;
mod keys;
mod message;
mod panel;
pub(in crate::ui) mod people;
mod person;
mod recent;
mod sections;
mod spotlight;
mod suggest;
pub(in crate::ui) mod templates;

#[cfg(test)]
pub(in crate::ui) use crate::list::bar::BOX_LABEL;
pub(in crate::ui) use crate::list::bar::{Affordance, affordance, clear};
pub(in crate::ui) use commands::{
    Acts, Command, KeyboardShortcuts, Profiles, ReportProblem, Settings, Sidebar, TidyUp,
};
#[cfg(test)]
pub(in crate::ui) use mail_ui_kit::summon::FIELD;
pub(in crate::ui) use mail_ui_kit::summon::summon;
#[cfg(test)]
pub(in crate::ui) use spotlight::LABEL;
pub(in crate::ui) use spotlight::Spotlight;

use dioxus::prelude::*;
use items::Pick;
use mail_ui_kit::view::{Bar, PageMenu, Shell};
use sections::Choice;
use spotlight::Ctx;

/// The panel closed. Its card gives the keyboard back to what had it.
fn close(mut shell: Signal<Shell>) {
    shell.write().bar = Bar::Closed;
    shell.write().page_menu = PageMenu::Closed;
}

/// The search the list showed before a command's name was typed over it, back in the list: the
/// name was never a search.
fn restore(mut shell: Signal<Shell>, mut pages: Signal<u32>) {
    let before = match &shell.peek().bar {
        Bar::Open(open) => open.before.clone(),
        Bar::Closed => return,
    };
    if shell.peek().search != before {
        shell.write().search = before;
        pages.set(1);
    }
}

/// Do what the picked row says. A recent conversation opens; a person's mail becomes the search;
/// a place, a Space or a command runs on the search there was.
fn act(ctx: Ctx, choice: Option<Choice>) {
    let Ctx {
        mut shell,
        mut pages,
        side,
        desk,
        ..
    } = ctx;
    let Some(choice) = choice else {
        return;
    };
    match choice {
        Choice::Pick(Pick::Open(id)) => {
            // What is being read already was not searched for: nothing changes behind it.
            if shell.peek().opened() == Some(id) {
                restore(shell, pages);
            }
            shell.write().open(id);
            close(shell);
        }
        Choice::Pick(Pick::From(email)) => {
            shell.write().search_for(format!("from:{email}"));
            pages.set(1);
            close(shell);
        }
        Choice::Place(index) => {
            restore(shell, pages);
            crate::ui::sidebar::go_to(shell, pages, index);
            side.close_over();
            close(shell);
        }
        Choice::Draft(draft) => {
            close(shell);
            if let Some(desk) = desk {
                spawn(crate::compose::composer::reopen(desk, shell, draft));
            }
        }
        Choice::Space(index) => {
            restore(shell, pages);
            close(shell);
            if let Some(handle) = try_consume_context::<mail_ui_kit::space::Handle>() {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "an index past the last Space switches nowhere"
                )]
                let _ = handle.switch_index(index);
            }
        }
        Choice::Pick(Pick::Action(command)) => perform(command, Acts { shell, pages, side }),
    }
}

/// Do what picking `command` does: the search there was comes back in the list, the panel
/// closes (unless the command keeps it or closes it at a moment of its own), and it runs. The
/// panel's rows and the sidebar's foot menu both come here.
pub(in crate::ui) fn perform(command: &dyn Command, acts: Acts) {
    restore(acts.shell, acts.pages);
    if command.closes_first() {
        close(acts.shell);
    }
    command.run(acts);
}

#[cfg(test)]
mod bar_tests;
#[cfg(test)]
pub(in crate::ui) mod pictures;
#[cfg(test)]
pub(in crate::ui) mod tests;
#[cfg(test)]
mod window_tests;
