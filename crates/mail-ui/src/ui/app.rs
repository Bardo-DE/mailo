use super::frame::{self, Frame};
use super::pane::ThreadList;
use super::sidebar::Places;
use super::style::STYLE;
use super::window_core::{use_window_core, use_window_desk};
use crate::compose::composer::{self, Desk, SendPill};
use crate::reader::reading::{ReaderIn, reading_column};
use crate::ui::ask::{self, Window};
use crate::ui::style::css;
use dioxus::prelude::*;
use keymap::StandardAction;
use mail_core::client::Logged;
use mail_domain::*;
use mail_ui_kit::actions::{self, Heard};
use mail_ui_kit::data::PAGE;
use mail_ui_kit::intent::{Intent, Scope, intent, on_thread};
use mail_ui_kit::list_query::{ListView, use_list};
use mail_ui_kit::live::use_live;
use mail_ui_kit::ops::{Writes, open_composer};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::side::use_side;
use mail_ui_kit::space::Handle;
use mail_ui_kit::spaces::{Showing, Switched, space_pressed, use_spaces};
use mail_ui_kit::style as shared;
use mail_ui_kit::view::Bar;
use mail_ui_kit::view::{
    PageMenu, Peek, Rows, Shell, Shortcut, Whole, nothing_to_show, places_with, unread_filter,
};
use mail_ui_model::ask::{Ask, Open};
use mail_ui_model::copy;
use mail_ui_model::selection::Toward;
use ui_components::components::chrome::split_view::model::{
    PaneArrangement, PaneAt, PaneSize, PaneSpec, SplitPane,
};
use ui_components::components::chrome::split_view::view::SplitView;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;

/// Put the window in the Space [`ask::space_for`] chooses for a window started on `ask` (`mailo
/// open`, its conversation already in the shell), written so that is where the window is. Shown
/// without a switch: nothing was on screen to remember.
async fn arrive_at(handle: Handle, ask: &dyn Ask) {
    let client = mail_ui_kit::live::client();
    let account = ask.account(&client).await;
    let mut spaces = handle.spaces();
    let chosen = {
        let list = spaces.peek();
        ask::space_for(&list, account.as_ref()).filter(|id| *id != list.current().id)
    };
    if let Some(id) = chosen {
        spaces.write().select(id);
        frame::keep(&spaces.peek());
    }
}

/// The Spaces and Today the window opens on, read once ([`frame::load_boot`]) and shared with the
/// window that draws from them.
#[derive(Clone)]
struct Booted(std::rc::Rc<frame::Boot>);

impl PartialEq for Booted {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl std::ops::Deref for Booted {
    type Target = frame::Boot;

    fn deref(&self) -> &frame::Boot {
        &self.0
    }
}

/// The window: nothing until what it opens on is read, then [`Opened`].
#[component]
pub(super) fn App() -> Element {
    let boot = use_resource(|| async { Booted(std::rc::Rc::new(frame::load_boot().await)) });
    let ready = boot.read().clone();
    match ready {
        Some(boot) => rsx! { Opened { boot } },
        None => rsx! {},
    }
}

/// The window, over the Spaces and Today it opens on.
#[component]
fn Opened(boot: Booted) -> Element {
    // The fixtures draw this with no layout, so every row is mounted (the program windows them),
    // and read the window's contexts from here.
    #[cfg(test)]
    {
        crate::list::pane::mount_every_row();
        crate::ui::fixtures::opened_here(dioxus::core::current_scope_id());
    }
    // The places, labels and badges are values the client keeps read (`use_live`), never a read
    // on the thread that draws.
    // Opened on a conversation when the window was started to show one (`mailo open`), or on
    // the composer when it was started from a `mailto:` link.
    let mut shell = use_signal(|| {
        let mut shell = Shell {
            // The user's keys, read once. A window handed no directories reads no file.
            keymap: try_consume_context::<mail_ui_kit::appearance::WindowDirs>()
                .map(|dirs| mail_ui_kit::keymap::load(&dirs.config))
                .unwrap_or_default(),
            // The orders chosen for the places, where the window's root already read them; the
            // effect after `use_prefs` below reads them where it did not.
            sorts: mail_ui_model::settings::sorts_of(&mail_ui_kit::prefs::current().window),
            ..Shell::default()
        };
        // What the window was started to show (`mailo open`, a banner's click): its conversation
        // or inbox, shown here. Its Space is chosen with the Spaces, below, and what it does
        // once shown is done after the first draw.
        if let Some(open) = try_consume_context::<Open>() {
            ask::show(&*open.ask, &mut shell);
        }
        shell
    });
    // The window's keymap, with mailo's actions in it.
    let core = use_window_core();
    let keys = core.keys;
    // The conversations opened in windows of their own, to raise one asked for again.
    super::window::use_opened();
    super::settings::use_settings_opened(super::settings::settings_window);
    // the UI kit's Spaces: the list, switching, the look and the menu. Where a Space was left is the
    // shell's place and open thread; arriving shows where the Space was left.
    // How many pages of the list have been asked for. Reset whenever the list itself changes,
    // because "page 3" of the Inbox means nothing once the user is looking at Archive.
    let mut pages = use_signal(|| 1u32);
    let handle = {
        let first = boot.spaces.clone();
        use_spaces(
            move || first,
            |spaces: &mail_ui_kit::space::Spaces| frame::keep(spaces),
            move || super::switch::recall_of(&shell.peek()),
            move |arrived: Switched<mail_ui_kit::space::Recall>| {
                super::switch::restore(&mut shell.write(), &arrived.restore);
                pages.set(1);
            },
        )
    };
    // For what switches Space from elsewhere: ⌘K's Spaces.
    use_context_provider(|| handle);
    // This window's part in ending the program, and the question about mail still to send.
    let guard = crate::settings::unsaved::Guard::use_new();
    use_context_provider(|| guard);
    let waiting = mail_ui_kit::ending::use_ending(mail_ui_kit::ending::Rank::Main, move |then| {
        guard.may_close(move || then())
    });
    // What a running window is asked from outside: a notification's click, `mailo open`. A
    // conversation opens here, where the person reads, in a Space that shows its account, and
    // the window is raised with the click's token.
    crate::ui::handoff::use_handoff(shell, handle);
    // A window started on an ask does what it asks once it is shown: a banner's Archive archives
    // the conversation as the window's own Archive does (the toast with Undo, a failure said in
    // it), a Reply opens the composer, a `mailto:` link saves its draft and opens it.
    // It runs as an effect, after the first draw: the toast host is mounted with the list, and a
    // toast said before it is would only be kept as words, never shown.
    let mut launched = use_hook(|| CopyValue::new(try_consume_context::<Open>()));
    use_effect(move || {
        let asked = launched.write().take();
        if let Some(open) = asked {
            spawn(async move {
                arrive_at(handle, &*open.ask).await;
                ask::run(
                    &*open.ask,
                    Window {
                        shell,
                        spaces: handle,
                    },
                )
                .await;
            });
        }
    });
    let spaces = handle.spaces();
    let mut today_list = use_signal(|| boot.today.clone());
    // ⌘K's Recent reads it: what was opened and put aside in each Space.
    use_context_provider(|| today_list);
    let dirs = boot.dirs.clone();
    // A Space deleted in another window (Settings › Spaces) takes its Today with it here, as one
    // deleted from the Space's menu does.
    let mut known = use_hook(|| CopyValue::new(space_ids(&spaces.peek())));
    use_effect({
        let dirs = dirs.clone();
        move || {
            let now = space_ids(&spaces.read());
            let gone: Vec<mail_ui_kit::space::SpaceId> = known
                .peek()
                .iter()
                .filter(|id| !now.contains(id))
                .copied()
                .collect();
            known.set(now);
            if gone.is_empty() {
                return;
            }
            for id in gone {
                today_list.write().drop_space(id);
            }
            if let Some(dirs) = &dirs {
                mail_ui_kit::today::save(&dirs.state, &today_list.peek())
                    .or_log("saving the today list");
            }
        }
    });
    // The files this window saves, behind the sidebar's Downloads button.
    mail_ui_kit::downloads::use_provide_shelf(dirs.as_ref());
    let side = use_side(false);
    let prefs = mail_ui_kit::prefs::use_prefs(dirs.as_ref());
    // The places' orders follow `settings.toml`, so one chosen in another window sorts this one.
    use_effect(move || {
        let sorts = mail_ui_model::settings::sorts_of(&prefs.read().window);
        if shell.peek().sorts != sorts {
            shell.write().sorts = sorts;
        }
    });
    // Another window (Settings) may have written a key binding or the Spaces: the desk's hook
    // reads them again. `settings.toml` needs nothing here: the window's root watches it.
    let desk = use_window_desk(core, shell, spaces, Some(handle), today_list, dirs.clone());
    // Where only one of the two is shown, what a search found is what was asked for: the reader
    // makes way for it, whichever part of the window searched. Not while the ⌘K panel is open,
    // which searches as it is typed in, and not for a conversation opened from it.
    let mut searched = use_hook(|| CopyValue::new(Searched::of(&shell.peek())));
    use_effect(move || {
        let now = {
            let read = shell.read();
            if read.bar != Bar::Closed {
                return;
            }
            Searched::of(&read)
        };
        let before = searched.replace(now.clone());
        if side.arrangement() == PaneArrangement::Single && now.found_behind(&before) {
            back_to_list(desk, shell);
        }
    });
    let mut seen_open = use_signal(|| None::<mail_domain::ThreadId>);
    // Every account with its folders and labels, and the saved views, kept read by the client:
    // the places are made of them.
    let every = use_live(|| mail_core::client::query::Accounts);
    // Every reading of them, not only one that differs: the window takes a deleted view out of the
    // sidebar itself, and an Undo in the store before the next reading leaves that one as the last.
    let views = mail_ui_kit::live::use_live_as_read(|| mail_core::client::query::Views);
    // The VIPs, whom the VIPs place lists and its badge counts.
    let vips_live = use_live(|| mail_core::client::query::VipList);
    let vip_list = use_memo(move || {
        vips_live
            .read()
            .value()
            .map(|vips| vips.as_ref().clone())
            .unwrap_or_default()
    });
    // The labels, folders and saved views the places are made of, as they stand. Equal values
    // are not news, so a reading that changed nothing redraws nothing.
    let known = use_memo(move || {
        every
            .read()
            .value()
            .map(|accounts| super::sidebar::known_labels(accounts))
            .unwrap_or_default()
    });
    let folder_refs = use_memo(move || {
        every
            .read()
            .value()
            .map(|accounts| super::sidebar::folder_places(accounts))
            .unwrap_or_default()
    });
    let saved_views = use_memo(move || {
        views
            .read()
            .1
            .value()
            .map(|views| views.as_ref().clone())
            .unwrap_or_default()
    });
    // The first frame has the places when the client already has the accounts read (the
    // program reads them before the window opens): a chip's name is a lookup, and a lookup
    // against an empty list draws an empty chip.
    use_hook(|| {
        if let Some(accounts) = every.peek().value() {
            super::sidebar::learn(shell, accounts, &vip_list.peek());
            let mut write = shell.write();
            write.places = places_with(
                &known.peek(),
                &folder_refs.peek(),
                &saved_views.peek(),
                &vip_list.peek(),
            );
        }
    });

    // The window follows the store's moves from its first frame: a client that reads on the thread
    // that draws (a test's window) acts on its commits from then on.
    use_hook(mail_ui_kit::live::moved_peek);

    // Mail that only arrives when you press a button is mail you miss: every account's link, the
    // timers that poll them and the loop that runs their passes (`fetching`).
    mail_ui_kit::fetching::use_fetching();
    // Whom to ask to sign in again, once the links have all said how they stand.
    super::reauth::use_reauth();
    // The unread count on the dock or the Dash, when the window was launched with one.
    super::launcher_count::use_launcher_count();
    // Trash and Spam erased after the time Settings gives them, and Delete's under "deletes now".
    super::erase::use_eraser(shell);
    // A newer mailo, looked for and downloaded in the background, ready for the next restart.
    super::update::use_updates();

    // The accounts the list is showing. A memo of its own, so only a change of Space reaches the
    // counts, never a keystroke.
    let badge_scope = use_memo(move || shell.read().listed_scope());
    // What each place's badge counts, in the order of the places drawn. A memo, so a keystroke
    // (a shell change that leaves the places as they are) asks nothing again.
    let badge_filters = use_memo(move || {
        let scope = badge_scope();
        shell
            .read()
            .places
            .iter()
            .map(|place| unread_filter(&place.source).map(|filter| (scope.clone(), filter)))
            .collect::<Vec<Option<mail_core::client::query::Counting>>>()
    });
    // The counts, kept by the client and read again as mail arrives or changes, off the thread
    // that draws.
    let counted = use_live(move || {
        mail_core::client::query::Counts(badge_filters().into_iter().flatten().collect())
    });
    // Each place's badge: the count of its own filter, found by the filter, so an answer read
    // for another list of places never puts a count on the wrong row. None until counted, and
    // none for nothing unread.
    let badges = use_memo(move || {
        let counted = counted.read();
        let counted = counted.value();
        badge_filters()
            .iter()
            .map(|filter| {
                let filter = filter.as_ref()?;
                mail_core::client::query::Counts::of(counted?, filter).filter(|n| *n > 0)
            })
            .collect::<Vec<Option<u64>>>()
    });

    // The label names the search box can resolve, as the client reads them: a sync that ingests
    // a new Gmail label makes `label:` find it without a restart. Written back only when it has
    // actually changed, so an unrelated reading does not invalidate the list below.
    use_effect(move || {
        // Not before both are read: the places of an account list not read yet are not "no
        // labels", and the chosen place must not be lost to them.
        if every.read().value().is_none() || views.read().1.value().is_none() {
            return;
        }
        let known = known();
        let folders = folder_refs();
        let views = saved_views();
        // And the VIPs: one marked in the reader, a row's menu or Settings is listed at once.
        let vips = vip_list();
        if let Some(accounts) = every.read().value() {
            super::sidebar::learn(shell, accounts, &vips);
        }
        let next = places_with(&known, &folders, &views, &vips);
        if shell.peek().places != next {
            // The same place stays chosen when one is added before it: a new label moves every
            // folder down by one, and the list must not jump to the folder above.
            shell.write().replace_places(next);
        }
    });

    // The accounts the From row can send from: an account added in a terminal reaches the open
    // window without a restart.
    use_effect(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        spawn(async move {
            let sending = client.compose().sending_accounts().await;
            if shell.peek().accounts != sending {
                shell.write().accounts = sending;
            }
        });
    });

    // The Space's account list, whenever the Spaces change: the Space's menu (Accounts) edits
    // it. Read through `peek`, so a shell change (a tile pressed) does not run this. Another
    // Space, or a pressed tile whose account left the Space, goes back to every account.
    let mut on_space = use_hook(|| CopyValue::new(None::<mail_ui_kit::space::SpaceId>));
    use_effect(move || {
        let (id, scope) = {
            let all = spaces.read();
            (all.current().id, all.current().payload.scope())
        };
        let moved = on_space.replace(Some(id)).is_some_and(|was| was != id);
        if moved || *shell.peek().shown.space() != scope {
            shell.write().show_space(scope, moved);
        }
    });

    // How the list is drawn is kept (`window.snippets`, `window.label_chips`,
    // `window.group_by_date`): the list's ⋯ menu writes it, and Settings or another window may.
    // Memoised, so a change to any other setting does not run the effect.
    let drawn = use_memo(move || {
        let window = prefs.read().window.clone();
        (window.snippets, window.label_chips, window.group_by_date)
    });
    use_effect(move || {
        let (snippets, label_chips, group) = drawn();
        if shell.peek().snippets != snippets
            || shell.peek().label_chips != label_chips
            || shell.peek().group != group
        {
            let mut write = shell.write();
            write.snippets = snippets;
            write.label_chips = label_chips;
            write.group = group;
        }
    });

    // The places kept a message to a row (`window.single_messages`): the list's ⋯ writes them,
    // and another window may.
    use_effect(move || {
        let single = prefs.read().window.single_messages.clone();
        if shell.peek().single != single {
            shell.write().single = single;
        }
    });

    // An account removed, here or from a terminal, leaves every Space. One added stays where it
    // was put, which may be no Space. Not while a part of the Space's menu is open: its close
    // writes the Spaces. Run again when the part closes, which also takes the account out of the
    // Space it kept.
    // The ids as the client has read them; none while that read has not happened or failed,
    // which must not look like every account gone. Equal ids are not news.
    let account_ids = use_memo(move || {
        every.read().value().map(|accounts| {
            accounts
                .iter()
                .map(|account| account.id.clone())
                .collect::<Vec<_>>()
        })
    });
    use_effect(move || {
        let known = account_ids();
        if handle.editing().is_some() {
            return;
        }
        let Some(known) = known else {
            return;
        };
        let mut next = spaces.peek().clone();
        if mail_ui_kit::space::forget_unknown(&mut next, &known)
            == mail_ui_kit::space::Forgot::Changed
        {
            frame::keep(&next);
            let scope = next.current().payload.scope();
            let mut spaces = spaces;
            spaces.set(next);
            shell.write().show_space(scope, false);
        }
    });

    // Opening a thread is a shortcut in Today and a line in History. Closing one is not a write
    // to the mail.
    let today_dirs = dirs.clone();
    use_effect(move || {
        let open = shell.read().opened();
        if open == seen_open() {
            return;
        }
        seen_open.set(open);
        let Some(id) = open else {
            return;
        };
        let space = spaces.peek().current().id;
        let now = jiff::Timestamp::now();
        // Off the frame: the store's writer may be held by a sync.
        let client = mail_ui_kit::live::client();
        spawn(async move {
            client.history().record(id, now).await;
        });
        today_list
            .write()
            .opened(space, id, mail_ui_kit::today::at(now));
        if let Some(dirs) = today_dirs.clone() {
            mail_ui_kit::today::save(&dirs.state, &today_list.read())
                .or_log("saving the today list");
        }
    });

    // The list, by the same rule as the badges: computed here the first time, off the thread
    // afterwards, and for a search only once the box is still (`list_query`).
    let ListView {
        threads,
        messages,
        above,
        opened,
        read,
        top,
        marking,
        current,
        paging,
        asked,
        failed,
    } = use_list(shell, pages);
    // The order the list last stood in with the open row in it, conversations and messages:
    // once that row has left, `j` and `k` go on from where it was.
    let mut stood = use_hook(|| CopyValue::new((Vec::<ThreadId>::new(), Vec::<MessageId>::new())));
    // Said to the shell, so a key that moves knows whether to open what it reaches.
    use_effect(move || {
        let one = side.arrangement() == PaneArrangement::Single;
        if shell.peek().one_pane != one {
            shell.write().one_pane = one;
        }
    });
    let at = use_memo(move || {
        let on = shell.read().on_row();
        (on.map(On::thread), on.and_then(On::message))
    });
    use_effect(move || {
        let (Some(open), focus) = at() else {
            return;
        };
        let ids: Vec<ThreadId> = threads.read().iter().map(|row| row.id).collect();
        let singles = messages();
        let listed = match focus {
            Some(message) if !singles.is_empty() => singles.contains(&message),
            _ => ids.contains(&open),
        };
        if listed {
            stood.set((ids, singles));
        }
    });
    // Render what the person is about to open before they open it — the top of the list, and
    // the neighbours of the open conversation — so that opening it is a lookup.
    mail_ui_kit::cache::use_warming(shell, threads);

    // The drafts of the accounts listed, kept read, while Drafts or Scheduled is shown; nothing is read
    // for any other place.
    let held = mail_ui_kit::live::use_live(move || {
        let listing = shell.read().listing(PAGE);
        mail_core::client::query::DraftsOf(match listing.rows {
            Rows::Drafts | Rows::Scheduled => listing.scope,
            _ => mail_ui_kit::space::Scope::Accounts(Vec::new()),
        })
    });
    let drafts = use_memo(move || {
        let found = held
            .read()
            .value()
            .map(|drafts| drafts.to_vec())
            .unwrap_or_default();
        match shell.read().listing(PAGE).rows {
            Rows::Drafts => found,
            Rows::Scheduled => crate::compose::composer::scheduled_in(found),
            _ => Vec::new(),
        }
    });

    // One more row than asked for means there is another page. Asking the client for the count
    // would be a second query answering a question this one already answers.
    // Deliberately a growing limit rather than `Page::next`, which the client also returns. A
    // cursor is the usual answer for an accumulating list — but accumulating means holding
    // pages in a signal and rebuilding them after every archive, star and ingest, and a mixture
    // of pages fetched at different moments is exactly the inconsistency keyset pagination
    // exists to avoid. One query for the whole visible list is always self-consistent, costs a
    // few thousand indexed rows at the sizes this client is
    // for, and needs no invalidation logic at all. Revisit when a mailbox is large enough to
    // measure, at which point the cursor is already there.
    // Of the rows read, not those drawn: a row an archive under way has taken out is still one
    // the list was asked for.
    let more = use_memo(move || read() as u32 >= PAGE * pages());

    // Why the pane is empty, when it is. Counted rather than assumed: the shell cannot add an
    // account, so the first run needs to name the command that can.
    let nothing = use_memo(move || {
        // Before the client has read the accounts there is no telling there are none, so the
        // pane does not say "No account" for the moment the first read takes.
        let count = every.read().value().map_or(1, |accounts| accounts.len());
        let shell = shell.read();
        nothing_to_show(count, &shell.search, &shell.known())
    });

    // The keyboard.
    //
    // A keydown targets the focused element and bubbles *up*, `body` is that element until
    // something focusable is clicked, and `body` is the app div's parent — so a handler on the
    // div is simply never reached. `tabindex` alone does not fix it and `autofocus` does not
    // either: that attribute is for form controls and WebKit ignores it on a div. Both compiled,
    // rendered, and did nothing, which nothing in this repository could have told me.
    //
    // So the div is focused from JavaScript, and refocused whenever focus falls back to `body` —
    // which is what happens after a click on anything that is not itself focusable. Written as a
    // fire-and-forget script rather than a task with a channel because a future spawned from a
    // component body is never polled here: `use_hook`'s closure runs, `spawn` inside it does not,
    // and `use_future` does not run at all. Spawning works from an event handler, which is where
    // the Sync button does it.
    let on_key = move |event: Event<KeyboardData>| {
        // A key pressed while an input method composes is the input method's.
        if event.is_composing() {
            return;
        }
        // `Key`'s Display is the DOM key name: "e", "ArrowDown", "Escape".
        let key = event.key().to_string();
        // A Select All still waiting for its whole list is dropped by the next key: what the
        // person does after it is about what they see, not what they will.
        if !matches!(key.as_str(), "Shift" | "Control" | "Alt" | "Meta" | "Super") {
            drop_wanted(shell);
        }
        // What the conversation put up owns it: Peek's arrows, Esc for the rest, and nothing
        // reaches the mail behind it.
        if crate::reader::sheets::sheet_key(shell, keys, &event) {
            return;
        }
        // The Import and Export sheets likewise: their fields take letters, Esc closes them.
        if shell.read().files.is_some() {
            if key == "Escape" {
                mail_ui_kit::files::close(shell);
            }
            return;
        }
        // The sign-in question: Esc is Later, and no other key does what it would to the rows
        // behind it.
        if let Some(reauth) = try_consume_context::<super::reauth::Reauth>()
            && reauth.asking()
        {
            if key == "Escape" {
                reauth.later();
            }
            return;
        }
        // The view editor likewise: its fields take letters, Esc closes it.
        if shell.read().view_editor.is_some() {
            if key == "Escape" {
                super::views::close(shell);
            }
            return;
        }
        // Tidy Up likewise: Esc cancels it, and only its button archives.
        if shell.read().applying_rules.is_some() {
            if key == "Escape" {
                super::rules::apply::close(shell);
            }
            return;
        }
        if shell.read().tidying.is_some() {
            if key == "Escape" {
                super::tidy::close(shell);
            }
            return;
        }
        // A template's sheet likewise: its fields and its words take the keys.
        if shell.read().editing_template.is_some() {
            if key == "Escape" {
                super::template_editor::close(shell);
            }
            return;
        }
        // The shortcuts sheet and Report a Problem likewise: the sheet's field takes letters.
        if shell.read().help.is_some() {
            if key == "Escape" {
                super::help::close(shell);
            }
            return;
        }
        // A Space's menu, or the part it opened, owns the keyboard while it shows: the name
        // field takes letters, the colour field's handles the arrows, and the UI kit's layer stack
        // closes it on Escape. A part that holds no focus (the Delete question) never sees the
        // key, so an Escape that reaches the window closes it here.
        if let Some(open) = handle.open() {
            if key == "Escape" && open.showing != Showing::Menu {
                handle.close_menu();
            }
            return;
        }
        // Escape clears the marks of a find before it closes anything behind them (the card's
        // field leaves itself, and keeps the key).
        if key == "Escape" && shell.peek().marks_showing() {
            shell.write().clear_find();
            return;
        }
        // A letter is a shortcut while reading and a letter while writing. The composer counts
        // wholesale: its fields are many and focus can sit between them. The command panel's
        // field is in the UI kit's overlay, and its keys never come here.
        let typing_now = shell.read().composing.is_some();
        // What the press asks, from keymap's keymap with the user's keys over it: a standard
        // action (⌘F, ⌘P, ⌘Z), one of mailo's chords (⌘K, ⌘1), or a mail key (j, e, #).
        let heard = actions::heard(keys, &event, typing_now);
        let scope = if typing_now {
            Scope::Typing
        } else {
            Scope::List
        };
        let intent = intent(heard, scope);
        if mail_ui_kit::motion::key(
            &key,
            heard == Some(Heard::Standard(StandardAction::Undo)),
            typing_now,
            shell,
        ) {
            return;
        }
        // ⌘1 to ⌘9 are Space n.
        if let Some(number) = space_pressed(keys.platform(), &event.key(), event.modifiers()) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a number past the last Space switches nowhere"
            )]
            let _ = handle.switch_index(usize::from(number.get()) - 1);
            return;
        }
        match intent {
            Some(Intent::ToggleSidebar) => {
                side.toggle();
                return;
            }
            Some(Intent::Print) => {
                // The open conversation, as one flow. Nothing open: nothing printed, nothing said.
                let open = shell.read().opened();
                if let Some(job) = crate::reader::print::job_for(open) {
                    crate::reader::print::print(job);
                }
                return;
            }
            Some(Intent::Search) => {
                super::command::summon(shell);
                return;
            }
            Some(Intent::Find) => {
                // With no conversation open there is nothing to find in: it is the search.
                if !mail_ui_kit::summon::summon_message(shell) {
                    super::command::summon(shell);
                }
                return;
            }
            Some(Intent::FindStep(step)) => {
                shell.write().step_find(step);
                return;
            }
            Some(Intent::Settings) => {
                mail_ui_kit::settings_at::open();
                return;
            }
            Some(Intent::Zoom(step)) => {
                crate::reader::reading::zoom(step);
                return;
            }
            Some(Intent::Raw(raw)) => {
                let open = shell.read().opened();
                if let Some(open) = open {
                    crate::reader::reading::ask_raw(shell, open, raw);
                }
                return;
            }
            _ => {}
        }
        // A menu is showing its own cursor. Shortcuts would archive a thread the user is
        // trying to filter for, and the menu's own handler already took the arrows.
        let menu_open = {
            let current = shell.read();
            current.page_menu != PageMenu::Closed || current.further.is_some()
        };
        if menu_open {
            if key == "Escape" {
                let mut write = shell.write();
                write.page_menu = PageMenu::Closed;
                write.further = None;
            }
            return;
        }
        // Filtering the list is the list's, so a menu that is open takes the key first.
        if intent == Some(Intent::FilterUnread) {
            crate::list::filter::toggle(shell, pages, mail_ui_kit::quick::Toggle::Unread);
            return;
        }
        // Return opens the row the keys moved to, wherever in the window the keyboard is: a field
        // or a button that takes Return has had it already.
        if key == "Enter"
            && event.modifiers().is_empty()
            && !typing_now
            && shell.peek().opened().is_none()
            && shell.peek().rested.is_some()
        {
            shell.write().reopen();
            return;
        }
        let listed = || -> Vec<ThreadId> { threads().iter().map(|t| t.id).collect() };
        // ⌘A picks every listed conversation. In a field it is the field's select-all.
        if intent == Some(Intent::SelectAll) {
            let read = crate::list::pane::Read {
                more,
                paging,
                current,
                threads,
                messages,
            };
            crate::list::pane::on_whole_list(shell, pages, read, Whole::SelectAll);
            return;
        }
        // Esc lets go of a selection before it closes anything behind it.
        if key == "Escape" && !typing_now && shell.read().picked.any(&listed()) {
            shell.write().unpick(&listed());
            return;
        }
        // Esc closes a centre or full peek and revokes image consent. Side peek still falls
        // through to Shortcut::Back, and a composer still takes Esc.
        if key == "Escape" {
            let floating = {
                let current = shell.read();
                current.composing.is_none() && current.opened().is_some() && current.peek.floats()
            };
            if floating {
                shell.write().close();
                return;
            }
        }
        // Shift+Enter opens the open conversation in a window of its own (a focused row's own
        // handler takes it first, for that row).
        if intent == Some(Intent::OpenInWindow) {
            let open = shell.read().opened();
            if let Some(open) = open {
                mail_ui_kit::window::open_in_window(
                    open,
                    mail_ui_kit::bin::filed_shown(&shell.peek()),
                );
            }
            return;
        }
        // ⌘N writes a message wherever the caret is, Move to Trash trashes while reading. No bare letter is
        // a shortcut with ⌘ held: ⌘C is copy, and ⌘A was select-all above. Esc still closes.
        let Some(Intent::Mail(action)) = intent else {
            return;
        };
        let client = mail_ui_kit::live::client();
        let open = shell.read().opened();
        // What the keys that move go from: the open row, else the one gone back from.
        let on = shell.read().on_row();
        // A list with the focus that moves by these keys itself has moved already.
        if matches!(
            action,
            Shortcut::Next | Shortcut::Previous | Shortcut::ExtendNext | Shortcut::ExtendPrevious
        ) {
            if !event.default_action_enabled() {
                return;
            }
            // Nor does the key scroll what holds the focus as well.
            event.prevent_default();
            // The list takes the keyboard, as it does from a click on a row: it names the row the
            // keys rest on, which is what a screen reader follows. Not where the conversation
            // opened stands in the list's place.
            if side.arrangement() != PaneArrangement::Single {
                focus_list();
            }
        }
        match action {
            Shortcut::Next | Shortcut::Previous => {
                let forward = action == Shortcut::Next;
                // In a list of drafts the keys move the cursor among them; Return opens one.
                let listed_drafts: Vec<mail_domain::DraftId> =
                    drafts().iter().map(|draft| draft.id).collect();
                if !listed_drafts.is_empty() {
                    let here = shell.read().draft_cursor.and_then(|resting| {
                        listed_drafts.iter().position(|draft| *draft == resting)
                    });
                    let next = match here {
                        Some(at) if forward => (at + 1).min(listed_drafts.len() - 1),
                        Some(at) => at.saturating_sub(1),
                        None => 0,
                    };
                    shell.write().draft_cursor = listed_drafts.get(next).copied();
                    return;
                }
                let singles = messages();
                let rows = threads();
                if !singles.is_empty() && singles.len() == rows.len() {
                    // A message to a row: the cursor moves by message, and opens each alone.
                    let here = on.and_then(On::message);
                    if let Some(next) = neighbour(here, &singles, &stood.peek().1, forward)
                        && let Some(at) = singles.iter().position(|m| *m == next)
                    {
                        if shell.peek().walks() {
                            shell.write().rest_on(On::Message(rows[at].id, next));
                        } else {
                            shell.write().open_message(rows[at].id, next, at);
                        }
                    }
                } else {
                    let ids: Vec<ThreadId> = rows.iter().map(|t| t.id).collect();
                    let here = on.map(On::thread);
                    if let Some(id) = neighbour(here, &ids, &stood.peek().0, forward) {
                        if shell.peek().walks() {
                            shell.write().rest_on(On::Conversation(id));
                        } else {
                            shell.write().open(id);
                        }
                    }
                }
            }
            Shortcut::ExtendNext | Shortcut::ExtendPrevious => {
                let toward = if action == Shortcut::ExtendNext {
                    Toward::Next
                } else {
                    Toward::Previous
                };
                let singles = messages();
                if singles.is_empty() || singles.len() != threads().len() {
                    shell.write().extend(toward, &listed());
                } else {
                    // A message to a row: the range moves by row, as a conversation can have several.
                    shell.write().extend_rows(toward, &listed());
                }
            }
            Shortcut::Back => {
                if shell.read().composing.is_some() {
                    // Parked, not closed: saved, and waiting in Today.
                    composer::park_current(desk, shell);
                } else if open.is_some() {
                    if side.arrangement() == PaneArrangement::Single {
                        back_to_list(desk, shell);
                    } else {
                        shell.write().close();
                    }
                } else if matches!(
                    super::command::affordance(&shell.read().search, &shell.read().bar),
                    super::command::Affordance::Searching(_)
                ) {
                    // With nothing open, Esc lets go of the search narrowing the list, as the
                    // × at the end of its header does.
                    super::command::clear(shell, pages);
                }
            }
            Shortcut::TogglePin | Shortcut::Reply | Shortcut::ReplyAll | Shortcut::Forward => {
                // The row the keys moved to is the one acted on, open or not, while it is listed.
                let shown = mail_ui_kit::motion::drawn_messages();
                let on = shell.peek().row_acted_on(&listed(), &shown);
                if let Some(on) = on {
                    on_thread(&client, shell, on, action);
                }
            }
            Shortcut::ToggleMute => {
                let shown = threads();
                let client = client.clone();
                spawn(async move {
                    mail_ui_kit::picks::mute_picked(&client, shell, &shown).await;
                });
            }
            Shortcut::Compose => {
                // The only shortcut that does not consult the conversation under the cursor, and
                // so the only one that does anything in an empty mailbox.
                // Cloned out and the guard dropped before anything writes back. The same
                // hazard the composer's handlers document, caught here by the borrow checker
                // rather than at runtime.
                let client = client.clone();
                spawn(async move {
                    open_composer(&client, shell, Writes::New).await;
                });
            }
            Shortcut::Help => super::help::open_shortcuts(shell),
            _ => {
                // The picked conversations, or with none picked the open one. Resolved against
                // their own summaries, so the keyboard reaches exactly what their rows offer and
                // nothing else, and all of it is one gesture with one undo.
                let shown = threads();
                let client = client.clone();
                spawn(async move {
                    mail_ui_kit::picks::act_on_picked(&client, shell, action, &shown).await;
                });
            }
        }
    };

    // Follow-up reminders: swept at launch, when the next comes due, and whenever the store moves,
    // so a conversation nobody answered comes back to the top of the inbox
    // (`mail_logic::follow_up`).
    super::follow_up::use_reminders();
    super::follow_up::use_unsent_notices();
    super::follow_up::use_snooze_wake();
    // The copies Open wrote, removed once their message is deleted when the setting says so.
    mail_ui_kit::downloads::unedited::use_remove_unedited();

    let peek = shell.read().peek;
    let mut frame_class = shared::app.to_owned();
    if !side.in_column() {
        frame_class = format!("{frame_class} {}", crate::compose::css::no_side);
    }
    if desk.outbox.read().is_some() {
        frame_class = format!("{frame_class} {}", crate::compose::css::sending);
    }
    if shell.read().composing.is_some() {
        frame_class = format!("{frame_class} {}", crate::compose::css::writing);
    }
    // The open thread or the composer: a column of the card, or, floating, the UI kit's `Peek` over it.
    let reading = rsx! {
        {reading_column(shell.read().opened(), shell, ReaderIn::Pane, composer::beside(shell))}
    };
    let floating = shell.read().opened().is_some() || shell.read().composing.is_some();
    let pinned = side.in_column();
    // Too narrow for both, the card shows the list or the reader, one at a time.
    let single = side.arrangement() == PaneArrangement::Single;
    let only = single.then_some(if floating {
        PaneAt::Rest
    } else {
        PaneAt::Pane(0)
    });
    // The card: the list in a pane of its own (resizable, with a hairline between it and the
    // reader), then the reader, which takes what is left.
    let card = rsx! {
        div { class: css::card,
            SplitView {
                label: "List and reader",
                divider_label: copy::aria::RESIZE_LIST,
                only,
                least_rest: if single { Px(0.0) } else { READER_LEAST },
                panes: vec![SplitPane::new(LIST, rsx! {
                    ThreadList {
                        shell, pages, threads, messages, above, opened, drafts, nothing, more,
                        marking, top, paging, current, side, question: asked, failed,
                    }
                })],
                section { class: crate::reader::css::reader,
                    if single && floating {
                        div { class: css::back_bar,
                            Button {
                                bezel: Bezel::Toolbar,
                                image: ImagePosition::Leading,
                                label: copy::controls::BACK,
                                icon: Some(IconSource::Glyph(Icon::ChevronLeft)),
                                onclick: on_primary(move || back_to_list(desk, shell)),
                            }
                        }
                    }
                    match (peek, floating) {
                        (Peek::Float(mode), true) => rsx! {
                            ui_components::components::app::peek::Peek {
                                mode,
                                label: "Reader",
                                onclose: move |()| shell.write().close(),
                                {reading}
                            }
                        },
                        _ => reading,
                    }
                    mail_ui_kit::hover::LinkPill {}
                }
            }
            SendPill { shell }
        }
    };
    rsx! {
        Frame { spaces,
        AppStyle { css: *STYLE }
        div { class: frame_class,
            style: "--side-w: {SIDEBAR_WIDTH}px",
            // Focusable, so its keys are heard, and no stop of Tab's.
            tabindex: "-1",
            onmounted: mail_ui_kit::host::Host::app_mounted,
            onkeydown: on_key,
            onpointerdown: move |_| drop_wanted(shell),
            onpointermove: move |event| {
                let at = event.client_coordinates();
                let held = !event.held_buttons().is_empty();
                mail_ui_kit::motion::drag::moved(shell, (at.x, at.y), held);
            },
            onpointerup: move |_| {
                mail_ui_kit::motion::drag::release(shell);
            },
            "data-peek": peek.slug(),
            // With no column for the sidebar, its divider is put away with it (shell.css).
            "data-narrow": (side.arrangement() != PaneArrangement::Beside).then_some("true"),
            // The window is the UI kit's `SplitView`: the sidebar pane, resizable and folding away past
            // half its least, then the card. The sidebar is an `EdgePeek`, which the pane slides
            // away with all it holds and then lets stand over the card from the window's edge.
            SplitView {
                label: "Mail",
                divider_label: copy::aria::RESIZE_SIDEBAR,
                least_rest: if single {
                    Px(0.0)
                } else {
                    Px(LIST_LEAST.0 + READER_LEAST.0)
                },
                on_extent: move |width| {
                    side.arrange(
                        PaneArrangement::at(width, SIDEBAR_LEAST, LIST_LEAST, READER_LEAST),
                    );
                },
                panes: vec![SplitPane::new(SIDEBAR, rsx! {
                    Places {
                        shell, pages, badges, handle,
                        side,
                    }
                })
                .shown(pinned)
                .peeking()],
                on_shown: move |(_, shown): (usize, bool)| side.folded(shown),
                {card}
            }
            super::space_menu::MailSpaceMenu { handle, today: today_list }
            // A sign-in straight in the browser: run here, and said here when it ends.
            super::add_account::DirectSignInWatch {}
            // The search panel, at the top centre of the window while it is up.
            super::command::Spotlight { shell, pages, side, spaces }
            if shell.read().files.is_some() {
                mail_ui_kit::files::FilesSheet { shell }
            }
            if shell.read().view_editor.is_some() {
                super::views::ViewSheet { shell, pages }
            }
            crate::reader::sheets::ReaderSheets { shell }
            if shell.read().applying_rules.is_some() {
                super::rules::apply::ApplyRulesAlert { shell }
            }
            if shell.read().tidying.is_some() {
                super::tidy::TidySheet { shell }
            }
            if shell.read().editing_template.is_some() {
                super::template_editor::TemplateSheet { shell }
            }
            if shell.read().help.is_some() {
                super::help::HelpSheets { shell }
            }
            if shell.read().no_account {
                super::no_account::NoAccountAlert { shell }
            }
            super::reauth::ReauthPrompt {}
            crate::settings::unsaved::AskBeforeLeaving {}
            mail_ui_kit::ending::AskBeforeQuitting { question: waiting }
            // Once, at a launch with an account: make mailo the application email links open.
            super::default_mail::DefaultMailQuestion { shell }
        }
        }
    }
}

/// The sidebar's preferred width. The stylesheet reads it as `--side-w` (set on the window's root),
/// since the send pill is centred over what is right of the sidebar.
pub(super) const SIDEBAR_WIDTH: f32 = 232.0;

/// The least the sidebar, the list and the reader are drawn at: together, what says how the
/// window stands at its width ([`PaneArrangement`]).
const SIDEBAR_LEAST: Px = Px(212.0);
const LIST_LEAST: Px = Px(280.0);
const READER_LEAST: Px = Px(360.0);

/// The search the list shows, and what is open in front of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Searched {
    search: String,
    open: Option<mail_domain::ThreadId>,
    composing: Option<mail_domain::DraftId>,
}

impl Searched {
    fn of(shell: &Shell) -> Self {
        Self {
            search: shell.search.clone(),
            open: shell.opened(),
            composing: shell.composing,
        }
    }

    /// Whether a search was made since `before` behind something that was open already.
    fn found_behind(&self, before: &Self) -> bool {
        !self.search.is_empty()
            && self.search != before.search
            && (self.open.is_some() || self.composing.is_some())
            && (self.open, self.composing) == (before.open, before.composing)
    }
}

/// Back from the reader to the list, where only one of the two is shown: a draft being written
/// is parked, the conversation closed with its row still the keyboard's, and the list given the
/// keyboard once it is drawn.
fn back_to_list(desk: Desk, mut shell: Signal<Shell>) {
    let draft = shell.peek().composing;
    if draft.is_some() {
        composer::park_current(desk, shell);
    }
    {
        let mut write = shell.write();
        write.back();
        if draft.is_some() {
            write.draft_cursor = draft;
        }
    }
    focus_list();
}

/// Give the list the keyboard, once it is drawn.
fn focus_list() {
    mail_ui_kit::host::Host::focus_next_frame(".list .ds-virtual-list");
}

/// Drop a Select All or End still waiting for its whole list.
fn drop_wanted(mut shell: Signal<Shell>) {
    if shell.peek().wanted.is_some() {
        shell.write().wanted = None;
    }
}

/// The sidebar pane: 232 wide, 212 to 320, and it folds away past half of its least. 212 is
/// what the sidebar's rows need; the foot (Downloads, the Space dots, one chevron) needs less.
const SIDEBAR: PaneSpec = PaneSpec {
    preferred: PaneSize::Fixed(Px(SIDEBAR_WIDTH)),
    min: PaneSize::Fixed(SIDEBAR_LEAST),
    max: PaneSize::Fixed(Px(320.0)),
    collapsing: true,
};

/// The list pane: 400 wide, 280 to 640, and it does not fold.
const LIST: PaneSpec = PaneSpec {
    preferred: PaneSize::Fixed(Px(400.0)),
    min: PaneSize::Fixed(LIST_LEAST),
    max: PaneSize::Fixed(Px(640.0)),
    collapsing: false,
};

/// The ids of `spaces`, in order.
fn space_ids(spaces: &mail_ui_kit::space::Spaces) -> Vec<mail_ui_kit::space::SpaceId> {
    spaces.list().iter().map(|space| space.id).collect()
}

/// The row `j` or `k` goes to from `here` among `ids`. When `here` has left the list, the
/// nearest still listed of those that came after it (going forward) or before it, in the order
/// it last stood in (`stood`), else of those on its other side.
fn neighbour<T: Copy + PartialEq>(
    here: Option<T>,
    ids: &[T],
    stood: &[T],
    forward: bool,
) -> Option<T> {
    let left = here
        .filter(|here| !ids.contains(here))
        .and_then(|here| stood.iter().position(|row| *row == here));
    if let Some(at) = left {
        let listed = |row: &&T| ids.contains(row);
        let after = stood[at + 1..].iter().find(listed);
        let before = stood[..at].iter().rev().find(listed);
        let found = if forward {
            after.or(before)
        } else {
            before.or(after)
        };
        if let Some(found) = found {
            return Some(*found);
        }
    }
    mail_core::client::conversation::step(here, ids, forward)
}

#[cfg(test)]
mod tests {
    use super::{App, Searched};
    use crate::ui::fixtures::{
        INSIDE_THE_SHELL, acct_account, chord, dispatching, drain, empty, inbox_query, markup,
        press, realistic, rebuild_settled, seeded, settle_quiet, settle_quiet_seen,
        settle_until_read, type_into,
    };
    use dioxus::core::VirtualDom;
    use dioxus::prelude::Modifiers;
    use mail_core::client::Client;
    use mail_core::client::testing::seed;

    #[tokio::test]
    async fn the_first_run_offers_a_way_to_add_an_account() {
        // A database with no account looked exactly like an empty mailbox: six folders, a Sync
        // button and "Nothing here." A new person needs a way out, and it is a button in the
        // window, not a command to type in a terminal.
        let (store, _dir) = empty().await;
        let markup = markup(store).await;

        assert!(markup.contains("No account"), "{markup}");
        assert!(
            markup.contains(mail_ui_model::copy::controls::ADD_ACCOUNT),
            "no way to add an account:\n{markup}"
        );
        assert!(
            !markup.contains("mailo account add"),
            "a command line is not the way out of the window:\n{markup}"
        );
        let shown = without_styles(&markup);
        assert!(
            !shown.contains("Nothing here"),
            "it still says the thing that told a new user nothing:\n{shown}"
        );
        // No command text anywhere in the frame, whatever it is named in.
        assert!(
            !shown.to_lowercase().contains("mailo "),
            "the first run tells of a command line:\n{shown}"
        );
    }

    #[tokio::test]
    async fn compose_with_no_account_says_so_and_offers_to_add_one() {
        // The pencil, ⌘N and `c` did nothing at all with no account to send from: the reason
        // went to the terminal. The window says it, and offers the way out.
        dispatching();
        let (store, _dir) = empty().await;
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        rebuild_settled(&mut dom).await;
        assert!(
            !dioxus_ssr::render(&dom).contains("No Account to Send From"),
            "the alert is up before anything asked for a message"
        );

        press(&mut dom, "c", INSIDE_THE_SHELL);
        // The alert is a the UI kit sheet: placed in the root's overlay by an effect, drawn after.
        drain(&mut dom);
        settle_quiet(&mut dom).await;

        let page = dioxus_ssr::render(&dom);
        assert!(page.contains("No Account to Send From"), "{page}");
        assert!(
            page.contains("Add an account to write a message."),
            "{page}"
        );
    }

    /// Escape in the filter of the shortcuts sheet empties it first, and closes the sheet once
    /// it is empty, as in every other search field.
    #[tokio::test]
    async fn escape_empties_the_shortcut_filter_before_it_closes_the_sheet() {
        dispatching();
        let (store, _dir) = seeded().await;
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        rebuild_settled(&mut dom).await;
        press(&mut dom, "?", INSIDE_THE_SHELL);
        let sheet = settle_quiet_seen(&mut dom).await;
        let field = sheet.one("aria-label", mail_ui_model::copy::aria::FILTER_SHORTCUTS);
        type_into(&mut dom, field, "zebra");
        settle_quiet(&mut dom).await;
        let nothing = mail_ui_model::copy::help::NO_SHORTCUT_MATCHES;
        assert!(dioxus_ssr::render(&dom).contains(nothing));

        chord(&mut dom, "Escape", Modifiers::empty(), field);
        settle_quiet(&mut dom).await;
        let page = dioxus_ssr::render(&dom);
        assert!(!page.contains(nothing), "the filter still holds its text");
        assert!(
            page.contains(mail_ui_model::copy::aria::FILTER_SHORTCUTS),
            "the sheet closed with text in its filter"
        );
    }

    /// The reader makes way for a search made behind it, and for nothing else.
    #[test]
    fn a_search_behind_an_open_conversation_is_told_from_one_opened_from_it() {
        let (one, two) = (
            mail_domain::ThreadId::generate(),
            mail_domain::ThreadId::generate(),
        );
        let at = |search: &str, open| Searched {
            search: search.to_owned(),
            open,
            composing: None,
        };
        let cases = [
            (
                "a search behind it",
                at("", Some(one)),
                at("lunch", Some(one)),
                true,
            ),
            (
                "another search",
                at("a", Some(one)),
                at("b", Some(one)),
                true,
            ),
            ("nothing open", at("", None), at("lunch", None), false),
            (
                "a result opened",
                at("lunch", None),
                at("lunch", Some(one)),
                false,
            ),
            (
                "another opened with it",
                at("a", Some(one)),
                at("b", Some(two)),
                false,
            ),
            (
                "the search let go",
                at("lunch", Some(one)),
                at("", Some(one)),
                false,
            ),
        ];
        for (name, before, now, makes_way) in cases {
            assert_eq!(now.found_behind(&before), makes_way, "{name}");
        }
    }

    /// How many conversations the Inbox lists.
    async fn inbox_count(client: &Client) -> usize {
        client
            .stored()
            .threads(
                &mail_ui_kit::space::Scope::All,
                &inbox_query(),
                jiff::Timestamp::now(),
            )
            .await
            .unwrap()
            .items
            .len()
    }

    /// How many drafts the fixture's account holds.
    async fn draft_count(client: &Client) -> usize {
        client.stored().drafts(acct_account()).await.unwrap().len()
    }

    /// Render until `holds`, for as long as the window's own work takes.
    async fn until(dom: &mut VirtualDom, holds: impl AsyncFn() -> bool) {
        settle_until_read(
            dom,
            &mut crate::ui::fixtures::Seen::default(),
            std::time::Duration::from_millis(80),
            std::time::Duration::from_secs(10),
            async |_| holds().await,
        )
        .await;
    }

    /// A reply that cannot start says why, wherever it was asked for: the key goes through the
    /// one door every button and menu does (`open_composer`).
    #[tokio::test]
    async fn a_reply_that_cannot_start_says_so() {
        dispatching();
        // An account with mail and no identity to answer it as.
        let (store, _dir) = empty().await;
        let account = seed::id("a");
        seed::add_planned(
            &store,
            &account,
            &seed::plan("me@example.test"),
            Some(&seed::caps()),
        )
        .await;
        let thread = seed::bare_thread(&store, &account).await;
        seed::put(&store, &[seed::record(&account, thread, 1)]).await;
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        rebuild_settled(&mut dom).await;
        press(&mut dom, "j", INSIDE_THE_SHELL);
        settle_quiet(&mut dom).await;
        press(&mut dom, "r", INSIDE_THE_SHELL);
        let mut page = String::new();
        for _ in 0..8 {
            settle_quiet(&mut dom).await;
            page = dioxus_ssr::render(&dom);
            if page.contains("Couldn\u{2019}t start that message") {
                break;
            }
        }
        assert!(
            page.contains("Couldn\u{2019}t start that message"),
            "`r` did nothing and said nothing:\n{page}"
        );
    }

    /// Closing the window over a reply the store will not take asks before its words are lost.
    #[tokio::test]
    async fn the_window_asks_before_closing_over_a_draft_it_could_not_save() {
        use dioxus::prelude::{ReadableExt as _, WritableExt as _};
        dispatching();
        let (store, _dir) = realistic().await;
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        rebuild_settled(&mut dom).await;
        press(&mut dom, "j", INSIDE_THE_SHELL);
        settle_quiet(&mut dom).await;
        press(&mut dom, "r", INSIDE_THE_SHELL);
        let desk = dom.in_scope(
            crate::ui::fixtures::opened(),
            dioxus::core::consume_context::<crate::compose::composer::Desk>,
        );
        let guard = dom.in_scope(
            crate::ui::fixtures::opened(),
            dioxus::core::consume_context::<crate::settings::unsaved::Guard>,
        );
        let open = |dom: &VirtualDom| dom.in_runtime(|| *desk.current.peek());
        for _ in 0..20 {
            if open(&dom).is_some() {
                break;
            }
            settle_quiet(&mut dom).await;
        }
        let mut page = open(&dom).expect("`r` opens a reply");
        let may_close = |dom: &VirtualDom| {
            dom.in_scope(crate::ui::fixtures::opened(), || guard.may_close(|| ()))
        };
        assert!(may_close(&dom), "nothing written, and it asked");

        seed::refuse_draft_writes(&store).await;
        dom.in_runtime(|| page.write().touch());
        for _ in 0..40 {
            if dom.in_runtime(|| desk.would_lose()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            settle_quiet(&mut dom).await;
        }
        assert!(!may_close(&dom), "it closed over words nothing holds");
        settle_quiet(&mut dom).await;
        let drawn = dioxus_ssr::render(&dom);
        assert!(
            drawn.contains("Discard Changes?"),
            "nothing was asked:\n{drawn}"
        );
    }

    #[tokio::test]
    async fn a_letter_typed_into_a_reply_is_not_a_shortcut() {
        // The failure the whole `typing` guard exists for, through the real tree rather than
        // only against the pure function: open a conversation, start a reply, and then "e" is a
        // letter someone is writing rather than Archive.
        dispatching();
        let (store, _dir) = realistic().await;
        let client = crate::ui::fixtures::client(&store);
        let mut dom = VirtualDom::new(App).with_root_context(client.clone());
        rebuild_settled(&mut dom).await;

        let drafts_before = draft_count(&client).await;
        press(&mut dom, "j", INSIDE_THE_SHELL);
        settle_quiet(&mut dom).await;
        press(&mut dom, "r", INSIDE_THE_SHELL);
        until(&mut dom, async || {
            draft_count(&client).await > drafts_before
        })
        .await;
        // Counted across the keystroke, not merely "more than none": `realistic()` seeds a
        // draft of its own, so `drafts > 0` would have been true whatever `r` did.
        assert_eq!(
            draft_count(&client).await,
            drafts_before + 1,
            "`r` did not open a reply, so the rest of this proves nothing"
        );

        let before = inbox_count(&client).await;
        press(&mut dom, "e", INSIDE_THE_SHELL);
        settle_quiet(&mut dom).await;

        assert_eq!(
            inbox_count(&client).await,
            before,
            "an \"e\" typed into a reply archived the conversation behind it"
        );
    }

    #[tokio::test]
    async fn the_root_can_hold_focus_so_the_keyboard_has_somewhere_to_land() {
        // A keydown targets the focused element and bubbles up, so a handler on an element that
        // can never hold focus is never called. This asserts the one half of that which markup
        // can carry; the other half is the host's, which gives `.app` the keyboard when it
        // mounts and after a press that left it nowhere (`ui/host/native.rs`).
        let (store, _dir) = seeded().await;
        let markup = markup(store).await;
        let root = shell_markup(&markup);
        let tag = &root[..root.find('>').unwrap_or(root.len())];
        assert!(
            tag.contains(r#"tabindex="-1""#),
            "the app root is not focusable:\n{tag}"
        );
    }

    #[tokio::test]
    async fn the_shell_draws_the_mail_it_holds() {
        // `rebuild_in_place` only proved the components run. This is the first assertion in the
        // project about what they actually put on the page.
        let (store, _dir) = realistic().await;
        let markup = markup(store).await;

        for expected in [
            "Inbox",
            "Waiting",
            "Starred",
            "Archive",
            "Sent",
            "Pinned",
            "History",
            crate::ui::command::BOX_LABEL,
            "GitHub",
            "dinner?",
        ] {
            assert!(markup.contains(expected), "no {expected:?} in:\n{markup}");
        }
        // Long subjects are ellipsised by CSS, not truncated in the markup — the full text has
        // to be there for the browser to do it and for a wider window to show more.
        assert!(
            markup.contains("stabilisation (#53667)"),
            "the subject was cut short before it reached the page:\n{markup}"
        );
        // An account with mail is not given the first run's setup advice.
        let shown = without_styles(&markup);
        assert!(!shown.contains("No account"), "{shown}");
    }

    /// The markup after the stylesheet. `data-peek` is also a selector in the CSS, and a search
    /// of the whole page would find that selector whether or not the shell wrote the attribute.
    fn shell_markup(page: &str) -> &str {
        let Some(class_at) = page.find(r#"class="app""#) else {
            panic!("no app root:\n{page}");
        };
        let start = page[..class_at].rfind('<').unwrap_or(class_at);
        &page[start..]
    }

    fn peek_attr(page: &str) -> String {
        let shell = shell_markup(page);
        let key = "data-peek=\"";
        let Some(at) = shell.find(key) else {
            panic!("the shell has no data-peek:\n{shell}");
        };
        let rest = &shell[at + key.len()..];
        rest.split('"').next().unwrap_or("").to_owned()
    }

    /// How many of the UI kit's `Peek` panels are up: the reader over the card.
    fn peeks_up(page: &str) -> usize {
        page.matches(r#"class="ds-peek""#).count()
    }

    /// `(what to do, the data-peek value, whether the UI kit's peek panel is up)`.
    ///
    /// The slugs are literals. The shell writes `Peek::slug()`; if this table called `slug()`
    /// too, the two would agree whatever the function returned.
    const PEEK_STEPS: &[(&str, &str, bool)] = &[
        ("start", "side", false),
        ("open", "side", false),
        ("Centre peek", "center", true),
        ("scrim", "center", false),
        ("open", "center", true),
        ("Full page", "full", true),
        ("escape", "full", false),
        ("open", "full", true),
        ("Side peek", "side", false),
    ];

    /// A press on the reader's ⋯, its View row, then `label` in the view menu, once the UI kit's
    /// blink has passed and the pick has acted: what the window drew.
    async fn pick_view(
        dom: &mut VirtualDom,
        seen: crate::ui::fixtures::Seen,
        label: &str,
    ) -> crate::ui::fixtures::Seen {
        use crate::ui::fixtures::{Seen, click, menu_names, pick_named, settle_until};
        async fn offering(dom: &mut VirtualDom, seen: &mut Seen, item: &str) {
            let quiet = std::time::Duration::from_millis(20);
            settle_until(dom, seen, quiet, crate::ui::fixtures::WAIT_BOUND, |dom| {
                menu_names(&dioxus_ssr::render(dom))
                    .iter()
                    .any(|name| name == item)
            })
            .await;
        }
        let view = mail_ui_model::copy::menus::VIEW;
        let more = *seen
            .all("aria-label", mail_ui_model::copy::aria::MORE)
            .last()
            .expect("no reader ⋯");
        click(dom, more);
        // Only the rows this menu drew: what was seen before may hold an earlier menu's.
        let mut drawn = Seen::default();
        offering(dom, &mut drawn, view).await;
        let mut viewing = pick_named(dom, &drawn, view).await;
        offering(dom, &mut viewing, label).await;
        let after = pick_named(dom, &viewing, label).await;
        seen.merge(drawn).merge(viewing).merge(after)
    }

    #[tokio::test]
    async fn each_peek_writes_data_peek_and_the_panel_only_while_a_thread_is_open() {
        use crate::ui::fixtures::{click, key};

        dispatching();
        let (store, _dir) = realistic().await;
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        rebuild_settled(&mut dom).await;
        let mut seen = crate::ui::fixtures::Seen::default();
        // The list is read after the first frame; `j` opens what it draws.
        crate::ui::fixtures::settle_until(
            &mut dom,
            &mut seen,
            std::time::Duration::from_millis(20),
            crate::ui::fixtures::WAIT_BOUND,
            |dom| dioxus_ssr::render(dom).contains("class=\"ds-list-item"),
        )
        .await;

        let mut failures = Vec::new();
        for (action, slug, scrim) in PEEK_STEPS {
            match *action {
                "start" => {}
                "open" | "escape" => {
                    let key_name = if *action == "open" { "j" } else { "Escape" };
                    seen = key(&mut dom, key_name);
                    // A panel the UI kit floats is drawn on the render after the one that asked,
                    // and the reader is drawn once the client has read the conversation.
                    let later = crate::ui::fixtures::settle_quiet_seen(&mut dom).await;
                    seen = seen.merge(later);
                }
                "scrim" => {
                    // The panel has two ways to close it, the scrim and its own tool; the scrim
                    // is the first drawn.
                    let id = *seen
                        .all("aria-label", "Close peek")
                        .first()
                        .expect("the panel draws no way to close it");
                    click(&mut dom, id);
                    crate::ui::fixtures::drain(&mut dom);
                }
                label => {
                    seen = pick_view(&mut dom, std::mem::take(&mut seen), label).await;
                }
            }
            let page = dioxus_ssr::render(&dom);
            let got = peek_attr(&page);
            let panels = peeks_up(&page);
            let want_panels = if *scrim { 1 } else { 0 };
            if got != *slug || panels != want_panels {
                failures.push(format!(
                    "{action}: data-peek {got:?} (want {slug:?}), {panels} peek panels (want {want_panels})"
                ));
            }
            if *action == "start" {
                if !page.contains(mail_ui_model::copy::empty::NO_MESSAGE_SELECTED) {
                    failures.push(format!(
                        "the empty reader does not say what is open:\n{page}"
                    ));
                }
                if page.contains("Select a conversation.") {
                    failures.push("the empty reader still says Select a conversation.".to_owned());
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// `page` without its `<style>` elements.
    fn without_styles(page: &str) -> String {
        let mut shown = String::new();
        let mut rest = page;
        while let Some(open) = rest.find("<style>") {
            shown.push_str(&rest[..open]);
            rest = rest[open..]
                .find("</style>")
                .map_or("", |close| &rest[open + close + "</style>".len()..]);
        }
        shown.push_str(rest);
        shown
    }
}
