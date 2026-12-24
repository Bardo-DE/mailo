# mail_core::client: the window's one door to mail

The window draws; it never waits. What it shows of the mail comes from a `Client` as a value that
is already there, and what it changes goes to the `Client`. The window never holds the store, so no
frame is stuck behind a sync, and no part of the window has to remember to read again after a
write.

## Where it sits

```
mail-domain  mail-proto  mail-logic  mail-discover                 (pure)
mail-store                                                         (I/O: SQLite)
mail-net → mail-auth → mail-backends                               (I/O: the wire, credentials, servers)
mail-core: runtime → schedule → agent → client                     (I/O; layers in check-source.sh)
mail-ui-model, mail-ui-kit, mail-ui → mail_core::client            (the window)
mail-app → mail-ui, mail-core                                      (binary, command line, background)
```

The window's crates name no `mail-store` (`scripts/boundary.toml`) and nothing of `mail-core` but
`mail_core::client` (`scripts/check-source.sh`). `mail_core::client` re-exports, in `pure.rs`, the
parts of `mail-core` that read no store and that the window uses.

`mail_core::client` is logic only. Its queries are facts about the mail (the accounts with their
folders and labels, the saved views, how many conversations each filter matches) and it has no
word for a sidebar, a place, a badge or a Space. The window puts the facts together and gives them
their meaning.

The command line calls `mail-core` directly: it has no frame to protect, and the rules it shares
with the window live in `mail-core`.

## Client

A `Client` is made over an open `Store` and a `ClientConfig` (the program's tokio runtime and a
clock). Every clone is the same client. It starts no thread and no runtime; each of these is a task
on the runtime it was given, held by a tracker that a stop waits on:

- **Readings:** one for each value that went stale. A value is read by at most one task at a time;
  one that goes stale while it is read is read again when that reading ends.
- **Changes:** hears every commit (`Store::subscribe`, and `Store::hear_others` for other
  processes), gathers the ones that come together (30 ms, at most 150 ms), and marks stale every
  value that reads what they touched.
- **Act:** applies changes one at a time, in the order given; the only one that waits on the
  store's writer.
- **Clock:** marks stale what reads the clock when a snooze ends.
- **Fetching:** once a caller asks for it, the scheduler.

`Client::shutdown` takes no more changes, applies what was given, cancels the rest and waits, up to
a bound, for the tracker to empty.

## Values

`client.live(query)` hands back a `Live<T>` at once; `client.read(query)` reads once. A `Query`
reads the store in one snapshot and says which parts of it it reads.

- **Shared.** Two callers asking the same query share one value and one reading.
- **Dropped.** When the last `Live` goes, the value goes.
- **Quiet.** An answer equal to the last one wakes no one.
- **One moment.** A count is answered beside the filter it counted, never by position, so a number
  cannot land on another row.

A `Live`'s `Snapshot` is `Loading`, `Ready` (with the store generation it was read at) or `Failed`.

## Invalidation

Every write goes through the store, so the store says what changed. A commit publishes `Topics`:
the threads and accounts it touched and the areas (folders, labels, outbox, drafts, contacts, keys,
rules, views, settings). A commit made by another process cannot be named, so it is told as
everything. `client.moved()` and `client.moved_for(watch)` tell a caller that reads the store itself
when to read again.

## Changes

`client.act(command)` returns a `Ticket` that resolves to `Acted { done, generation }`: what was
done, and the generation a value has to be read at to show it. The commands are `Perform`,
`TakeBack`, `Destroy` and `Keep`, and they apply the same rules as the command line
(`mail_core::act`). A ticket the client stopped before answering resolves to `None`.

Undo and toasts are the window's. So is optimism: the list hides on the press what an op takes out
of it (`client::act::after` says what an op makes of a conversation), and lets go once the list is
read at the ticket's generation or the command is refused.

What else the window does in `mail-core` it calls on a handle named for the module
(`client.compose()`, `template()`, `book()`, `keys()`, `certs()`, `print()`, …, in `calls/`),
taking what the function takes but the store. The store's own reads are `client.stored()`, bodies
and attachments are `client.blobs()`, and what reaches a server is `client.net()`, on the runtime
the program says to reach servers with (`Client::reach`). A client never told has no keyring and no
OAuth client.

## Fetching

`client.fetch(seams)` starts the one scheduler (`mail_core::schedule`, the loop `mailo watch` runs
too), once however many callers ask. What reaches a server is lent as `Seams`: the pass, the push,
the folder fetch, who else schedules, and the timing; the program lends the servers and a test its
own. Every account's link and each folder fetched on opening are one `Fetched` value, followed
through `client.fetched()`. A send that comes due asks its account for a pass.

## In Dioxus

`mail_ui_kit::live::use_live(key)` follows a query as a signal: the key is a memo, so it follows
the signals it reads, and an equal key does not resubscribe. `use_client()` reads the `Client` root
context.

## Testing

`ClientConfig::paused` gives a client whose time stands still until `Client::advance` moves it, on
the test's own runtime (`client::testing::paused_runtime`). A test seeds the store through
`client::testing` and the window is handed a client, never a store.
