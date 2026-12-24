//! Searching a mailbox: `GET …/messages` with `$search` (KQL) or `$filter`, never both and never
//! `$orderby` with `$search`, as Graph requires of messages.
//!
//! One page, of at most the number asked for. Each message comes with the properties a delta
//! asks for, so its header is written from the answer as a delta entry's is
//! ([`super::entry::message`]) and nothing more is requested: no body, nothing it links to.

use super::client::{json, segment, unless_gone};
use super::entry::{self, EXPAND, SELECT};
use super::pull::{values, with_query};
use super::{Asked, Graph, INBOX, well_known};
use crate::backend::{Answer, Error, Hits, Search};
use mail_domain::{Filter, LabelId, RemoteRef};
use mail_proto::search;
use mail_proto::search::graph::{GraphPlace, GraphPlan, GraphQuery, translate};
use reqwest::Method;
use serde_json::Value;

const NOTHING: Hits = Hits::Found {
    found: Vec::new(),
    total: 0,
};

impl Graph {
    async fn searched(&self, plan: &GraphPlan, most: usize) -> Result<Hits, Error> {
        let place = match &plan.place {
            GraphPlace::Everywhere => "messages".to_owned(),
            GraphPlace::Role(role) => format!("mailFolders/{}/messages", well_known(*role)),
            GraphPlace::Folder(path) => {
                let id = self.folder_id(path).await?;
                format!("mailFolders/{}/messages", segment(&id))
            }
        };
        let asked = match &plan.query {
            GraphQuery::All => None,
            // The KQL goes inside one quoted string; a quotation mark inside it is escaped.
            GraphQuery::Search(kql) => {
                Some(("$search", format!("\"{}\"", kql.replace('"', "\\\""))))
            }
            GraphQuery::Filter(odata) => Some(("$filter", odata.clone())),
        };
        let top = most.to_string();
        let query: Vec<(&str, &str)> = asked
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .chain([("$top", &*top), ("$select", SELECT), ("$expand", EXPAND)])
            .collect();
        let url = with_query(&self.client.url(&place), &query)?;
        let answered = self.client.ask(Asked::Mail, Method::GET, &url, None).await;
        // A folder that has gone since it was listed holds nothing to find.
        let Some(answered) = unless_gone(answered)? else {
            return Ok(NOTHING);
        };
        let page = json(answered, "search answer").await?;
        let mut found = Vec::new();
        let mut listed = false;
        for item in values(&page).take(most) {
            let (Some(id), Some(folder)) = (
                item.get("id").and_then(Value::as_str),
                item.get("parentFolderId").and_then(Value::as_str),
            ) else {
                continue;
            };
            // A folder this client does not know of — hidden, or made since the last listing —
            // has no path to keep the message under; the message is left on the server.
            let Some(path) = self.path_of(folder, &mut listed).await? else {
                continue;
            };
            let remote = RemoteRef::Graph {
                mailbox: path,
                id: id.to_owned(),
            };
            found.push(entry::message(remote, item));
        }
        // Graph does not count, and says only that there is more by naming a next page.
        let more = page.get("@odata.nextLink").is_some() || values(&page).count() > most;
        Ok(Hits::Found {
            total: found.len() as u64 + u64::from(more),
            found,
        })
    }

    /// This client's path for the folder Graph calls `id`, listing the folders if it is not
    /// known yet and they have not been `listed` for this search.
    async fn path_of(&self, id: &str, listed: &mut bool) -> Result<Option<String>, Error> {
        let known = || {
            self.known()
                .folders
                .iter()
                .find(|(_, folder)| folder.as_str() == id)
                .map(|(path, _)| path.clone())
        };
        if let Some(path) = known() {
            return Ok(Some(path));
        }
        if *listed {
            return Ok(None);
        }
        *listed = true;
        self.list().await?;
        Ok(known().or_else(|| (id == "inbox").then(|| INBOX.to_owned())))
    }
}

impl Search for Graph {
    fn search<'a>(
        &'a self,
        filter: &'a Filter,
        _: &'a [(LabelId, String)],
        most: usize,
    ) -> Answer<'a, Result<Hits, Error>> {
        Box::pin(async move {
            match translate(filter, self.account.clone()) {
                Err(unsaid) => Ok(Hits::Unsaid(unsaid)),
                Ok(search::Asked::Nothing) => Ok(NOTHING),
                Ok(search::Asked::Ask(plan)) => self.searched(&plan, most).await,
            }
        })
    }
}
