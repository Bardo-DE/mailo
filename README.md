<p align="center">
  <img src="packaging/icons/hicolor/256x256/apps/mailo.png" width="112" alt="">
</p>

<h1 align="center">mailo</h1>

<p align="center">
  <b>All your email in one calm place.</b><br>
  Free, for Mac, Windows and Linux.
</p>

<p align="center">
  <a href="https://bardo-de.github.io/mailo/"><img src="docs/pictures/download.svg" width="190" height="46" alt="Download mailo"></a>
</p>

<p align="center">
  <img src="docs/pictures/demo.webp" width="900" alt="mailo with sample mail: opening an email, replying, dropping a file on the reply, sending it, and switching to the work account.">
</p>

Gmail, Outlook, iCloud, Yahoo, Fastmail, GMX, and your shop or company address. See them all
together, or press one to see only its mail. No ads, no AI, and nothing to buy.

## You know that email is in there somewhere

<img align="right" width="400" src="docs/pictures/search.webp" alt="Searching for cabin: two emails, with the word marked in each.">

Type a word you remember. mailo keeps your mail on your computer, so there’s no website to wait for.

Our slowest try took 0.2 seconds, looking through 50,000 emails.

<br clear="right">

## Deal with it on Monday

<img align="left" width="400" src="docs/pictures/snooze.webp" alt="Picking tomorrow at 09:00 on a wheel, over the inbox.">

Put an email away and it comes back on the day you pick.

Sent something too soon? You have five seconds to stop it, or up to 30 if you like. Archiving and
deleting can be undone too.

<br clear="left">

## Is that really your bank?

<img align="right" width="400" src="docs/pictures/link.webp" alt="A made-up scam email. mailo says: A link goes to example.net, not example.com. You will be asked before it opens.">

A link can say one place and open another. mailo tells you where it really goes before you follow
it.

It also keeps out the hidden pictures that tell a sender you opened their email.

<br clear="right">

## Leave work at work

Keep work and home apart, each with its own color. On Saturday, open Home and the work emails aren’t
there.

## And the small things

- **Works without signal.** Keep reading and replying on a plane. It all goes out when you’re back.
- **Your drafts, on your phone too.** Start here, finish in the mail app on your phone.
- **We can’t see your mail.** It goes straight from Gmail or Outlook to your computer. There’s no
  mailo account to make, and your passwords stay with you.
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
