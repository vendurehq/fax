# Privacy

Fax sends data to these services only:

- **Google**: the OAuth sign-in (`accounts.google.com`, `oauth2.googleapis.com`) and the Gmail API (`gmail.googleapis.com`). All mail data comes from there, and all changes go there. While Fax runs, it also keeps one IMAP connection to `imap.gmail.com` as the signal for new mail. See [Instant new mail](#instant-new-mail). The Google Calendar API (`www.googleapis.com/calendar`) gets the answers to invites. See [Calendar invites](#calendar-invites).
- **TypeSafe**, only when a Jev key is set: for each new inbox thread, Fax sends your address and the sender, the recipients, the subject and the first 6,000 characters of the body of the newest message to `api.typesafe.ai`. See [Triage](triage.md#triage).
- **Image hosts**: an open mail loads its remote images while **Show images in mails** is on (the default). The images of your Gmail signature load in the editor.
- **Your browser** opens the links that you click.
- **GitHub**: the update check, and the download of a release after you click Install. See [Updates](updates.md).
- **Feedback** goes to GitHub only through your browser. **Open in GitHub** opens a new issue of the public repository `vendurehq/fax` with your text and this system data: the Fax version, the macOS version, the architecture, the appearance (dark or light) and the kind of the open view (such as "inbox" or "search, thread open", never a label name or a query). The dialog shows the exact line before you submit. Nothing is public until you create the issue in GitHub. See [Feedback](#feedback).

A remote image tells its sender that you opened the mail, and when. The request also gives the image host your IP address, which shows your approximate location, and the user agent of macOS WebKit. Fax sends no referrer and no cookie from an earlier session. Many newsletters use a tracking pixel for this. Turn off **Show images in mails** in the settings (`⌘,`) to stop it. Then the image button of a thread shows the images of that thread only.

Fax keeps a copy of your mail on your Mac. See [Local mail](#local-mail).

Fax gives the sender and the subject of new mail to the notification system of macOS. See [Notifications](#notifications).

Fax keeps these files on your Mac: `config.json` with the client ID and the settings, the Jev answers in `~/Library/Application Support/fax/triage.json` and the contacts in `~/Library/Caches/fax/contacts.json`. Sign-out deletes the last two. Your [templates](writing.md#templates) are in `~/Library/Application Support/fax/templates.json`, with mode 0600. They contain the text and the subjects that you saved, not mail of the account, so sign-out keeps the file. Demo mode, a capture and a test build do not read or write it. The refresh token, the client secret and the Jev key are in the keychain. Fax writes a setup file only when you export one, to the place that you choose. An import reads only the file that you choose or drop, and does not keep its path. Fax writes no mail content to its log on stderr. When Fax stops because of an internal error, it writes the place in its source code (file, line and column), the version, the time and the thread name to `~/Library/Application Support/fax/panic.log` (mode 0600, the 5 newest entries). When an error of macOS (an Objective-C exception) stops Fax, the entry also has the name of the exception, such as `NSRangeException`, but not its text. The file has no mail content, no account data and no error text. Sign-out keeps it. Send it with a crash report, or delete it.

## Local mail

Fax keeps the threads of your views with their bodies in `~/Library/Application Support/fax/mail.sqlite`, so that a thread opens without a request to Gmail. The file contains the headers, the text and the HTML of each message, and the labels. It does not contain the bytes of attachments or of inline images. They load from Gmail when you open them, as before.

The file also contains the list of each view after its last sync (the thread ids in the order of Gmail), the headers of the listed threads, and the address of the account. So at the start, the inbox shows before Gmail answers. When Gmail then gives another address, that list goes and the normal start runs. Fax keeps no list of a search, of Trash and of Spam.

- The file is not encrypted. It and its `-wal` and `-shm` files have mode 0600, so only your macOS user can read them. FileVault encrypts the disk. Without FileVault, a person with the disk can read the mail.
- Sign-out deletes the file. **Clear local mail** in the settings (`⌘,`) deletes it at once and shows its size. It also works on the welcome screen, for example after Google ended the session and Fax kept the file. When macOS does not let Fax delete the file, the status line says `Local mail not cleared` and the file stays. After a clear, the next sync of a view stores its threads again. An answer of Gmail for a request that began before the clear does not go into the new file.
- When Gmail confirms that you moved a thread to Trash or marked it as spam, the thread leaves the file. A thread whose messages are all in Trash or Spam does not go in. A thread that Gmail no longer has (HTTP 404) leaves the file when Fax asks for it. A thread that only left a view stays until eviction.
- Above 2 GB of mail data, Fax removes the threads that you opened or that it stored longest ago. It checks at the start and once a day. See [Sync and Gmail quota](sync-and-quota.md).
- The file also has the [offline queue](mail.md#offline-changes): the changes that Gmail did not get yet. A row has the account address, the thread id, the message id for a star, the method (`modify`, `trash` or `untrash`), the label ids to add and to remove, the time, and the message ids and label ids of the thread before the change. It has no subject, no sender and no text. When Gmail accepts or refuses a change, its row goes.
- When changes wait, sign-out, **Sign out** in the settings and **Remove client** do not act at the first click. The status line says how many changes are not in Gmail yet, and the sidebar says `Click again to drop N changes`. A second click in the next 10 seconds signs out and drops them. An [import of a setup file](setup.md) that replaces the Google client signs out, so it follows the same rule, also for the messages of the [outbox](writing.md#outbox): the first import only says so, and a second import in the next 10 seconds goes on. An import that keeps the client does not sign out and needs no second click. Signed in, **Clear local mail** keeps the queue, because the queue has no mail content: it writes the queue into the new file. Signed out, it warns first in the same way. When Google asks for a new sign-in because a permission is missing, the file and the queue stay for the next sign-in. When Google revoked the access, Fax deletes the file and the queue, as at a sign-out.
- The file also has the [outbox](writing.md#outbox): each message that you sent without a connection, as the full message with its recipients, subject, text, files and inline images, the id of its Gmail draft, the thread id and the time. A message stays in the file until Gmail accepts its send, or until you open it with **Edit** and the composer saves it as a draft, sends it or discards it. A message that Gmail refused stays until you edit it. The log on stderr has only counts and times of the outbox.
- When messages wait in the outbox, sign-out, **Sign out** in the settings and **Remove client** do not act at the first click. The status line says how many messages are not sent, and the sidebar says `Click again to drop N messages`. A second click in the next 10 seconds signs out and drops them, with the file. Signed in, **Clear local mail** keeps the outbox: it writes the messages into the new file. Signed out, it warns first in the same way. When Google revoked the access, Fax deletes the file and the outbox, as at a sign-out.
- Demo mode, a capture and a test build write no such file. Their store is in memory.

## Instant new mail

While Fax runs and you are signed in, Fax keeps one connection to the IMAP server of Gmail (`imap.gmail.com`, port 993, TLS). It signs in with your address and the access token of the session (`AUTHENTICATE XOAUTH2`), opens the inbox read-only and waits for Gmail to say that the inbox changed. Then Fax asks the Gmail API for the change, as it does each minute without the connection. Fax reads no mail through IMAP: it sends no command that reads a message, a header or a flag, and it changes nothing. The connection ends when you quit Fax or sign out. Fax has no helper that runs after you quit it, and no login item.

- **What Google sees.** Google sees an IMAP client that signs in with the OAuth client of Fax, from your IP address, with a connection that stays open while Fax runs. The security page of your Google account can list it as access by Fax. Google sees no more mail data than without the connection, because Fax reads no mail through it.
- **The scope.** IMAP needs the scope `https://mail.google.com/`. On the consent screen, Google describes it as "Read, compose, send, and permanently delete all your email from Gmail". Fax uses it only for the IMAP sign-in. It never deletes mail permanently: all Gmail API requests stay the same as before. A sign-in from before this scope keeps working without the connection.
- **The log.** Fax writes one line to stderr for each connect, each disconnect and each signal, with counts, states and times only. The access token, your address and the text of the server never go to the log.
- Demo mode, a capture and a test build open no connection.

## Calendar invites

When you open a mail with a calendar invite, Fax asks your primary Google Calendar for the event with the ID of the invite (`events.list` with `iCalUID`), once per invite while Fax runs. For the agenda of the card, Fax also asks once for your events of the day of the invite (`events.list` with `timeMin` and `timeMax`). The reply has only the time, the title, the status, the transparency and your answer of each event (`fields` and `maxAttendees=1`): no guests, descriptions or links. The titles stay on your Mac. When you answer, Fax sets only your own answer and note on that event (`events.patch`), and Google Calendar sends the answer to the organizer (`sendUpdates=all`). Fax reads no event of another day or another calendar, never creates or deletes an event, and sends no request before you open an invite.

- **The scope.** This needs the scope `https://www.googleapis.com/auth/calendar.events`. Google describes it as "View and edit events on all your calendars". A sign-in from before this scope keeps working: the invite shows the event without the buttons, and the row **Answers to invites** in Settings says to sign in again. Sign out and sign in again to turn it on.
- **The invite is hostile input.** Fax reads only the fields of the card and shows them as text. The titles of the agenda are hostile input too, and show as text. It opens no link, loads nothing and shows no HTML from the invite.
- **The log.** Fax writes no title, address or ID of an event to stderr.
- Demo mode, a capture and a test build send no calendar request.

## Notifications

When **New mail** is on in the settings (`⌘,`) and you allowed notifications for Fax, Fax gives the sender name (or the address) and the subject of new inbox mail to the notification system of macOS (`UNUserNotificationCenter`). That is the purpose of a notification. macOS can show it on the lock screen and keeps it in the Notification Center until you remove it. **System Settings › Notifications › Fax** sets where and how it shows, for example **Show previews: Never** or no lock screen. The badge on the Dock icon shows a count only. Fax sends no notification data to a service, and writes no sender or subject to its log. See [Notifications, sounds and the Dock badge](notifications.md).

## Feedback

`⌘⇧I` opens a small dialog. Choose Bug, Idea or Other, write the feedback and press `⌘↵` or click **Open in GitHub**. Your browser opens a new issue of `vendurehq/fax` with the form "Feedback" (`.github/ISSUE_TEMPLATE/feedback.yml`). The title is the kind and the first line of the text, at most 80 characters. You create the issue there with your GitHub account, so the issue is public. Fax has no GitHub token and sends nothing itself.

- A link can be only about 4,000 bytes long. When the text is longer, the dialog says so before you submit. Fax then copies the text to the pasteboard, and the issue asks you to paste it.
- `Esc` closes the dialog. The text stays until you quit Fax. Fax writes no file for it.
- While the composer is open, `⌘⇧I` does nothing: the dialog cannot show above the composer.
