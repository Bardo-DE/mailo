//! `mailo view …`: the saved views the window lists in its sidebar.

use super::{command::word, remedy};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::Store;
use mail_domain::View;
use mail_logic::query::Known;
use mail_logic::saved_search::{Draft, Refusal, written};
use mail_logic::when::HourCycle;

/// `mailo view …`. A view is named by what it is called.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum ViewCommand {
    /// Every saved view, and the search it keeps
    List,
    /// The conversations a view finds now
    Show {
        #[arg(value_parser = word)]
        name: String,
        /// How many to list
        #[arg(long, default_value_t = super::ROWS)]
        limit: u32,
    },
    /// Keep a search as a view, in place of one already called that
    Save {
        #[arg(value_parser = word)]
        name: String,
        /// The search, in the words `search` takes
        #[arg(required = true, value_name = "SEARCH", value_parser = word)]
        words: Vec<String>,
    },
    /// Forget a view; its mail stays
    Delete {
        #[arg(value_parser = word)]
        name: String,
    },
}

pub(super) async fn run(
    store: &Store,
    command: &ViewCommand,
    now: Timestamp,
    clock: HourCycle,
) -> Result<String, String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let views = mail_core::query::views(&mut read)
        .await
        .map_err(remedy::error)?;
    let labels = mail_core::query::known_labels(&mut read).await;
    let accounts = mail_core::query::known_accounts(&mut read).await;
    drop(read);
    let known = Known {
        labels: &labels,
        accounts: &accounts,
    };
    let zone = TimeZone::system();
    let called = |name: &str| {
        views
            .iter()
            .find(|view| view.name.to_lowercase() == name.trim().to_lowercase())
    };
    let needed = |name: &str| -> Result<&View, String> {
        called(name).ok_or_else(|| format!("no view {name:?}; `mailo view list` shows them"))
    };
    match command {
        ViewCommand::List => {
            if views.is_empty() {
                return Ok("no views. Save one with: mailo view save <name> <search>\n".to_owned());
            }
            Ok(views
                .iter()
                .map(|view| match written(&view.filter, &known, &zone) {
                    Some(words) => format!("{}: {words}\n", view.name),
                    // One whose search the search box has no words for.
                    None => format!("{}\n", view.name),
                })
                .collect())
        }
        ViewCommand::Show { name, limit } => {
            let view = needed(name)?;
            let query = mail_domain::Query {
                sort: view.sort,
                ..super::list_query(view.filter.clone(), *limit)
            };
            let page = super::listed(store, &query, now).await?;
            if page.items.is_empty() {
                return Ok(format!("nothing is in {}\n", view.name));
            }
            Ok(super::render_list(&page.items, clock))
        }
        ViewCommand::Save { name, words } => {
            let had = called(name);
            let base = match had {
                Some(view) => Draft::of(view, &known, &zone),
                None => Draft::from_search(""),
            };
            let view = Draft {
                name: name.clone(),
                query: words.join(" "),
                ..base
            }
            .build(&known, &zone)
            .map_err(|why| match why {
                Refusal::NoName => "a view needs a name".to_owned(),
                Refusal::NoQuery => "a view needs a search".to_owned(),
            })?;
            let mut write = store.write().await.map_err(remedy::error)?;
            mail_core::query::put_view(&mut write, &view)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(match had {
                Some(_) => format!("changed view {}\n", view.name),
                None => format!("saved view {}\n", view.name),
            })
        }
        ViewCommand::Delete { name } => {
            let view = needed(name)?;
            let mut write = store.write().await.map_err(remedy::error)?;
            mail_core::query::remove_view(&mut write, view.id)
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!("forgot view {}\n", view.name))
        }
    }
}
