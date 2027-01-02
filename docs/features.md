# What mailo does, in detail

## Accounts and protocols

- IMAP, POP3 (with a leave-on-server choice), JMAP, Microsoft Graph, and local-only accounts that
  have no server.
- Sending over SMTP, JMAP `EmailSubmission` or Graph `sendMail`.
- OAuth sign-in for Microsoft accounts, and for Google accounts with an OAuth client of your own
  ([Google and Microsoft accounts](using.md#google-and-microsoft-accounts)). Passwords and
  PLAIN/LOGIN-style SASL for the rest. Server settings are discovered from the address where
  possible.
- Offline use: actions are queued in an outbox and replayed when the server is reachable.
- `mailo watch` fetches continuously without a window. It waits on IMAP IDLE, JMAP's event stream
  or, through a relay you deploy (`relay/`), Microsoft Graph's change notifications, and polls
  otherwise.

## Reading and writing

- HTML mail is sanitised; remote images are blocked until you allow them (per message or per
  trusted sender or domain; a domain counts only for mail that passed the sender check). Read receipts are never sent unless you answer one or set Settings › Privacy
  to ask or always.
- Protect Mail Activity (Settings › Privacy): remote images can be fetched through a relay
  (go-camo, or the Worker in [`relay/image`](../relay/image/README.md)) or a proxy, so senders see
  its address and not yours.
- HTML mail is drawn dark in a dark window, unless you keep it light.
- A warning on a message that imitates someone or whose link goes elsewhere than it says, and
  Report Phishing. Whom a sender could be imitating comes from your own mail: people you write to,
  your contacts, and domains that have written to you several times. There is no built-in list of
  companies, so the first mail from a name you have never heard from is not warned about. Not
  Phishing, on the banner, in the message's menu, in ⌘K or `mailo not-phishing`, takes a report
  back: the mark goes and what is in Junk returns. What the server was already told stays told.
- Block Sender or Block Domain on every account, accounts added later included: new mail from
  them goes to Junk. The list is on Settings › Junk Mail and in `mailo block` and `mailo unblock`.
  Your own addresses, and the domains of public mail providers, are not blocked.
- Trusted senders and senders not warned about take an address or an `@domain`. A domain matches
  that domain alone, not its subdomains. It never quiets a lying link or a failed sender check.
- Threaded conversations, labels and folders, stars, archive, undo for most actions, and marks on
  what you replied to or forwarded.
- One message's menu replies to it, forwards, prints or trashes it alone. Labels are renamed and
  deleted (no mail goes with them), folders renamed and moved, people and saved views added to a
  Space's Favourites, and History cleared or pruned.
- Compose with signatures, templates, reply and forward, attachments, spell check, and
  `mailto:` links (RFC 6068). A signature can hold pictures, which HTML mail carries inline. A
  template starts a message, or goes into one at the caret above the quoted text, and can be
  renamed and changed. New messages can start from an account's address or one of its aliases.
  Drafts are shared with the server's Drafts folder, except on POP3. Replying to your own message
  writes to the people it went to, and a forward takes the message's files, naming any it can't
  attach. A formatted message is forwarded as it was, with its links and pictures, unless you
  write in plain text.
- Send later (`mailo send --at`, taken back with `mailo unsend`), snooze, and follow-up reminders.
  A snooze that ends puts the conversation back on top of the inbox and says so once; a message
  that could not be sent is said once too.
  A message leaves only while mailo is running: the window, `mailo watch`, or, on macOS and Windows,
  **Check for mail when quit**.
- One-click and mailto `List-Unsubscribe`.
- Import from mbox, Maildir, `.eml`, Apple Mail (an export or its `.emlx` files) and a
  Thunderbird profile; export; printing (PDF through the system print dialog).
- BIMI sender logos, once you add the mark certificate authorities' root certificates as
  `bimi-roots.pem` in mailo's config folder; none ships with mailo, and the setting for logos
  appears only once the file is there.

## Search and rules

- A junk filter of mailo's own. It learns from Spam and Not Spam, and by itself from what is in
  Spam and from mail you replied to, forwarded, starred, or read and archived. It starts judging
  new mail once it has seen 30 of each. Not Spam also spares that sender from then on, whatever
  your server says of their mail.
- Full-text search over the local store (SQLite FTS5), attachments' names and words included, plus
  server-side search where the protocol has it. `is:muted` and `flag:red` (or another flag colour)
  are answered on this computer only.
- Rules that run in mailo. Where the server offers ManageSieve, rules can be pushed to it, and an
  away reply (`mailo vacation`) is set there. A JMAP account's away reply is its server's own
  vacation response, and a Microsoft account that reads through Graph gets Exchange's automatic
  replies. Gmail and Microsoft offer no ManageSieve, so those accounts have local rules only, and
  Gmail and Microsoft over IMAP have no vacation reply.

## Encryption

- OpenPGP (RFC 4880/9580 via rPGP): generate and import keys, sign, encrypt, verify, Autocrypt,
  and key lookup through WKD. Someone's key can also be pasted (`mailo pgp import -`). A key
  looked up by address is asked of that address's domain alone and shown with its fingerprint
  before it is kept (`mailo pgp lookup … --keep`). Marking a key verified can be taken back.
- S/MIME: import PKCS#12 certificates, sign, encrypt, decrypt, verify, and a trust list.

## Contacts and calendar

- Contacts: a local address book, import from vCard or from the CSV Google Contacts and Outlook
  export, vCard export, and sync with Google, Microsoft and any CardDAV server. Google and
  Microsoft accounts' contacts are only read.
- A contact you make (New Contact, a new card saved from Edit Contact… on a sender,
  `mailo contacts add` with a name) goes to the CardDAV address book set up first, at its next sync; without one it stays on this
  computer, as do contacts imported or made before. Deleting or editing a synced card reaches its
  server the same way.
- Merge cards of one person from Settings › Contacts: nothing a card said is dropped, and Undo
  takes the merge back.
- A recipient suggestion can be removed (Shift+Delete, or a right click); it returns once you write
  to that address again.
- Calendar invitations in mail: shown in the reader, answered on request with an iTIP `REPLY`,
  saved as `.ics`, added to a calendar, and countered with a proposed new time (`COUNTER`).
  Add to Calendar goes to EventKit on a Mac and to the default calendar application elsewhere; an
  answer then updates an event already in the calendar, and a cancellation can take it out
  (Settings › General › Calendar). Nothing touches a calendar until a button is pressed. There is
  no CalDAV sync and no calendar view; mailo is not a calendar.

## AI assistants

- `mailo mcp`: an assistant of your own (Claude, or any that speaks MCP) searches,
  reads and sorts your mail and writes drafts. It cannot send or delete, and there is no AI in mailo
  itself.
  [Setting it up](using.md#your-own-ai-assistant).
