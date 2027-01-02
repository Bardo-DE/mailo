//! The decisions of a mail client that need no I/O. Pure: values in, values out.
//!
//! Its own crate because none of it touches a store, a socket, a clock or the environment, and
//! because a decision made here is made once for every program that asks: the window, the
//! command line and the agent. What the decisions are made over is `mail-domain`; what acts on
//! them is `mail-core` and the crates under it.
//!
//! What the decisions are asked of, when it is not a value, is a trait this crate owns: the
//! search asks an index through [`search::Source`], and `mail-core` answers with the store.
//!
//! A module that needs the time takes it as a value the caller hands in; none reads a clock, the
//! environment or the store itself.

pub mod account;
pub mod accounts;
pub mod act;
pub mod arrival;
pub mod attach;
pub mod attachment_image;
pub mod attachment_text;
pub mod auth;
pub mod bimi;
pub mod calendar;
pub mod commit;
pub mod compose;
pub mod contact;
pub mod contacts;
pub mod conversation;
pub mod dispatch;
pub mod draft_copy;
pub mod draft_incoming;
pub mod editor;
pub mod erase;
pub mod fetch;
pub mod filing;
pub mod follow;
pub mod follow_up;
pub mod frames;
pub mod history;
pub mod html_document;
pub mod ingest;
pub mod invite;
pub mod junk;
pub mod keys;
pub mod looks;
pub mod mailbox_filter;
pub mod notify;
pub mod offline;
pub mod operators;
pub mod otp;
mod otp_words;
pub mod outbox;
pub mod own;
pub mod password;
pub mod pending;
pub mod picture;
pub mod place_id;
pub mod profile;
pub mod protection;
pub mod query;
pub mod reader;
pub mod receipt;
pub mod recent;
pub mod remedy;
pub mod report;
pub mod rules;
pub mod saved_search;
pub mod schedule;
pub mod scope;
pub mod search;
pub mod server_search;
pub mod signature;
pub mod snooze;
pub mod sorting;
pub mod transfer;
pub mod trust;
pub mod undo;
pub mod unsubscribe;
pub mod vip;
pub mod when;
