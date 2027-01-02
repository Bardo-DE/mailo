//! What a caller may name of the layers below the client: the words for mail (a document being
//! edited, an undo, a time as a person reads it), what is decided with no store and no server
//! (parsing a search, the files under the config directory), and the client's own wrappers and
//! types for what does touch one. Everything that reads or writes the store, or asks a server, is
//! a call on [`Client`](crate::client::Client) instead, so a caller handed only a client has no way to
//! name a store.
//!
//! Each module stands for the `mail-core` module of the same name, and holds only what a caller
//! uses of it. None of it is `mail-core`'s own: an item is defined below the I/O, in `mail-logic`
//! or `mail-domain`, or by the client.

pub mod account {
    pub use crate::account::Added;
    pub use crate::account::direct::SignInError;
    pub use mail_logic::account::{Mode, Outcome, RemoveError, Setup};
    pub mod direct {
        pub use mail_logic::account::WAIT;
    }
}
pub mod attach {
    use crate::client::CallError;
    use std::path::{Path, PathBuf};

    pub use mail_domain::human_size;
    pub use mail_logic::attach::{OpenedAttachment, runs_when_opened, safe_name};

    /// Where the window puts a file it has been asked to save: the folder the desktop names for
    /// downloads, `~/Downloads` when it names none, and the working directory as a last resort.
    pub fn downloads_dir() -> PathBuf {
        crate::attach::downloads_dir()
    }

    /// Attachment `index` of an opened message, numbered as the reader lists an opened message's
    /// attachments.
    pub fn opened_attachment(
        shown: &mail_domain::mime::Parsed,
        index: usize,
    ) -> Result<OpenedAttachment, CallError> {
        Ok(crate::attach::opened_attachment(shown, index)?)
    }

    /// Save an opened message's attachment into `dir` under its name made safe, never over a file
    /// already there.
    pub fn save_opened(attachment: &OpenedAttachment, dir: &Path) -> Result<PathBuf, CallError> {
        Ok(crate::attach::save_opened(attachment, dir)?)
    }

    /// Write `bytes` into `dir` under `name` made safe, never over a file already there,
    /// returning the path written. How every file the window saves reaches the disk.
    pub fn write_new(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf, CallError> {
        Ok(crate::attach::write_new(dir, name, bytes)?)
    }
}
pub mod auth {
    pub use mail_logic::auth::{Standing, sentence, standing};
}
pub mod bimi {
    use crate::runtime::bimi::Txt;
    use email_crypto::smime::Certificate;
    use email_headers::AuthenticationResults;
    use std::path::Path;

    pub use crate::runtime::bimi::{Cached, Lookup, Shared, cached, shared};
    pub use mail_logic::bimi::{Setting, domain_of};

    /// What `bimi.json` in `dir` said, or off when there is none or it cannot be read. Never
    /// written.
    pub fn load(dir: &Path) -> Setting {
        crate::bimi::load(dir)
    }

    /// The mark verifying authorities' roots: the shipped ones and those in `dir`'s
    /// `bimi-roots.pem`. A file that does not read adds none.
    pub fn anchors(dir: &Path) -> Vec<Certificate> {
        crate::bimi::anchors(dir)
    }

    /// Whether there is any root to check a logo's certificate against: with none, no logo is
    /// ever drawn and the switch does nothing.
    pub fn has_roots(dir: &Path) -> bool {
        !crate::bimi::anchors(dir).is_empty()
    }

    /// The logo of the sender at `from`, as a PNG, when the setting is on, the believed `results`
    /// say DMARC passed for `from`'s domain, and a certified one is found (in the cache under
    /// `cache_dir`, or asked of `lookup`). Nothing is looked up unless the first two hold.
    pub async fn brand_logo<D: Txt + Sync>(
        setting: Setting,
        results: Option<&AuthenticationResults>,
        from: &str,
        lookup: &Lookup<'_, D>,
        cache_dir: &Path,
    ) -> Option<Vec<u8>> {
        crate::bimi::brand_logo(setting, results, from, lookup, cache_dir).await
    }
}
pub mod compose {
    pub use crate::client::protect::SendError;
    pub use crate::compose::{Carried, Kept};
    pub use mail_logic::compose::addresses;
    pub use mail_logic::compose::doc::doc_of;
    pub use mail_logic::compose::weight::{Fit, Said, SendLimit, Weight, fit};
    pub use mail_logic::compose::{
        ATTACHMENT_BUDGET, Answer, Forwards, Leaves, Myself, Quote, Redirected, Replies, Writing,
        Written, shows_inline,
    };
}
pub mod config {
    use crate::client::CallError;
    use std::path::{Path, PathBuf};

    /// Read `file_name` from `dir`. A missing file, or one that is not this type's JSON, is
    /// `T::default`: a damaged preference must not stop the window opening.
    pub fn read_json<T>(dir: &Path, file_name: &str) -> T
    where
        T: serde::de::DeserializeOwned + Default,
    {
        crate::config::read_json(dir, file_name)
    }

    /// Why `dir/file_name` cannot be read as a `T`: `None` when it is missing or reads. A file
    /// that is there and cannot be used is the person's, so a caller asks before putting the
    /// defaults in its place, and never writes over it.
    pub fn json_damage<T: serde::de::DeserializeOwned>(
        dir: &Path,
        file_name: &str,
    ) -> Option<String> {
        crate::config::json_damage::<T>(dir, file_name)
    }

    /// Write `value` as JSON to `dir/file_name`, creating `dir` if needed, by a temporary file
    /// and a rename, so a crash mid-write cannot leave a half-written file.
    pub fn write_json(
        dir: &Path,
        file_name: &str,
        value: &impl serde::Serialize,
    ) -> Result<(), CallError> {
        Ok(crate::config::write_json(dir, file_name, value)?)
    }

    /// Write `body` to `dir/file_name` by a temporary file and a rename, creating `dir` if
    /// needed.
    pub fn write_text(dir: &Path, file_name: &str, body: &str) -> Result<(), CallError> {
        Ok(crate::config::write_text(dir, file_name, body)?)
    }

    /// The user's home directory.
    pub fn home_dir() -> Option<PathBuf> {
        crate::config::home_dir()
    }

    /// mailo's state directory: what was opened and expires, rather than a preference.
    pub fn state_dir() -> Option<PathBuf> {
        crate::config::state_dir()
    }

    /// mailo's cache directory: what can be fetched again.
    pub fn cache_dir() -> Option<PathBuf> {
        crate::config::cache_dir()
    }
}
pub mod contacts {
    pub use crate::contacts::consent::{Ask, ConsentError};
    pub use crate::contacts::sources::{OnRemove, Target};
    pub use mail_logic::contacts::Imported;
    pub use mail_store::contact::{Card, CardId, Contact, Failure, Group, GroupId, Home, Origin};
    pub mod groups {
        pub use crate::client::book::{Expanded, GroupError, Labelled, Offer};

        /// A contact as a chip names it: their name, else the local part of the address.
        pub fn person_of(contact: &mail_store::contact::Contact) -> mail_logic::editor::Person {
            crate::contacts::groups::person_of(contact)
        }
    }
    pub mod people {
        pub use crate::client::book::{Added, MergeError, PersonError};
        pub use crate::contacts::merge::Merged;
        pub use mail_domain::pim::vcard::Details;

        /// What `card` says, for the editor.
        pub fn details(card: &mail_store::contact::Card) -> Details {
            crate::contacts::people::details(card)
        }
    }
}
pub mod discover {
    pub use mail_discover::{
        Failed, Found, Gap, Looked, Source, Standing, claimed_by, known, settle, typed_domain,
    };
}
pub mod export {
    pub use crate::client::files::{Target, usual};
    pub use crate::export::What;
    pub use mail_logic::transfer::{Exported, RawHead};
}
pub mod folder {
    pub use mail_domain::folder::Refusal;
}
pub mod formats {
    pub use crate::client::files::{Writer, writers};
}
pub mod import {
    pub use crate::client::files::Source;
    pub use mail_logic::transfer::{Destination, Imported};
}
pub mod label {
    pub use crate::label::{Carried, Refusal};
}
pub mod invite {
    use crate::client::CallError;
    use mail_domain::calendar::{CalendarRef, CalendarStore, Event, Stored};

    pub use mail_domain::invite::Answered;
    pub use mail_logic::calendar::{Followed, pick};
    pub use mail_logic::invite::{repeats_words, say_when};

    /// Put `event` into `calendar`: a new event, or the one with its `UID` replaced.
    pub async fn add<S: CalendarStore>(
        store: &S,
        calendar: &str,
        event: &Event,
    ) -> Result<Stored, CallError> {
        Ok(crate::invite::add(store, calendar, event).await?)
    }

    /// Bring the calendar in step with an answer to the invitation `event` is: accepting or
    /// saying maybe puts it in, declining takes it out if it is there.
    pub async fn follow_answer<S: CalendarStore>(
        store: &S,
        calendar: &str,
        event: &Event,
        attendance: mail_domain::Attendance,
    ) -> Result<Followed, CallError> {
        Ok(crate::invite::follow_answer(store, calendar, event, attendance).await?)
    }

    /// Take the event a cancellation names out of `calendar`. `true` when it was there.
    pub async fn follow_cancellation<S: CalendarStore>(
        store: &S,
        calendar: &str,
        uid: &str,
    ) -> Result<bool, CallError> {
        Ok(crate::invite::follow_cancellation(store, calendar, uid).await?)
    }

    /// A calendar store's calendars, or none when it cannot say: a store that cannot be reached
    /// offers nothing to choose.
    pub async fn calendars<S: CalendarStore>(store: &S) -> Vec<CalendarRef> {
        crate::invite::calendars(store).await
    }
}
pub mod watching {
    pub use crate::Environment;
    pub use crate::agent::watching::running;
}
pub mod mail {
    pub use mail_net::time::Clock;
}
pub mod message {
    pub use crate::client::caches::{Frames, Looks};
    pub use mail_logic::frames::{FIRST_PAGE, INLINE_BYTES, Key, Sent, ahead};
    pub use mail_logic::looks::{Bodies, Invited, Read, Receipt};
    pub use mail_logic::protection::{Opening, Protection, Scheme, Sealed, Tried};
    pub use mail_logic::unsubscribe::Offer;
}
pub mod notify {
    pub use mail_logic::notify::{Interest, Notification, Notifier, Places, Setting, Sound, Whom};

    /// What `notify.json` in `dir` said, or on when there is none or it cannot be read. Never
    /// written.
    pub fn load(dir: &std::path::Path) -> Setting {
        crate::notify::load(dir)
    }
    #[cfg(feature = "desktop")]
    pub mod desktop {
        /// What the app hands the macOS notification centre's banners through, and the click it
        /// hears back.
        #[cfg(target_os = "macos")]
        pub use crate::agent::notify::desktop::heard;
        pub use crate::agent::notify::desktop::{Desktop, Launch};
    }
    #[cfg(all(feature = "desktop", target_os = "macos"))]
    pub mod banner {
        pub use crate::agent::notify::banner::{Banner, Click, Posts, Pressed};
    }
}
pub mod offline {
    use crate::client::CallError;
    use std::path::Path;

    pub use mail_logic::offline::{Every, FILE_NAME, Keep, Kept, Remove, Window};

    /// The stored setting, or every account off when there is none or it cannot be read. Ask
    /// about a file that cannot be read ([`damage`]) before anything runs over it.
    pub fn load(dir: &Path) -> Kept {
        crate::offline::load(dir)
    }

    /// Why `offline.json` in `dir` cannot be read: `None` when it is missing or reads.
    pub fn damage(dir: &Path) -> Option<String> {
        crate::offline::damage(dir)
    }

    /// Set what `account` keeps, leaving every other account as it was. A file that cannot be
    /// read is left as it is, and nothing is set.
    pub fn save(dir: &Path, account: mail_domain::AccountId, keep: Keep) -> Result<(), CallError> {
        Ok(crate::offline::save(dir, account, keep)?)
    }

    /// Write the setting in `dir` as `edit` leaves it, every other account as it was; a file that
    /// cannot be read is left as it is.
    pub fn change(dir: &Path, edit: impl FnOnce(Kept) -> Kept) -> Result<(), CallError> {
        Ok(crate::offline::change(dir, edit)?)
    }
}
pub mod pgp {
    pub use crate::client::protect::PgpError;
    pub use mail_logic::protection::pgp::Protected;
    pub use mail_logic::protection::{Ask, WithSecret, no_passphrase};
    pub mod keys {
        pub use crate::pgp::keys::Imported;

        /// The public key, armored.
        pub fn export_public(
            key: &mail_domain::PgpKey,
        ) -> Result<String, crate::client::CallError> {
            Ok(crate::pgp::keys::export_public(key)?)
        }
    }
}
pub mod attachment_image {
    pub use mail_logic::attachment_image::{
        Fit, Kind, LARGE, PDF_PAGE, Page, Picture, Refusal, SMALL, Unavailable, sniff,
    };

    /// `bytes`, an image of `kind`, fitted into `fit` and written as a PNG.
    pub fn picture(bytes: &[u8], kind: Kind, fit: Fit) -> Result<Picture, Refusal> {
        crate::attachment_image::picture(bytes, kind, fit)
    }

    /// Page `number` (from 0) of the PDF `bytes`, fitted into `fit` on white. A number past the
    /// end is the last page.
    pub fn pdf_page(bytes: Vec<u8>, number: u32, fit: Fit) -> Result<Page, Refusal> {
        crate::attachment_image::pdf_page(bytes, number, fit)
    }
}
pub mod html_document {
    use mail_domain::MessageId;
    pub use mail_logic::html_document::{LABELS, Printed};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// A remote image is a read receipt, so this is only ever built from the reader's consent:
    /// which messages it covers, and how to fetch what they show. The printout's own
    /// [`mail_logic::html_document::Pictures`], owned so it can run on the client's runtime.
    pub struct Remote {
        /// Whether the reader's consent to remote images covers this message.
        pub consented: Consented,
        /// The images of `urls` that could be fetched, each as a `data:` URI of a raster image.
        /// Blocking.
        pub fetch: Fetch,
    }

    /// Whether the reader's consent to remote images covers a message.
    pub type Consented = Arc<dyn Fn(MessageId) -> bool + Send + Sync>;

    /// The images of some urls that could be fetched, each as a `data:` URI. Blocking.
    pub type Fetch = Arc<dyn Fn(&[String]) -> BTreeMap<String, String> + Send + Sync>;

    impl std::fmt::Debug for Remote {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Remote").finish_non_exhaustive()
        }
    }

    /// Write `bytes` into `dir` as a file named from `subject` and ending `.{extension}`, never
    /// over a file already there, returning the path written.
    pub fn write_file_into(
        dir: &std::path::Path,
        subject: &str,
        extension: &str,
        bytes: &[u8],
    ) -> Result<std::path::PathBuf, crate::client::CallError> {
        Ok(crate::html_document::write_file_into(
            dir, subject, extension, bytes,
        )?)
    }
}
pub mod provider {
    pub use mail_discover::provider::{Provider, provider, service_name};
    pub mod icon {
        use crate::client::{CallError, Fault};
        use mail_discover::provider::Provider;
        use std::path::Path;

        pub use mail_discover::provider::Loaded;

        /// Every cached icon under `dir`, drawn at each of `sides` (in device pixels). A file
        /// that is not a cached PNG is skipped.
        pub fn read(dir: &Path, sides: &[u32]) -> Loaded {
            crate::provider::icon::read(dir, sides)
        }

        /// Fetch `providers`' icons into `dir`, once each. One failure does not stop the others.
        pub async fn refresh(
            dir: &Path,
            providers: &[Provider],
        ) -> Vec<(Provider, Result<usize, CallError>)> {
            crate::provider::icon::refresh(dir, providers)
                .await
                .into_iter()
                .map(|(provider, done)| {
                    (
                        provider,
                        done.map_err(|why| CallError::new(Fault::Other, why.to_string())),
                    )
                })
                .collect()
        }
    }
}
pub mod receipt {
    pub use mail_logic::receipt::ReceiptState;
}
pub mod remote_image {
    pub use mail_net::remote_image::{Image, ImageFetcher, Route};
}
pub mod rules {
    pub use mail_logic::rules::ListedRule;
    pub mod manage {
        pub use crate::client::saved::SaveError;
        pub use mail_domain::rule::DEFAULT_REPLY_DAYS;
        pub use mail_logic::rules::condition::{ConditionError, read_condition};
        pub use mail_logic::rules::manage::{Draft, Sending, Step};
    }
    pub mod server {
        pub use crate::client::saved::PushDone;
        pub use mail_logic::rules::server::{AwayServer, away_server, instant, vacation_for};
    }

    pub mod block {
        pub use crate::rules::block::{Listed, On, Unblocked};
        pub use mail_logic::rules::block::Blocked;
    }
}
pub mod schedule {
    pub use mail_logic::schedule::{Daemon, Lost, Schedule, Timing};
}
pub mod search {
    // `run` reads what it is handed: a caller has only the client's, a snapshot of
    // `Client::source` read through `StoreSource`.
    pub use crate::search::StoreSource;
    pub use mail_logic::search::{
        ActionHit, Affinity, Command, Find, Found, Highlight, MOST_FOUND, Order, PersonHit,
        Results, SenderStats, Source, Step, Top, find_in, find_terms, first, list_highlight,
        match_list, parse, run, search_list, snippet, text_words, without_operator,
    };
}
pub mod server_search {
    pub use mail_logic::server_search::{Automatic, needs_server};

    /// What `server-search.json` in `dir` said, or off when there is none or it cannot be read.
    /// Never written.
    pub fn load(dir: &std::path::Path) -> Automatic {
        crate::server_search::load(dir)
    }
}
pub mod smime {
    pub use crate::client::protect::SmimeError;
    pub use mail_logic::protection::smime::Protected;
    pub mod certs {
        /// The certificate, PEM.
        pub fn export(cert: &mail_domain::SmimeCert) -> Result<String, crate::client::CallError> {
            Ok(crate::smime::certs::export(cert)?)
        }
    }
}
pub mod sync {
    pub use mail_logic::accounts::Configured;
    pub mod due {
        pub use mail_logic::accounts::IDLE;
    }
    pub mod fresh {
        pub use mail_logic::fetch::fresh::{Freshness, Pace, of_link};
    }
    pub mod report {
        pub use mail_logic::remedy::Offer;
    }
}
pub mod template {
    pub use crate::template::{Changed, Deleted, Picture};
}

pub mod transfer {
    pub use crate::client::files::{Seen, expand_here, look, suggested};
    pub use mail_logic::transfer::{IoCause, Refusal};
}
pub mod unsubscribe {
    pub use mail_logic::unsubscribe::{Found, Outcome};

    /// The HTTP client a one-click unsubscribe is made with: HTTPS only, and no redirect off it.
    pub fn client() -> Result<reqwest::Client, crate::client::CallError> {
        crate::runtime::unsubscribe::client()
            .map_err(|e| crate::client::CallError::new(crate::client::Fault::Other, e.to_string()))
    }
}
pub mod update {
    use std::time::Duration;

    /// The HTTP client a new mailo is looked for and downloaded with: the system's roots, a
    /// bound on connecting and on a stall, none on the whole, since a release is tens of
    /// megabytes. A redirect is followed to an `https` address only. GitHub's API turns away a
    /// request that names no agent.
    pub fn client() -> Result<reqwest::Client, crate::client::CallError> {
        mail_net::clients::build(
            mail_net::clients::account_builder(mail_net::clients::Redirects::HttpsUpTo(10))
                .connect_timeout(Duration::from_secs(15))
                .read_timeout(Duration::from_secs(60))
                .user_agent(concat!("mailo/", env!("CARGO_PKG_VERSION"))),
        )
        .map_err(|e| crate::client::CallError::new(crate::client::Fault::Other, e.to_string()))
    }
}
pub mod conversation {
    pub use crate::single::alone;
    pub use mail_logic::conversation::{
        Place, Say, Source, allowed_actions, default_places, find_place, folder_filter, folder_of,
        is_label_place, is_vips, kept_single, label_choices, meant_in, mute_for_all, mute_op,
        offers, op_for, organises, own_places, places_with, reply_target, saved_of, saved_place,
        says, says_for_all, seen_in, step, threading_of, turns_off, unread_filter,
    };
    pub use mail_logic::place_id::{OwnPlace, PlaceId};
}
pub mod wanted {
    pub use crate::runtime::wanted::{Claim, Wanted};
}
pub use mail_proto::Storage;
pub mod junk {
    pub use mail_logic::junk::{Filtering, Heed, Order, Policy, Treat};
}
pub use crate::runtime::Logged;
pub use mail_backends::graph::relay::RelayRefused;
pub use mail_store::account::Syncing;
pub mod erase {
    pub use mail_logic::erase::{Delete, Keep, Policy};
}
pub mod signature {
    pub use mail_logic::signature::{
        Picture, Placement, nodes_of, over_budget, pictures_of, purpose_of, recognise, swap,
    };
}
pub mod vip {
    pub use mail_logic::vip::{Mark, Vips, toggled};
    pub use mail_store::contact::Vip;
}
pub mod identity {
    pub use mail_domain::account::Typed;
}
