//! Looking an address up over the network, for the servers the provider table does not know.
//!
//! What to ask, and what the answers come to, is [`mail_discover::search`]'s; here the questions
//! are asked, over [`crate::net::lookup`]'s resolver and HTTP client. Saying what was found, and
//! getting a yes before any of it is used, is the front end's: at the terminal,
//! `mail_app::cli::discover`.

mod jmap;
pub use jmap::find as find_jmap;

use crate::OAuthClients;
use crate::net::lookup::{Documents, SystemDns, TOTAL};
use futures_util::future::join_all;
use jiff::Timestamp;
use mail_discover::{
    Answer, Answers, Failed, Found, Looked, PersonalMicrosoft, Question, Step, settle,
};
use mail_domain::providers::Providers;
use mail_domain::{Retry, presets};

/// Look `address` up: the search and the domain's `/.well-known/jmap` side by side. Each is handed
/// only what it needs, the address and the well-known URL. What the address alone proves
/// ([`mail_discover::known`]) is the caller's to ask first, since it needs no lookup.
pub async fn resolve(
    address: &str,
    providers: &Providers,
    clients: &OAuthClients,
    now: Timestamp,
) -> Looked {
    let jmap = async {
        match presets::well_known(address) {
            // a lookup that finds no JMAP offers none
            Some(url) => find_jmap(&url).await.ok(),
            None => None,
        }
    };
    let (found, jmap) = tokio::join!(search(address, providers, clients, now), jmap);
    settle(found, jmap)
}

/// The servers of `address`, in at most [`TOTAL`]. A personal Microsoft address is set up when
/// one of `clients` signs personal accounts in, and is otherwise told why not.
pub async fn search(
    address: &str,
    providers: &Providers,
    clients: &OAuthClients,
    now: Timestamp,
) -> Result<Found, Failed> {
    let broken = |why: crate::net::NetError| Failed::Broken(why.to_string());
    let network = Network {
        documents: Documents::new().map_err(broken)?,
        dns: SystemDns::new().map_err(broken)?,
    };
    let microsoft = match clients.takes_personal_microsoft() {
        true => PersonalMicrosoft::Accepted,
        false => PersonalMicrosoft::Refused,
    };
    // Real time: a lookup's deadline is the network's, whatever the mail's clock says.
    tokio::time::timeout(TOTAL, network.search(address, providers, microsoft, now))
        .await
        .unwrap_or_else(|_| {
            Err(Failed::Unreachable {
                address: address.to_owned(),
                retry: Retry::Now,
                why: format!("no answer in {} seconds", TOTAL.as_secs()),
            })
        })
}

struct Network {
    documents: Documents,
    dns: SystemDns,
}

impl Network {
    async fn search(
        &self,
        address: &str,
        providers: &Providers,
        microsoft: PersonalMicrosoft,
        now: Timestamp,
    ) -> Result<Found, Failed> {
        let mut answers = Answers::default();
        loop {
            match mail_discover::search(address, providers, microsoft, now, &answers) {
                Step::Done(result) => return result.map(|found| *found),
                Step::Ask(questions) => answers.extend(
                    join_all(questions.into_iter().map(|question| self.ask(question))).await,
                ),
            }
        }
    }

    async fn ask(&self, question: Question) -> Answer {
        match question {
            Question::Document(url) => {
                let heard = self.documents.get(&url).await;
                Answer::Document(url, heard)
            }
            Question::Srv(name) => {
                let heard = self.dns.srv(&name).await;
                Answer::Srv(name, heard)
            }
            Question::Mx(domain) => {
                let heard = self.dns.mx(&domain).await;
                Answer::Mx(domain, heard)
            }
        }
    }
}
