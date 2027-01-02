//! What the list pane shows, read by the client off the thread that draws, a pause after the last
//! keystroke.
//!
//! Split from [`super::app`]. The place's list follows the shell at once: choosing a place, a
//! Space or another page is one question. A search follows the box through [`crate::debounce`]:
//! it is asked once the box has been still for its quiet period, and an answer for a question no
//! longer asked is never drawn.

use crate::data::PAGE;
use crate::debounce::use_debounced;
use crate::list_search::{Listed, Request};
use crate::live::use_live_as_read;
use crate::view::Shell;
use crate::view::{Listing, Rows};
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::query::StillListed;
use mail_core::client::{Generation, Snapshot};
use mail_domain::{
    Filter, MessageId, On, Op, OpPreview, PageReq, ReadState, ThreadId, ThreadSummary,
};
use mail_logic::history::Opened;
use std::sync::Arc;

/// The list's answer, split into what each part of the pane reads.
#[derive(Debug, Clone, Copy)]
pub struct ListView {
    /// The rows: the place, or a search's matches newest first.
    pub threads: Memo<Vec<ThreadSummary>>,
    /// Which message each row is, row for row, while the place lists a message to a row; empty
    /// while it lists conversations.
    pub messages: Memo<Vec<MessageId>>,
    /// Those of the rows that came back and are on top, out of the list's order.
    pub above: Memo<Vec<On>>,
    /// In History, the listing the rows are of, with when each was opened; `None` elsewhere.
    pub opened: Memo<Option<Arc<[Opened]>>>,
    /// How many rows were read, those a write on its way has taken out of [`Self::threads`]
    /// included: what says whether the list may go on past what was asked for.
    pub read: Memo<usize>,
    /// A search's "Top results" strip.
    pub top: Memo<Vec<ThreadSummary>>,
    pub marking: Memo<crate::list_search::Marking>,
    /// Whether the rows answer the question asked now, rather than the last one while this one
    /// is read.
    pub current: Memo<bool>,
    /// Whether a deeper page has been asked for and has not been drawn yet.
    pub paging: Memo<bool>,
    /// Which question the rows answer, counted: it moves when rows for another place or another
    /// search land and take rows out of the list, and not when the same one is asked again
    /// deeper or after the store moved. The list is keyed by it, so a new answer replaces the
    /// rows outright instead of playing an exit for every row the last answer had — a search
    /// that drops 240 rows would otherwise stay unreadable while they leave. An archive is the
    /// same question, and its row still leaves the way the design says.
    pub asked: ReadSignal<u64>,
    /// Whether the last reading of the rows failed (the rows shown, if any, are an earlier
    /// one's): the pane says so when it has none.
    pub failed: Memo<bool>,
}

/// The list for `shell`, `pages` pages deep, as the client keeps it read: again whenever a commit
/// touches what it lists, off the thread that draws.
///
/// The pane shows what it last drew until the answer for a new question lands, never a blank.
///
/// History's first answer is also handed to the shell to hold ([`Shell::history`]), so the
/// readings after it keep its order.
///
/// Under a filter that lists unread mail, the open conversation's row stays while it is open,
/// read though opening made it, and only so long as it would still be listed were it unread:
/// archived or deleted, from here or anywhere else, it goes.
pub fn use_list(mut shell: Signal<Shell>, pages: Signal<u32>) -> ListView {
    let debounced = use_debounced(shell, |shell| shell.search.clone());
    let settled = debounced.settled;
    // A memo, so a shell change the list does not depend on — a letter typed into ⌘F, a
    // peek mode — does not ask again.
    let request = use_memo(move || {
        let settled = settled.read();
        let shell = shell.read();
        let request = Request::of(&shell, &settled.text, PAGE * pages());
        // The same question at no depth, to tell another question from a deeper page.
        let question = Request::of(&shell, &settled.text, 0);
        (request, question, pages())
    });
    let found = use_live_as_read(move || request().0.asked());
    let mut drawn = use_signal(|| {
        found
            .peek()
            .1
            .value()
            .map(|found| Listed::from(found.as_ref()))
            .unwrap_or_default()
    });
    let mut reached = use_signal(|| *pages.peek());
    // The generation the rows were read at, which tells the window's own writes in them from
    // those still on their way.
    let mut read_at = use_signal(Generation::default);
    let mut hides = use_signal(Vec::<Hide>::new);
    let listed = use_memo(move || request().0.filter());
    // The open conversation, or the one gone back from: its row stays the keyboard's.
    let open = use_memo(move || shell.read().on_row().map(On::thread));
    // Whether the open conversation would be listed were it unread, asked while the list is one
    // of unread mail.
    let still = use_live_as_read(move || {
        let within = match request().1 {
            Request::Place(Listing {
                scope,
                rows: Rows::Threads(query) | Rows::Inbox { query, .. },
            }) if lists_unread(&query.filter) => Some((
                scope,
                mail_domain::Query {
                    filter: whatever_read(&query.filter),
                    page: PageReq {
                        after: None,
                        limit: PAGE,
                    },
                    ..query
                },
            )),
            _ => None,
        };
        StillListed(
            open()
                .zip(within)
                .map(|(thread, (scope, query))| (thread, scope, query)),
        )
    });
    // The open row a write of the window's own took away, which is not held.
    let mut released = use_signal(|| None::<ThreadId>);
    use_context_provider(|| Hidden {
        hides,
        filter: listed,
        drawn,
        read_at,
        open,
        released,
    });
    let mut answered = use_signal(|| request.peek().1.clone());
    let mut asked = use_signal(|| 0u64);
    // An answer for the question asked now — not the last one's, shown while this one is read —
    // is drawn. The question is followed as well as the answer: a new question can have the
    // same answer, and it is still the one the rows answer from then on.
    use_effect(move || {
        let (asking, question, depth) = request();
        let open = open();
        if released.peek().is_some() && *released.peek() != open {
            released.set(None);
        }
        // Read here, so that an answer changing draws the list again.
        let answer = match &*still.read() {
            (StillListed(Some((asked, ..))), Snapshot::Ready { value, .. }) => {
                Some((*asked, value.clone()))
            }
            _ => None,
        };
        // The last question's answer, read before this one's has been taken up, is not this
        // one's: it would pass for the whole list at the depth now asked for.
        let (answers, snapshot) = &*found.read();
        if *answers != asking.asked() {
            return;
        }
        let Snapshot::Ready { value, as_of } = snapshot else {
            return;
        };
        if *read_at.peek() != *as_of {
            read_at.set(*as_of);
            // Those the rows have been read past are no longer anything to keep.
            let past = |hide: &Hide| hide.until.is_some_and(|until| until <= *as_of);
            if hides.peek().iter().any(past) {
                hides.write().retain(|hide| !past(hide));
            }
        }
        let mut done = Listed::from(value.as_ref());
        if *answered.peek() == question
            && asking.filter().is_some_and(|filter| lists_unread(&filter))
            && let Some(held) = open.filter(|id| *released.peek() != Some(*id))
        {
            let still = answer
                .as_ref()
                .filter(|(asked, _)| *asked == held)
                .map(|(_, row)| row.as_ref().as_ref());
            hold(&drawn.peek(), &mut done, held, still);
        }
        if *answered.peek() != question {
            // Another question. A new list only when it would lose rows: the same rows under a
            // reworded filter are the same list, and redrawing it whole would cost a frame for
            // nothing.
            // The same rows in another order are a new list too: a row moving must not be
            // drawn as one leaving and arriving.
            if answered.peek().order() != question.order() || drops_rows(&drawn.peek(), &done) {
                asked += 1;
            }
            answered.set(question);
        }
        if *drawn.peek() != done {
            drawn.set(done);
        }
        reached.set(depth);
        if let Request::Place(Listing {
            rows: Rows::History(None),
            ..
        }) = &asking
            && let Some(taken) = &value.opened
        {
            shell.write().history = Some(Arc::clone(taken));
        }
    });
    // What a write of the window's own took out of the list and the rows do not show yet is not
    // drawn: the row leaves on the press, not when the store has it.
    let hidden = move |row: On| {
        let at = read_at();
        hides
            .read()
            .iter()
            .filter(|hide| hide.until.is_none_or(|until| at < until))
            .any(|hide| hide.rows.contains(&row))
    };

    ListView {
        threads: use_memo(move || {
            let drawn = drawn.read();
            drawn
                .rows()
                .filter(|(on, _)| !hidden(*on))
                .map(|(_, row)| row.clone())
                .collect()
        }),
        messages: use_memo(move || {
            let drawn = drawn.read();
            drawn
                .rows()
                .filter(|(on, _)| !hidden(*on))
                .filter_map(|(on, _)| on.message())
                .collect()
        }),
        top: use_memo(move || {
            let drawn = drawn.read();
            drawn
                .top
                .iter()
                .filter(|row| !hidden(On::Conversation(row.id)))
                .cloned()
                .collect()
        }),
        above: use_memo(move || drawn.read().above.clone()),
        opened: use_memo(move || drawn.read().opened.clone()),
        read: use_memo(move || drawn.read().threads.len()),
        marking: use_memo(move || drawn.read().marking.clone()),
        paging: use_memo(move || pages() > reached()),
        asked: asked.into(),
        current: use_memo(move || *answered.read() == request().1),
        failed: use_memo(move || matches!(found.read().1, Snapshot::Failed { .. })),
    }
}

/// What a write of the window's own takes out of the list, not drawn from the press until the
/// rows are read at or after the generation it committed at.
#[derive(Debug, Clone, PartialEq)]
struct Hide {
    serial: u64,
    /// What each row taken out stands for.
    rows: Vec<On>,
    /// `None` while the write is on its way.
    until: Option<Generation>,
}

/// The list's hidden rows, as a write reaches them: provided by [`use_list`].
#[derive(Debug, Clone, Copy)]
pub struct Hidden {
    hides: Signal<Vec<Hide>>,
    /// What the place lists, when the summary alone can say whether a conversation is in it;
    /// `None` for a search, whose rows are only known once it is asked again.
    filter: Memo<Option<Filter>>,
    drawn: Signal<Listed>,
    read_at: Signal<Generation>,
    open: Memo<Option<ThreadId>>,
    released: Signal<Option<ThreadId>>,
}

/// The rows a write takes out of the list, once it is under way: [`Hidden::settle`] it when
/// the write is done.
#[derive(Debug, Clone, Copy)]
pub struct Hiding(Option<(Hidden, u64)>);

/// Stop drawing what `ops` take out of the window's list, now, before they are written. Nothing
/// for a window with no list, or a list whose rows only a reading can tell.
pub fn hide(ops: &[(On, Op)]) -> Hiding {
    let Some(hidden) = try_consume_context::<Hidden>() else {
        return Hiding(None);
    };
    let Some(filter) = hidden.filter.peek().clone() else {
        return Hiding(None);
    };
    let now = crate::clock::now();
    release(hidden, &filter, ops, now);
    let rows: Vec<On> = {
        let drawn = hidden.drawn.peek();
        drawn
            .rows()
            .filter(|(on, row)| {
                ops.iter().any(|(acted, op)| {
                    acted.holds(*on) && mail_core::client::act::leaves(&filter, row, op, now)
                })
            })
            .map(|(on, _)| on)
            .collect()
    };
    if rows.is_empty() {
        return Hiding(None);
    }
    let mut hides = hidden.hides;
    let serial = hides
        .peek()
        .iter()
        .map(|hide| hide.serial)
        .max()
        .unwrap_or(0)
        + 1;
    hides.write().push(Hide {
        serial,
        rows,
        until: None,
    });
    Hiding(Some((hidden, serial)))
}

/// What `ops` do to the open row held under a filter of unread mail ([`hold`]): one that would
/// take it out of the list were it still unread drops it, and any other is drawn on it, as no
/// reading of the list will show it again.
fn release(hidden: Hidden, filter: &Filter, ops: &[(On, Op)], now: Timestamp) {
    if !lists_unread(filter) {
        return;
    }
    let Some(open) = *hidden.open.peek() else {
        return;
    };
    let mut drawn = hidden.drawn;
    let mut released = hidden.released;
    for (_, op) in ops.iter().filter(|(on, _)| on.thread() == open) {
        // Marking it read or unread is what the row is held through.
        if matches!(op, Op::SetRead(_)) {
            continue;
        }
        let Some(at) = drawn.peek().threads.iter().position(|row| row.id == open) else {
            return;
        };
        let row = drawn.peek().threads[at].clone();
        if row.read != ReadState::Read {
            continue;
        }
        let unread = ThreadSummary {
            read: ReadState::Unread,
            ..row.clone()
        };
        if mail_core::client::act::leaves(filter, &unread, op, now) {
            drawn.write().threads.remove(at);
            released.set(Some(open));
        } else if let OpPreview::Becomes(next) = mail_core::client::act::after(&row, op) {
            drawn.write().threads[at] = *next;
        }
    }
}

/// Whether `filter` lists only unread mail, so that opening a row takes it out of the answer.
fn lists_unread(filter: &Filter) -> bool {
    match filter {
        Filter::Read(ReadState::Unread) => true,
        Filter::And(all) => all.iter().any(lists_unread),
        _ => false,
    }
}

/// `filter` with what it asks of reading mail left out.
fn whatever_read(filter: &Filter) -> Filter {
    match filter {
        Filter::Read(ReadState::Unread) => Filter::All,
        Filter::And(all) => Filter::And(all.iter().map(whatever_read).collect()),
        other => other.clone(),
    }
}

/// Keep `held`'s row of `was` in `next`, which no longer lists it: after the nearest row before
/// it that is still listed, and marked read. `still` is whether it would be listed were it
/// unread, and as what: `Some(None)` when it would not, and it is let go; `None` while that is
/// not read yet, and it is kept as it was.
fn hold(was: &Listed, next: &mut Listed, held: ThreadId, still: Option<Option<&ThreadSummary>>) {
    let listed = |id: ThreadId| next.threads.iter().any(|row| row.id == id);
    if listed(held) {
        return;
    }
    let Some(at) = was.threads.iter().position(|row| row.id == held) else {
        return;
    };
    let mut row = match still {
        Some(None) => return,
        Some(Some(row)) => row.clone(),
        None => was.threads[at].clone(),
    };
    let before = was.threads[..at].iter().rev().find(|row| listed(row.id));
    let insert = before
        .and_then(|before| next.threads.iter().position(|row| row.id == before.id))
        .map_or(0, |found| found + 1);
    row.read = ReadState::Read;
    next.threads.insert(insert, row);
}

impl Hiding {
    /// The write is done, at `generation`: what it took out stays hidden until the rows are read
    /// at it, and `kept` (what it did not do after all) is shown again now. `None` when it was
    /// not done at all, and everything is shown again.
    pub fn settle(self, generation: Option<Generation>, kept: &[On]) {
        let Some((hidden, serial)) = self.0 else {
            return;
        };
        let at = *hidden.read_at.peek();
        let mut hides = hidden.hides;
        let mut hides = hides.write();
        // Those the rows have been read past are no longer anything to keep.
        hides.retain(|hide| hide.until.is_none_or(|until| at < until));
        match generation {
            Some(generation) => {
                for hide in hides.iter_mut().filter(|hide| hide.serial == serial) {
                    hide.until = Some(generation);
                    hide.rows
                        .retain(|row| !kept.iter().any(|on| on.holds(*row)));
                }
            }
            None => hides.retain(|hide| hide.serial != serial),
        }
    }
}

/// Whether drawing `next` over `was` would take a row out of the list: a conversation in either
/// part of `was` that `next` does not hold, or, a message to a row, a message. Turning
/// Organise by Conversation on or off makes every row another row.
fn drops_rows(was: &Listed, next: &Listed) -> bool {
    if !was.messages.is_empty() || !next.messages.is_empty() {
        return was
            .messages
            .iter()
            .any(|message| !next.messages.contains(message))
            || (was.messages.is_empty() && !was.threads.is_empty());
    }
    let kept = |id: &ThreadId| {
        next.threads
            .iter()
            .chain(&next.top)
            .any(|thread| thread.id == *id)
    };
    was.threads
        .iter()
        .chain(&was.top)
        .any(|thread| !kept(&thread.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The file that reads the list asks the store nothing: what a
    /// frame shows is a query the client keeps read, and what a press changes is a command. A
    /// call to `stored()` on the thread that draws waits behind whatever an ingest holds.
    #[test]
    fn the_files_that_draw_ask_the_store_nothing() {
        let files = [("list_query.rs", include_str!("list_query.rs"))];
        for (name, source) in files {
            let drawn = source.split("#[cfg(test)]").next().unwrap_or(source);
            let calls: Vec<&str> = drawn
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .filter(|line| line.contains(".stored()"))
                .collect();
            assert!(calls.is_empty(), "{name} asks the store: {calls:?}");
        }
    }

    use mail_domain::*;

    fn row() -> ThreadSummary {
        ThreadSummary {
            from: Some(Address {
                name: None,
                email: "a@b.test".parse().unwrap(),
            }),
            ..mail_domain::testing::summary()
        }
    }

    fn listing(threads: &[ThreadSummary], top: &[ThreadSummary]) -> Listed {
        Listed {
            threads: threads.to_vec(),
            messages: Vec::new(),
            above: Vec::new(),
            opened: None,
            top: top.to_vec(),
            marking: Default::default(),
        }
    }

    /// The open row stays where it was while it would still be listed were it unread, as it is
    /// now; once it would not (archived or deleted elsewhere), it goes.
    #[test]
    fn a_row_is_held_only_while_it_would_be_listed_unread() {
        let (a, b, c) = (row(), row(), row());
        let was = listing(&[a.clone(), b.clone(), c.clone()], &[]);
        let after = listing(&[a.clone(), c.clone()], &[]);
        let read = |row: &ThreadSummary| ThreadSummary {
            read: ReadState::Read,
            ..row.clone()
        };
        let starred = ThreadSummary {
            star: Star::Starred,
            ..b.clone()
        };
        for (still, want) in [
            (None, vec![a.clone(), read(&b), c.clone()]),
            (
                Some(Some(&starred)),
                vec![a.clone(), read(&starred), c.clone()],
            ),
            (Some(None), vec![a.clone(), c.clone()]),
        ] {
            let mut next = after.clone();
            hold(&was, &mut next, b.id, still);
            assert_eq!(next.threads, want, "{still:?}");
        }
    }

    #[test]
    fn a_new_list_only_when_rows_would_leave() {
        let (a, b, c) = (row(), row(), row());
        let was = listing(&[a.clone(), b.clone()], &[]);
        // The same rows, or more of them: nothing leaves.
        assert!(!drops_rows(&was, &listing(&[a.clone(), b.clone()], &[])));
        assert!(!drops_rows(
            &was,
            &listing(&[a.clone(), b.clone(), c.clone()], &[])
        ));
        // A row moved up into the top results has not left.
        assert!(!drops_rows(
            &was,
            &listing(std::slice::from_ref(&a), std::slice::from_ref(&b))
        ));
        // A search that keeps one of them drops the other.
        assert!(drops_rows(&was, &listing(&[a.clone(), c], &[])));

        // A message to a row: a message that leaves is a row that leaves, whatever its
        // conversation, and turning conversations on or off replaces every row.
        let single = |messages: &[u128]| Listed {
            messages: messages
                .iter()
                .map(|n| MessageId::from_uuid(uuid::Uuid::from_u128(*n)))
                .collect(),
            ..listing(&vec![a.clone(); messages.len()], &[])
        };
        assert!(!drops_rows(&single(&[1, 2]), &single(&[1, 2, 3])));
        assert!(drops_rows(&single(&[1, 2]), &single(&[1])));
        assert!(drops_rows(&was, &single(&[1])));
        assert!(drops_rows(&single(&[1]), &was));
    }
}
