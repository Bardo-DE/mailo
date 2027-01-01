<p align="center">
  <img src="packaging/icons/hicolor/256x256/apps/mailo.png" width="112" alt="">
</p>

<h1 align="center">mailo</h1>

<p align="center">
  <b>Fast, local-first email.</b><br>
  Free, for Mac, Windows and Linux.
</p>

<p align="center">
  <a href="https://bardo-de.github.io/mailo/"><img src="docs/pictures/download.svg" width="190" height="46" alt="Download mailo"></a>
</p>

<p align="center">
  <img src="docs/pictures/demo.webp" width="900" alt="mailo with sample mail: opening an email, replying, dropping a file on the reply, sending it, and switching to the work account.">
</p>

Gmail, Outlook, iCloud, Yahoo, Fastmail, GMX, and your shop or company address. Every
account in one inbox. Press one to see only its mail. No ads, no AI unless you connect your own,
and nothing to buy.

## Find any email

<img align="right" width="400" src="docs/pictures/search.webp" alt="Searching for cabin: two emails, with the word marked in each.">

Type a word you remember. 50,000 emails searched in 0.2 seconds.

<br clear="right">

## Deal with it on Monday

<img align="left" width="400" src="docs/pictures/snooze.webp" alt="Picking tomorrow at 09:00 on a wheel, over the inbox.">

Put an email away and it comes back on the day you pick.

Stop an email up to 30 seconds after you press Send. Undo archiving and deleting too.

<br clear="left">

## Is that really your bank?

<img align="right" width="400" src="docs/pictures/link.webp" alt="A made-up scam email. mailo says: A link goes to example.net, not example.com. You will be asked before it opens.">

mailo warns you when a link goes somewhere other than it says.

It also blocks the hidden pictures that tell senders you read their email.

<br clear="right">

## Leave work at work

Work and home, each with its own color. Open Home on Saturday and work is gone.

## Bring your own AI

Ask Claude to find the booking email, or to draft the reply. An assistant on your computer can
search your mail, read it and write drafts through mailo. Sending stays with you: mailo gives it no
way to.

In Claude Code:

```sh
claude mcp add --scope user mailo -- mailo mcp
```

On a Mac, write `/Applications/mailo.app/Contents/MacOS/mailo` in place of the second `mailo`.
Other assistants that use MCP connect the same way: [how to set one up](docs/using.md#your-own-ai-assistant).

It can read every account in mailo, and what it reads goes to the company that runs it.

## And the small things

- **Works without signal.** Read and reply on a plane. Everything goes out when you land.
- **Your drafts, on your phone too.** Start here, finish in the mail app on your phone.
- **We can’t see your mail.** It goes straight from Gmail or Outlook to your computer. There’s no
  mailo account. Your passwords never reach us.
- **Easy to leave.** Delete the app and your mail is still where it was.

## Get mailo

**[Download it from mailo’s page](https://bardo-de.github.io/mailo/)**, for Mac (M1 or newer),
Windows 10 or newer, Ubuntu, Debian, Fedora and other Linux.

mailo is new, and Apple and Microsoft don’t know it yet, so the first time you open it:

- **On a Mac,** open mailo once and let it be refused. Then go to System Settings › Privacy &
  Security and press **Open Anyway**.
- **On Windows,** press **More info**, then **Run anyway**.

<a name="google-and-microsoft-accounts"></a>
For Outlook and Hotmail, you sign in on Microsoft’s own page. Gmail, iCloud and Yahoo ask for an
[app password](https://support.google.com/accounts/answer/185833): a separate password you make once
on their website. Some companies need to approve mailo first.

## Something wrong, or missing?

[Tell us](https://github.com/Bardo-DE/mailo/issues). You don’t need to know how to code.

## For the curious

mailo is written in Rust and draws its own window; there’s no web browser inside. Almost
everything the window does, the `mailo` command can do in a terminal too.

- [Everything it does](docs/features.md), with the protocols by name
- [Installing and using it](docs/using.md): packages, the command line, more mail providers
- [Building it](docs/building.md), and how the code is laid out
- [Contributing](CONTRIBUTING.md)
- [What changed](CHANGELOG.md)

mailo is open source under the [GPL](LICENSE), version 3 or later. The licence covers the code, not
the name: a changed version you share should have a name and an icon of its own.

Copyright © 2026 Po Hsuan Lai. The demo’s photos are credited in
[site/PHOTOS.txt](site/PHOTOS.txt).
