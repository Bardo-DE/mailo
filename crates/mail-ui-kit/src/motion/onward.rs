//! Where the reader goes once the conversation it shows has been archived, deleted, moved or marked
//! as spam (`reading.after_filing`): the next one listed, or nowhere, leaving the list.

use super::Motion;
use crate::view::Shell;
use dioxus::prelude::*;
use mail_domain::{MessageId, On, Op, ThreadId};
use mail_ui_model::settings::AfterFiling;

/// A row of the list: what it stands for, and its place once the rows that are leaving have left.
type Row = (On, usize);

/// What the reader does when the write is done, settled as it was asked: by then the list no
/// longer has the row to go on from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Onward {
    /// What the reader showed.
    from: On,
    /// The row to go to; `None` when nothing else is listed.
    to: Option<Row>,
    /// Whether it is opened, or only has the keyboard, over the list.
    opens: bool,
}

/// Whether `op` files a conversation away.
pub(super) fn files(op: &Op) -> bool {
    matches!(
        op,
        Op::Archive | Op::Trash | Op::Spam | Op::File(_) | Op::FileFrom(..) | Op::Destroy
    )
}

impl Onward {
    /// Where to once `leaving` are filed away, when what the reader shows is among them and is
    /// listed, and the settings ask for more than leaving it open.
    pub(super) fn after(
        motion: Option<Motion>,
        shell: Signal<Shell>,
        leaving: &[On],
    ) -> Option<Onward> {
        let then = crate::prefs::current().reading.after_filing;
        let leaves = |row: On| leaving.iter().any(|on| on.holds(row));
        let from = {
            let shell = shell.peek();
            shell.opened().map(|open| shell.shown_of(open))
        }
        .filter(|from| leaves(*from))?;
        let motion = motion?;
        let (threads, messages) = (motion.order.peek(), motion.messages.peek());
        let to = match next_row(&rows(&threads, &messages), from, leaves) {
            Found::NotListed => return None,
            Found::Last => None,
            Found::Row(row) => Some(row),
        };
        let opens = match then {
            AfterFiling::KeepOpen => return None,
            AfterFiling::OpenNext => true,
            AfterFiling::ShowList => false,
        };
        Some(Onward { from, to, opens })
    }

    /// What the reader leaves.
    pub(super) fn from(&self) -> On {
        self.from
    }

    /// Go there, unless something else was opened meanwhile. The list is shown with the keyboard on
    /// that row, never on the one that was filed, which the keys would act on unseen.
    pub(super) fn go(self, mut shell: Signal<Shell>) {
        let here = {
            let shell = shell.peek();
            shell.opened().map(|open| shell.shown_of(open))
        };
        if here != Some(self.from) {
            return;
        }
        let mut shell = shell.write();
        match self.to {
            Some((On::Message(thread, message), at)) if self.opens => {
                shell.open_message(thread, message, at);
            }
            Some((On::Conversation(thread), _)) if self.opens => shell.open(thread),
            to => {
                shell.close();
                shell.rested = None;
                if let Some((on, _)) = to {
                    shell.rest_on(on);
                }
            }
        }
    }
}

/// The list's rows, as what each stands for: `messages` holds one for each of `threads` where the
/// list shows a message to a row, and nothing otherwise.
fn rows(threads: &[ThreadId], messages: &[MessageId]) -> Vec<On> {
    threads
        .iter()
        .enumerate()
        .map(|(at, thread)| On::of(*thread, messages.get(at).copied()))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    /// The open conversation has no row in this list.
    NotListed,
    /// Nothing else is left in it.
    Last,
    Row(Row),
}

/// The row after `from`'s that stays, else the nearest before it. A conversation read whole from
/// a list of its messages stands at the first of them.
fn next_row(rows: &[On], from: On, leaves: impl Fn(On) -> bool) -> Found {
    let Some(here) = rows.iter().position(|row| from.holds(*row)) else {
        return Found::NotListed;
    };
    let stays = |at: &usize| rows.get(*at).is_some_and(|row| !leaves(*row));
    let next = (here + 1..rows.len())
        .find(stays)
        .or_else(|| (0..here).rev().find(stays));
    let Some(next) = next else {
        return Found::Last;
    };
    let gone = (0..next).filter(|at| !stays(at)).count();
    Found::Row((rows[next], next - gone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reader_goes_to_the_next_row_that_stays() {
        let ids: Vec<On> = (0..4)
            .map(|_| On::Conversation(ThreadId::generate()))
            .collect();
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
            let found = next_row(&ids, ids[*open], |row| {
                leaving.iter().any(|at| ids[*at] == row)
            });
            let want = to.map_or(Found::Last, |(row, at)| Found::Row((ids[row], at)));
            assert_eq!(found, want, "{what}");
        }
        let elsewhere = next_row(&ids, On::Conversation(ThreadId::generate()), |_| false);
        assert_eq!(elsewhere, Found::NotListed);
    }

    #[test]
    fn a_message_read_alone_goes_to_the_next_message() {
        let thread = ThreadId::generate();
        let threads = [thread; 3];
        let messages: Vec<MessageId> = (0..3).map(|_| MessageId::generate()).collect();
        let read = On::Message(thread, messages[1]);
        let found = next_row(&rows(&threads, &messages), read, |row| read.holds(row));
        assert_eq!(found, Found::Row((On::Message(thread, messages[2]), 1)));
    }
}
