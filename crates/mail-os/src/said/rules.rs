//! What pushing the rules to a server did, in words: the command line prints it, the window
//! shows it.

use mail_proto::sieve::Pushed;
use mail_proto::sieve::{Deleted, SieveOutcome, VacationPlaced};

/// What a push did, for a person.
pub fn said(address: &str, pushed: &Pushed) -> String {
    let mut out = String::new();
    match &pushed.outcome {
        SieveOutcome::Installed { displaced, .. } => {
            out.push_str(&format!(
                "{address}: the server now runs {} rule(s){}\n",
                pushed.compiled.mapped.len(),
                match pushed.compiled.vacation {
                    VacationPlaced::Dated | VacationPlaced::Undated => " and the vacation reply",
                    _ => "",
                }
            ));
            if let Some(theirs) = displaced {
                out.push_str(&format!(
                    "  {theirs:?} is no longer active; it is still on the server\n"
                ));
            }
        }
        SieveOutcome::Refused { active, .. } => {
            out.push_str(&format!(
                "{address}: nothing installed. The server runs a script called {active:?}, made \
                 elsewhere, and a server runs one script at a time. Merge its rules into \
                 `mailo rules`, then `mailo sieve push --replace-active`\n"
            ));
        }
        SieveOutcome::Removed { deleted, .. } => {
            out.push_str(&format!(
                "{address}: nothing here for the server to run{}\n",
                match deleted {
                    Deleted::Ours => "; this client's script is taken down",
                    Deleted::NothingThere => "",
                }
            ));
        }
        SieveOutcome::Status { .. } => {}
    }
    for (name, why) in &pushed.compiled.local_only {
        out.push_str(&format!("  {name:?} runs in this client only: {why}\n"));
    }
    match pushed.compiled.vacation {
        VacationPlaced::Undated => out.push_str(
            "  the server cannot test dates, so the reply is on until a push after its end \
             (`mailo sieve push`, or `vacation off`)\n",
        ),
        VacationPlaced::Outside => out.push_str(
            "  the reply has yet to begin and the server cannot test dates: it is left out, \
             and a push once it has begun puts it in\n",
        ),
        VacationPlaced::Ended => out.push_str("  the reply has ended: it is left out\n"),
        VacationPlaced::Unsupported => {
            out.push_str("  the server's Sieve has no vacation extension: no reply is sent\n");
        }
        VacationPlaced::Absent | VacationPlaced::Dated => {}
    }
    out
}
