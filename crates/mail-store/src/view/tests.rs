use mail_domain::{Filter, GroupKey, Property, Sort, SortDir, Threading, ViewKind};

use super::*;
use crate::Areas;
use crate::fixture::{committed, open};

fn view(name: &str) -> View {
    View {
        id: ViewId::generate(),
        name: name.to_owned(),
        kind: ViewKind::Query,
        filter: Filter::All,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        group_by: None::<GroupKey>,
        threading: Threading::Threaded,
        hover: Vec::new(),
    }
}

fn names(views: &[View]) -> Vec<&str> {
    views.iter().map(|view| view.name.as_str()).collect()
}

#[tokio::test]
async fn views_are_listed_in_the_order_first_kept_and_an_edit_does_not_move_one() {
    let (_dir, store) = open().await;
    let (a, b, c) = (view("a"), view("b"), view("c"));
    let (_, topics) = committed!(store, w => {
        for v in [&a, &b, &c] {
            put(&mut w, v).await.unwrap();
        }
    });
    assert!(topics.areas.contains(Areas::VIEWS));
    let edited = View {
        name: "b edited".to_owned(),
        ..b.clone()
    };
    committed!(store, w => put(&mut w, &edited).await.unwrap());
    let mut read = store.read().await.unwrap();
    let listed = list(&mut read).await.unwrap();
    assert_eq!(names(&listed), ["a", "b edited", "c"]);
    assert_eq!(listed[0], a);
}

#[tokio::test]
async fn views_are_reordered_and_removed_and_a_missing_one_is_said() {
    let (_dir, store) = open().await;
    let (a, b, c) = (view("a"), view("b"), view("c"));
    committed!(store, w => {
        for v in [&a, &b, &c] {
            put(&mut w, v).await.unwrap();
        }
    });
    let (_, topics) = committed!(store, w => reorder(&mut w, &[c.id, a.id, b.id]).await.unwrap());
    assert!(topics.areas.contains(Areas::VIEWS));
    let mut read = store.read().await.unwrap();
    assert_eq!(names(&list(&mut read).await.unwrap()), ["c", "a", "b"]);
    drop(read);

    committed!(store, w => remove(&mut w, a.id).await.unwrap());
    // A view put after a removal still goes last.
    let d = view("d");
    committed!(store, w => put(&mut w, &d).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(names(&list(&mut read).await.unwrap()), ["c", "b", "d"]);
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        remove(&mut write, a.id).await,
        Err(StoreError::NotFound { what: "view" })
    ));
    assert!(matches!(
        reorder(&mut write, &[ViewId::generate()]).await,
        Err(StoreError::NotFound { what: "view" })
    ));
}

#[tokio::test]
async fn a_view_this_build_cannot_read_is_left_out_and_left_in_its_row() {
    let (_dir, store) = open().await;
    let (a, b) = (view("a"), view("b"));
    committed!(store, w => {
        put(&mut w, &a).await.unwrap();
        put(&mut w, &b).await.unwrap();
        sqlx::query("UPDATE saved_view SET view = '{\"from\":\"the future\"}' WHERE id = ?")
            .bind(codec::id_blob(a.id.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(list(&mut read).await.unwrap(), vec![b]);
    let rows = sqlx::query("SELECT count(*) AS n FROM saved_view")
        .fetch_one(read.connection())
        .await
        .unwrap();
    assert_eq!(rows.try_get::<i64, _>("n").unwrap(), 2);
}
