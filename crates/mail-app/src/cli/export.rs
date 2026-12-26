//! `mailo export`: what it says as it goes and when it is done.

use super::Store;
use mail_core::error::CoreError;
use mail_core::export::{self, Target, What};
use mail_logic::scope::Scope;
use mail_os::said::export::said;

/// `mailo export QUERY… --mbox FILE | --maildir DIR | --eml DIR`: what matches is counted on
/// stderr, then progress every hundred, then the answer.
pub async fn run(store: &Store, query: &str, target: &Target) -> Result<String, CoreError> {
    let now = jiff::Timestamp::now();
    let chosen = export::select(store, &Scope::All, &What::Words(query.to_owned()), now).await?;
    eprintln!("{} message(s) match", chosen.len());
    let done = export::export(
        store,
        &mail_os::process::environment(),
        &chosen,
        target,
        now,
        &mut |done| {
            eprintln!("  {} written", done.written);
        },
    )
    .await?;
    Ok(said(&done, &target.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::export::usual;
    use mail_logic::transfer::Exported;

    #[test]
    fn it_says_how_many_were_written_and_why_the_rest_were_not() {
        let target = Target::new(usual(), "out.mbox".into());
        assert_eq!(
            said(
                &Exported {
                    written: 4,
                    ..Exported::default()
                },
                &target.path
            ),
            "4 messages written to out.mbox\n"
        );
        let skipped = said(
            &Exported {
                written: 0,
                absent: 1,
                partial: 2,
            },
            &target.path,
        );
        assert_eq!(
            skipped,
            "0 messages written to out.mbox\n\
             3 skipped: 1 with no body downloaded yet, 2 with attachments still on the \
             server. `mailo sync` downloads bodies; `mailo save` fetches an attachment.\n"
        );
    }
}
