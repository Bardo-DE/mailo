//! The mailbox's automatic replies, set: one `PATCH` of `/me/mailboxSettings` with the body
//! [`mail_proto::automatic_replies`] builds. Graph answers `200` with the settings as they stand.
//!
//! It needs `MailboxSettings.ReadWrite`, which a sign-in asks for
//! (`mail_domain::providers::graph().scopes`). One that lacks it gets Graph's `403`, said as that,
//! with the way out: signing in again.

use super::{Asked, Graph};
use crate::backend::{Answer, AutoReply, Error};
use jiff::Timestamp;
use mail_domain::Vacation;
use mail_proto::automatic_replies::automatic_replies;
use reqwest::Method;

impl AutoReply for Graph {
    fn reply<'a>(
        &'a self,
        vacation: Option<&'a Vacation>,
        now: Timestamp,
    ) -> Answer<'a, Result<(), Error>> {
        Box::pin(async move {
            let body = automatic_replies(vacation, now);
            let url = self.client.url("mailboxSettings");
            self.client
                .ask(Asked::AutomaticReplies, Method::PATCH, &url, Some(&body))
                .await
                .map(drop)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{caps, graph, now, requests};
    use super::*;
    use mail_domain::{Retry, Retryable};

    #[tokio::test]
    async fn the_settings_are_patched_with_the_token_and_the_body() {
        let (server, asked) = graph(caps(), |_| ("200 OK", "{}".to_owned())).await;
        server.reply(None, now()).await.unwrap();
        assert_eq!(requests(&asked), ["PATCH /v1.0/me/mailboxSettings"]);
        let request = asked.lock().unwrap()[0].1.clone();
        assert!(
            request
                .to_ascii_lowercase()
                .contains("authorization: bearer token-1"),
            "{request}"
        );
        assert!(
            request.ends_with(r#"{"automaticRepliesSetting":{"status":"disabled"}}"#),
            "{request}"
        );
    }

    #[tokio::test]
    async fn a_forbidden_patch_says_the_permission_is_missing() {
        let denied = r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#;
        let (server, _) = graph(caps(), move |_| ("403 Forbidden", denied.to_owned())).await;
        let e = server.reply(None, now()).await.unwrap_err();
        assert_eq!(e.retry(), Retry::Fatal, "{e:?}");
        let said = e.to_string();
        assert!(said.contains("MailboxSettings.ReadWrite"), "{said}");
        assert!(said.contains("ErrorAccessDenied"), "{said}");
    }
}
