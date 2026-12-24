//! Leaving a list from the window. No test here reaches the network: one-click is the runtime's
//! to test against its local listener, and every fixture below that could reach it stops at
//! the alert.

use crate::reader::reading::Reader;
use crate::reader::unsubscribe::head::{Confirm, Phase};
use crate::reader::unsubscribe::{Offer, archive_from, ask, leave};
use crate::ui::app::App;
use crate::ui::fixtures::settle_for;
use crate::ui::fixtures::{
    Seen, acct_account, click, dispatching, menu_names, rebuild_into, seeded,
};
use dioxus::prelude::*;
use dioxus_core::VirtualDom;
use mail_core::client::message::{Looks, Read};
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_logic::unsubscribe::offer_of;
use mail_logic::unsubscribe::{Found, Outcome};
use mail_ui_kit::view::Shell;
use mail_ui_model::copy::menus::UNSUBSCRIBE;
use std::sync::Arc;
use std::time::Duration;
use ui_components::prelude::*;

const ONE_CLICK: &str = "List-Id: Rust Weekly <weekly.rust.test>\r\n\
     List-Unsubscribe: <https://lists.rust.test/u/abc>, <mailto:leave@rust.test>\r\n\
     List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n";
const MAILTO: &str = "List-Id: <announce.example.test>\r\n\
     List-Unsubscribe: <mailto:leave@example.test?subject=remove>\r\n";
const WEB: &str = "List-Id: Deals <deals.shop.test>\r\n\
     List-Unsubscribe: <https://www.shop.test/prefs?u=1>\r\n";
const NO_WAY_OUT: &str = "List-Id: Quiet <quiet.example.test>\r\n";

/// Whether the body was fetched, or only its headers.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Body,
    HeadersOnly,
}

/// One message from `sender` in its own thread, with `headers` in its stored bytes.
async fn put(store: &Store, sender: &str, headers: &str, held: Held) -> ThreadId {
    let rfc = format!("{}@example.test", uuid::Uuid::new_v4());
    let bytes = format!(
        "From: {sender}\r\nTo: me@example.test\r\nSubject: news\r\nMessage-ID: <{rfc}>\r\n\
         {headers}\r\nthis week's news\r\n"
    );
    let raw = mail_core::client::testing::seed::put_blob(store, bytes.as_bytes()).await;
    let id = MessageId::generate();
    let message = Message {
        id,
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&rfc).unwrap()),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: Some("News".to_owned()),
            email: sender.parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "me@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "news".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&rfc),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: match held {
            Held::Body => Body::Present {
                text: Some("this week's news".to_owned()),
                raw,
            },
            Held::HeadersOnly => Body::Absent,
        },
        attachments: vec![],
    };
    mail_core::client::testing::core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop { uidl: rfc },
                key: message.key.clone(),
                raw,
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is written");
    // The ingest threads it; ask the store which thread it landed in.
    mail_core::client::testing::in_read!(store, |read| {
        mail_core::client::testing::core::read::message(&mut read, id)
            .await
            .expect("the message is read")
            .expect("the message is there")
            .thread
    })
}

fn address(email: &str) -> Address {
    Address {
        name: None,
        email: email.parse().unwrap(),
    }
}

/// The list headers of `bytes`, from one parse of it.
fn list_headers(bytes: &[u8]) -> email_headers::ListHeaders {
    let message = email_headers::mail_parser::MessageParser::default()
        .parse(bytes)
        .unwrap();
    email_headers::ListHeaders::from_headers(
        message.root().headers(),
        &email_headers::Limits::default(),
    )
}

fn offer_from(raw_headers: &str) -> Option<Offer> {
    let bytes = format!("From: news@example.test\r\n{raw_headers}\r\nbody\r\n");
    let found = Found {
        message: MessageId::generate(),
        account: acct_account(),
        addressed: vec![address("me@example.test")],
        list: list_headers(bytes.as_bytes()),
    };
    offer_of(
        found,
        address("news@example.test"),
        address("me@example.test"),
    )
}

#[component]
fn Open(thread: ThreadId) -> Element {
    let shell = use_signal(Shell::default);
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread, shell, tools: true } } }
}

/// Open the reader's ⋯ and return the names it lists.
fn more_names(dom: &mut VirtualDom, seen: &Seen) -> Vec<String> {
    let more = *seen
        .all("aria-label", mail_ui_model::copy::aria::MORE)
        .last()
        .expect("the reader's ⋯");
    let opened = click(dom, more);
    crate::ui::fixtures::settle(dom, opened);
    menu_names(&dioxus_ssr::render(dom))
}

/// The reader on `thread`, once its lookups have landed: the names its ⋯ lists, its markup
/// before the ⋯ was opened, and the lookups it used.
async fn reader_looking(store: Arc<Store>, thread: ThreadId) -> (Vec<String>, String, Arc<Looks>) {
    dispatching();
    let looks = Arc::new(Looks::new());
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(looks.clone());
    let mut seen = rebuild_into(&mut dom);
    settle_for(&mut dom, &mut seen, Duration::from_millis(400)).await;
    let markup = dioxus_ssr::render(&dom);
    let names = more_names(&mut dom, &seen);
    (names, markup, looks)
}

#[tokio::test]
async fn the_more_menu_offers_unsubscribe_only_when_the_thread_has_a_way_out() {
    let (store, _dir) = seeded().await;
    let listed = put(&store, "weekly@rust.test", MAILTO, Held::Body).await;
    let quiet = put(&store, "quiet@example.test", NO_WAY_OUT, Held::Body).await;
    let unfetched = put(&store, "later@example.test", ONE_CLICK, Held::HeadersOnly).await;

    let (names, markup, _) = reader_looking(store.clone(), listed).await;
    assert!(names.iter().any(|name| name == UNSUBSCRIBE), "{names:?}");
    // The head no longer carries it: the ⋯ is its one home.
    assert!(!markup.contains("aria-label=\"Unsubscribe\""), "{markup}");
    for thread in [quiet, unfetched] {
        let (names, ..) = reader_looking(store.clone(), thread).await;
        assert!(!names.iter().any(|name| name == UNSUBSCRIBE), "{names:?}");
    }
}

/// One reader, whose thread the test moves through the signal it provides.
#[component]
fn Moving(first: ThreadId) -> Element {
    let shell = use_signal(Shell::default);
    let thread = use_context_provider(|| Signal::new(first));
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread: thread(), shell, tools: true } } }
}

#[tokio::test]
async fn the_answer_for_one_thread_is_never_offered_under_the_next() {
    // The same reader, moved to another thread, must ask again: the lookout is keyed on the
    // thread and its bodies, and its answer is read back only under that key.
    dispatching();
    let (store, _dir) = seeded().await;
    let listed = put(&store, "weekly@rust.test", MAILTO, Held::Body).await;
    let quiet = put(&store, "quiet@example.test", NO_WAY_OUT, Held::Body).await;
    let mut dom = VirtualDom::new_with_props(Moving, MovingProps { first: listed })
        .with_root_context(crate::ui::fixtures::client(&store));
    let mut seen = rebuild_into(&mut dom);
    settle_for(&mut dom, &mut seen, Duration::from_millis(400)).await;
    let before = more_names(&mut dom, &seen);
    assert!(before.iter().any(|name| name == UNSUBSCRIBE), "{before:?}");
    let mut thread = dom.in_scope(
        dioxus_core::ScopeId::APP,
        consume_context::<Signal<ThreadId>>,
    );
    dom.in_runtime(|| thread.set(quiet));
    let mut seen = Seen::default();
    dom.render_immediate(&mut seen);
    settle_for(&mut dom, &mut seen, Duration::from_millis(400)).await;
    let markup = dioxus_ssr::render(&dom);
    // The ⋯ opened above is still up, and lists what the quiet thread offers.
    let after = if markup.contains("class=\"ds-menu-item\"") {
        menu_names(&markup)
    } else {
        more_names(&mut dom, &seen)
    };
    assert!(
        !after.iter().any(|name| name == UNSUBSCRIBE),
        "the listed thread's way out is offered under the quiet one: {after:?}"
    );
}

/// The alert for `offer`, as it opens.
#[component]
fn Popover(offer: Offer) -> Element {
    let phase = use_signal(|| Phase::Asking);
    let asked = ask(&offer).unwrap();
    rsx! {
        Ds { appearance: Appearance::default(), material: Material::Window,
            Confirm { offer, asked, phase }
        }
    }
}

fn alert(headers: &str) -> String {
    let offer = offer_from(headers).unwrap();
    let mut dom = VirtualDom::new_with_props(Popover, PopoverProps { offer });
    crate::ui::fixtures::rebuild_into(&mut dom);
    crate::ui::fixtures::drain(&mut dom);
    // The renderer escapes the apostrophe; the words are compared as they read.
    dioxus_ssr::render(&dom).replace("&#39;", "'")
}

#[test]
fn the_alert_says_what_each_way_out_will_do() {
    let one_click = alert(ONE_CLICK);
    assert!(one_click.contains("Leave Rust Weekly?"), "{one_click}");
    assert!(
        one_click.contains("aria-label=\"Unsubscribe\""),
        "{one_click}"
    );

    let mailto = alert(MAILTO);
    assert!(
        mailto.contains(
            "Leave announce.example.test? This sends a message to leave@example.test from \
             me@example.test."
        ),
        "{mailto}"
    );
    assert!(mailto.contains("aria-label=\"Send\""), "{mailto}");

    let web = alert(WEB);
    assert!(
        web.contains("This list can only be left on its web page. https://www.shop.test/prefs?u=1"),
        "{web}"
    );
    assert!(web.contains("aria-label=\"Copy\""), "{web}");
    assert!(!web.contains("aria-label=\"Send\""), "{web}");
    assert!(!web.contains("data-role=\"destructive\""), "{web}");
}

#[tokio::test]
async fn a_web_page_is_never_given_a_client() {
    // `leave` asks for a client only when it could use one. A page returns first, so there is
    // no request to make and nothing to make it with.
    let (store, _dir) = seeded().await;
    let offer = offer_from(WEB).unwrap();
    assert_eq!(ask(&offer).and_then(|asked| asked.action()), None);
    let outcome = leave(
        &crate::ui::fixtures::client(&store),
        &offer.found,
        jiff::Timestamp::now(),
        || panic!("a client was built for a page"),
    )
    .await;
    assert_eq!(
        outcome,
        Ok(Outcome::Page {
            url: "https://www.shop.test/prefs?u=1".to_owned()
        })
    );
}

#[tokio::test]
async fn archive_all_takes_the_senders_inbox_and_nothing_else() {
    let (store, _dir) = seeded().await;
    let first = put(&store, "weekly@rust.test", ONE_CLICK, Held::Body).await;
    let second = put(&store, "weekly@rust.test", ONE_CLICK, Held::Body).await;
    let other = put(&store, "quiet@example.test", NO_WAY_OUT, Held::Body).await;

    let undone = archive_from(&crate::ui::fixtures::client(&store), "weekly@rust.test").await;
    let archived: Vec<ThreadId> = undone.iter().filter_map(|undo| undo.thread).collect();
    assert!(
        archived.contains(&first) && archived.contains(&second),
        "{archived:?}"
    );
    assert!(!archived.contains(&other));
}

thread_local! {
    /// The shell the archiving page was drawn with, which the test reads the undo from.
    static ARCHIVER_SHELL: std::cell::Cell<Option<Signal<Shell>>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone)]
struct Handed(Arc<Store>);

#[component]
fn Archiver() -> Element {
    let Handed(store) = consume_context::<Handed>();
    let client = crate::ui::fixtures::client(&store);
    let shell = use_signal(Shell::default);
    ARCHIVER_SHELL.with(|slot| slot.set(Some(shell)));
    use_hook(|| {
        spawn(async move {
            crate::reader::unsubscribe::archive_list(
                &client,
                shell,
                "weekly@rust.test",
                "Rust Weekly",
            )
            .await;
        })
    });
    rsx! {}
}

#[tokio::test]
async fn archive_all_is_one_undo_for_the_whole_list() {
    dispatching();
    let (store, _dir) = seeded().await;
    let mut listed = Vec::new();
    for _ in 0..2 {
        listed.push(put(&store, "weekly@rust.test", ONE_CLICK, Held::Body).await);
    }
    let mut dom = VirtualDom::new(Archiver)
        .with_root_context(Handed(store.clone()))
        .with_root_context(crate::ui::fixtures::client(&store));
    let mut seen = rebuild_into(&mut dom);
    let shell = ARCHIVER_SHELL
        .with(std::cell::Cell::get)
        .expect("the page drew");
    // The undo is kept once the client has archived the list.
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut seen,
        Duration::from_millis(50),
        Duration::from_secs(10),
        |dom| dom.in_runtime(|| !shell.peek().undo.is_empty()),
    )
    .await;
    crate::ui::fixtures::settle_quiet(&mut dom).await;
    assert_eq!(
        dom.in_runtime(|| shell.peek().undo.len()),
        1,
        "one list, one undo"
    );
    let client = crate::ui::fixtures::client(&store);
    for thread in listed {
        let loaded = client.stored().thread(thread).await.unwrap();
        assert!(!loaded.summary.mailboxes.contains(MailboxRole::Inbox));
    }
}

#[tokio::test]
async fn the_list_does_not_read_a_list_header() {
    // The lookup reads a stored blob. The list draws rows; it may not reach it. Only the open reader does.
    dispatching();
    let (store, _dir) = seeded().await;
    let thread = put(&store, "weekly@rust.test", MAILTO, Held::Body).await;
    let looks = Arc::new(Looks::new());
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(looks.clone());
    let _seen = rebuild_into(&mut dom);
    settle_for(&mut dom, &mut Seen::default(), Duration::from_millis(50)).await;
    assert_eq!(looks.reads(Read::List), 0, "the list read a list header");

    let (names, _, reader) = reader_looking(store, thread).await;
    assert!(reader.reads(Read::List) > 0 && names.iter().any(|name| name == UNSUBSCRIBE));
}
