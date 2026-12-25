//! What a JMAP server may also offer: a search, a quota (RFC 9425), a vacation reply (RFC 8621 §8).

use super::{Jmap, at};
use crate::{Answer, AutoReply, Bytes, Error, Hits, Message, Quota, Search};
use jiff::Timestamp;
use mail_domain::{Filter, LabelId, Vacation};
use mail_proto::jmap::{
    CORE, MAIL, QUOTA, QueryPage, Quotas, VACATION, Vacations, quota_get, storage, vacation_set,
    vacation_set_done,
};
use mail_proto::search::Asked;
use mail_proto::search::jmap::{JmapCtx, extensions, query, translate};
use mail_proto::{ProtoError, Storage};

impl Jmap {
    async fn searched(
        &self,
        filter: &Filter,
        labels: &[(LabelId, String)],
        most: usize,
    ) -> Result<Hits, Error> {
        let client = self.session().await?;
        let mailboxes = self.current_mailboxes(&client).await?;
        let ctx = JmapCtx {
            account: self.account.clone(),
            mailboxes: &mailboxes,
            labels_named: labels,
            attachment_names: client.session.attachment_names,
        };
        let condition = match translate(filter, &ctx) {
            Err(unsaid) => return Ok(Hits::Unsaid(unsaid)),
            Ok(Asked::Nothing) => {
                return Ok(Hits::Found {
                    found: Vec::new(),
                    total: 0,
                });
            }
            Ok(Asked::Ask(condition)) => condition,
        };
        let call = query(
            &client.session.account,
            condition,
            &mailboxes.unsearched(),
            most as u64,
            "q",
        );
        let using: Vec<&str> = [CORE, MAIL]
            .into_iter()
            .chain(extensions(filter).iter().copied())
            .collect();
        let responses = client.call(&using, &[call]).await?;
        let page = QueryPage::parse(responses.answer("q", "Email/query")?)?;
        let found: Vec<Message> = page
            .ids
            .iter()
            .take(most)
            .map(|id| Message {
                remote: at(id),
                bytes: Bytes::None,
                seen: None,
                size: None,
            })
            .collect();
        Ok(Hits::Found {
            total: page.total.unwrap_or(found.len() as u64),
            found,
        })
    }

    async fn stored(&self) -> Result<Option<Storage>, Error> {
        let client = self.session().await?;
        if client.session.quotas == Quotas::Absent {
            return Ok(None);
        }
        let call = quota_get(&client.session.account, "q");
        let responses = client.call(&[CORE, QUOTA], &[call]).await?;
        Ok(storage(responses.answer("q", "Quota/get")?)?)
    }

    async fn replying(&self, vacation: Option<&Vacation>) -> Result<(), Error> {
        let client = self.session().await?;
        // Refused before anything is sent: the server would only answer `unknownMethod`, and the
        // person should hear why.
        if client.session.vacation == Vacations::Absent {
            return Err(ProtoError::Unsupported(
                "the JMAP server keeps no vacation reply for this account".to_owned(),
            )
            .into());
        }
        let call = vacation_set(&client.session.account, vacation, "v");
        let responses = client.call(&[CORE, MAIL, VACATION], &[call]).await?;
        Ok(vacation_set_done(
            responses.answer("v", "VacationResponse/set")?,
        )?)
    }
}

impl Search for Jmap {
    fn search<'a>(
        &'a self,
        filter: &'a Filter,
        labels: &'a [(LabelId, String)],
        most: usize,
    ) -> Answer<'a, Result<Hits, Error>> {
        Box::pin(async move { self.noted(self.searched(filter, labels, most).await).await })
    }
}

impl Quota for Jmap {
    fn quota(&self) -> Answer<'_, Result<Option<Storage>, Error>> {
        Box::pin(async move { self.noted(self.stored().await).await })
    }
}

impl AutoReply for Jmap {
    fn reply<'a>(
        &'a self,
        vacation: Option<&'a Vacation>,
        _: Timestamp,
    ) -> Answer<'a, Result<(), Error>> {
        Box::pin(async move { self.noted(self.replying(vacation).await).await })
    }
}
