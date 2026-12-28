//! Scenario lanes: whole flows through the real window on Blitz, driven only the way a person
//! drives it (keys, clicks, typing, paste, drag), with what they would see checked after each
//! step and what was stored or queued checked at the end.
//!
//! Every lane opens [`window::Window`]: the window over a store in a `TempDir`, on the harness's
//! virtual clock, every seam to the desktop (print dialog, file dialog, browser, notifications,
//! the save directory) a recorder. Nothing here reads or touches the real store, config,
//! keyring, downloads or network.
//!
//! A lane that stops at a gap carries `#[ignore = "gap: …"]` and keeps the asserts that describe
//! what should happen.

use crate::drive;
use crate::row_menu;
use crate::settle;

// What every lane drives and reads.
mod body;
mod hands;
mod look;
mod seed;
mod settings;
mod window;

// 0: opening and reading, floats laid out, the gutter a message is read in, and the reader's own
// choices.
mod floats;
mod inset;
mod reader_state;
mod reader_view;
mod reading;

// 1–2: writing, attaching and sending; formatting.
mod compose;
mod format;
mod plain;

// 3–6: a reply's round trip, an invitation, links and copying a message's words, forwarding.
mod answer;
mod copying;
mod downloads;
mod forward;
mod invite;
mod links;
mod reply;

// 7–11: triage, send later and remind, contacts, rules, print.
mod contacts;
mod later;
mod list;
mod print;
mod rules;
mod triage;

// 13–14: the sidebar's Spaces, tiles and folders; the Settings window.
mod every_setting;
mod find;
mod preferences;
mod search;
mod sidebar;
mod sidebar_scope;

// 15: who a message is from: the name, the aliases, the From.
mod identity;

// 16: the list as conversations or a message to a row.
mod organise;

// 17: signatures, made in Settings and signing what is written.
mod signatures;

// 18: how an account is synced.
mod syncing;

// 19: a notification's click, in the Space that holds its account.
mod clicks;

// 20: sorting the list.
mod sort;

// 21: the quick filter.
mod quick;

// 22: the ⌘K card's commands.
mod panel;
// 22: Settings' editor pages: where the keyboard goes, and what leaving one loses.
mod editors;
// 22: what is typed is kept, whatever takes the page.
mod parking;

// 23: a window too narrow for the list and the reader together.
mod narrow;

// 24: quitting while a message has not left.
mod quitting;

// A window that is dropped takes its client, and the client's threads, with it.
mod closing;

// 22–23: what a screen reader is told; input methods and right to left.
mod a11y;
mod input;
