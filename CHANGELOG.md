# Changelog

All notable changes to mailo are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project aims to follow
[Semantic Versioning](https://semver.org/spec/v2.0.0.html) from the first release.

## [0.1.0] - 2026-12-29

First public release.

### Help

- Six example search words under the empty search field, and every word search understands from
  the button at the end of that line.
- A sheet of every keyboard shortcut (`?`), with your own keys.
- On macOS, File and Window menus: ⌘W closes a window and ⌘M minimizes it.
- Report a Problem: see exactly what would be shared, copy it, and open the issue page. mailo
  sends nothing itself.
- A command line that does the app's work from a terminal: `mailo --help` lists its commands,
  `mailo <command> --help` says what each takes, and `mailo completions <shell>` completes them.
  It files, flags and labels conversations, changes drafts and signatures, marks VIPs, blocks
  senders, keeps contact groups and saved searches, sets up accounts, and reads or changes any
  setting. It works on the same store as the window and does as your settings say. `mailo sync`
  exits 1 when any account could not be synced.
- Archiving a conversation, or moving it to a folder, leaves your reply in Sent and what you deleted
  or marked as spam where you put it. Move to Inbox brings back only what is in the list you are
  looking at.
- `mailo mcp` lets an AI assistant of your own read and sort your mail and write drafts. It
  cannot send or delete.
- A failure to start is shown in a window (on Linux, when mailo's own window cannot start, this
  needs `zenity`).

### Accounts and protocols

- IMAP, POP3 (leave-on-server is a choice), JMAP, Microsoft Graph, and local-only accounts.
- Sending over SMTP, JMAP `EmailSubmission` or Graph `sendMail`.
- OAuth sign-in for Microsoft accounts, personal ones included, and for Google accounts with a
  client id of your own (`MAILO_OAUTH_CLIENT_ID`, or mailo's `oauth.json`); password
  sign-in with SASL for the rest, and server discovery from an address.
- Account secrets and signing keys are kept in the OS keychain.
- Profiles, each with its own store, accounts, keys and agent, added, renamed and removed in
  Settings and each opened in a window of its own.
- Spaces in the sidebar, each with the accounts you give it: every list, count and search stays
  within the Space, or the one account pressed in it.
- An account can be paused: nothing is fetched or sent for it until it is resumed. Its tile is
  dimmed, and Sync's arrows are struck through while it is the one looked at.
- Offline use through an outbox that replays queued actions. What cannot be done says why, and
  what a server turned down is kept to be seen until you put it away.
- `mailo watch` for continuous fetching without a window.
- Push for Microsoft 365 accounts that read through Graph, through a relay you deploy on a
  Cloudflare account of your own (`relay/`): set its address as the account's Push relay in
  Settings, and new mail arrives at once. Without one, or with it unreachable, the account polls
  as before.

### Reading

- HTML mail is sanitised; remote images are blocked until allowed per message or per trusted
  sender; read receipts are only sent on request.
- A message is drawn dark in a dark window, by the colours it came with; a setting, or the reader's
  ⋯ menu for one message, keeps it light.
- Threaded conversations, folders and labels, stars, archive, pin, and undo for most actions.
- A message's own menu replies to it, forwards it, prints it or moves it alone to Trash. A message
  moved to Trash leaves its conversation, and is read in Trash.
- History can be cleared, or one conversation removed from it.
- Labels are renamed and deleted from their menu in the sidebar, or with `mailo label rename` and
  `mailo label delete`. Deleting a label deletes no mail.
- Move To… in a folder's menu puts it under another folder or at the top level.
- A person and a saved view are added to a Space's Favourites, and removed, from their menus.
- A message you replied to or forwarded is marked so. IMAP and JMAP accounts share the mark with
  your other mail programs; POP3 and Microsoft accounts keep it on this computer.
- Small marks say how a conversation stands, and what each means when the pointer rests on it: a
  reply not sent yet, a reminder set, back from snooze, muted. The open conversation shows its
  labels and, with several accounts, which one a message came to.
- Reader that fits a wide message to the pane, folds older messages in a thread, and shows
  attachments as tiles with previews through anyview.
- Attachments of other kinds than pictures, PDFs, calendars, contacts and messages have previews
  in the Linux packages only.
- `List-Unsubscribe` (one-click and mailto) and Authentication-Results. BIMI sender logos, once you
  give mailo the mark certificate authorities' roots (`bimi-roots.pem`); none ships, and the
  setting appears only once the file is there.
- Printing to PDF through the system print dialog.

### Security

- A message whose sender imitates you, someone you write to or a domain your own mail knows, or
  whose link goes elsewhere than it says, carries a warning. Report Phishing moves it to Junk and
  tells the mail server, and Not Phishing takes the report back.
- Block a sender or a whole domain on every account, and see and undo blocks under Junk Mail.
- Trust pictures from, or stop warnings about, an address or a whole domain.
- The mail server's sender checks are read for iCloud, Fastmail and Microsoft accounts, which
  each write them in their own way.
- Remote fetches are HTTPS-only (an `http:` image is asked for over `https:`) and refuse
  loopback, private, link-local and `.local` addresses.
- Protect Mail Activity: remote images can be loaded through a relay (go-camo, or the Worker in
  `relay/image`) or a proxy, so senders see its address and not yours.
- Server responses and fetched bodies are read up to a fixed size.
- Data folders are 0700 and the database, blobs and saved attachments 0600; on macOS and Windows
  attachments carry the system's download mark. A program, script, shortcut or disk image is never
  opened from mailo; it is shown in its folder.
- Servers found through DNS are shown before a password is sent to them when they are outside the
  address's own domain and mailo's listed providers.
- An S/MIME body decrypted without integrity (AES-CBC) keeps remote content blocked and says it is
  not authenticated.

### Writing and scheduling

- Composer with signatures, templates, spell check, attachments, reply and forward. A signature
  can hold pictures; a template starts a message or goes into one at the caret, and can be renamed
  and changed; new messages can start from an alias.
- Spelling is checked in the language each paragraph is written in, by the system's own checker on
  macOS and Windows and the installed Hunspell dictionaries on Linux. Settings says when there is
  no dictionary.
- Replying to a message you sent goes to the people you sent it to. Forwarding downloads the
  message's files first and names any it couldn't attach, and files may be as large as your mail
  server takes.
- A forwarded message goes as it was, with its formatting, links and pictures, shown under what
  you write and left out with one press.
- Several signatures to an address, written and chosen in Settings. A reply is signed with the
  default for replies under the quoted original, as Apple Mail does, unless
  `compose.signature_above_quote` is on; `mailo reply` does the same.
- `mailto:` links open a composer (to, cc, bcc, subject, body).
- Drafts are kept in the server's Drafts folder on IMAP, Gmail, JMAP and Microsoft accounts, so one
  begun in another program is continued here and the other way round. A mark on each draft says
  whether the server has it. Signed and encrypted drafts stay on this computer.
- Send asks once when the subject is empty.
- Quitting while a message is still waiting to send asks first: Send Now, Quit Anyway or Cancel.
- When the server's answer to a send is lost, the message is not sent again on its own; the draft
  says it may have been sent.
- A message waiting to be tried again is read-only until you cancel the send.
- Send later (`mailo send --at`) and unsend before the time, snooze, and follow-up reminders. A day
  and a time are picked on wheels, wherever one is asked for. A message leaves only while mailo is
  running: the window, `mailo watch`, or, on macOS and Windows, Check for mail when quit.
- A snooze that ends puts the conversation back on top of the inbox and says so; a message that
  could not be sent raises a notification; and Later Today and This Weekend are offered only while
  they mean it.

### Search and rules

- The Filter menu sorts a place or a search, by best match too, and narrows it to unread, starred,
  mail with attachments, a flag colour, a span of dates, one account or one mailbox.
- `is:muted` finds the conversations you muted, and `flag:red`, or another colour, those flagged
  in that colour.
- Search… on an account, a place, a label, a person or words selected in a message opens search
  with it already typed.
- Full-text search over the local store, with server-side search where the protocol has it,
  on ⌘K. An attachment is found by its name (`filename:`), its kind and the words inside it.
- Find in the open conversation on ⌘F: matches marked in each message, plain or HTML, counted,
  and stepped through with Enter and ⌘G.
- Rules and a junk filter that learns run in mailo, over new mail once its text is here; where the
  server has ManageSieve, rules and an away reply can be pushed to it.
- The junk filter learns by itself from Spam and from mail you replied to, forwarded, starred or
  read and archived, and a sender whose mail you call Not Spam stays out of Spam.
- A rule can be started from a message (⋯ › Make a Rule…) or from a suggestion, says how many
  conversations it matches as it is written, and says in the list what it does.
- `is:list` finds, and rules act on, mail that came through a mailing list (a `List-Id` or
  `List-Unsubscribe` header).
- Tidy Up for the inbox.
- History lists the conversations you opened, and ⌘K the latest of them.

### Encryption

- A reply to an encrypted message starts with encryption on.
- OpenPGP: key generation, import (from a file or pasted) and export, sign, encrypt, verify,
  Autocrypt, WKD lookup, and marking a key verified or taking that back.
- S/MIME: PKCS#12 import, sign, encrypt, decrypt, verify, and a trust list. AES-GCM and AES-CBC
  content encryption are read; triple DES is refused for mail dated after 2023.

### Contacts and calendar

- Local address book with vCard import and export, kept in step with Google, Microsoft or any
  CardDAV server, set up in Settings.
- Import contacts from vCard files or the CSV that Google Contacts and Outlook export, and merge
  duplicate cards, with Undo.
- Contacts you make reach the CardDAV address book you set up; ones already on this computer stay
  on it. A mistyped address can be removed from the suggestions.
- Calendar invitations are shown in the reader, answered on request with an iTIP reply, and saved
  as `.ics`. There is no CalDAV sync.

### Import and export

- Import from mbox, Maildir, `.eml`, Apple Mail (an export or its `.emlx` files) and a
  Thunderbird profile; export of messages.

### Desktop integration

- macOS: `mailo.app` in a `.dmg`, registration for `mailto:` with an offer to become the default
  mail app, links handed to a running window, Dock reopen, notification centre. `mailo.app`
  updates itself from the signed releases; the other packages do not.
- Linux: `.deb`, `.rpm` and Flatpak packages, a desktop entry, freedesktop notifications whose
  click opens the conversation with an activation token, and hand-off to a running window over
  D-Bus. Installing from a checkout (`dist/install.sh`) adds a systemd user unit for
  `mailo watch`.
- Windows: an MSI registering `mailo` for `mailto:`, and toast notifications.

### Accessibility and languages

- Screen readers are told the window's parts, the list and the place of each row, and what is
  selected.
- Typing Chinese, Japanese or Korean through an input method fires no shortcut.
- Shortcuts work in any keyboard layout: ⌘K is ⌘K in Zhuyin or Russian too.
- Right-to-left text keeps its side and direction in the list, the reader and the composer.
- mailo's own words are in English only.

### Settings

- Settings has your accounts at its head: Account, Signatures, Rules and Vacation Reply are of the
  one pressed, and the pages under them are mailo's own. An account's servers, storage and folders
  are on its Advanced page.
- The accent colour, the size of a message's text, and which shortcut does what.

### Libraries

- `mail-domain`, `mail-proto`, `mail-logic` and `mail-discover` do no input or output of their own,
  which `scripts/check-boundary.sh` enforces.

### Known limitations

- The macOS and Windows packages are unsigned.
- Windows has no hand-off to a running window, and toasts carry Windows PowerShell's name.
- On macOS, a banner raised by `mailo watch` in a terminal opens nothing when clicked.
