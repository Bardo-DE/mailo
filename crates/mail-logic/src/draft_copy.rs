//! What is to be done about the copies of drafts in a server's Drafts folder.
//!
//! A draft kept here and its copy on the server are tied by a [`Link`]. [`settle`] compares the
//! links with what the folder lists and says what to do about each copy; a copy whose bytes have
//! to be read first is asked for, and [`arrived`] decides about it once they are here.
//!
//! In doubt a draft too many is kept, never one too few: a draft here goes only when it says what
//! the server's copy said, and that copy is known to be gone or replaced.

use mail_domain::{DraftId, RemoteRef};

/// Which link: a draft being replaced on the server has two copies for a moment, and a link each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CopyId(pub i64);

/// One draft the folder holds. The caller lists only messages the server marks as drafts and has
/// not marked deleted, and only a listing that came whole is settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub remote: RemoteRef,
    /// Which writing of it this is, on a server that changes a draft in place (Graph's
    /// `changeKey`). `None` where a changed draft has another address.
    pub version: Option<String>,
    /// Its `Message-ID`, without angle brackets.
    pub message_id: Option<String>,
}

/// Whether the copy is to stay on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Kept,
    /// The draft was sent or discarded here, and its copy is still to go.
    Removed,
}

/// The draft here, beside what it said when it and its copy last agreed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Here {
    /// It is not here any more.
    Absent,
    /// Being written, and it says what the copy said.
    AsAgreed,
    /// Being written, and changed since.
    Changed,
    /// Queued, on its way, sent, or refused: what it says was settled when it was sent.
    Leaving,
}

/// What ties a draft to one copy of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub id: CopyId,
    pub draft: DraftId,
    /// Where the copy is. `None` from when an upload begins until the server says, which it never
    /// does when its answer is lost.
    pub remote: Option<RemoteRef>,
    pub version: Option<String>,
    pub message_id: String,
    pub wanted: Wanted,
    pub here: Here,
    pub numbering: Numbering,
}

/// Whether the address in a link is still one the folder gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    Same,
    /// The folder was renumbered (IMAP's `UIDVALIDITY` changed): no old address says anything.
    New,
}

/// One thing to do about a copy or a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Read this copy whole, then ask [`arrived`]. `replaces` is the link whose copy it took the
    /// place of.
    Fetch {
        copy: Listed,
        replaces: Option<CopyId>,
    },
    /// Forget the link, and put up another copy of its draft.
    Upload(CopyId),
    /// Remove the copy from the server, at the link's address and version alone.
    Remove(CopyId),
    /// Throw the draft here away, and the link.
    Throw(CopyId),
    /// Forget the link alone.
    Forget(CopyId),
}

impl Step {
    /// Copies are read before anything is thrown away, so words that moved to another copy are
    /// here before the draft that held them goes.
    fn turn(&self) -> u8 {
        match self {
            Step::Fetch { .. } => 0,
            Step::Upload(_) => 1,
            Step::Remove(_) | Step::Throw(_) | Step::Forget(_) => 2,
        }
    }
}

/// What to do about each link and each copy listed, in the order to do it. When a step fails, the
/// ones after it are not done: the next listing says them again.
pub fn settle(listed: &[Listed], links: &[Link]) -> Vec<Step> {
    let at = |link: &Link| match (link.numbering, &link.remote) {
        (Numbering::Same, Some(remote)) => listed.iter().find(|copy| copy.remote == *remote),
        (Numbering::Same, None) | (Numbering::New, _) => None,
    };
    let mut unlinked: Vec<&Listed> = listed
        .iter()
        .filter(|copy| {
            !links
                .iter()
                .any(|link| at(link).is_some_and(|its| its.remote == copy.remote))
        })
        .collect();
    let mut steps = Vec::new();
    // A copy to be kept has the first claim on a new one: the one it replaces has the same
    // `Message-ID` and is to go.
    let (kept, going): (Vec<&Link>, Vec<&Link>) =
        links.iter().partition(|link| link.wanted == Wanted::Kept);
    for link in kept.into_iter().chain(going) {
        match at(link) {
            Some(copy) if copy.version == link.version => {
                if link.wanted == Wanted::Removed {
                    steps.push(Step::Remove(link.id));
                }
            }
            Some(copy) => steps.push(Step::Fetch {
                copy: copy.clone(),
                replaces: Some(link.id),
            }),
            None => match take_successor(&mut unlinked, &link.message_id) {
                Some(copy) => steps.push(Step::Fetch {
                    copy: copy.clone(),
                    replaces: Some(link.id),
                }),
                None => steps.push(without_copy(link)),
            },
        }
    }
    steps.extend(unlinked.into_iter().map(|copy| Step::Fetch {
        copy: copy.clone(),
        replaces: None,
    }));
    steps.sort_by_key(Step::turn);
    steps
}

/// The one copy that carries `message_id`, taken from `unlinked`. Of several none is the
/// successor: each is then read as a copy of its own.
fn take_successor<'a>(unlinked: &mut Vec<&'a Listed>, message_id: &str) -> Option<&'a Listed> {
    let carries = |copy: &&Listed| copy.message_id.as_deref() == Some(message_id);
    let at = unlinked.iter().position(carries)?;
    if unlinked.iter().filter(|copy| carries(copy)).count() > 1 {
        return None;
    }
    Some(unlinked.remove(at))
}

/// What to do about a link whose copy is not in the folder.
fn without_copy(link: &Link) -> Step {
    // Only an address the folder still gives can be known to be gone: a copy never placed, or one
    // in a renumbered folder, may be there under another `Message-ID`.
    let gone = link.numbering == Numbering::Same && link.remote.is_some();
    match (link.wanted, link.here) {
        (Wanted::Removed, _) | (Wanted::Kept, Here::Absent | Here::Leaving) => {
            Step::Forget(link.id)
        }
        (Wanted::Kept, Here::AsAgreed) if gone => Step::Throw(link.id),
        (Wanted::Kept, Here::AsAgreed | Here::Changed) => Step::Upload(link.id),
    }
}

/// Whose writing a copy just read is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// Byte for byte what was put up from here.
    Here,
    /// Another device's.
    Elsewhere,
}

/// What becomes of a copy once it is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrived {
    /// The draft's own copy, at an address not known until now: the link names it.
    Linked,
    /// The draft's own copy, and it is to go.
    Unwanted,
    /// A new draft.
    New,
    /// A new draft, in place of the one here, which said nothing the server had not.
    InPlace,
    /// A new draft beside the one here, which has words of its own and goes up again.
    Beside,
}

/// What a copy becomes. `replaced` is the link whose bytes these are, or else the one whose copy
/// it took the place of.
pub fn arrived(written: Written, replaced: Option<&Link>) -> Arrived {
    let Some(link) = replaced else {
        return Arrived::New;
    };
    match (written, link.wanted, link.here) {
        (Written::Here, Wanted::Kept, _) => Arrived::Linked,
        (Written::Here, Wanted::Removed, _) => Arrived::Unwanted,
        (Written::Elsewhere, Wanted::Kept, Here::AsAgreed) => Arrived::InPlace,
        (Written::Elsewhere, Wanted::Kept, Here::Changed) => Arrived::Beside,
        (Written::Elsewhere, Wanted::Kept, Here::Absent | Here::Leaving)
        | (Written::Elsewhere, Wanted::Removed, _) => Arrived::New,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(id: &str, version: &str, message_id: &str) -> Listed {
        Listed {
            remote: RemoteRef::Graph {
                mailbox: "Drafts".to_owned(),
                id: id.to_owned(),
            },
            version: Some(version.to_owned()),
            message_id: Some(message_id.to_owned()),
        }
    }

    /// Draft 1's link to the copy "a", version "1", `Message-ID` "m".
    fn link(wanted: Wanted, here: Here) -> Link {
        let Listed {
            remote, version, ..
        } = copy("a", "1", "m");
        Link {
            id: ONE,
            draft: DraftId::from_uuid(uuid::Uuid::from_u128(1)),
            remote: Some(remote),
            version,
            message_id: "m".to_owned(),
            wanted,
            here,
            numbering: Numbering::Same,
        }
    }

    const ONE: CopyId = CopyId(1);
    const TWO: CopyId = CopyId(2);

    fn fetch(copy: &Listed, replaces: Option<CopyId>) -> Step {
        Step::Fetch {
            copy: copy.clone(),
            replaces,
        }
    }

    #[test]
    fn each_copy_and_each_link_is_settled() {
        use Here::*;
        use Numbering::{New, Same};
        use Wanted::*;
        let (kept, edited, moved, other) = (
            copy("a", "1", "m"),
            copy("a", "2", "m"),
            copy("b", "1", "m"),
            copy("c", "1", "n"),
        );
        let (throw, upload) = (Step::Throw(ONE), Step::Upload(ONE));
        let (forget, remove) = (Step::Forget(ONE), Step::Remove(ONE));
        for (name, listed, wanted, here, numbering, want) in [
            ("in step", vec![&kept], Kept, AsAgreed, Same, vec![]),
            (
                "changed here alone",
                vec![&kept],
                Kept,
                Changed,
                Same,
                vec![],
            ),
            (
                "to be removed",
                vec![&kept],
                Removed,
                Absent,
                Same,
                vec![remove],
            ),
            (
                "edited in place",
                vec![&edited],
                Kept,
                AsAgreed,
                Same,
                vec![fetch(&edited, Some(ONE))],
            ),
            (
                "edited after a discard here",
                vec![&edited],
                Removed,
                Absent,
                Same,
                vec![fetch(&edited, Some(ONE))],
            ),
            (
                "replaced",
                vec![&moved],
                Kept,
                Changed,
                Same,
                vec![fetch(&moved, Some(ONE))],
            ),
            (
                "gone, unchanged",
                vec![],
                Kept,
                AsAgreed,
                Same,
                vec![throw.clone()],
            ),
            (
                "gone, changed here",
                vec![],
                Kept,
                Changed,
                Same,
                vec![upload.clone()],
            ),
            (
                "gone, being sent",
                vec![],
                Kept,
                Leaving,
                Same,
                vec![forget.clone()],
            ),
            (
                "gone, as asked",
                vec![],
                Removed,
                Absent,
                Same,
                vec![forget.clone()],
            ),
            // The new one is read before the draft here goes.
            (
                "gone, another there",
                vec![&other],
                Kept,
                AsAgreed,
                Same,
                vec![fetch(&other, None), throw],
            ),
            (
                "another beside it",
                vec![&kept, &moved],
                Kept,
                AsAgreed,
                Same,
                vec![fetch(&moved, None)],
            ),
            // An old address in a renumbered folder may be any message's.
            (
                "renumbered",
                vec![&kept],
                Kept,
                AsAgreed,
                New,
                vec![fetch(&kept, Some(ONE))],
            ),
            (
                "renumbered, not found",
                vec![],
                Kept,
                AsAgreed,
                New,
                vec![upload],
            ),
            (
                "renumbered, discarded, not found",
                vec![],
                Removed,
                Absent,
                New,
                vec![forget],
            ),
        ] {
            let listed: Vec<Listed> = listed.into_iter().cloned().collect();
            let link = Link {
                numbering,
                ..link(wanted, here)
            };
            let got = settle(&listed, &[link]);
            assert_eq!(got, want, "{name}");
        }
    }

    /// An upload whose answer was lost: the draft has a copy that is to go, and one put up at an
    /// address nobody was told.
    #[test]
    fn a_copy_put_up_with_no_answer_is_the_kept_link_s_and_not_the_one_to_go() {
        let (old, new) = (copy("a", "1", "m"), copy("b", "1", "m"));
        let going = link(Wanted::Removed, Here::Changed);
        let unplaced = Link {
            id: TWO,
            remote: None,
            version: None,
            ..link(Wanted::Kept, Here::Changed)
        };
        let links = [going, unplaced];
        for (listed, want) in [
            (
                vec![old.clone(), new.clone()],
                vec![fetch(&new, Some(TWO)), Step::Remove(ONE)],
            ),
            // The old one went already.
            (
                vec![new.clone()],
                vec![fetch(&new, Some(TWO)), Step::Forget(ONE)],
            ),
            // It never got there.
            (vec![old], vec![Step::Upload(TWO), Step::Remove(ONE)]),
        ] {
            assert_eq!(settle(&listed, &links), want, "{listed:?}");
        }
    }

    #[test]
    fn of_two_copies_with_the_linked_message_id_neither_is_the_successor() {
        let (b, c) = (copy("b", "1", "m"), copy("c", "1", "m"));
        assert_eq!(
            settle(
                &[b.clone(), c.clone()],
                &[link(Wanted::Kept, Here::AsAgreed)]
            ),
            [fetch(&b, None), fetch(&c, None), Step::Throw(ONE)]
        );
    }

    #[test]
    fn a_copy_read_takes_the_place_only_of_a_draft_with_no_words_of_its_own() {
        use Written::{Elsewhere, Here as Ours};
        assert_eq!(arrived(Elsewhere, None), Arrived::New);
        for (written, wanted, here, want) in [
            (Ours, Wanted::Kept, Here::Changed, Arrived::Linked),
            (Ours, Wanted::Removed, Here::Absent, Arrived::Unwanted),
            (Elsewhere, Wanted::Kept, Here::AsAgreed, Arrived::InPlace),
            (Elsewhere, Wanted::Kept, Here::Changed, Arrived::Beside),
            (Elsewhere, Wanted::Kept, Here::Leaving, Arrived::New),
            (Elsewhere, Wanted::Removed, Here::Absent, Arrived::New),
        ] {
            assert_eq!(arrived(written, Some(&link(wanted, here))), want);
        }
    }
}
