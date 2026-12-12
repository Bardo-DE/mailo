use mail_domain::{AccountId, AccountPlan, Endpoint, Outgoing, Tls};
use mail_logic::compose::weight::{Measure, Said, SendLimit};
use mail_store::Store;
use mail_store::testing::{at, id, plan};

const MB: u64 = 1024 * 1024;

/// An account called `name` at `address` that sends by `outgoing`, with what its server said of
/// its largest message.
async fn seed(
    store: &Store,
    name: &str,
    address: &str,
    outgoing: Outgoing,
    said: Option<u64>,
) -> AccountId {
    let account = id(name);
    let plan = AccountPlan {
        outgoing,
        ..plan(address)
    };
    let caps = mail_store::testing::caps();
    let mut write = store.write().await.unwrap();
    mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &account,
            plan: &plan,
            caps: Some(&caps),
            at: at(1),
        },
    )
    .await
    .unwrap();
    mail_store::account::put_send_limit(&mut write, &account, said)
        .await
        .unwrap();
    write.commit().await.unwrap();
    account
}

fn smtp() -> Outgoing {
    Outgoing::Smtp(Endpoint {
        host: "smtp.example.test".to_owned(),
        port: 465,
        tls: Tls::Implicit,
    })
}

#[tokio::test]
async fn an_accounts_limit_is_what_its_server_said_or_graphs_or_the_usual() {
    let (_dir, store) = mail_store::testing::open().await;
    let server = |octets| SendLimit {
        octets,
        measure: Measure::Wire,
        said: Said::Server,
    };
    let graph = SendLimit {
        octets: crate::runtime::graph::MAX_MESSAGE,
        measure: Measure::Content,
        said: Said::Graph,
    };
    let cases = [
        (
            "smtp that said SIZE",
            seed(&store, "a", "a@x.test", smtp(), Some(10 * MB)).await,
            server(10 * MB),
        ),
        (
            "smtp not yet heard",
            seed(&store, "b", "b@x.test", smtp(), None).await,
            SendLimit::USUAL,
        ),
        (
            "jmap that said",
            seed(&store, "c", "c@x.test", Outgoing::Jmap, Some(50 * MB)).await,
            server(50 * MB),
        ),
        // Graph says nothing, and what a stray number says is not what Graph takes.
        (
            "graph",
            seed(&store, "d", "d@x.test", Outgoing::Graph, Some(MB)).await,
            graph,
        ),
        (
            "local",
            seed(&store, "e", "e@x.test", Outgoing::Nowhere, None).await,
            SendLimit::USUAL,
        ),
        ("an account not here", id("gone"), SendLimit::USUAL),
    ];
    let mut read = store.read().await.unwrap();
    for (case, account, expected) in cases {
        assert_eq!(
            super::send_limit(&mut read, &account).await,
            expected,
            "{case}"
        );
    }
}

/// Graph's `sendMail` cannot ask for delivery reports, so the composer offers the choice for every
/// account but a Graph one.
#[tokio::test]
async fn delivery_reports_are_offered_for_every_account_but_graph() {
    let (_dir, store) = mail_store::testing::open().await;
    let graph = seed(&store, "g", "g@x.test", Outgoing::Graph, None).await;
    let jmap = seed(&store, "j", "j@x.test", Outgoing::Jmap, None).await;
    let by_smtp = seed(&store, "s", "s@x.test", smtp(), None).await;
    let mut read = store.read().await.unwrap();
    assert!(!super::can_ask_delivery_report(&mut read, &graph).await);
    assert!(super::can_ask_delivery_report(&mut read, &jmap).await);
    assert!(super::can_ask_delivery_report(&mut read, &by_smtp).await);
}
