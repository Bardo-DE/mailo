use mail_domain::{
    ContentId, DeliveryReport, DraftId, IsDefault, Mode, Priority, ReceiptRequest, ReplyStands,
    Retry, SendState, TemplateId, ThreadId,
};
use sqlx::AssertSqlSafe;

use super::*;
use crate::fixture::{self, at, committed, id, open, person};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Store, account, message, outbox};

async fn composer() -> (tempfile::TempDir, Store, AccountId, IdentityId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    let identity =
        fixture::add_identity(&store, &ada, "ada@example.test", IsDefault::Default).await;
    (dir, store, ada, identity)
}

async fn count(store: &Store, table: &'static str) -> i64 {
    let mut read = store.read().await.unwrap();
    sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
        .fetch_one(read.connection())
        .await
        .unwrap()
}

/// A draft with every field that is not a default set, so a column the store forgot reads back
/// as a difference.
async fn full(store: &Store, ada: &AccountId, identity: IdentityId) -> Record {
    let (attachments, _) = committed!(store, w => vec![
        attach(&mut w, "notes.txt", "text/plain", b"notes", None).await.unwrap(),
        attach(
            &mut w,
            "logo.png",
            "image/png",
            b"logo",
            ContentId::parse("<logo@example.test>"),
        )
        .await
        .unwrap(),
    ]);
    Record {
        to: vec![person("one@example.test"), person("two@example.test")],
        cc: vec![person("carbon@example.test")],
        bcc: vec![person("blind@example.test")],
        reply_to: vec![person("list@example.test")],
        html: Some("<p>hello</p>".to_owned()),
        attachments,
        receipt: ReceiptRequest::Requested,
        openpgp: Some(Mode::Sign),
        smime: None,
        priority: Priority::High,
        delivery: DeliveryReport::Requested,
        original: None,
        automatic: true,
        ..fixture::draft(ada, identity, "Re: the thing", 10)
    }
}

#[tokio::test]
async fn a_draft_reads_back_whole_with_its_addresses_and_attachments_in_order() {
    let (_dir, store, ada, identity) = composer().await;
    let draft = full(&store, &ada, identity).await;
    let ((), topics) = committed!(store, w => put(&mut w, &draft).await.unwrap());
    assert!(topics.areas.contains(Areas::DRAFTS));

    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, draft.id).await.unwrap(), Some(draft.clone()));
    assert_eq!(get(&mut read, DraftId::generate()).await.unwrap(), None);
    let read_back = get(&mut read, draft.id).await.unwrap().unwrap();
    assert_eq!(
        read_back.to,
        vec![person("one@example.test"), person("two@example.test")],
        "recipients keep their order"
    );
    assert_eq!(read_back.bcc, vec![person("blind@example.test")]);
    assert_eq!(read_back.attachments[0].name, "notes.txt");
    assert_eq!(
        read_back.attachments[1].content_id,
        ContentId::parse("logo@example.test")
    );
    let bytes = blob::get(&mut read, &read_back.attachments[0].blob)
        .await
        .unwrap();
    assert_eq!(
        bytes.as_deref(),
        Some(&b"notes"[..]),
        "the bytes are the blob store's"
    );
}

#[tokio::test]
async fn the_message_a_draft_passes_on_is_kept_with_its_pictures_until_it_is_dropped() {
    let (_dir, store, ada, identity) = composer().await;
    let (original, _) = committed!(store, w => Original {
        text: "what it said".to_owned(),
        html: blob::put(&mut w, b"<p>what it said</p>").await.unwrap(),
        pictures: vec![
            attach(&mut w, "logo.png", "image/png", b"logo", ContentId::parse("<logo@x.test>"))
                .await
                .unwrap(),
        ],
    });
    let kept = Record {
        original: Some(original.clone()),
        ..fixture::draft(&ada, identity, "Fwd: the thing", 10)
    };
    committed!(store, w => put(&mut w, &kept).await.unwrap());
    // Long after: nothing but the draft names these bytes.
    let later = at(0) + jiff::SignedDuration::from_hours(24 * 400);
    committed!(store, w => blob::sweep(&mut w, later).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, kept.id).await.unwrap(), Some(kept.clone()));
    for hash in [original.html, original.pictures[0].blob] {
        assert!(blob::exists(&mut read, &hash).await.unwrap());
    }
    drop(read);

    // Dropped from the draft, it is gone from it.
    let without = Record {
        original: None,
        ..kept.clone()
    };
    committed!(store, w => put(&mut w, &without).await.unwrap());
    assert_eq!(count(&store, "draft_original").await, 0);
    assert_eq!(count(&store, "draft_original_picture").await, 0);

    // And it goes with a draft that is removed.
    committed!(store, w => put(&mut w, &kept).await.unwrap());
    committed!(store, w => remove(&mut w, kept.id).await.unwrap());
    assert_eq!(count(&store, "draft_original").await, 0);
    assert_eq!(count(&store, "draft_original_picture").await, 0);
}

#[tokio::test]
async fn every_send_state_reads_back_as_written() {
    let (_dir, store, ada, identity) = composer().await;
    let message = {
        let thread = fixture::bare_thread(&store, &ada).await;
        fixture::bare_message(&store, &ada, thread).await
    };
    let states = [
        SendState::Editing,
        SendState::Queued,
        SendState::Scheduled { at: at(5_000) },
        SendState::Sending,
        SendState::Failed {
            reason: "refused".to_owned(),
            retry: Retry::After(std::time::Duration::from_secs(30)),
        },
        SendState::Sent {
            at: at(6_000),
            message: None,
        },
        SendState::Sent {
            at: at(6_000),
            message: Some(message),
        },
    ];
    for state in states {
        let draft = Record {
            state: state.clone(),
            ..fixture::draft(&ada, identity, "state", 1)
        };
        committed!(store, w => put(&mut w, &draft).await.unwrap());
        let mut read = store.read().await.unwrap();
        assert_eq!(
            get(&mut read, draft.id).await.unwrap().unwrap().state,
            state
        );
    }
}

#[tokio::test]
async fn drafts_list_newest_first_and_saving_again_replaces_in_place() {
    let (_dir, store, ada, identity) = composer().await;
    let older = fixture::draft(&ada, identity, "older", 1);
    let mut newer = fixture::draft(&ada, identity, "newer", 99);
    committed!(store, w => {
        put(&mut w, &older).await.unwrap();
        put(&mut w, &newer).await.unwrap();
    });
    let ids = |drafts: Vec<Record>| drafts.iter().map(|draft| draft.id).collect::<Vec<_>>();
    let mut read = store.read().await.unwrap();
    assert_eq!(
        ids(list(&mut read, &ada).await.unwrap()),
        vec![newer.id, older.id]
    );
    drop(read);

    newer.subject = "edited".to_owned();
    newer.to = vec![person("only@example.test")];
    newer.updated = at(100);
    committed!(store, w => put(&mut w, &newer).await.unwrap());
    let mut read = store.read().await.unwrap();
    let drafts = list(&mut read, &ada).await.unwrap();
    assert_eq!(
        ids(drafts.clone()),
        vec![newer.id, older.id],
        "an autosave is not a new draft"
    );
    assert_eq!(
        drafts[0].to,
        vec![person("only@example.test")],
        "its addresses are replaced"
    );
    assert_eq!(count(&store, "draft_address").await, 2);

    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let mut read = store.read().await.unwrap();
    assert!(list(&mut read, &id("bob")).await.unwrap().is_empty());
}

#[tokio::test]
async fn saving_a_draft_again_keeps_what_is_queued_for_it() {
    let (_dir, store, ada, identity) = composer().await;
    let draft = fixture::draft(&ada, identity, "queued", 1);
    committed!(store, w => put(&mut w, &draft).await.unwrap());
    let queued = outbox::tests::enqueue_submit(&store, &ada, draft.id).await;

    committed!(store, w => put(&mut w, &Record { subject: "edited".into(), ..draft.clone() }).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert!(
        outbox::get(&mut read, queued).await.unwrap().is_some(),
        "an upsert, not a delete and an insert, which would cascade"
    );
}

#[tokio::test]
async fn a_removed_draft_takes_its_rows_and_what_is_queued_for_it_and_leaves_its_reminder() {
    let (_dir, store, ada, identity) = composer().await;
    let draft = full(&store, &ada, identity).await;
    committed!(store, w => put(&mut w, &draft).await.unwrap());
    let submit = outbox::tests::enqueue_submit(&store, &ada, draft.id).await;
    let upload = outbox::tests::enqueue_keep(&store, &ada, draft.id, 5).await;
    let drop_copy = outbox::tests::enqueue_drop(&store, &ada, draft.id).await;
    let held = Held {
        draft: draft.id,
        account: ada.clone(),
        message_id: fixture::rfc("sent@example.test"),
        thread: None,
        at: at(9_000),
        set: at(8_000),
    };
    committed!(store, w => hold(&mut w, &held).await.unwrap());

    let (removed, topics) = committed!(store, w => remove(&mut w, draft.id).await.unwrap());
    assert!(removed);
    assert!(topics.areas.contains(Areas::DRAFTS | Areas::OUTBOX));
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, draft.id).await.unwrap(), None);
    assert_eq!(
        outbox::get(&mut read, submit).await.unwrap(),
        None,
        "a discarded draft is not sent"
    );
    assert_eq!(outbox::get(&mut read, upload).await.unwrap(), None);
    assert!(
        outbox::get(&mut read, drop_copy).await.unwrap().is_some(),
        "taking its copy off the server is for after it is gone"
    );
    assert_eq!(held_for(&mut read, draft.id).await.unwrap(), Some(held));
    drop(read);
    assert_eq!(count(&store, "draft_address").await, 0);
    assert_eq!(count(&store, "draft_attachment").await, 0);

    let (again, topics) = committed!(store, w => remove(&mut w, draft.id).await.unwrap());
    assert!(!again);
    assert!(topics.is_empty());
}

#[tokio::test]
async fn the_send_state_moves_without_touching_the_rest() {
    let (_dir, store, ada, identity) = composer().await;
    let draft = full(&store, &ada, identity).await;
    committed!(store, w => put(&mut w, &draft).await.unwrap());

    let sent = SendState::Sent {
        at: at(50),
        message: None,
    };
    committed!(store, w => set_state(&mut w, draft.id, &sent, at(50)).await.unwrap());
    let mut read = store.read().await.unwrap();
    let read_back = get(&mut read, draft.id).await.unwrap().unwrap();
    assert_eq!(
        read_back,
        Record {
            state: sent,
            updated: at(50),
            ..draft.clone()
        }
    );

    let failed = SendState::Failed {
        reason: "no".to_owned(),
        retry: Retry::Fatal,
    };
    committed!(store, w => set_state(&mut w, draft.id, &failed, at(60)).await.unwrap());
    committed!(store, w => set_state(&mut w, draft.id, &SendState::Queued, at(70)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, draft.id).await.unwrap().unwrap().state,
        SendState::Queued,
        "a failure does not outlive the state it was of"
    );
}

#[tokio::test]
async fn moving_a_draft_that_is_gone_is_an_error_and_not_an_insert() {
    let (_dir, store, _ada, _identity) = composer().await;
    let mut write = store.write().await.unwrap();
    let ghost = set_state(&mut write, DraftId::generate(), &SendState::Queued, at(1)).await;
    assert!(
        matches!(ghost, Err(StoreError::NotFound { what: "draft" })),
        "{ghost:?}"
    );
}

#[tokio::test]
async fn a_draft_names_a_stored_identity_account_and_blob() {
    let (_dir, store, ada, identity) = composer().await;
    let mut no_blob = fixture::draft(&ada, identity, "x", 1);
    no_blob.attachments.push(Attachment {
        name: "a".to_owned(),
        mime: "text/plain".to_owned(),
        blob: fixture::hash(9),
        content_id: None,
    });
    let drafts = [
        fixture::draft(&id("nobody"), identity, "x", 1),
        fixture::draft(&ada, IdentityId::generate(), "x", 1),
        no_blob,
    ];
    for draft in &drafts {
        let mut write = store.write().await.unwrap();
        let refused = put(&mut write, draft).await;
        assert!(
            matches!(refused, Err(StoreError::Conflict { .. })),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn the_message_a_draft_answers_going_leaves_the_draft() {
    let (_dir, store, ada, identity) = composer().await;
    let thread = ThreadId::generate();
    let original = fixture::record(&ada, thread, 1);
    fixture::put(&store, std::slice::from_ref(&original)).await;
    let draft = Record {
        in_reply_to: Some(original.id),
        ..fixture::draft(&ada, identity, "Re: Subject 1", 1)
    };
    committed!(store, w => put(&mut w, &draft).await.unwrap());
    committed!(store, w => message::delete(&mut w, &[original.id]).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, draft.id).await.unwrap().unwrap().in_reply_to,
        None
    );
}

#[tokio::test]
async fn a_conversation_says_how_the_reply_answering_it_stands_until_it_has_left() {
    let (_dir, store, ada, identity) = composer().await;
    let (answered, forwarded) = (ThreadId::generate(), ThreadId::generate());
    let original = fixture::record(&ada, answered, 1);
    let other = fixture::record(&ada, forwarded, 2);
    fixture::put(&store, &[original.clone(), other.clone()]).await;
    let reply = Record {
        in_reply_to: Some(original.id),
        ..fixture::draft(&ada, identity, "Re: Subject 1", 3)
    };
    let second = Record {
        id: DraftId::generate(),
        state: SendState::Failed {
            reason: "refused".to_owned(),
            retry: Retry::NeedsReauth,
        },
        ..reply.clone()
    };
    let forward = Record {
        forward_of: Some(other.id),
        ..fixture::draft(&ada, identity, "Fwd: Subject 2", 4)
    };
    let ruled = Record {
        id: DraftId::generate(),
        in_reply_to: Some(other.id),
        original: None,
        automatic: true,
        ..reply.clone()
    };
    committed!(store, w => {
        put(&mut w, &reply).await.unwrap();
        put(&mut w, &second).await.unwrap();
        put(&mut w, &forward).await.unwrap();
        put(&mut w, &ruled).await.unwrap();
    });
    let stands = async || {
        let mut read = store.read().await.unwrap();
        unsent_replies(&mut read, &ada).await.unwrap()
    };
    assert_eq!(
        stands().await,
        [(answered, ReplyStands::Failed)].into(),
        "the failed one over the one being written; no forward, and none a rule made"
    );

    committed!(store, w => remove(&mut w, second.id).await.unwrap());
    let held = at(60);
    let cases = [
        (SendState::Editing, Some(ReplyStands::Written)),
        (SendState::Queued, Some(ReplyStands::Leaving)),
        (SendState::Sending, Some(ReplyStands::Leaving)),
        (
            SendState::Scheduled { at: held },
            Some(ReplyStands::Scheduled { at: held }),
        ),
        (
            SendState::Failed {
                reason: "no network".to_owned(),
                retry: Retry::Now,
            },
            Some(ReplyStands::Leaving),
        ),
        (
            SendState::Failed {
                reason: "refused".to_owned(),
                retry: Retry::Fatal,
            },
            Some(ReplyStands::Failed),
        ),
        (
            SendState::Sent {
                at: at(61),
                message: None,
            },
            None,
        ),
    ];
    for (state, want) in cases {
        committed!(store, w => set_state(&mut w, reply.id, &state, at(5)).await.unwrap());
        assert_eq!(stands().await.get(&answered).copied(), want, "{state:?}");
    }
}

#[tokio::test]
async fn two_drafts_attaching_the_same_bytes_share_one_blob() {
    let (_dir, store, ada, identity) = composer().await;
    let (first, _) =
        committed!(store, w => attach(&mut w, "a.txt", "text/plain", b"same", None).await.unwrap());
    let (second, _) =
        committed!(store, w => attach(&mut w, "b.txt", "text/plain", b"same", None).await.unwrap());
    assert_eq!(first.blob, second.blob);
    let one = Record {
        attachments: vec![first],
        ..fixture::draft(&ada, identity, "one", 1)
    };
    let two = Record {
        attachments: vec![second],
        ..fixture::draft(&ada, identity, "two", 2)
    };
    committed!(store, w => {
        put(&mut w, &one).await.unwrap();
        put(&mut w, &two).await.unwrap();
    });
    assert_eq!(count(&store, "blob").await, 1);
}

#[tokio::test]
async fn removing_an_identity_hands_its_drafts_and_templates_to_the_default() {
    let (_dir, store, ada, default) = composer().await;
    let other =
        fixture::add_identity(&store, &ada, "alias@example.test", IsDefault::Alternate).await;
    let draft = fixture::draft(&ada, other, "from the alias", 1);
    let template = fixture::template(&ada, other, "from the alias");
    committed!(store, w => {
        put(&mut w, &draft).await.unwrap();
        put_template(&mut w, &template).await.unwrap();
    });
    let ((), topics) =
        committed!(store, w => account::remove_identity(&mut w, other).await.unwrap());
    assert!(topics.areas.contains(Areas::DRAFTS));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, draft.id).await.unwrap().unwrap().identity,
        default
    );
    assert_eq!(
        self::template(&mut read, template.id)
            .await
            .unwrap()
            .unwrap()
            .identity,
        default
    );
}

#[tokio::test]
async fn templates_list_by_name_without_case_replace_and_remove() {
    let (_dir, store, ada, identity) = composer().await;
    let zed = fixture::template(&ada, identity, "Zed");
    let mut apple = fixture::template(&ada, identity, "apple");
    let mut bob = fixture::template(&ada, identity, "Bob");
    bob.to = vec![person("one@example.test")];
    bob.openpgp = Some(Mode::SignAndEncrypt);
    bob.smime = Some(Mode::Encrypt);
    bob.receipt = ReceiptRequest::Requested;
    let (file, _) =
        committed!(store, w => attach(&mut w, "f", "text/plain", b"f", None).await.unwrap());
    bob.attachments = vec![file];
    committed!(store, w => {
        put_template(&mut w, &zed).await.unwrap();
        put_template(&mut w, &bob).await.unwrap();
        put_template(&mut w, &apple).await.unwrap();
    });
    let names = |all: Vec<TemplateRecord>| all.into_iter().map(|t| t.name).collect::<Vec<_>>();
    let mut read = store.read().await.unwrap();
    assert_eq!(
        names(templates(&mut read, &ada).await.unwrap()),
        ["apple", "Bob", "Zed"]
    );
    assert_eq!(
        self::template(&mut read, bob.id).await.unwrap(),
        Some(bob.clone())
    );
    drop(read);

    apple.name = "zzz".to_owned();
    committed!(store, w => put_template(&mut w, &apple).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        names(templates(&mut read, &ada).await.unwrap()),
        ["Bob", "Zed", "zzz"],
        "saving again replaces"
    );
    drop(read);

    let (_, topics) = committed!(store, w => remove_template(&mut w, bob.id).await.unwrap());
    assert!(topics.areas.contains(Areas::DRAFTS));
    assert_eq!(count(&store, "template_address").await, 0);
    assert_eq!(count(&store, "template_attachment").await, 0);
    let mut write = store.write().await.unwrap();
    let again = remove_template(&mut write, bob.id).await;
    assert!(
        matches!(again, Err(StoreError::NotFound { what: "template" })),
        "{again:?}"
    );
    let missing = remove_template(&mut write, TemplateId::generate()).await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn a_template_is_not_a_draft() {
    let (_dir, store, ada, identity) = composer().await;
    let template = fixture::template(&ada, identity, "t");
    committed!(store, w => put_template(&mut w, &template).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert!(list(&mut read, &ada).await.unwrap().is_empty());
    assert_eq!(
        get(&mut read, DraftId::from_uuid(*template.id.as_uuid()))
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_reminder_is_held_replaced_and_released() {
    let (_dir, store, ada, _identity) = composer().await;
    let draft = DraftId::generate();
    let thread = fixture::bare_thread(&store, &ada).await;
    let first = Held {
        draft,
        account: ada.clone(),
        message_id: fixture::rfc("one@example.test"),
        thread: Some(thread),
        at: at(9_000),
        set: at(8_000),
    };
    let ((), topics) = committed!(store, w => hold(&mut w, &first).await.unwrap());
    assert!(topics.areas.contains(Areas::DRAFTS));
    let second = Held {
        message_id: fixture::rfc("two@example.test"),
        thread: None,
        at: at(10_000),
        ..first.clone()
    };
    committed!(store, w => hold(&mut w, &second).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        held(&mut read).await.unwrap(),
        vec![second.clone()],
        "one reminder a draft"
    );
    drop(read);

    let (released, _) = committed!(store, w => release(&mut w, draft).await.unwrap());
    assert!(released);
    let (nothing, topics) = committed!(store, w => release(&mut w, draft).await.unwrap());
    assert!(!nothing, "letting go of nothing is not a failure");
    assert!(topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert!(held(&mut read).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_reminder_outlives_its_thread_as_a_reminder_for_no_thread() {
    let (_dir, store, ada, _identity) = composer().await;
    let thread = fixture::bare_thread(&store, &ada).await;
    let reminder = Held {
        draft: DraftId::generate(),
        account: ada.clone(),
        message_id: fixture::rfc("one@example.test"),
        thread: Some(thread),
        at: at(9_000),
        set: at(8_000),
    };
    committed!(store, w => hold(&mut w, &reminder).await.unwrap());
    committed!(store, w => {
        sqlx::query("DELETE FROM thread WHERE id = ?")
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        held_for(&mut read, reminder.draft).await.unwrap(),
        Some(Held {
            thread: None,
            ..reminder
        })
    );
}

/// A submission queued under a draft id that has no draft row (a redirect) is withdrawn by
/// removing that id, as a draft's own is.
#[tokio::test]
async fn removing_a_draft_id_with_no_row_withdraws_what_is_queued_under_it() {
    let (_dir, store, ada, _identity) = composer().await;
    let id = DraftId::generate();
    let submit = outbox::tests::enqueue_submit(&store, &ada, id).await;
    let (removed, topics) = committed!(store, w => remove(&mut w, id).await.unwrap());
    assert!(removed);
    assert!(topics.areas.contains(Areas::OUTBOX));
    let mut read = store.read().await.unwrap();
    assert_eq!(outbox::get(&mut read, submit).await.unwrap(), None);
}

/// A draft replaced on the server and then discarded: its links say what is still to go, and
/// outlast it.
#[tokio::test]
async fn a_draft_s_links_follow_its_copies_and_outlive_it() {
    use mail_domain::{BlobHash, RemoteRef};
    use mail_logic::draft_copy::Wanted;

    let (_dir, store, ada, identity) = composer().await;
    let draft = fixture::draft(&ada, identity, "Half written", 10);
    committed!(store, w => put(&mut w, &draft).await.unwrap());
    let at_uid = |uid| Place {
        remote: RemoteRef::Imap {
            mailbox: "Drafts".to_owned(),
            uidvalidity: 7,
            uid,
        },
        version: None,
    };
    let first = DraftCopy {
        account: ada.clone(),
        draft: draft.id,
        place: Some(at_uid(1)),
        message_id: "one@example.test".to_owned(),
        put: None,
        agreed: BlobHash::from_bytes([1; 32]),
        wanted: Wanted::Kept,
    };
    let second = DraftCopy {
        place: None,
        put: Some(BlobHash::from_bytes([2; 32])),
        agreed: BlobHash::from_bytes([3; 32]),
        ..first.clone()
    };
    let (old, _) = committed!(store, w => link(&mut w, &first).await.unwrap());
    let (new, _) = committed!(store, w => link(&mut w, &second).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        links_of(&mut read, draft.id).await.unwrap(),
        [(old, first.clone()), (new, second.clone())]
    );
    drop(read);

    let graph = Place {
        remote: RemoteRef::Graph {
            mailbox: "Drafts".to_owned(),
            id: "AAMk".to_owned(),
        },
        version: Some("CQAAAB".to_owned()),
    };
    committed!(store, w => {
        assert!(place(&mut w, new, &graph).await.unwrap());
        assert_eq!(unwant(&mut w, draft.id, Some(new)).await.unwrap(), 1);
    });
    let gone = DraftCopy {
        wanted: Wanted::Removed,
        ..first
    };
    let placed = DraftCopy {
        place: Some(graph),
        ..second
    };
    let mut read = store.read().await.unwrap();
    assert_eq!(
        links(&mut read, &ada).await.unwrap(),
        [(old, gone), (new, placed.clone())]
    );
    drop(read);

    committed!(store, w => {
        assert!(unlink(&mut w, old).await.unwrap());
        assert!(!unlink(&mut w, old).await.unwrap());
        assert_eq!(unwant(&mut w, draft.id, None).await.unwrap(), 1);
        assert!(remove(&mut w, draft.id).await.unwrap());
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        links(&mut read, &ada).await.unwrap(),
        [(
            new,
            DraftCopy {
                wanted: Wanted::Removed,
                ..placed
            }
        )],
        "a discarded draft's copy is still to be removed"
    );
}

/// What shows where a draft is kept is told whenever a link to its copy changes.
#[tokio::test]
async fn a_link_to_a_copy_made_placed_or_gone_is_told() {
    use mail_logic::draft_copy::Wanted;
    let (_dir, store, ada, _) = composer().await;
    let copy = DraftCopy {
        account: ada,
        draft: DraftId::generate(),
        place: None,
        message_id: "one@example.test".to_owned(),
        put: None,
        agreed: BlobHash::of(b"words"),
        wanted: Wanted::Kept,
    };
    let at = Place {
        remote: mail_domain::RemoteRef::Imap {
            mailbox: "Drafts".to_owned(),
            uidvalidity: 7,
            uid: 1,
        },
        version: None,
    };
    let (id, made) = committed!(store, w => link(&mut w, &copy).await.unwrap());
    let (_, placed) = committed!(store, w => assert!(place(&mut w, id, &at).await.unwrap()));
    let (_, gone) = committed!(store, w => assert!(unlink(&mut w, id).await.unwrap()));
    for told in [made, placed, gone] {
        assert_eq!(told.areas, Areas::DRAFT_COPIES);
    }
}
