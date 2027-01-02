//! Status lines: what the window says while something is so (fresh, syncing, offline).
//!
//! Case: Sentence case, as short as says it ("Updated 3 minutes ago").

use mail_domain::Missed;

/// Between two names on a line of recipients.
pub const LIST_SEPARATOR: &str = ", ";

/// "1 message", "132 messages".
pub fn messages(count: u64) -> String {
    if count == 1 {
        "1 message".to_owned()
    } else {
        format!("{count} messages")
    }
}

/// A send whose server never answered. Short enough for the pill to show whole.
pub const MAY_BE_SENT: &str = "May have been sent · look in Sent first";

/// What a send that has not gone says when its last failure is `retry`: on its mark, the pill
/// and over the draft. `None` for one being tried again at once.
pub fn send_trouble(retry: &mail_domain::Retry) -> Option<&'static str> {
    use mail_domain::Retry;
    Some(match retry {
        Retry::Now => return None,
        Retry::After(_) => "Not sent yet · will try again",
        Retry::NeedsReauth => "Not sent · the sending server refused the sign-in",
        Retry::NeedsGrant => "Not sent · sign in to the account again",
        Retry::Fatal => "Not sent",
        Retry::Unanswered => MAY_BE_SENT,
    })
}

/// The line over the list, for a send with no draft that has not gone.
pub fn answer_not_sent(title: &str) -> String {
    format!(
        "Your answer to “{}” hasn’t been sent",
        mail_domain::subject_or_none(title)
    )
}

/// As [`answer_not_sent`], for a proposed time.
pub fn proposal_not_sent(title: &str) -> String {
    format!(
        "Your proposed time for “{}” hasn’t been sent",
        mail_domain::subject_or_none(title)
    )
}

/// As [`answer_not_sent`], for a redirect.
pub fn redirect_not_sent(to: &str) -> String {
    format!("Redirect to {to} hasn’t been sent")
}

/// As [`answer_not_sent`], for several.
pub fn several_not_sent(count: usize) -> String {
    format!("{count} messages haven’t been sent")
}

/// The invitation card's words while its answer has not gone.
pub const ANSWER_NOT_SENT: &str = "Answer not sent yet";
/// As [`ANSWER_NOT_SENT`], for a proposed time.
pub const PROPOSAL_NOT_SENT: &str = "Proposal not sent yet";

// How fresh the mail is, in the sync mark's tip's fewer words.
pub const JUST_NOW: &str = "just now";

/// Where a search's row was found, when it was in an attached file's text.
pub fn found_in_attachment(name: &str) -> String {
    if name.is_empty() {
        "Found in an attachment".to_owned()
    } else {
        format!("Found in attachment {name}")
    }
}

/// The cloud beside Drafts, while a server holds drafts that cannot be opened here.
pub fn drafts_on_server_only(count: u64) -> String {
    if count == 1 {
        "1 more on the server can’t be opened here".to_owned()
    } else {
        format!("{count} more on the server can’t be opened here")
    }
}

/// Over the list, what was asked of a mail server and did not happen there, the newest about the
/// message called `subject`, if it is still held.
pub fn not_done_on_server(count: usize, subject: Option<&str>) -> String {
    match (count, subject) {
        (1, Some(subject)) => format!(
            "The mail server didn’t change “{}”",
            mail_domain::subject_or_none(subject)
        ),
        (1, None) => "A change didn’t happen on the mail server".to_owned(),
        (count, _) => format!("{count} changes didn’t happen on the mail server"),
    }
}

/// Over the list, what did not happen: the newest, about the message called `subject`, if it has
/// one. `count` is how many refused changes are said together; anything else is said one at a
/// time.
pub fn not_done(missed: &Missed, count: usize, subject: Option<&str>) -> String {
    let about = subject.map(mail_domain::subject_or_none);
    match (missed, about) {
        (Missed::Change, _) => not_done_on_server(count, subject),
        (Missed::SentCopy, Some(about)) => {
            format!("The copy of “{about}” is in Sent on this computer only")
        }
        (Missed::SentCopy, None) => "A sent copy is on this computer only".to_owned(),
        (Missed::Forward { count: count @ 2.. }, _) => {
            format!("Couldn’t forward {}", messages(*count))
        }
        (Missed::Reply { count: count @ 2.. }, _) => {
            format!("Couldn’t reply to {}", messages(*count))
        }
        (Missed::Forward { .. }, Some(about)) => format!("Couldn’t forward “{about}”"),
        (Missed::Forward { .. }, None) => "Couldn’t forward a message".to_owned(),
        (Missed::Reply { .. }, Some(about)) => format!("Couldn’t reply to “{about}”"),
        (Missed::Reply { .. }, None) => "Couldn’t reply to a message".to_owned(),
        (Missed::Unreadable { folder, count }, _) => unreadable(folder, *count),
    }
}

/// How many messages of the folder at `folder` could not be read. An account held as one mailbox
/// has no folder to name.
fn unreadable(folder: &str, count: u64) -> String {
    let within = match folder {
        mail_domain::JMAP_ALL => String::new(),
        inbox if inbox.eq_ignore_ascii_case("INBOX") => " in Inbox".to_owned(),
        path => format!(" in {path}"),
    };
    format!("{}{within} couldn’t be read", messages(count))
}

/// What Apply Rules did.
pub fn rules_applied(acted: usize) -> String {
    match acted {
        0 => "No rule matched".to_owned(),
        1 => "Rules acted on 1 message".to_owned(),
        n => format!("Rules acted on {n} messages"),
    }
}

/// Why Apply Rules did nothing.
pub fn rules_not_applied(why: &str) -> String {
    super::because("Couldn’t apply your rules", why)
}

/// A list order that could not be kept, so the list is back in the order it had.
pub fn sort_not_kept(why: &str) -> String {
    super::because("Couldn’t remember that order", why)
}

/// "1 min ago", "3 min ago".
pub fn minutes_ago(minutes: i64) -> String {
    format!("{minutes} min ago")
}

/// A draft's row in ⌘K's Recent, under its name: "Draft · 14:05", "Draft · Tue".
pub fn draft_touched(when: &str) -> String {
    format!("Draft \u{b7} {when}")
}

/// The bar over a message held to leave at a time: "Leaves Tue 09:00".
pub fn leaves(when: &str) -> String {
    format!("Leaves {when}")
}

/// A draft's row named by who it goes to, when it has no subject: "To Ada Lovelace".
pub fn draft_to(who: &str) -> String {
    format!("To {who}")
}

/// A server that cannot serve the account now, in the server's own words: "Server busy:
/// “Temporary authentication failure”".
pub fn server_said(words: &str) -> String {
    format!("Server busy: \u{201c}{words}\u{201d}")
}

/// The keyring, by what this system calls it, is locked or not answering.
pub const KEYRING_LOCKED: &str = if cfg!(target_os = "macos") {
    "Keychain locked"
} else {
    "Keyring locked"
};

/// "at 14:05", for an update an hour or more ago.
pub fn at_clock(clock: &str) -> String {
    format!("at {clock}")
}

/// The selection bar's count: "3 selected".
pub fn selected(count: usize) -> String {
    format!("{count} selected")
}

// ⌘F's count, beside what was typed.
/// The match it is on, counted from 1: "3 of 12".
pub fn match_of(at: usize, total: usize) -> String {
    format!("{at} of {total}")
}
pub const NO_MATCHES: &str = "No matches";
/// The composer's warning on Send: the words speak of an attachment and there is none.
pub const NO_FILE_ATTACHED: &str = "No file attached";
/// The composer's warning on Send: the subject is empty.
pub const NO_SUBJECT_WRITTEN: &str = "No subject";
/// The composer's warning on Send: both of the above.
pub const NO_SUBJECT_NO_FILE: &str = "No subject and no file attached";

// Peek, while it draws an attachment or when it cannot.
/// A PDF's page, counted from 1.
pub fn page_of(page: u32, count: u32) -> String {
    format!("Page {page} of {count}")
}
/// What the Import sheet calls a source of the format `slug` (`Archive::slug`), before its count:
/// "Thunderbird profile, 1 204 messages".
pub fn source_kind(slug: &str) -> &'static str {
    match slug {
        "maildir" => "Maildir",
        "eml" => "One message file",
        "emlx" => "Apple Mail message",
        "apple-mail" => "Apple Mail mailboxes",
        "thunderbird" => "Thunderbird profile",
        "mbox" => "mbox",
        // A format the registry gained without words here: the test over `ARCHIVES` fails first.
        _ => "",
    }
}
/// Under a source on the Import sheet: what its format leaves out. A Thunderbird profile's IMAP
/// mail is only there if Thunderbird downloaded it.
pub fn source_note(slug: &str) -> Option<&'static str> {
    match slug {
        "thunderbird" => Some(
            "Only the mail Thunderbird kept offline is imported, so messages it left on the server aren’t included.",
        ),
        _ => None,
    }
}
/// Under Check spelling while the computer has no dictionary to check against.
pub const NO_DICTIONARY: &str = "No dictionary installed";
pub const LOADING: &str = "Loading…";
pub const NOT_DOWNLOADED: &str = "Not downloaded yet";
pub const NO_PREVIEW: &str = "No preview for this file";
/// Why a part that should have drawn did not.
pub fn no_preview(why: &str) -> String {
    format!("No preview: {why}")
}
/// A forwarded message with no plain text to show.
pub const NO_TEXT: &str = "This message has no plain text";
/// Why anyview drew no card: what follows "No preview: ".
pub const LOCKED: &str = "it’s locked with a password";
pub const DAMAGED: &str = "it’s damaged";
/// A part the store could not read; the reason goes to the log.
pub const UNREADABLE: &str = "it couldn’t be read here";
pub fn no_attachment(index: usize) -> String {
    format!("there is no attachment {index}")
}

/// The trust popover's last line: what the receiving server checked about the sender, in the
/// checks' own words ("SPF pass · DKIM pass · DMARC pass — checked by mx.example.com").
pub fn sender_checks(said: &str) -> String {
    format!("Sender checks: {said}")
}

/// The quiet line under a message's header that carries a one-time code: the code, then Copy
/// Code.
pub fn one_time_code(code: &str) -> String {
    format!("Code {code}")
}

/// The quiet line over a message whose remote images are held back; its actions follow it.
pub const IMAGES_HIDDEN: &str = "Images hidden";
/// Under a message mailo read only part of: it has more parts, or deeper nesting, than mailo reads,
/// so what is shown, its attachments included, stops short of the end.
pub const CUT_SHORT: &str = "This message is too large to show all of: only its first parts are shown, and attachments after them aren’t listed";

/// The same line when the relay or proxy chosen in Privacy settings cannot be used: images wait
/// for it rather than load straight from the sender, and the line says what to mend.
pub fn images_not_routed(problem: crate::settings::RouteProblem) -> &'static str {
    use crate::settings::RouteProblem;
    match problem {
        RouteProblem::Relay => {
            "Images hidden. The privacy relay\u{2019}s address can\u{2019}t be used. Check Privacy in Settings."
        }
        RouteProblem::RelayKey => {
            "Images hidden. The privacy relay has no key. Add it in Privacy settings."
        }
        RouteProblem::Proxy => {
            "Images hidden. The privacy proxy\u{2019}s address can\u{2019}t be used. Check Privacy in Settings."
        }
    }
}

/// The message source sheet, for a message whose body is not here yet.
pub const SOURCE_NOT_HERE: &str = "This message isn’t downloaded yet.";

/// The message source sheet, when the message is longer than it shows: "Showing the first
/// 256.0 kB of 4.2 MB."
pub fn source_cut(shown: &str, whole: &str) -> String {
    format!("Showing the first {shown} of {whole}. Download the message for all of it.")
}

/// Under a message's receipt mark when the receipt would go to an address other than the one the
/// message came back from: where it would go.
pub fn receipt_goes_elsewhere(to: &str) -> String {
    format!("It would go to {to}, not where the message came from")
}

/// Under a message's receipt mark when the message names no address it came back from, so where the
/// receipt would go can be said but not checked.
pub fn receipt_goes_unchecked(to: &str) -> String {
    format!("It would go to {to}, which can’t be checked against where the message came from")
}

/// An account's kept vacation reply, in words.
pub mod vacation {
    /// When a kept reply runs: from `from` until `until`, each `None` when it is unbounded.
    pub fn runs(from: Option<&str>, until: Option<&str>) -> String {
        match (from, until) {
            (None, None) => "from now until it is turned off".to_owned(),
            (Some(from), None) => format!("from {from} until it is turned off"),
            (None, Some(until)) => format!("from now until {until}"),
            (Some(from), Some(until)) => format!("from {from} until {until}"),
        }
    }
}

/// Under a kept vacation reply's switch: how it stands now.
pub mod replying {
    pub const UNTIL_OFF: &str = "Replying until you turn it off";
    pub fn until(when: &str) -> String {
        format!("Replying until {when}")
    }
    pub fn starts(when: &str) -> String {
        format!("Starts {when}")
    }
    pub fn ended(when: &str) -> String {
        format!("Ended {when}")
    }
    /// Switched off here, and the server not yet told.
    pub const OFF_NOT_SENT: &str = "Off here, but the server may still be replying";
    /// Kept here, and the server has refused it.
    pub const ON_NOT_SENT: &str = "On here, but the server isn\u{2019}t replying yet";
}

/// Why a server does not hold what is kept here: a tip, or what follows a colon.
pub fn server_refused(why: &mail_logic::rules::server::Refusal) -> String {
    use mail_logic::rules::server::Refusal;
    match why {
        Refusal::Said(said) if said.is_empty() => "The server refused it".to_owned(),
        Refusal::Said(said) => said.clone(),
        Refusal::OtherScript(name) => {
            format!("The server runs another script, \u{201c}{name}\u{201d}")
        }
        Refusal::NoVacation => "This server can\u{2019}t send vacation replies".to_owned(),
        Refusal::ReplyNotBegun => {
            "This server can\u{2019}t start a reply by date, so mailo sends it on \
             the day if it\u{2019}s open"
                .to_owned()
        }
        Refusal::NoService => {
            "mailo has never reached a vacation reply service on this server".to_owned()
        }
    }
}

/// `line`, and why, where both are said at once.
pub fn because(line: &str, why: &str) -> String {
    format!("{line}: {why}")
}

/// Under an account's rules while its server has refused them.
pub fn rules_not_on_server(why: &str) -> String {
    format!("Kept here, but the server doesn\u{2019}t have these rules yet: {why}")
}

/// Under a rule's conditions: how many conversations here match them now.
pub fn rule_matches(count: usize) -> String {
    match count {
        0 => "Matches nothing here yet".to_owned(),
        1 => "Matches 1 conversation here".to_owned(),
        many => format!("Matches {many} conversations here"),
    }
}

/// A rule on one line: when it acts, and what it does.
pub fn rule_line(when: &str, does: &str) -> String {
    format!("{when} → {does}")
}

/// How many accounts a Space shows, beside its name in Settings › Spaces.
pub fn accounts_shown(count: usize) -> String {
    match count {
        0 => "No accounts".to_owned(),
        1 => "1 account".to_owned(),
        many => format!("{many} accounts"),
    }
}

/// Several of a Space's accounts are in trouble, as the All tile's mark says.
pub fn accounts_need_attention(count: usize) -> String {
    format!("{count} accounts need attention.")
}

/// Under the rules of an account whose server cannot run them: mailo runs them as it syncs.
pub const RULES_RUN_HERE: &str = "Runs only while mailo is open.";

/// What the reader says about a message's protection, a line a fact, for OpenPGP and S/MIME
/// (`ui::pgp::said`). No full stop: each is one of several lines.
pub mod protection {
    pub const NOT_ENCRYPTED: &str = "Not encrypted";
    pub const NOT_SIGNED: &str = "Not signed";
    pub const ONLY_PART_SIGNED: &str = "Only part of this message is signed";

    // OpenPGP.
    pub const DECRYPTED: &str = "Encrypted, and decrypted for reading";
    /// `ids` are the keys it is encrypted to, grouped and joined.
    pub fn to_keys_not_held(ids: &str) -> String {
        format!("Encrypted to keys you don’t have ({ids})")
    }
    /// Under the line naming the keys a message was encrypted to, none of them held.
    pub const IMPORT_KEY_TO_READ: &str = "Import the key it was encrypted to, and it opens here.";
    /// The same for an S/MIME message.
    pub const IMPORT_CERTIFICATE_TO_READ: &str =
        "Import a certificate it was encrypted to, with its key, and it opens here.";
    pub fn passphrase_needed(key: &str) -> String {
        format!("Encrypted to your key {key}: passphrase needed")
    }
    pub fn unreadable(why: &str) -> String {
        format!("Encrypted, and couldn’t be read: {why}")
    }
    /// Who signed, when the key held names nobody.
    pub const A_KEY_YOU_HOLD: &str = "a key you hold";
    pub const VERIFIED_BY_YOU: &str = "verified by you";
    pub const NOT_VERIFIED_BY_YOU: &str = "not verified by you";
    pub fn good_signature(name: &str, key: &str, trust: &str) -> String {
        format!("Good signature by {name} · {key} · {trust}")
    }
    pub const BAD_SIGNATURE: &str =
        "Bad signature: the message changed after signing, or the signature is forged";
    /// A signature that matches the message, by a key whose owner has since revoked it.
    pub fn revoked_signature(name: &str, key: &str) -> String {
        format!(
            "Signature by {name} · {key}, whose key has since been revoked: the message is unchanged, but whoever holds that key now may have signed it"
        )
    }
    /// A signature that matches the message, by a key that may be revoked.
    pub fn revocation_unverified(name: &str, key: &str) -> String {
        format!(
            "Signature by {name} · {key}, whose key may have been revoked: the key it names to revoke it has done so, and you don’t have that key to check"
        )
    }
    /// A signature that matches the message and is not accepted; `why` is one of the reasons below.
    pub fn invalid_signature(name: &str, key: &str, why: &str) -> String {
        format!("Signature by {name} · {key} isn’t accepted: {why}")
    }
    pub const WRONG_TYPE: &str = "it isn’t a signature over a message";
    pub const NO_CREATION_TIME: &str = "it doesn’t say when it was made";
    pub const MADE_IN_THE_FUTURE: &str = "it says it was made in the future";
    pub const SIGNATURE_EXPIRED: &str = "the signature has expired";
    pub const KEY_CANNOT_SIGN: &str = "the key isn’t one for signing";
    pub const KEY_NOT_YET_VALID: &str = "the key didn’t exist yet when it was made";
    pub const KEY_EXPIRED: &str = "the key had expired when it was made";
    pub const KEY_REVOKED: &str = "the key had been revoked when it was made";
    pub const WEAK_HASH: &str = "it uses a hash too weak to trust";
    pub fn signed_by_key_not_held(key: &str) -> String {
        format!("Signed by key {key}, which you don’t have")
    }

    // S/MIME.
    pub const SMIME_DECRYPTED: &str = "Encrypted with S/MIME, and decrypted for reading";
    /// Decrypted from encryption that cannot show it unchanged (CBC): why its remote images do
    /// not load.
    pub const SMIME_NOT_AUTHENTICATED: &str = "Encrypted with S/MIME and decrypted for reading, but the encryption can\u{2019}t show the message wasn\u{2019}t changed, so its remote images stay blocked";
    /// `to` are the certificates it is encrypted to, joined.
    pub fn smime_to_certs_not_held(to: &str) -> String {
        format!(
            "Encrypted with S/MIME to certificates you hold no key for ({to}), so it can’t be read here"
        )
    }
    pub fn smime_unreadable(why: &str) -> String {
        format!("Encrypted with S/MIME, and couldn’t be read: {why}")
    }
    /// Who signed, when the certificate names nobody.
    pub const A_CERTIFICATE_WITH_NO_NAME: &str = "a certificate with no name";
    pub fn smime_good(name: &str) -> String {
        format!("Good S/MIME signature by {name}, from a certificate you trust")
    }
    pub fn smime_doubtful(name: &str) -> String {
        format!(
            "S/MIME signature by {name}: the message is unchanged, but the certificate doesn’t vouch for the sender"
        )
    }
    pub const SMIME_UNKNOWN_SIGNER: &str = "Signed with S/MIME by a certificate that isn’t in the message and that you don’t hold, so it can’t be checked";

    // The signer's certificate, in one line of parts joined by " · ".
    pub fn certificate_of(subject: &str) -> String {
        format!("Certificate of {subject}")
    }
    pub fn issued_by(issuer: &str) -> String {
        format!("issued by {issuer}")
    }
    pub fn valid(from: &str, to: &str) -> String {
        format!("valid {from} to {to}")
    }

    // One thing wrong with the certificate behind a signature that matches.
    pub const UNTRUSTED: &str = "Untrusted: no authority you trust issued its certificate, so anyone could have made it. \
                                 Trust it in Other Keys (Settings › Privacy) only after checking with its owner";
    /// `extension` is the extension's object identifier, dotted.
    pub fn critical_extension(extension: &str) -> String {
        format!(
            "Its certificate has an extension marked critical that Mail doesn’t check ({extension}), so it isn’t believed"
        )
    }
    pub fn expired(on: &str) -> String {
        format!(
            "Expired: a certificate in its chain stopped being valid on {on}, before the message was signed"
        )
    }
    pub fn not_yet_valid(until: &str) -> String {
        format!(
            "Not yet valid: a certificate in its chain wasn’t valid until {until}, after the message was signed"
        )
    }
    pub const NOT_FOR_EMAIL: &str = "Not for mail: its certificate wasn’t issued for signing mail";
    pub fn key_for_someone_else(from: &str) -> String {
        format!("Signed with a key for someone else’s address, not {from}")
    }
    pub const NO_SENDER_FOR_KEY: &str = "No sender to check the key against";
    pub const NO_SENDER: &str = "No sender to check the certificate against";
    pub fn for_someone_else(from: &str) -> String {
        format!("Signed with a certificate for someone else’s address, not {from}")
    }

    // A signature that does not hold.
    pub const SMIME_ALTERED: &str = "Bad S/MIME signature: changed after signing";
    pub const SMIME_FORGED: &str = "Bad S/MIME signature: doesn’t match its certificate";
    pub fn smime_weak(algorithm: &str) -> String {
        format!("S/MIME signature made with {algorithm}, which is too weak")
    }
    pub fn smime_unsupported(algorithm: &str) -> String {
        format!("S/MIME signature made with {algorithm}, which isn’t checked")
    }
    pub fn smime_malformed(why: &str) -> String {
        format!("S/MIME signature that can’t be read: {why}")
    }
}

/// An account's page in Settings: how the account has each of its rows
/// ([`super::fields::account`]).
/// The sync line, and the Status row, of an account that is given up on.
pub const CANNOT_FETCH: &str = "Can’t fetch mail";
/// The sync line when a pass went through and left undone something that is no folder's.
pub const NOT_ALL_UPDATED: &str = "Something couldn’t update";

pub mod account {
    /// The Status row while the account waits for the person: the same for a sign-in refused
    /// and for Mail no longer allowed, since the button beside it is the same.
    pub const WAITING: &str = "mailo can\u{2019}t fetch new mail until you sign in again.";

    // How a server's connection is protected.
    pub const TLS: &str = "TLS";
    pub const STARTTLS: &str = "STARTTLS";
    pub const NOT_ENCRYPTED: &str = "not encrypted";
    /// A server: "IMAP, imap.example.com:993, TLS".
    pub fn server(protocol: &str, host: &str, port: u16, security: &str) -> String {
        format!("{protocol}, {host}:{port}, {security}")
    }

    pub const GRAPH: &str = "Microsoft Graph";
    pub fn jmap(session: &str) -> String {
        format!("JMAP, {session}")
    }
    pub const KEPT_HERE: &str = "Kept on this computer";
    pub const JMAP_SAME_SERVER: &str = "JMAP, on the same server";
    pub const DOES_NOT_SEND: &str = "Does not send";

    // Who an account signs in with.
    pub const GOOGLE: &str = "Google";
    pub const MICROSOFT: &str = "Microsoft";
    pub fn in_the_browser(issuer: &str) -> String {
        format!("With {issuer}, in the browser")
    }
    pub fn with_a_token(username: &str) -> String {
        format!("With a token, as {username}")
    }
    pub fn with_a_password(username: &str) -> String {
        format!("With a password, as {username}")
    }

    /// A folder role left to the server: "Automatic (Sent Items)", or plain "Automatic" before
    /// the server has named one.
    pub fn automatic(observed: Option<&str>) -> String {
        match observed {
            Some(path) => format!("Automatic ({path})"),
            None => "Automatic".to_owned(),
        }
    }
    /// A folder picked for a use that the server no longer lists, in the folder's pop-up.
    pub fn missing(path: &str) -> String {
        format!("{path} (missing)")
    }
    /// What the ⓘ beside Keep Labels on the Server says: what it shares, and what it leaves out.
    pub const KEEP_LABELS_HELP: &str = "Writes each label to the server as a keyword, so other mail programs on this account see it. Names are shared as they are spelled, with spaces and accents turned into underscores or left out.";
    /// The Storage row: "1.2 GB of 15.0 GB used".
    pub fn storage_used(used: &str, limit: &str) -> String {
        format!("{used} of {limit} used")
    }
    /// The Storage row once little is left: mail that does not fit is refused by the server.
    pub fn storage_nearly_full(used: &str, limit: &str) -> String {
        format!("{used} of {limit} used, nearly full")
    }
}

/// The composer's attachment strip: what the message comes to, as it would be sent.
pub fn message_size(size: &str) -> String {
    format!("About {size} in all")
}

/// Under Picture Size, while pictures are sent smaller.
pub const PICTURES_WITHOUT_LOCATION: &str = "Smaller pictures leave out where they were taken.";

/// The composer's warning, before Send, of a message larger than its server takes: its size, the
/// limit, and who set it.
pub fn too_large(size: &str, limit: &str, said: mail_core::client::compose::Said) -> String {
    use mail_core::client::compose::Said;
    match said {
        Said::Server => {
            format!("This message is {size}, and its mail server takes at most {limit}.")
        }
        Said::Graph => format!("This message is {size}, and Microsoft 365 sends at most {limit}."),
        Said::Usual => {
            format!("This message is {size}, and many mail servers refuse messages over {limit}.")
        }
    }
}

// Where a search applied to the list looks, said at the end of the search shown in its header.
/// A search of every account in view.
pub const SEARCHED_ALL_MAIL: &str = "in all mail";
/// A search of one account of several: "in ada@example.com".
pub fn searched_in(account: &str) -> String {
    format!("in {account}")
}
/// A bare pattern, matched against the rows the place had loaded: "on this page of Inbox".
pub fn searched_page_of(place: &str) -> String {
    format!("on this page of {place}")
}

/// A group's row in Settings › Contacts: how many members it has.
pub fn members(count: usize) -> String {
    match count {
        0 => "No members".to_owned(),
        1 => "1 member".to_owned(),
        many => format!("{many} members"),
    }
}

/// The title of the list pane when nothing can be loaded.
pub const CANNOT_LOAD: &str = "Couldn\u{2019}t load this mailbox";

/// Under [`CANNOT_LOAD`] when the client could not read the accounts or the rows from the store.
pub const NOT_READ: &str = "The mail on this computer couldn’t be read. Try again.";

/// The title of the reader when the conversation could not be read.
pub const CONVERSATION_CANNOT_LOAD: &str = "Couldn\u{2019}t load this conversation";

// What the search header's globe says of the servers asked for the line shown.
pub const SEARCHING_SERVER: &str = "Searching the server…";
pub const NOTHING_MORE_ON_SERVER: &str = "Nothing more on the server";
pub const SERVER_NOT_SEARCHED: &str = "Couldn’t search the server";

/// The servers named `found` conversations the list does not hold, and matched `more` messages
/// that were not brought.
pub fn found_on_server(found: usize, more: u64) -> String {
    match more {
        0 => format!("{found} found on the server"),
        more => format!("{found} found on the server, {more} more there"),
    }
}

/// [`SERVER_NOT_SEARCHED`] where several accounts were asked: which of them were not.
pub fn server_not_searched_for(names: &[String]) -> String {
    format!("Couldn’t search {}", names.join(", "))
}

/// Why a server was not asked: `what` in the line it has no word for.
pub fn server_cannot_search(what: &str) -> String {
    format!("The server can’t search by {what}.")
}

// Add Account: what a step that waits is waiting on.
pub const THIS_TAKES_A_MOMENT: &str = "This takes a moment.";
pub fn finish_in_browser(provider: &str) -> String {
    format!("Finish signing in to {provider} in the window that opened.")
}

/// Over a message queued to leave at once, and over one on the wire.
pub const WAITING_TO_LEAVE: &str = "Waiting in the outbox. Cancel sending to change it.";
pub const BEING_SENT: &str = "This message is being sent.";
/// A message on its way: the pill, and the question at quit while it waits.
pub const SENDING: &str = "Sending…";

/// The tip on a send held for later, where nothing checks for mail while mailo is quit.
pub const SENDS_WHILE_OPEN: &str =
    "mailo must be open then. If it isn’t, this sends when you next open it.";

/// On a draft's row, ahead of its words.
pub const SENT: &str = "Sent";

// Contact sync.
pub const CONTACTS_OFF: &str = "Off.";
pub const CONTACTS_WORKING: &str = "Working…";
pub const CONTACTS_NOT_SYNCED: &str = "Not synced yet.";
pub const CONTACTS_NOT_KEPT: &str = "No longer synced.";

/// Where the contacts of an account's provider are changed: they are only read here.
pub fn contacts_read_only(provider: &str) -> String {
    format!("Read-only. Change these contacts at {provider}.")
}

/// When contacts last synced, `seconds` ago.
pub fn contacts_synced(seconds: u64) -> String {
    let ago = |n: u64, unit: &str| match n {
        1 => format!("Synced 1 {unit} ago."),
        n => format!("Synced {n} {unit}s ago."),
    };
    match seconds {
        0..60 => "Synced just now.".to_owned(),
        60..3600 => ago(seconds / 60, "minute"),
        3600..86_400 => ago(seconds / 3600, "hour"),
        _ => ago(seconds / 86_400, "day"),
    }
}

/// What a profile is called: the name it was given. Only the default profile can have none.
pub fn profile_name(name: Option<&str>) -> String {
    name.unwrap_or("Default").to_owned()
}

/// Under the name of the profile the window is of.
pub const THIS_WINDOW: &str = "This window";
/// Under the name of a profile whose removal began and did not finish.
pub const PARTLY_REMOVED: &str = "Partly removed";
/// On the default profile's page, where Remove would be.
pub const DEFAULT_PROFILE_STAYS: &str = "The default profile can’t be removed.";
/// On the page of the profile the window is of, where Remove would be.
pub const SHOWN_PROFILE_STAYS: &str =
    "This window shows this profile. To remove it, use another profile’s window.";
