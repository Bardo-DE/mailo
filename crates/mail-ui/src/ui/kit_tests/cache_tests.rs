use email_sanitize::RemoteImages;
use mail_core::client::message::Frames;
use mail_domain::Message;
use mail_logic::reader::SanitizePolicy;

#[tokio::test]
async fn warming_a_conversation_makes_opening_it_a_lookup() {
    let (store, _dir) = crate::ui::fixtures::realistic().await;
    let client = crate::ui::fixtures::client(&store);
    let thread = crate::ui::fixtures::thread_like(&store, "rust-lang/rust").await;
    let mut messages: Vec<Message> = Vec::new();
    for id in client.stored().thread(thread).await.unwrap().messages {
        messages.push(client.stored().message(id).await.unwrap());
    }
    let policy = SanitizePolicy::FRAME;
    assert!(
        messages.iter().any(|m| m.body.raw().is_some()),
        "the fixture has bodies"
    );
    let frames = Frames::plain();
    client
        .framing(&frames)
        .warm_now(&[thread], policy, || true)
        .await;
    for message in messages.iter().filter(|m| m.body.raw().is_some()) {
        let had = frames.peek(message, policy).expect("warmed");
        assert_eq!(
            *had,
            client.framing(&frames).uncached(message, policy).await
        );
    }
}

#[tokio::test]
async fn warming_that_is_no_longer_wanted_stops() {
    let (store, _dir) = crate::ui::fixtures::realistic().await;
    let client = crate::ui::fixtures::client(&store);
    let thread = crate::ui::fixtures::thread_like(&store, "rust-lang/rust").await;
    let first = client.stored().thread(thread).await.unwrap().messages[0];
    let message = client.stored().message(first).await.unwrap();
    let policy = SanitizePolicy {
        remote_images: RemoteImages::Allowed,
        version: u32::MAX,
        ..SanitizePolicy::FRAME
    };
    let frames = Frames::plain();
    client
        .framing(&frames)
        .warm_now(&[thread], policy, || false)
        .await;
    assert_eq!(frames.peek(&message, policy), None);
}
