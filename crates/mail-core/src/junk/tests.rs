use super::*;
use crate::support_tests::{account, at, caps};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::testing::message;
use mail_domain::{
    AccountCaps, Address, Body, Change, ChangeId, IsDefault, MailboxRole, Membership, MessageId,
    Op, Patch,
};
use mail_logic::junk::{ENOUGH, Filtering, Heed, JUNK_LABEL, Policy, Treat};
use mail_store::Store;

/// What judging a pass's arrivals did.
struct Sifted {
    junk: Vec<MessageId>,
}

/// Judge `arrived` as `policy` says, with the account's rules, as a pass does.
async fn sift(
    store: &Store,
    account: AccountId,
    caps: &AccountCaps,
    arrived: &[MessageId],
    policy: &Policy,
    now: Timestamp,
) -> Result<Sifted, CoreError> {
    let mut write = store.write().await?;
    let ran =
        crate::arrival::arrive(&mut write, &account, true, caps, arrived, *policy, now).await?;
    write.commit().await?;
    Ok(Sifted { junk: ran.junk })
}

/// [`learn`], committed.
async fn teach(store: &Store, messages: &[Message], judged: Judged) -> usize {
    let mut write = store.write().await.unwrap();
    let learned = learn(&mut write, messages, judged).await.unwrap();
    write.commit().await.unwrap();
    learned
}

/// What the account's filter has learned, as spam and as ham.
async fn counts(store: &Store) -> (u64, u64) {
    let mut read = store.read().await.unwrap();
    let counts = mail_store::junk::counts(&mut read, &account(), &[])
        .await
        .unwrap();
    (counts.spam, counts.ham)
}

/// The message `id` as the store holds it.
async fn held(store: &Store, id: MessageId) -> mail_store::message::Record {
    let mut read = store.read().await.unwrap();
    mail_store::message::get(&mut read, id)
        .await
        .unwrap()
        .unwrap()
        .record
}

/// The policy the person's settings give by default: the filter switched on.
fn on() -> Policy {
    Policy {
        filtering: Filtering::On,
        ..Policy::default()
    }
}

async fn stored(store: &Store, mut message: Message, raw: &[u8]) -> Message {
    let mut write = store.write().await.unwrap();
    let blob = mail_store::blob::put(&mut write, raw).await.unwrap();
    if let Body::Present { raw, .. } = &mut message.body {
        *raw = blob;
    }
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageUpsert(Box::new(message.clone()))],
        },
        Timestamp::now(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    message
}

const SPAMMY: &str = "winner claim your free prize now lottery cash bonus";
const HAMMY: &str = "minutes from the meeting about the quarterly budget review";

/// A store whose filter has learned enough: spam about prizes, good mail about meetings.
async fn trained() -> (tempfile::TempDir, Store) {
    trained_as(Some("Ada Lovelace")).await
}

/// [`trained`], for a user whose identity has `name`.
async fn trained_as(name: Option<&str>) -> (tempfile::TempDir, Store) {
    let (dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "ada@example.test").await;
    let mut identity =
        mail_store::testing::identity(&account(), "ada@example.test", IsDefault::Default);
    identity.from.name = name.map(str::to_owned);
    let mut write = store.write().await.unwrap();
    mail_store::account::insert_identity(&mut write, &identity)
        .await
        .unwrap();
    write.commit().await.unwrap();
    for n in 0..ENOUGH as u128 {
        let spam = stored(
            &store,
            message(n, "promo@prizes.example", "You won", SPAMMY),
            b"",
        )
        .await;
        let ham = stored(
            &store,
            message(100 + n, "bob@work.example", "Minutes", HAMMY),
            b"",
        )
        .await;
        teach(&store, &[spam], Judged::Spam).await;
        teach(&store, &[ham], Judged::Ham).await;
    }
    (dir, store)
}

#[tokio::test]
async fn learning_a_message_twice_counts_it_once_and_changing_ones_mind_moves_it() {
    let (_dir, store) = trained().await;
    let before = counts(&store).await;
    let again = message(0, "promo@prizes.example", "You won", SPAMMY);
    assert_eq!(
        teach(&store, std::slice::from_ref(&again), Judged::Spam).await,
        0
    );
    assert_eq!(counts(&store).await, before);
    teach(&store, &[again], Judged::Ham).await;
    let after = counts(&store).await;
    assert_eq!(after, (before.0 - 1, before.1 + 1));
}

/// New mail in the inbox: junk moves to Spam, or is marked; a sender in Contacts, one written
/// to, and mail to the user's full name are spared; the server's own word is taken; mail the
/// server filed in Junk is learned from; nothing is judged with the filter off.
#[tokio::test]
async fn new_mail_is_judged_as_the_policy_says() {
    struct Case {
        name: &'static str,
        policy: Policy,
        from: &'static str,
        to_name: Option<&'static str>,
        text: &'static str,
        raw: &'static [u8],
        arrives_in: MailboxRole,
        contact: Option<mail_store::contact::Origin>,
        want_junk: bool,
        want_mailbox: MailboxRole,
        want_label: bool,
    }
    let base = || Case {
        name: "",
        policy: on(),
        from: "promo@prizes.example",
        to_name: None,
        text: SPAMMY,
        raw: b"Subject: You won\r\n\r\n",
        arrives_in: MailboxRole::Inbox,
        contact: None,
        want_junk: true,
        want_mailbox: MailboxRole::Spam,
        want_label: false,
    };
    let cases = vec![
        Case {
            name: "junk moves to Spam",
            ..base()
        },
        Case {
            name: "good mail stays",
            from: "carol@work.example",
            text: HAMMY,
            want_junk: false,
            want_mailbox: MailboxRole::Inbox,
            ..base()
        },
        Case {
            name: "marked, not moved",
            policy: Policy {
                treat: Treat::Mark,
                ..on()
            },
            want_mailbox: MailboxRole::Inbox,
            want_label: true,
            ..base()
        },
        Case {
            name: "a sender in Contacts is spared",
            contact: Some(mail_store::contact::Origin::Manual),
            want_junk: false,
            want_mailbox: MailboxRole::Inbox,
            ..base()
        },
        Case {
            name: "unless Contacts are not heeded",
            policy: Policy {
                contacts: Heed::No,
                ..on()
            },
            contact: Some(mail_store::contact::Origin::Manual),
            ..base()
        },
        Case {
            name: "mail to the user's full name is spared",
            to_name: Some("Ada Lovelace"),
            want_junk: false,
            want_mailbox: MailboxRole::Inbox,
            ..base()
        },
        Case {
            name: "the server's word is taken",
            from: "carol@work.example",
            text: HAMMY,
            raw: b"X-Spam-Flag: YES\r\n\r\n",
            ..base()
        },
        Case {
            name: "unless it is not heeded",
            policy: Policy {
                server_says: Heed::No,
                ..on()
            },
            from: "carol@work.example",
            text: HAMMY,
            raw: b"X-Spam-Flag: YES\r\n\r\n",
            want_junk: false,
            want_mailbox: MailboxRole::Inbox,
            ..base()
        },
        Case {
            name: "the server's Junk is learned from, not judged",
            arrives_in: MailboxRole::Spam,
            want_junk: false,
            want_mailbox: MailboxRole::Spam,
            ..base()
        },
        Case {
            name: "a policy nobody set up judges nothing",
            policy: Policy::default(),
            want_junk: false,
            want_mailbox: MailboxRole::Inbox,
            ..base()
        },
    ];
    for case in cases {
        let (_dir, store) = trained().await;
        if let Some(origin) = &case.contact {
            let mut write = store.write().await.unwrap();
            mail_store::contact::put(&mut write, case.from, None, origin)
                .await
                .unwrap();
            write.commit().await.unwrap();
        }
        let mut arriving = message(500, case.from, "Hello", case.text);
        arriving.mailbox = case.arrives_in;
        if let Some(name) = case.to_name {
            arriving.to = vec![Address::named(name, "ada@example.test".parse().unwrap())];
        } else {
            arriving.to = vec![Address::new("ada@example.test".parse().unwrap())];
        }
        let arriving = stored(&store, arriving, case.raw).await;
        let sifted = sift(
            &store,
            account(),
            &caps(),
            &[arriving.id],
            &case.policy,
            at(1000),
        )
        .await
        .unwrap();
        assert_eq!(
            sifted.junk.contains(&arriving.id),
            case.want_junk,
            "{}",
            case.name
        );
        let now = held(&store, arriving.id).await;
        assert_eq!(now.role, case.want_mailbox, "{}", case.name);
        let mut read = store.read().await.unwrap();
        let junk_label = mail_store::label::list(&mut read, &account())
            .await
            .unwrap()
            .into_iter()
            .find(|label| label.name == JUNK_LABEL)
            .map(|label| label.id);
        assert_eq!(
            junk_label.is_some_and(|label| now.labels.contains(&label)),
            case.want_label,
            "{}",
            case.name
        );
    }
}

#[tokio::test]
async fn an_identity_with_an_empty_name_spares_nobody() {
    let (_dir, store) = trained_as(Some("")).await;
    let mut arriving = message(500, "promo@prizes.example", "Hello", SPAMMY);
    arriving.to = vec![Address::named("", "ada@example.test".parse().unwrap())];
    let arriving = stored(&store, arriving, b"").await;
    let sifted = sift(&store, account(), &caps(), &[arriving.id], &on(), at(1000))
        .await
        .unwrap();
    assert!(
        sifted.junk.contains(&arriving.id),
        "spared by an empty name"
    );
}

#[tokio::test]
async fn mail_whose_body_has_not_come_is_not_judged() {
    let (_dir, store) = trained().await;
    let mut arriving = message(500, "promo@prizes.example", "winner claim prize", SPAMMY);
    arriving.body = Body::Absent;
    let mut write = store.write().await.unwrap();
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::MessageUpsert(Box::new(arriving.clone()))],
        },
        Timestamp::now(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let sifted = sift(&store, account(), &caps(), &[arriving.id], &on(), at(1000))
        .await
        .unwrap();
    assert!(sifted.junk.is_empty());
}

#[tokio::test]
async fn undoing_spam_and_not_spam_leaves_the_counts_as_they_were() {
    let (_dir, store) = trained().await;
    let before = counts(&store).await;
    let arriving = stored(
        &store,
        message(500, "promo@prizes.example", "Hello", SPAMMY),
        b"",
    )
    .await;
    let spam = crate::act::perform(
        &store,
        mail_domain::On::Conversation(arriving.thread),
        Op::Spam,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert_eq!(counts(&store).await, (before.0 + 1, before.1));
    assert!(crate::act::take_back(&store, &spam).await.is_ok());
    assert_eq!(counts(&store).await, before, "Spam, undone");

    // Not Spam: from the Spam folder back out.
    crate::act::perform(
        &store,
        mail_domain::On::Conversation(arriving.thread),
        Op::Spam,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let restored = crate::act::perform(
        &store,
        mail_domain::On::Conversation(arriving.thread),
        Op::Restore,
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    // Spam taught spam, then Not Spam turned it to ham.
    assert_eq!(counts(&store).await, (before.0, before.1 + 1));
    assert!(crate::act::take_back(&store, &restored).await.is_ok());
    assert_eq!(
        counts(&store).await,
        (before.0, before.1),
        "ham forgotten, the spam it turned stays gone"
    );
}

#[tokio::test]
async fn taking_the_junk_label_off_teaches_not_spam() {
    let (_dir, store) = trained().await;
    let ham = || async { counts(&store).await.1 };
    let arriving = stored(
        &store,
        message(500, "promo@prizes.example", "Hello", SPAMMY),
        b"",
    )
    .await;
    let label = mail_domain::Label {
        id: mail_domain::LabelId::generate(),
        account: account(),
        name: JUNK_LABEL.to_owned(),
        color: None,
        origin: mail_domain::LabelOrigin::User,
    };
    let mut write = store.write().await.unwrap();
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::LabelUpsert(label.clone())],
        },
        Timestamp::now(),
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    let label = label.id;
    crate::act::perform(
        &store,
        mail_domain::On::Conversation(arriving.thread),
        Op::Label(label, Membership::In),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let before = ham().await;
    let off = crate::act::perform(
        &store,
        mail_domain::On::Conversation(arriving.thread),
        Op::Label(label, Membership::Out),
        mail_logic::erase::Delete::ToTrash,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    assert_eq!(ham().await, before + 1);
    assert!(crate::act::take_back(&store, &off).await.is_ok());
    assert_eq!(ham().await, before);
}

#[tokio::test]
async fn mail_already_here_teaches_once_from_spam_and_from_what_was_wanted_and_stays_put() {
    use mail_domain::{Mute, ReadState, ReplyMark, Star};
    let (_dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "ada@example.test").await;
    let put = async |n: u128, role: MailboxRole, change: fn(&mut Message)| {
        let mut m = message(n, "bob@work.example", "Minutes", HAMMY);
        m.mailbox = role;
        change(&mut m);
        stored(&store, m, b"").await
    };
    let plain: fn(&mut Message) = |_| {};
    let read: fn(&mut Message) = |m| m.read = ReadState::Read;
    let spam = put(1, MailboxRole::Spam, plain).await;
    put(2, MailboxRole::Inbox, |m| {
        m.marks = m.marks.with(ReplyMark::Replied);
    })
    .await;
    put(3, MailboxRole::Inbox, |m| m.star = Star::Starred).await;
    put(4, MailboxRole::Archive, read).await;
    // None of these teach: unread and left, opened and left, archived unread, thrown away,
    // muted, and called junk by the filter itself.
    put(5, MailboxRole::Inbox, plain).await;
    put(6, MailboxRole::Inbox, read).await;
    put(7, MailboxRole::Archive, plain).await;
    put(8, MailboxRole::Trash, read).await;
    let muted = put(9, MailboxRole::Archive, read).await;
    let judged = put(10, MailboxRole::Spam, plain).await;
    let mut write = store.write().await.unwrap();
    crate::write::apply(
        &mut write,
        &account(),
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::ThreadMute(muted.thread, Mute::Muted)],
        },
        Timestamp::now(),
    )
    .await
    .unwrap();
    mail_store::junk::judged_here(&mut write, judged.id)
        .await
        .unwrap();
    write.commit().await.unwrap();

    let stop = tokio_util::sync::CancellationToken::new();
    assert_eq!(learn_held(&store, &account(), &stop).await.unwrap(), 4);
    assert_eq!(counts(&store).await, (1, 3));
    assert_eq!(learn_held(&store, &account(), &stop).await.unwrap(), 0);
    assert_eq!(held(&store, spam.id).await.role, MailboxRole::Spam);
}

#[tokio::test]
async fn not_spam_spares_the_sender_whatever_the_server_says_until_called_spam_again() {
    let (_dir, store) = trained().await;
    let arrive = async |n: u128| {
        let mut m = message(n, "promo@prizes.example", "Hello", SPAMMY);
        // Not to the person's full name, which spares it by itself.
        m.to = Vec::new();
        let m = stored(&store, m, b"X-Spam-Flag: YES\r\n\r\n").await;
        let sifted = sift(&store, account(), &caps(), &[m.id], &on(), at(1000))
            .await
            .unwrap();
        let junk = sifted.junk.contains(&m.id);
        (m, junk)
    };
    let act = async |thread, op| {
        crate::act::perform(
            &store,
            mail_domain::On::Conversation(thread),
            op,
            mail_logic::erase::Delete::ToTrash,
            at(2000),
        )
        .await
        .unwrap();
    };
    let (first, junked) = arrive(500).await;
    assert!(junked);
    act(first.thread, Op::Restore).await;
    assert!(!arrive(501).await.1, "Not Spam sticks");
    act(first.thread, Op::Spam).await;
    assert!(arrive(502).await.1, "and Spam undoes it");
}
