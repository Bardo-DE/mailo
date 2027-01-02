use super::*;
use crate::view::Shell;
use mail_domain::*;

fn summary_in(roles: &[MailboxRole]) -> ThreadSummary {
    ThreadSummary {
        from: Some(Address {
            name: None,
            email: "a@example.test".parse().unwrap(),
        }),
        last_date: jiff::Timestamp::from_second(1_700_000_000).unwrap(),
        read: ReadState::Read,
        mailboxes: roles.iter().copied().collect(),
        ..mail_domain::testing::summary()
    }
}

fn shell_at(place: &str, search: &str) -> Shell {
    let mut shell = Shell::default();
    let index = shell
        .places
        .iter()
        .position(|p| crate::view::place_name(p) == place)
        .unwrap_or_else(|| panic!("no place {place}"));
    shell.select(index);
    shell.search = search.to_owned();
    shell
}

#[test]
fn only_trash_and_spam_are_bins_and_only_without_a_search() {
    // (place, search, the bin it is)
    const CASES: &[(&str, &str, Option<Bin>)] = &[
        ("Trash", "", Some(Bin::Trash)),
        ("Spam", "", Some(Bin::Spam)),
        ("Inbox", "", None),
        ("Archive", "", None),
        ("Sent", "", None),
        ("Starred", "", None),
        // A search's results are not the bin's, even typed from there.
        ("Trash", "from:ada", None),
        ("Trash", "   ", Some(Bin::Trash)),
    ];
    for (place, search, bin) in CASES {
        assert_eq!(
            bin_shown(&shell_at(place, search)),
            *bin,
            "{place} / {search:?}"
        );
    }
}

#[test]
fn archive_trash_and_spam_are_where_mail_is_filed_and_only_without_a_search() {
    for (place, search, filed) in [
        ("Archive", "", Some(MailboxRole::Archive)),
        ("Trash", "", Some(MailboxRole::Trash)),
        ("Spam", "", Some(MailboxRole::Spam)),
        ("Archive", "from:ada", None),
        ("Inbox", "", None),
        ("Sent", "", None),
    ] {
        assert_eq!(filed_shown(&shell_at(place, search)), filed, "{place}");
    }
}

/// A conversation's own window goes by the list it was opened from, and has no bin to empty.
#[test]
fn a_window_of_its_own_is_where_it_was_opened_from() {
    for place in [None, Some(MailboxRole::Archive), Some(MailboxRole::Trash)] {
        let shell = Shell {
            only_from: place,
            ..Shell::on(ThreadId::generate())
        };
        assert_eq!(filed_shown(&shell), place);
        assert_eq!(bin_shown(&shell), None);
    }
}

#[test]
fn a_row_offers_delete_forever_only_with_mail_in_the_bin_shown() {
    // (bin shown, where the conversation's mail is, offered)
    let cases: &[(Option<Bin>, &[MailboxRole], bool)] = &[
        (Some(Bin::Trash), &[MailboxRole::Trash], true),
        (
            Some(Bin::Trash),
            &[MailboxRole::Trash, MailboxRole::Sent],
            true,
        ),
        (Some(Bin::Trash), &[MailboxRole::Spam], false),
        (Some(Bin::Spam), &[MailboxRole::Spam], true),
        (None, &[MailboxRole::Trash], false),
        (Some(Bin::Trash), &[MailboxRole::Inbox], false),
    ];
    for (bin, roles, want) in cases {
        assert_eq!(
            offered(*bin, &summary_in(roles)),
            *want,
            "{bin:?} {roles:?}"
        );
    }
}

fn destroying(reach: Reach, threads: usize, messages: usize) -> Destroying {
    Destroying {
        bin: Bin::Trash,
        reach,
        targets: (0..threads)
            .map(|_| On::Conversation(ThreadId::generate()))
            .collect(),
        messages,
    }
}

#[test]
fn deleting_one_message_asks_about_that_message() {
    let one = Destroying {
        targets: vec![On::Message(ThreadId::generate(), MessageId::generate())],
        ..destroying(Reach::Chosen, 1, 1)
    };
    assert_eq!(words(&one).title, "Delete This Message Forever?");
}

#[test]
fn the_sheet_names_the_count_and_says_it_cannot_be_undone() {
    // (reach, conversations, messages, title, confirm)
    const CASES: &[(Reach, usize, usize, &str, &str)] = &[
        (
            Reach::Chosen,
            1,
            1,
            "Delete This Conversation Forever?",
            mail_ui_model::copy::aria::DELETE_FOREVER,
        ),
        (
            Reach::Chosen,
            3,
            5,
            "Delete 3 Conversations Forever?",
            mail_ui_model::copy::aria::DELETE_FOREVER,
        ),
        (Reach::Everything, 12, 20, "Empty Trash?", "Empty Trash"),
    ];
    for (reach, threads, messages, title, confirm) in CASES {
        let said = words(&destroying(*reach, *threads, *messages));
        assert_eq!(said.title, *title);
        assert_eq!(said.confirm, *confirm);
        let count = if *messages == 1 {
            "1 message in Trash".to_owned()
        } else {
            format!("{messages} messages in Trash")
        };
        assert!(said.body.starts_with(&count), "{}", said.body);
        assert!(said.body.contains("can’t be undone"), "{}", said.body);
    }
}
