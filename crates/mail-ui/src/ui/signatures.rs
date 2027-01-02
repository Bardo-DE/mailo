//! Signatures: a pane of two levels, of the account Settings is on
//! ([`crate::settings::window::tiles`]). Its root is the signatures of each address the account sends
//! from, ending in New Signature (a group for each only when the account has more than one
//! address, aliases); a signature's row pushes its page. Which are shown is the window's
//! `Shell` (`signatures_pane`).
//!
//! A signature's page is its name, its words, written in the composer's own body (`compose::Body`
//! over a page of its own that is never a draft), and Delete Signature. Which one a new message and
//! a reply start with is chosen once for each address, under its signatures. Everything is kept as it is changed: a name as it is typed,
//! the words with every edit; a change the client would not take is
//! said under the words, and the next one tries again. Delete Signature says so in a toast whose
//! Undo puts the signature back. The composer reads the client when it opens a message, so the
//! next one is signed with what was kept here.

use crate::compose::composer::page::{Held, Keeps};
use crate::compose::composer::{ApartBody, Page};
use crate::settings::field::leave_field;
use crate::settings::window::tiles::OfAccount;
use dioxus::prelude::*;
use mail_core::client::Logged;
use mail_core::client::signature;
use mail_domain::AccountId;
use mail_domain::{Draft, Identity, IdentityId, IsDefault, Signature, SignatureId, SignatureUse};
use mail_logic::editor::{Doc, Node, ParaKind, Session};
use mail_ui_kit::data::AccountRow;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_kit::view::{Shell, SignaturesAt};
use mail_ui_model::copy;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::focus::request::use_focus_request;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The stack's element id: its back button is `signatures-pane-back-detail`.
const STACK: &str = "signatures-pane";

/// The element id of the row that pushes `signature`, where the keyboard goes back to.
pub(in crate::ui) fn row_id(signature: SignatureId) -> String {
    format!("signatures-pane-open-{signature}")
}

/// The element id of an identity's New Signature row.
fn new_row_id(identity: IdentityId) -> String {
    format!("signatures-pane-new-{identity}")
}

/// What an identity's group is headed: its name and address, or the address alone.
fn heading(identity: &Identity) -> String {
    match identity.from.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => format!("{name} <{}>", identity.from.email),
        _ => identity.from.email.to_string(),
    }
}

/// The signatures whose last change was refused, for the pages to say under their words. Kept
/// with the pane and keyed to the signature, not to the page that drew it: the store moving draws
/// a page again, and a refusal must outlast that, even when what moved it was the signature
/// going.
#[derive(Clone, Copy)]
struct Refusals(Signal<Vec<SignatureId>>);

impl Refusals {
    fn has(self, id: SignatureId) -> bool {
        self.0.read().contains(&id)
    }

    fn set(mut self, id: SignatureId, refused: bool) {
        let mut all = self.0.write();
        all.retain(|held| *held != id);
        if refused {
            all.push(id);
        }
    }
}

/// One signature's [`Refusals`] entry.
#[derive(Clone, Copy)]
struct Unkept {
    refusals: Refusals,
    id: SignatureId,
}

impl Unkept {
    fn get(self) -> bool {
        self.refusals.has(self.id)
    }

    fn set(self, refused: bool) {
        self.refusals.set(self.id, refused);
    }
}

/// Say whether `change`, which answers whether it was kept, was refused; it answers nothing when
/// a later change has taken its place. The task is the window's and not the page's, so a refusal
/// is said even when the page is drawn again, or the signature has gone, before it comes.
fn keep(unkept: Unkept, change: impl Future<Output = Option<bool>> + 'static) {
    dioxus::core::spawn_forever(async move {
        if let Some(kept) = change.await {
            unkept.set(!kept);
        }
    });
}

/// The signature New Signature just made, whose page puts the keyboard in its name once.
#[derive(Clone, Copy)]
struct Fresh(Signal<Option<SignatureId>>);

/// Push `at` over the page shown.
fn push(mut shell: Signal<Shell>, at: SignaturesAt) {
    let pushed = shell.peek().signatures_pane.pushed(at);
    shell.write().signatures_pane = pushed;
}

/// Back one page.
fn back(mut shell: Signal<Shell>) {
    let back = shell.peek().signatures_pane.popped();
    shell.write().signatures_pane = back;
}

/// The pane: the account's signatures at its root, a signature's page over them.
#[component]
pub(super) fn Signatures(shell: Signal<Shell>) -> Element {
    // The window's, as the tasks that write it are (see `keep`).
    use_context_provider(|| Refusals(Signal::new_in_scope(Vec::new(), ScopeId::ROOT)));
    use_context_provider(|| Fresh(Signal::new(None)));
    let path = shell.read().signatures_pane.clone();
    // The names of the signatures, read again with each change, for the titles of their pages.
    let names = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        async move {
            client
                .signing()
                .every()
                .await
                // Unreadable is no names: a page is then titled as the list is.
                .unwrap_or_default()
                .into_iter()
                .flat_map(|(_, signatures)| signatures)
                .map(|kept| (kept.id, kept.name))
                .collect::<std::collections::HashMap<_, _>>()
        }
    });
    let title = use_callback(move |at: SignaturesAt| match at {
        SignaturesAt::List => copy::titles::SIGNATURES.to_owned(),
        SignaturesAt::Signature(id) => names
            .read()
            .as_ref()
            .and_then(|names| names.get(&id).cloned())
            .unwrap_or_else(|| copy::titles::SIGNATURES.to_owned()),
    });
    let list =
        use_callback(move |row: AccountRow| rsx! { SignatureList { shell, account: row.id } });
    let page = use_callback(move |at: SignaturesAt| match at {
        SignaturesAt::List => rsx! { OfAccount { shell, draw: list } },
        SignaturesAt::Signature(id) => rsx! { SignaturePage { key: "{id}", shell, id } },
    });
    let opener = use_callback(|at: SignaturesAt| match at {
        SignaturesAt::List => None,
        SignaturesAt::Signature(id) => Some(row_id(id)),
    });
    rsx! {
        PaneStack::<SignaturesAt> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
    }
}

/// The first words of a signature, under its name in the list.
fn opening(signature: &Signature) -> Option<TextLine> {
    signature
        .text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(TextLine::from)
}

/// Which of `signatures` a message from `identity` starts with: one for new messages, one for
/// replies. Greyed while there is none to choose. `of` is the identity, named to a screen reader
/// where the account has another.
#[component]
fn Starts(signatures: Vec<Signature>, of: Option<String>) -> Element {
    let row = |purpose: SignatureUse, label: &'static str| {
        let chosen = signatures
            .iter()
            .find(|kept| kept.default_for(purpose) == IsDefault::Default)
            .map(|kept| kept.id);
        let items: Vec<MenuItem<Option<SignatureId>>> =
            std::iter::once(MenuItem::new(None, copy::fields::NO_SIGNATURE))
                .chain(
                    signatures
                        .iter()
                        .map(|kept| MenuItem::new(Some(kept.id), kept.name.clone())),
                )
                .collect();
        let spoken = of
            .as_ref()
            .map_or_else(|| label.to_owned(), |of| copy::aria::for_address(label, of));
        rsx! {
            FieldRow { label,
                PopUpButton::<Option<SignatureId>> {
                    items,
                    value: Some(chosen),
                    title: Some(label.to_owned()),
                    availability: mail_ui_kit::press::available(!signatures.is_empty()),
                    common: Common { aria_label: Some(spoken), ..Common::default() },
                    onpick: move |next: Option<SignatureId>| start_with(purpose, chosen, next),
                }
            }
        }
    };
    rsx! {
        {row(SignatureUse::NewMail, copy::fields::SIGN_NEW_MESSAGES)}
        {row(SignatureUse::Replies, copy::fields::SIGN_REPLIES)}
    }
}

/// Start messages for `purpose` with `next` and no longer with `chosen`. Choosing one takes the
/// place of the other, so only None has one to take away.
fn start_with(purpose: SignatureUse, chosen: Option<SignatureId>, next: Option<SignatureId>) {
    let Some((id, default)) = (match (chosen, next) {
        (_, Some(next)) => Some((next, IsDefault::Default)),
        (Some(chosen), None) => Some((chosen, IsDefault::Alternate)),
        (None, None) => None,
    }) else {
        return;
    };
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let kept = client
            .signing()
            .make_default(id, purpose, default)
            .await
            .or_log("the signature's default was not kept");
        if kept.is_none() {
            not_kept();
        }
    });
}

/// The root: the account's identities, each with its signatures and New Signature, in a group of
/// its own titled by the address only where there is more than one to tell apart.
#[component]
fn SignatureList(shell: Signal<Shell>, account: AccountId) -> Element {
    // Read again with each change: a signature made, renamed, made a default or deleted.
    let listed = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        // Unreadable is nothing to list; the next change read again.
        async move { client.signing().every().await.unwrap_or_default() }
    });
    let every: Vec<_> = listed
        .read()
        .iter()
        .flatten()
        .filter(|(identity, _)| identity.account == account)
        .cloned()
        .collect();
    let none = listed.read().is_some() && every.is_empty();
    let aliased = every.len() > 1;
    rsx! {
        Form {
            if none {
                FormSection {
                    FieldRow { label: copy::empty::ACCOUNT_SENDS_NONE }
                }
            }
            for (identity, signatures) in every {
                OfIdentity { key: "{identity.id}", shell, identity, signatures, aliased }
            }
        }
    }
}

/// One identity's signatures and New Signature, then which its messages start with; headed by the
/// address when the account has another (`aliased`).
#[component]
fn OfIdentity(
    shell: Signal<Shell>,
    identity: Identity,
    signatures: Vec<Signature>,
    aliased: bool,
) -> Element {
    let fresh = use_context::<Fresh>();
    rsx! {
        FormSection { title: aliased.then(|| heading(&identity)),
            KeyList {
                label: heading(&identity),
                items: rows(&identity, &signatures, shell, fresh),
                onpick: picked(&identity, &signatures, shell, fresh),
            }
        }
        FormSection { title: Some(copy::titles::SIGNATURE_USED.to_owned()),
            Starts { signatures, of: aliased.then(|| heading(&identity)) }
        }
    }
}

/// What Return on one of an identity's [`rows`] does: what a click on it does.
fn picked(
    identity: &Identity,
    signatures: &[Signature],
    shell: Signal<Shell>,
    fresh: Fresh,
) -> EventHandler<String> {
    let whose = identity.id;
    let ids: Vec<SignatureId> = signatures.iter().map(|kept| kept.id).collect();
    EventHandler::new(move |key: String| {
        if key == new_row_id(whose) {
            new_signature(whose, shell, fresh);
        } else if let Some(id) = ids.iter().find(|id| row_id(**id) == key) {
            push(shell, SignaturesAt::Signature(*id));
        }
    })
}

/// Say that a change here was not kept.
fn not_kept() {
    crate::settings::refused::say(
        copy::titles::NOT_SAVED,
        copy::errors::NOT_KEPT_HERE.to_owned(),
    );
}

/// Make a signature for `whose` and push its page.
fn new_signature(whose: IdentityId, shell: Signal<Shell>, fresh: Fresh) {
    spawn(async move {
        let client = mail_ui_kit::live::client();
        match client.signing().create(whose, "").await {
            Ok(made) => {
                let mut fresh = fresh.0;
                fresh.set(Some(made.id));
                push(shell, SignaturesAt::Signature(made.id));
            }
            Err(why) => {
                log::warn!("a signature could not be made: {why}");
                not_kept();
            }
        }
    });
}

/// An identity's rows: each signature, which pushes its page, then New Signature, which makes
/// one and pushes its page.
fn rows(
    identity: &Identity,
    signatures: &[Signature],
    shell: Signal<Shell>,
    fresh: Fresh,
) -> Vec<ListItem<String>> {
    let mut items: Vec<ListItem<String>> = signatures
        .iter()
        .map(|kept| {
            let id = kept.id;
            let name = kept.name.clone();
            ListItem::row(
                row_id(id),
                name.clone(),
                rsx! {
                    Row {
                        title: name.clone(),
                        detail: opening(kept),
                        accessory: Accessory::Chevron,
                        size: RowSize::Settings,
                        onclick: move |_| push(shell, SignaturesAt::Signature(id)),
                        common: Common {
                            id: Some(row_id(id)),
                            aria_label: Some(copy::aria::details_for(&name)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    let whose = identity.id;
    items.push(ListItem::row(
        new_row_id(whose),
        copy::controls::NEW_SIGNATURE.to_owned(),
        rsx! {
            Row {
                leading: mail_ui_kit::common::add_mark(),
                title: copy::controls::NEW_SIGNATURE,
                size: RowSize::Settings,
                onclick: move |_| new_signature(whose, shell, fresh),
                common: Common {
                    id: Some(new_row_id(whose)),
                    aria_label: Some(copy::aria::new_signature_for(&identity.from.email)),
                    ..Common::default()
                },
            }
        },
    ));
    items
}

/// The page the composer's body writes on: never a draft, never saved as one. Its document is
/// the signature's, and the rest is what a blank page from the identity would be.
fn editing(kept: &Signature, identity: &Identity) -> Page {
    let blank = Draft::blank(identity, jiff::Timestamp::now());
    let pictures = signature::pictures_of(kept);
    let parts: Vec<_> = pictures.iter().map(signature::Picture::part).collect();
    let mut page = Page::opened(&blank, Vec::new(), Vec::new(), &parts);
    page.keeps = Keeps::Signature;
    // Held so that a picture taken out and put back by Undo is still there to keep.
    page.held = pictures
        .into_iter()
        .map(|picture| Held {
            cid: picture.cid.clone(),
            mime: picture.mime,
            name: picture.name(),
            bytes: picture.bytes.into(),
        })
        .collect();
    let mut nodes = signature::nodes_of(kept);
    if !matches!(nodes.last(), Some(Node::Para { .. })) {
        nodes.push(Node::plain(ParaKind::Paragraph, ""));
    }
    page.session = Session::with(Doc { nodes });
    page
}

/// A signature's page: its name, its words, and Delete Signature.
#[component]
fn SignaturePage(shell: Signal<Shell>, id: SignatureId) -> Element {
    // Read again with each change, so the page says what was kept.
    let read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        async move {
            // A signature or identity that cannot be read is gone, as far as the page can say.
            let kept = client.stored().signature(id).await.ok()?;
            let identity = client
                .stored()
                .identity(kept.identity)
                .await
                .ok()
                .flatten()?;
            Some((kept, identity))
        }
    });
    // Nothing until the first read is in: neither the page nor its being gone.
    let Some(found) = read.read().clone() else {
        return rsx! {};
    };
    let Some((kept, identity)) = found else {
        // Deleted from elsewhere while the page was shown, or its identity with it. A change
        // refused on the way is still said: it was the person's, and it was lost.
        return if use_context::<Refusals>().has(id) {
            rsx! {
                Form {
                    FormSection {
                        footer: Some(copy::errors::NOT_KEPT_HERE.to_owned()),
                        FieldRow { label: copy::empty::SIGNATURE_GONE }
                    }
                }
            }
        } else {
            rsx! {}
        };
    };
    rsx! { SignatureEditor { shell, kept, identity } }
}

/// [`SignaturePage`] once its signature and identity are read.
#[component]
fn SignatureEditor(shell: Signal<Shell>, kept: Signature, identity: Identity) -> Element {
    let id = kept.id;
    let page = use_signal({
        let kept = kept.clone();
        move || editing(&kept, &identity)
    });
    // The name as typed: a blank one is kept as the unnamed signature, and is still blank here.
    let mut typed = use_signal(|| kept.name.clone());
    // One just made opens with its name selected, for the first key to replace.
    let fresh = use_context::<Fresh>();
    let request = use_focus_request().with_select_all();
    let name_focus = use_hook(|| {
        let mut fresh = fresh.0;
        if *fresh.peek() == Some(id) {
            fresh.set(None);
            FieldFocus::Controlled(request)
        } else {
            FieldFocus::Manual
        }
    });
    // Whether the last name or words the page tried to keep were refused: said under the words
    // until a later change is kept.
    let unkept = Unkept {
        refusals: use_context::<Refusals>(),
        id,
    };
    // The words, kept with every edit: `edits` moves with each, and only then. The writes take
    // turns, in the order of the edits, and one whose edit is no longer the latest leaves the
    // keeping to the latest: so the words kept are the last typed, however the writes are timed.
    let mut kept_at = use_signal(|| 0u64);
    let latest = use_hook(|| std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));
    let turns = use_hook(|| std::sync::Arc::new(tokio::sync::Mutex::new(())));
    use_effect(move || {
        let edits = page.read().edits;
        if edits == *kept_at.peek() {
            return;
        }
        kept_at.set(edits);
        latest.store(edits, std::sync::atomic::Ordering::SeqCst);
        let latest = std::sync::Arc::clone(&latest);
        let doc = page.peek().session.doc.clone();
        let pictures: Vec<_> = page
            .peek()
            .held
            .iter()
            .map(|held| signature::Picture::new(held.mime, held.bytes.to_vec()))
            .collect();
        let client = mail_ui_kit::live::client();
        let turns = std::sync::Arc::clone(&turns);
        keep(unkept, async move {
            let _turn = turns.lock().await;
            if latest.load(std::sync::atomic::Ordering::SeqCst) != edits {
                return None;
            }
            // Kept, or not: the words stay on the page either way, and the next edit tries again.
            let kept = client
                .signing()
                .write(id, &doc, &pictures)
                .await
                .or_log("the signature's words were not kept");
            Some(kept.is_some())
        });
    });
    let name = kept.name.clone();
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::SIGNATURE_NAME,
                        value: typed(),
                        placeholder: mail_domain::UNNAMED_SIGNATURE,
                        focus: name_focus,
                        onkey: leave_field,
                        oninput: move |now: String| {
                            typed.set(now.clone());
                            // As above: the name stays as typed, and the next key tries again.
                            let client = mail_ui_kit::live::client();
                            keep(unkept, async move {
                                let kept = client
                                    .signing()
                                    .rename(id, &now)
                                    .await
                                    .or_log("the signature's name was not kept");
                                Some(kept.is_some())
                            });
                        },
                    }
                }
            }
            FormSection {
                title: Some(copy::fields::SIGNATURE.to_owned()),
                footer: unkept.get().then(|| copy::errors::NOT_KEPT_HERE.to_owned()),
                div { class: crate::settings::css::sig_edit,
                    onkeydown: leave_field,
                    ApartBody { page, shell }
                }
            }
            div { class: crate::settings::css::acct_actions,
                Button {
                    label: copy::controls::DELETE_SIGNATURE,
                    destructive: true,
                    common: Common { aria_label: Some(copy::aria::delete_signature(&name)), ..Common::default() },
                    onclick: mail_ui_kit::press::on_primary(move || {
                        spawn(async move {
                            let client = mail_ui_kit::live::client();
                            let Some(had) = client
                                .signing()
                                .delete(id)
                                .await
                                .or_log("the signature was not deleted")
                            else {
                                unkept.set(true);
                                return;
                            };
                            let said = copy::toasts::signature_deleted(&had.name);
                            tell(said, Follow::Restore(Restore::Signature(had)));
                            back(shell);
                        });
                    }),
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "signatures_tests.rs"]
mod tests;
