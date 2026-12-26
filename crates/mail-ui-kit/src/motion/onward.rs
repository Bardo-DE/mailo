//! Where the reader goes once the conversation it shows has been archived, deleted, moved or marked
//! as spam (`reading.after_filing`): the next one listed, or nowhere, leaving the list.

use super::Motion;
use crate::view::Shell;
use dioxus::prelude::*;
use mail_domain::{MessageId, Op, Target, ThreadId};
use mail_ui_model::settings::AfterFiling;

/// A row of the list: its conversation, the message it is in a list of single messages, and its
/// place once the rows that are leaving have left.
type Row = (ThreadId, Option<MessageId>, usize);

/// What the reader does when the write is done, settled as it was asked: by then the list no
/// longer has the row to go on from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Onward {
    from: ThreadId,
    /// The message read alone, in a list of single messages.
    focus: Option<MessageId>,
    /// The row to go to; `None` when nothing else is listed.
    to: Option<Row>,
    /// Whether it is opened, or only has the keyboard, over the list.
    opens: bool,
}

/// How much of the open conversation a write files away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaves {
    /// The one message read alone, where one is, as an op on it does.
    WhatIsRead,
    /// Every message of it, as deleting for good does.
    Whole,
}

/// Whether `op` files a conversation away.
pub(super) fn files(op: &Op) -> bool {
    matches!(
        op,
        Op::Archive | Op::Trash | Op::Spam | Op::File(_) | Op::Destroy
    )
}

impl Onward {
    /// Where to once `leaving` are filed away, when the open conversation is one of them and is
    /// listed, and the settings ask for more than leaving it open.
    pub(super) fn after(
        motion: Option<Motion>,
        shell: Signal<Shell>,
        leaving: &[ThreadId],
        how: Leaves,
    ) -> Option<Onward> {
        let then = crate::prefs::current().reading.after_filing;
        let from = shell
            .peek()
            .opened()
            .filter(|open| leaving.contains(open))?;
        let motion = motion?;
        let (threads, messages) = (motion.order.peek(), motion.messages.peek());
        let alone = match (how, super::target_of(shell, from)) {
            (Leaves::WhatIsRead, Target::Messages(messages)) => messages.first().copied(),
            _ => None,
        };
        let focus = shell.peek().focus();
        let found = next_row(
            &threads,
            &messages,
            from,
            focus,
            |row, thread| match alone {
                Some(alone) => messages.get(row) == Some(&alone),
                None => leaving.contains(&thread),
            },
        );
        let to = match found {
            Found::NotListed => return None,
            Found::Last => None,
            Found::Row(row) => Some(row),
        };
        let opens = match then {
            AfterFiling::KeepOpen => return None,
            AfterFiling::OpenNext => true,
            AfterFiling::ShowList => false,
        };
        Some(Onward {
            from,
            focus,
            to,
            opens,
        })
    }

    /// The conversation the reader leaves.
    pub(super) fn from(&self) -> ThreadId {
        self.from
    }

    /// Go there, unless something else was opened meanwhile. The list is shown with the keyboard on
    /// that row, never on the one that was filed, which the keys would act on unseen.
    pub(super) fn go(self, mut shell: Signal<Shell>) {
        let here = {
            let shell = shell.peek();
            (shell.opened(), shell.focus())
        };
        if here != (Some(self.from), self.focus) {
            return;
        }
        let mut shell = shell.write();
        match self.to {
            Some((thread, Some(message), at)) if self.opens => {
                shell.open_message(thread, message, at);
            }
            Some((thread, None, _)) if self.opens => shell.open(thread),
            to => {
                shell.close();
                shell.rested = None;
                if let Some((thread, message, _)) = to {
                    shell.rest_on(thread, message);
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The open conversation has no row in this list.
    NotListed,
    /// Nothing else is left in it.
    Last,
    Row(Row),
}

/// The row after `from`'s (`focus`'s, in a list of single messages) that stays, else the nearest
/// before it.
fn next_row(
    threads: &[ThreadId],
    messages: &[MessageId],
    from: ThreadId,
    focus: Option<MessageId>,
    leaves: impl Fn(usize, ThreadId) -> bool,
) -> Found {
    let here = match focus {
        Some(message) => messages.iter().position(|row| *row == message),
        None => threads.iter().position(|row| *row == from),
    };
    let Some(here) = here else {
        return Found::NotListed;
    };
    let stays = |at: &usize| threads.get(*at).is_some_and(|thread| !leaves(*at, *thread));
    let next = (here + 1..threads.len())
        .find(stays)
        .or_else(|| (0..here).rev().find(stays));
    let Some(next) = next else {
        return Found::Last;
    };
    let gone = (0..next).filter(|at| !stays(at)).count();
    Found::Row((threads[next], messages.get(next).copied(), next - gone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_goes_to_the_next_row_that_stays() {
        let ids: Vec<ThreadId> = (0..4).map(|_| ThreadId::generate()).collect();
        // (what, rows leaving, the one open, where to and its place then)
        type Case = (
            &'static str,
            &'static [usize],
            usize,
            Option<(usize, usize)>,
        );
        const CASES: &[Case] = &[
            ("the one after", &[1], 1, Some((2, 1))),
            ("past those leaving with it", &[1, 2], 1, Some((3, 1))),
            ("the last row goes to the one before", &[3], 3, Some((2, 2))),
            ("nothing left", &[0, 1, 2, 3], 2, None),
        ];
        for (what, leaving, open, to) in CASES {
            let found = next_row(&ids, &[], ids[*open], None, |row, _| leaving.contains(&row));
            let want = to.map_or(Found::Last, |(row, at)| Found::Row((ids[row], None, at)));
            assert_eq!(found, want, "{what}");
        }
        let elsewhere = next_row(&ids, &[], ThreadId::generate(), None, |_, _| false);
        assert_eq!(elsewhere, Found::NotListed);
    }

    #[test]
    fn a_message_read_alone_goes_to_the_next_message() {
        let thread = ThreadId::generate();
        let threads = [thread; 3];
        let messages: Vec<MessageId> = (0..3).map(|_| MessageId::generate()).collect();
        let found = next_row(&threads, &messages, thread, Some(messages[1]), |row, _| {
            row == 1
        });
        assert_eq!(found, Found::Row((thread, Some(messages[2]), 1)));
    }
}
