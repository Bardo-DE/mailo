//! A read that fails, as a frame shows it.

mod tests {
    use mail_core::client::testing::Read;
    use mail_core::client::{Changed, ClientError, Query};
    use mail_ui_kit::live::read_now;

    /// A reading that always fails.
    #[derive(Clone, PartialEq, Eq)]
    struct Unreadable;

    impl Query for Unreadable {
        type Output = Vec<u8>;

        fn reads(&self, _: &Changed) -> bool {
            false
        }

        async fn run(&self, _: &mut Read, _: jiff::Timestamp) -> Result<Vec<u8>, ClientError> {
            Err(ClientError::Store("no such table".to_owned()))
        }
    }

    /// A failed read is the empty answer, as a frame shows one, and not a panic.
    #[tokio::test]
    async fn a_read_that_fails_answers_nothing_and_does_not_panic() {
        let built = crate::ui::fixtures::work().await;
        let client = crate::ui::fixtures::client(&built.store);
        assert!(read_now(&client, Unreadable).await.is_empty());
    }
}
