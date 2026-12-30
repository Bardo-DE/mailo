//! What a person does all day, typed: filing and marking conversations, changing a draft, the
//! people and the accounts. Each command is typed as a terminal types it, and what it did is read
//! back from the store.

use crate::receipts::{ASKING, queued, raw_asking, seeded};
use crate::store::acct_account;
use jiff::Timestamp;
use mail_core::Store;
use mail_domain::*;
use std::sync::Arc;

const ME: &str = "me@example.test";

/// One person's terminal, over a store holding one conversation from Ada.
struct Terminal {
    store: Arc<Store>,
    thread: ThreadId,
    dir: tempfile::TempDir,
}

impl Terminal {
    async fn open() -> Terminal {
        let (store, dir, thread) = seeded(Some(raw_asking(""))).await;
        let folders = ["INBOX", "Junk", "Trash", "Archive", "Trips"];
        mail_core::fixtures::seed::folders(&store, &acct_account(), &folders).await;
        Terminal { store, thread, dir }
    }

    /// What `mailo <words>` answers. `THREAD` is the conversation, `MESSAGE` its message.
    async fn answers(&self, words: &[&str], stdin: &str) -> Result<String, String> {
        let words: Vec<String> = words
            .iter()
            .map(|word| match *word {
                "THREAD" => self.thread.to_string(),
                "MESSAGE" => ASKING.to_string(),
                word => word.to_owned(),
            })
            .collect();
        let mut command = crate::cli_mail::parse(&words)?;
        match &mut command {
            mail_app::cli::Command::Edit(edit) => edit.text = stdin.to_owned(),
            mail_app::cli::Command::Signature {
                verb: Some(mail_app::cli::signature::SignatureCommand::Add { text, .. }),
                ..
            } => *text = stdin.to_owned(),
            mail_app::cli::Command::Compose(compose) => compose.body = stdin.to_owned(),
            _ => {}
        }
        let now = Timestamp::from_second(1_700_000_100).unwrap();
        let mail = crate::cli_mail::mail_at(&self.store, now)
            .with_config(Some(self.dir.path().to_owned()));
        mail_app::cli::run(&mail, &command).await
    }

    async fn says(&self, line: &str) -> String {
        let words: Vec<&str> = line.split_whitespace().collect();
        self.answers(&words, "")
            .await
            .unwrap_or_else(|why| panic!("{line}: {why}"))
    }

    async fn refuses(&self, line: &str) -> String {
        let words: Vec<&str> = line.split_whitespace().collect();
        match self.answers(&words, "").await {
            Err(why) => why,
            Ok(said) => panic!("{line}: {said}"),
        }
    }

    async fn summary(&self) -> ThreadSummary {
        let mut read = self.store.read().await.unwrap();
        mail_core::read::summary(&mut read, self.thread)
            .await
            .unwrap()
            .expect("the conversation")
    }

    async fn message(&self) -> Message {
        let mut read = self.store.read().await.unwrap();
        mail_core::read::message(&mut read, ASKING)
            .await
            .unwrap()
            .expect("the message")
    }
}

#[tokio::test]
async fn a_conversation_is_filed_and_marked() {
    let at = Terminal::open().await;
    // (what is typed, what is then true of the message)
    type Holds = fn(&Message) -> bool;
    let steps: &[(&str, Holds)] = &[
        ("read THREAD", |m| m.read == ReadState::Read),
        ("unread THREAD", |m| m.read == ReadState::Unread),
        ("star THREAD", |m| m.star == Star::Starred),
        ("unstar THREAD", |m| m.star == Star::Unstarred),
        ("flag blue THREAD", |m| {
            m.star == Star::Starred && m.flag == Hue::Blue
        }),
        ("flag none THREAD", |m| m.star == Star::Unstarred),
        ("spam THREAD", |m| m.mailbox == MailboxRole::Spam),
        ("restore THREAD", |m| m.mailbox == MailboxRole::Inbox),
        ("archive THREAD", |m| m.mailbox == MailboxRole::Archive),
        ("restore THREAD", |m| m.mailbox == MailboxRole::Inbox),
        ("trash THREAD", |m| m.mailbox == MailboxRole::Trash),
        // So already: said, and nothing changes.
        ("trash THREAD", |m| m.mailbox == MailboxRole::Trash),
    ];
    for (line, holds) in steps {
        let said = at.says(line).await;
        assert!(said.contains("figures"), "{line}: {said}");
        let message = at.message().await;
        assert!(holds(&message), "{line}: {message:?}");
    }
    assert!(!queued(&at.store).await.is_empty(), "the server is told");
    let said = at.says("trash THREAD").await;
    assert!(said.starts_with("already "), "{said}");
    // The first is done and said before the one that is not there stops it.
    let nobody = ThreadId::generate();
    let said = at.refuses(&format!("restore THREAD {nobody}")).await;
    assert!(
        said.contains("figures") && said.contains("no conversation"),
        "{said}"
    );
    assert_eq!(at.message().await.mailbox, MailboxRole::Inbox);
    at.says("trash THREAD").await;

    let asked = at.refuses("erase THREAD").await;
    assert!(asked.contains("--yes"), "{asked}");
    assert_eq!(at.message().await.mailbox, MailboxRole::Trash);
    assert!(at.says("erase --yes THREAD").await.contains("1 message"));
    let gone = at.refuses("read THREAD").await;
    assert!(gone.contains("no conversation"), "{gone}");
}

#[tokio::test]
async fn mail_that_is_in_neither_trash_nor_spam_is_not_erased() {
    let at = Terminal::open().await;
    let said = at.refuses("erase --yes THREAD").await;
    assert!(said.contains("mailo trash"), "{said}");
    assert_eq!(at.message().await.mailbox, MailboxRole::Inbox);
}

#[tokio::test]
async fn a_conversation_is_muted_and_reminded_of() {
    let at = Terminal::open().await;
    at.says("mute THREAD").await;
    assert_eq!(at.summary().await.mute, Mute::Muted);
    at.says("unmute THREAD").await;
    assert_eq!(at.summary().await.mute, Mute::Unmuted);
    at.says("remind THREAD +3d").await;
    assert!(matches!(
        at.summary().await.follow_up,
        FollowUp::Until { .. }
    ));
    at.says("remind THREAD off").await;
    assert_eq!(at.summary().await.follow_up, FollowUp::Inactive);
    at.refuses("remind THREAD whenever").await;
    // Now is long after this terminal's clock, so the past is typed as a date before it.
    let said = at.refuses("remind THREAD 2020-01-01").await;
    assert!(said.contains("has passed"), "{said}");
}

#[tokio::test]
async fn labels_are_made_put_on_and_taken_off() {
    let at = Terminal::open().await;
    let missing = at.refuses("label add Trip THREAD").await;
    assert!(missing.contains("mailo label new"), "{missing}");
    at.says("label new me@example.test Trip").await;
    assert!(at.says("label").await.contains("Trip"));
    // Whatever its case.
    at.says("label add trip THREAD").await;
    assert_eq!(at.message().await.labels.len(), 1);
    at.says("label remove Trip THREAD").await;
    assert!(at.message().await.labels.is_empty());
    at.says("copy Trip THREAD").await;
    let message = at.message().await;
    assert_eq!(
        (message.labels.len(), message.mailbox),
        (1, MailboxRole::Inbox)
    );
    at.says("label remove Trip THREAD").await;
    at.says("move Trip THREAD").await;
    let message = at.message().await;
    assert_eq!(
        (message.labels.len(), message.mailbox),
        (1, MailboxRole::Archive)
    );
}

#[tokio::test]
async fn a_conversation_moves_into_a_folder_nothing_was_moved_to_before() {
    let at = Terminal::open().await;
    at.says("move trips THREAD").await;
    let message = at.message().await;
    assert_eq!(
        (message.labels.len(), message.mailbox),
        (1, MailboxRole::Archive)
    );
    // The folder's own label: the person can neither rename nor delete it as one of theirs.
    let mut write = at.store.write().await.unwrap();
    let now = Timestamp::from_second(1_700_000_200).unwrap();
    let label = mail_core::folder::label_of(&mut write, &acct_account(), "Trips", now)
        .await
        .unwrap();
    assert_eq!(message.labels, [label]);
}

/// The id a command printed after `word`.
fn id_after(said: &str, word: &str) -> String {
    said.lines()
        .find_map(|line| line.strip_prefix(word))
        .unwrap_or_else(|| panic!("no {word:?} in {said}"))
        .trim()
        .to_owned()
}

#[tokio::test]
async fn a_draft_is_changed_and_read_back() {
    let at = Terminal::open().await;
    let made = at
        .answers(
            &[
                "compose",
                "--to",
                "kim@x.test",
                "--subject",
                "lunch",
                "--cc",
                "lee@x.test",
                "--priority",
                "high",
                "--delivery-report",
            ],
            "noon?",
        )
        .await
        .unwrap();
    let id = id_after(&made, "draft ");
    let said = at.says(&format!("drafts {id}")).await;
    for part in [
        "kim@x.test",
        "lee@x.test",
        "lunch",
        "noon?",
        "high priority",
        "delivery report",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    let said = at
        .answers(
            &[
                "edit",
                &id,
                "--to",
                "ada@x.test",
                "--no-cc",
                "--subject",
                "dinner",
                "--text",
                "--priority",
                "normal",
                "--delivery-report",
                "off",
            ],
            "at eight",
        )
        .await
        .unwrap();
    for part in ["ada@x.test", "dinner", "at eight"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    for part in [
        "kim@x.test",
        "lee@x.test",
        "lunch",
        "noon?",
        "priority",
        "delivery",
    ] {
        assert!(!said.contains(part), "{part}: {said}");
    }
    // What is not named stays.
    let said = at.says(&format!("edit {id} --subject supper")).await;
    assert!(
        said.contains("ada@x.test") && said.contains("at eight"),
        "{said}"
    );
    // Text goes out as `format=flowed`: a line's trailing space would join it to the next.
    let typed = "one \ntwo\n";
    at.answers(&["edit", &id, "--text"], typed).await.unwrap();
    let mut read = at.store.read().await.unwrap();
    let held = mail_core::read::draft(&mut read, id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(held.text, mail_logic::editor::plain_to_flowed(typed));
    drop(read);
    // No text on stdin is not the wish for an empty message.
    at.answers(&["edit", &id, "--text"], "").await.unwrap_err();
    at.refuses(&format!("edit {id} --from nobody@x.test")).await;
    at.says("account alias add me@example.test sales@example.test")
        .await;
    let said = at
        .says(&format!("edit {id} --from sales@example.test"))
        .await;
    assert!(said.contains("sales@example.test"), "{said}");
    let said = at.says(&format!("edit {id} --from me@example.test")).await;
    assert!(!said.contains("sales@example.test"), "{said}");
    // Nothing to change, or both ways at once, is a mistake.
    at.refuses(&format!("edit {id}")).await;
    at.refuses(&format!("edit {id} --cc a@x.test --no-cc"))
        .await;
}

#[tokio::test]
async fn a_message_here_is_sent_again_and_passed_on() {
    let at = Terminal::open().await;
    let said = at.says("again MESSAGE").await;
    assert!(said.contains("figures"), "{said}");
    at.says(&format!("discard {}", id_after(&said, "draft ")))
        .await;
    at.refuses("redirect MESSAGE").await;
    let said = at.says("redirect MESSAGE --to kim@x.test").await;
    assert!(said.contains("kim@x.test"), "{said}");
    assert!(
        queued(&at.store)
            .await
            .iter()
            .any(|op| matches!(op, ProtoOp::Submit { .. })),
        "it waits to be sent"
    );
}

#[tokio::test]
async fn people_are_marked_blocked_and_reported() {
    let at = Terminal::open().await;
    at.says("vip add kim@x.test Kim Li").await;
    assert!(at.says("vip").await.contains("Kim Li"));
    at.says("vip remove kim@x.test").await;
    at.says("vip add ada@example.test").await;
    assert!(at.says("search is:vip").await.contains("figures"));
    at.says("vip remove ada@example.test").await;
    assert!(at.says("vip list").await.contains("no VIPs"));

    // By the conversation, then by the address, which is blocked already.
    assert!(at.says("block THREAD").await.contains("ada@example.test"));
    assert!(at.says("rules").await.contains("ada@example.test"));
    let again = at.says("block ada@example.test").await;
    assert!(again.contains("already"), "{again}");
    at.refuses("block nobody").await;
    at.refuses("block me@example.test").await;
    at.refuses("vip remove nobody@x.test").await;

    at.says("phishing THREAD").await;
    assert_eq!(at.message().await.mailbox, MailboxRole::Spam);
}

#[tokio::test]
async fn a_group_is_made_filled_and_deleted() {
    let at = Terminal::open().await;
    at.says("group new Climbers kim@x.test lee@x.test").await;
    let said = at.says("group show climbers").await;
    assert!(
        said.contains("kim@x.test") && said.contains("lee@x.test"),
        "{said}"
    );
    at.refuses("group new climbers").await;
    at.says("group add Climbers ada@x.test").await;
    at.says("group remove Climbers kim@x.test").await;
    at.refuses("group remove Climbers kim@x.test").await;
    let said = at.says("compose --to climbers --subject Saturday").await;
    assert!(
        said.contains("lee@x.test") && said.contains("ada@x.test"),
        "{said}"
    );
    at.refuses("compose --to Swimmers").await;
    at.says("group rename Climbers Walkers").await;
    let said = at.says("group").await;
    assert!(said.contains("Walkers  (2)"), "{said}");
    at.says("group delete Walkers").await;
    at.refuses("group show Walkers").await;
}

#[tokio::test]
async fn an_account_is_named_paused_and_checked_as_asked() {
    let at = Terminal::open().await;
    at.says("account name me@example.test Home mail").await;
    at.says("account pause me@example.test").await;
    let said = at.says("account").await;
    assert!(
        said.contains("called Home mail") && said.contains("paused"),
        "{said}"
    );
    at.says("account resume me@example.test").await;
    at.says("account name me@example.test").await;
    let said = at.says("account").await;
    assert!(
        !said.contains("called") && !said.contains("paused"),
        "{said}"
    );

    let said = at
        .says("account check me@example.test --every 15 --text 90")
        .await;
    assert!(
        said.contains("every 15 minutes") && said.contains("90 day"),
        "{said}"
    );
    // What is not named stays.
    let said = at
        .says("account check me@example.test --every manually")
        .await;
    assert!(
        said.contains("only when you sync") && said.contains("90 day"),
        "{said}"
    );
    at.refuses("account check me@example.test --every 0").await;
    // It is an IMAP account: no copies to remove, and no relay.
    at.refuses("account check me@example.test --remove 1 --yes")
        .await;
    at.refuses("account relay me@example.test https://relay.example.test/")
        .await;
    at.says("account labels me@example.test off").await;
    at.refuses("account pause nobody@x.test").await;
    // Its provider keeps no contacts.
    at.refuses("account contacts me@example.test on").await;

    at.says("folder use me@example.test archive Trips").await;
    at.says("folder use me@example.test archive").await;
    at.refuses("folder use me@example.test trash Delted").await;
    at.refuses("folder use me@example.test trash INBOX").await;
}

#[tokio::test]
async fn an_account_sends_as_its_aliases_too() {
    let at = Terminal::open().await;
    at.says("account sender me@example.test Mina Ek").await;
    let said = at
        .answers(
            &[
                "account",
                "alias",
                "add",
                ME,
                "sales@example.test",
                "--name",
                "Sales Desk",
            ],
            "",
        )
        .await
        .unwrap();
    assert!(said.contains("Sales Desk"), "{said}");
    at.says("account alias edit me@example.test sales@example.test --reply-to desk@example.test")
        .await;
    let said = at.says("account alias list me@example.test").await;
    for part in ["Mina Ek", "Sales Desk", "answers to desk@example.test"] {
        assert!(said.contains(part), "{part}: {said}");
    }
    at.says("account alias remove me@example.test sales@example.test")
        .await;
    at.refuses("account alias remove me@example.test me@example.test")
        .await;
}

#[tokio::test]
async fn an_address_keeps_several_signatures() {
    let at = Terminal::open().await;
    let first = at
        .answers(&["signature", "add", ME, "Work"], "Mina\nExample Ltd\n")
        .await
        .unwrap();
    assert!(first.contains("new messages and replies"), "{first}");
    let second = at
        .answers(&["signature", "add", ME, "Short"], "M.\n")
        .await
        .unwrap();
    let id = id_after(&second, "signature ");
    at.says(&format!("signature use {id} --for replies")).await;
    at.says(&format!("signature rename {id} Initial")).await;
    let said = at.says("signature list").await;
    assert!(said.contains("Initial  (replies)"), "{said}");
    assert!(said.contains("Work  (new messages)"), "{said}");
    at.refuses(&format!("signature delete {id}")).await;
    at.says(&format!("signature delete {id} --yes")).await;
    assert!(!at.says("signature list").await.contains("Initial"));
    at.refuses("signature").await;
}

#[tokio::test]
async fn a_search_is_kept_as_a_view() {
    let at = Terminal::open().await;
    at.says("view save Ada from:ada -subject:lunch").await;
    let said = at.says("view").await;
    assert!(
        said.contains("from:ada") && said.contains("-subject:lunch"),
        "{said}"
    );
    assert!(at.says("view show ada").await.contains("figures"));
    // Saved again, it is the same view with another search.
    at.says("view save Ada subject:nothing").await;
    assert_eq!(at.says("view").await.lines().count(), 1);
    assert!(at.says("view show Ada").await.contains("nothing is in"));
    at.says("view delete Ada").await;
    at.refuses("view show Ada").await;
}

#[tokio::test]
async fn a_rule_moves_in_the_order() {
    let at = Terminal::open().await;
    at.says("rules add first from:a --star").await;
    at.says("rules add second from:b --star").await;
    at.says("rules move second up").await;
    let said = at.says("rules").await;
    assert!(said.find("second") < said.find("first"), "{said}");
}

/// What the person chose in Settings holds for a message begun here and for Delete, as it does in
/// the window.
#[tokio::test]
async fn a_command_does_as_the_settings_say() {
    let at = Terminal::open().await;
    let blind = async || {
        let mut read = at.store.read().await.unwrap();
        let drafts = mail_core::read::drafts(&mut read, &acct_account())
            .await
            .unwrap();
        drafts.iter().map(|draft| draft.bcc.len()).sum::<usize>()
    };
    let erased_soon = async || {
        let mut read = at.store.read().await.unwrap();
        mail_core::fixtures::seed::erased_soon(&mut read, ASKING).await
    };
    at.says("reply MESSAGE").await;
    assert_eq!(blind().await, 0);
    at.says("trash THREAD").await;
    assert!(!erased_soon().await, "Delete moves to Trash");
    at.says("restore THREAD").await;

    std::fs::write(
        at.dir.path().join("settings.toml"),
        "[compose]\ncopy_myself = \"bcc\"\n[mailboxes]\ndelete = \"now\"\n",
    )
    .unwrap();
    at.says("reply MESSAGE").await;
    assert_eq!(blind().await, 1, "a copy to myself");
    at.says("trash THREAD").await;
    assert!(erased_soon().await, "Delete deletes now");
}

#[tokio::test]
async fn a_folder_the_server_does_not_list_is_given_no_role() {
    let at = Terminal::open().await;
    at.says("folder use me@example.test archive Trips").await;
    for path in ["INBOX", "Nowhere"] {
        let why = at
            .refuses(&format!("folder use me@example.test archive {path}"))
            .await;
        assert!(why.contains(path), "{why}");
    }
}

/// An account removed is closed to assistants, so that added again it starts as every account does.
#[tokio::test]
async fn an_account_removed_is_no_longer_open_to_assistants() {
    let at = Terminal::open().await;
    let file = mail_ui_model::settings::SettingsFile::in_dir(at.dir.path());
    mail_ui_model::settings::change(&file, |settings| {
        settings.assistants.accounts =
            vec!["Me@example.test".to_owned(), "b@example.test".to_owned()];
    })
    .unwrap();
    at.says(&format!("account remove {ME} --yes")).await;
    let left = mail_ui_model::settings::load(&file).assistants.accounts;
    assert_eq!(left, ["b@example.test"]);
}
