# Writing

## Editor

The body of a new message and the reply box are one editor: a web view with an editable page. Your signature is part of that page. You can edit it there, and the mail has it as you edited it. The page has these rules:

- The page has no script source. Only the editor script of the app runs. A Content-Security-Policy blocks all other script and all network loads except `https:` images and data URLs.
- Nothing in the page can navigate it or open a window.
- The editor removes script, frames, forms, event attributes and unsafe links from the signature and from pasted HTML. Pasted HTML also loses its styles.
- The fonts are part of the app.

## New messages

Press `c` or click the pen icon to write a new message.

- **Recipients.** Type an address in To. A comma, a semicolon, Enter or Tab turns it into a chip. A pasted list of addresses becomes several chips. Backspace in an empty field removes the last chip. An invalid address stays as red text, and Fax does not send while it is there. Click Cc or Bcc at the end of the To row to show those fields.
- **Contacts.** While you type, Fax suggests up to 6 contacts. It reads them from the To, Cc and Bcc headers of your 200 newest sent messages and saves them in `~/Library/Caches/fax/contacts.json`. A start loads that file, so suggestions work at once. Once a day, Fax reads only the sent mail since the last refresh, up to 500 messages, the oldest first. A refresh that has more to read continues the next day. The first build takes about 200 requests at 2.5 per second, so it needs about 90 seconds after the first sign-in. Sign-out deletes the file. Arrow keys select a suggestion. Enter or Tab adds it.
- **Markdown.** Markdown that you type becomes formatting: `**bold**` or `__bold__`, `*italic*` or `_italic_`, `` `code` ``, `[text](url)` links, `#` headings, `-` and `1.` lists, `>` quotes and ```` ``` ```` code blocks. `⌘B`, `⌘I` and `⌘K` also format. Fax sends the body as HTML with a plain-text alternative. An underscore in a word, as in `snake_case`, stays as text.
- **Signature.** Fax puts the default signature of the From address at the end of the body. Without a choice in the settings, it is the Gmail signature of the address. See [Signatures](#signatures). In dark mode, the editor shows it with dark colors, as the mail view shows HTML mail: dark text becomes light, a white background goes away, and colors keep their hue. Images show their own colors. Only the display changes: the sent mail and the draft have the signature HTML as in light mode. Press `⌘⇧S`, or select it and delete it, to leave it out of this message. Press `⌘⇧S` again to put the default signature back. If the signature loads after you opened the message, Fax adds it at the end, but not after you removed it. The sent mail has the signature HTML as you left it. The plain-text part has the signature as lines of text, with each link as `text (url)`.
- **Attachments.** Click the paperclip in the footer, press `⌘⇧A` or drop files on the message to attach them. Each file shows as a chip below the body, with its name, its size and a remove button. Tab goes from chip to chip, and Backspace removes the chip that has the focus. A click on a chip, or `Space` or `↵` on a chip that has the focus, shows the file in Quick Look. `⌘Y` shows the file of the chip with the focus, or else the first file. This works in the reply box too, where `⌘Y` is the only way to reach the chips by key. `Space` or `Esc` closes the panel. A file from your Mac shows from its own place, and Fax does not change it. A forwarded file shows from a private copy in the temporary folder, which Fax removes when the panel closes or the app quits. A file that still loads or did not load shows no panel: its chip says why. The cross removes the file and shows nothing. Fax reads a file at the send, not at attach. If the file changed or is gone, Fax does not send and names the file. Links, folders and files that Fax cannot read are refused with a message. Gmail sends at most 25 MB of files in one message, and the raw message must be below 35 MiB. Above the limit, Fax says so before the send. Share large files from Google Drive in Gmail web. The mail has only the file name, never its folder.
- **Send and close.** The message stays open until Gmail accepts it, so a failed send loses nothing. When you close a message that has content, Fax saves it as a draft. See [Drafts](#drafts).

The reply box below an open thread is the same editor, with the same signature. A thread opens without it. The end of the thread has a row with Reply, Reply all and Forward. Press `r`, or click Reply in the thread header, next to the newest message or in that row, to open the reply box with the caret in it. `⌘`-click on Reply opens the reply in the composer instead, where you can change the recipients. In the reply box, `⌘⇧P` moves the reply into the composer, with its text, signature, quote, files and draft. Escape in an empty reply box closes it. With text, Escape saves the draft and closes the box. The thread then shows the draft in red with "Edit draft", and "Edit draft" opens it in the reply box again. While the reply box is open, the thread does not show the draft of the box as a message, or the row at its end. After `⌘↵`, the reply box closes, and a notice says "Sent" when Gmail accepted the message.

The reply box grows with its text to 200 points and then scrolls. Press `⌘⇧S` to leave the signature out of this reply, or `⌘⇧L` to choose another one. The reply box takes files as the composer does, with its own paperclip, `⌘⇧A` and drop. After a send, or when you open another thread, the signature is there again. The reply box gets the default for "Replies and forwards" of its From address.

## Open from another app

Use a `fax://` link to fill a new message or a search in Fax. In Shortcuts, pass the link to **Open URL**. In AppleScript, use `open location "fax://search?q=has%3Aattachment"`.

- `fax://compose?to=anna%40example.com&subject=Test%20%2B%201&body=One%0ATwo` fills the To, Subject and body fields. You can also set `cc` and `bcc`. All five fields are optional. Use comma-separated ASCII email addresses without display names. The body is plain text.
- `fax://search?q=has%3Aattachment` fills the search field. Press Return in Fax to run it.
- Use percent encoding for values. Encode a space as `%20`. Both `+` and `%2B` give a plus sign. Fax accepts up to 16 KiB for the URL, 8 KiB for the decoded body and 1 KiB for each other decoded value. Fax rejects unknown or repeated fields, including file and attachment fields.
- Open the link while signed in. If the composer, settings or a dialog is already open, close it before you try again. Closing a message filled by a link discards it if you have made no edits. After your first edit, the usual draft rules apply. Use the controls in Fax to send, schedule or discard it.

## From address

If your Gmail account has more than one send-as address, the composer has a From row above To, and the reply box has the From address next to its paperclip. Click it or press `⌘⇧F` to choose another address. Up, Down and Enter move in the list, and Escape closes it.

- **Which address.** A new message starts with the default address of Gmail. A reply, a reply all and a forward start with the first of your addresses in the From, To or Cc of the message that they answer, else with the default address. A draft keeps its From address when it is one of your send-as addresses.
- **Signature.** Each address has its own default signature. A change of the address replaces the signature, unless you edited it or chose it in the signature menu. A signature that you removed with `⌘⇧S` does not come back.
- **Headers.** The mail has `From: "Name" <address>` with the display name of the address, and `Reply-To` when the address has a reply-to address in Gmail. Fax removes line breaks from both headers, as from To and Cc.
- **Addresses that are not ready.** Fax shows only the addresses that Gmail verified.
- **Quota.** Fax reads the addresses and their signatures with one `settings.sendAs.list` request (1 unit) at the start.

## Reply all and forward

Each message of an open thread has reply, reply all and forward links next to its date. The thread header and the row at the end of the thread have the same buttons for the newest message. `r` and the reply box answer the newest message. Reply to an older message, `⌘`-click on Reply and the other answers open the composer, where you can change the recipients. Each link has a random token of the page, as the attachment rows have. A link, a form or a refresh in the mail does not know it, so it cannot open a composer.

- **Reply all** puts the sender, or the Reply-To address, and the other To addresses in To, and the Cc addresses in Cc. Your address and duplicates are removed. An answer to your own message goes to its To and Cc.
- **Forward** has empty recipients and the subject `Fwd: …`. The original follows the header block "Forwarded message" with From, Date, Subject, To and Cc. The attachments of the original are chips that you can remove. Their bytes load in the background, and the footer says "Loading n attachments…" until they are there. Fax does not send before. A file that did not load must be removed before the send. A reply does not carry the attachments.
- **Thread.** Each answer and each forward stays in the thread. It has the thread id, `In-Reply-To` and `References` of the message that it answers.
- **Quote.** The answer has the original below your signature, as Gmail sends it, or above it when you turn on "Put the signature below the quote in replies": an attribution line, a `gmail_quote` block quote in HTML and `> ` lines in the text part. The quote is closed. Click `•••` or press `⌘⇧O` to open it. You can edit it, or remove it with "Remove quote". `⌘⇧S` removes only the signature. The quote goes through the same clean step as pasted HTML and loses the styles of the original. Remote images in it do not load in the editor. The sent mail keeps their URL. A `cid:` image of the original that the mail view showed is in the quote, and goes with the answer as an inline part with its `Content-ID`. If you remove the image or the quote, the part is not sent.
- **Partial thread.** While the bodies of the thread load, the composer says "Loading the original…" and does not send.

## Templates

A template is a text that you save once and insert into many messages. Press `⌘⇧T` in a new message or in the reply box, or click the page button next to the paperclip.

- **Insert.** Type a part of the name to filter the list. Up and Down move the highlight. Enter or a click inserts the template at the caret, with its format. `⌘Z` removes it again. When the caret is in the signature or in the quote, the template goes at the end of your text. Escape closes the list, and the caret is in the text again.
- **Save.** Choose **Save message as template**, the last row of the list. Type a name and press Enter. Fax saves your text as Markdown, without the signature and without the quote. The text in the filter is the first name. Two templates cannot have the same name.
- **Subject.** A save from a new message also keeps its subject. The prompt shows it below the name field, and the list shows it next to the name. To change the subject of a template, write the subject in a message and save the template again with a new name. A reply, a reply all and a forward get their subject from the thread, so a save from them keeps no subject. When you insert a template with a subject into a new message with an empty subject, the template fills the subject. A subject that you typed stays, and the subject of an answer stays. The reply box does not use the subject of a template.
- **Rename and delete.** `⌘R` renames and `⌘D` deletes the highlighted template. The pencil and the trash button of the row do the same. Fax asks before it deletes a template. There is no Undo.
- **No placeholders.** A template is fixed text. It has no fields that Fax fills in.
- **Safe text.** A template goes into the editor through the clean step of pasted HTML. HTML in a template shows as text, and script in it does not run.
- **On this Mac only.** The Gmail API has no method for templates. Fax keeps them in `~/Library/Application Support/fax/templates.json`, with mode 0600. Gmail web and the Gmail apps do not show them, and the templates of Gmail web do not show in Fax. Sign-out keeps the file. See [Privacy](privacy.md).
- **Quota.** Templates make no request to Gmail.

## Signatures

Fax has two kinds of signatures. A Gmail signature is the signature of a send-as address in Gmail settings. Fax reads it and cannot change it. A Fax signature is a signature that you make in Fax.

- **Menu.** Press `⌘⇧L`, or click the signature button in the footer of the composer or the reply box. The menu lists "No signature", the Gmail signatures and the Fax signatures. The check is at the signature of the message. Up and Down move the highlight, and Enter or a click chooses. A choice replaces only the signature block, and your text stays. Press `⌘Z` right after a choice to get the old signature back. A chosen signature stays when you change the From address.
- **Defaults.** On the settings page (`⌘,`), the section "Signatures" has two defaults for each send-as address: "New messages" and "Replies and forwards". Both are the Gmail signature of the address until you change them. Without send-as addresses, the account has one pair of defaults.
- **Below the quote.** Turn on "Put the signature below the quote in replies" to put the signature after the quote in replies and forwards. The sent HTML, the plain-text part and the draft have it there. It is off at the start, as in Gmail.
- **Gmail signatures.** The settings page shows each Gmail signature as text, with a link to Gmail settings. Change a Gmail signature there. Fax reads it again at the next start.
- **Fax signatures.** Click **New signature** to make one, or **Edit** on its row. The editor is the editor of the composer, so Markdown and pasted formats work. A name can have 100 characters, and two signatures cannot have the same name. `⌘↵` saves and Escape closes. **Delete** asks one time. A default that used the deleted signature is the Gmail signature again.
- **Images.** A Fax signature can have an image only from pasted HTML with an `https:` link. Fax does not upload images and refuses `data:` images.
- **Safe HTML.** A Fax signature goes into the editor through the clean step of pasted HTML, as a Gmail signature does. Script in it does not run.
- **On this Mac only.** Fax keeps the Fax signatures, the defaults and the place below the quote in `~/Library/Application Support/fax/signatures.json`, with mode 0600. Gmail web and the Gmail apps do not show Fax signatures. Sign-out keeps the file. See [Privacy](privacy.md).
- **Quota.** Signatures make no request to Gmail. The Gmail signatures come with the send-as addresses.

## Drafts

Fax saves each new message, each answer and the text of the reply box as a Gmail draft. Gmail web and the Gmail apps show the same drafts, and Fax shows the drafts that you wrote there.

- **Autosave.** Fax saves 3 seconds after you stop to type, and at most each 30 seconds while you type. It also saves when you close the message or open another thread. The first save creates the draft (`drafts.create`). Each next save replaces it (`drafts.update`). Fax saves nothing for an empty message, for a message that you did not change, or when nothing changed since the last save.
- **States.** The footer says "Saving…", "Saved", or "Not saved. Retry in N s". A failed save tries again after 5, 15 and 30 seconds, then each minute. When Fax does not know if Gmail created the draft, it looks for the draft before it creates one again. So a failed save does not make a second draft.
- **Send.** A send waits for a save that runs. Then Fax sends the draft with its final content (`drafts.send`), and Gmail removes the draft.
- **Drafts view.** The sidebar has Drafts with the count of your drafts. A row shows the recipients and the subject. Enter or a click opens the draft in the composer. In a thread, a draft shows in red with "Edit draft". "Edit draft" opens a reply to the newest message in the reply box. It opens other drafts in the composer, and also a reply with other recipients, another subject, Cc, Bcc, files or formats that the reply box does not keep. A draft changes no answer, no read mark and no triage. Jev does not sort a thread that has only drafts.
- **Discard.** Press `⌘⇧D` or click the trash button in the footer of the composer. In the Drafts view, press `#` or click the trash button of a row. A selection discards each selected draft. Fax asks first, and the prompt says that Gmail deletes the draft permanently. `drafts.delete` is the only call in Fax that deletes mail permanently. There is no Undo.
- **Round trip.** A draft keeps the recipients, the subject, the text with its format, the signature as you edited it, the quote and its open or closed state, and the files. A private header `X-Fax-Draft` keeps the state that Gmail does not have. A sent mail does not have this header. A draft from Gmail web goes through the clean step of pasted HTML. If it has formats that the editor does not keep, such as colors, tables or images in the text, the footer says what a save loses.
- **Conflicts.** Before each update, Fax compares the draft in Gmail with the last version that it saved. If you changed the draft in another app, Fax asks: open the Gmail version, or keep yours. If the draft was sent or discarded in another app, Fax offers to save your text as a new draft.
- **Quota.** The first save costs 10 units. Each next save costs 20: 5 for a list and 15 for the update. One hour of continuous writing costs about 2,400 units, far below the limit of 6,000 units per minute. Each update uploads the files again. Open costs 20 units. The count costs 1 unit at each sync.

## Undo Send

After `⌘↵`, Fax holds the message for 10 seconds before it sends it. A notice says "Sending…". Press `z` or click **Undo** to stop the send: the message opens again in the composer, with its recipients, text, signature, quote and files. A reply from the reply box opens again in the reply box, when its thread is open. When Gmail accepted the message, a notice says "Sent".

- **Setting.** In the settings (`⌘,`), choose Off, 5, 10, 20 or 30 seconds. Fax writes `"undo_send_seconds"` to `config.json`. Off sends at once, as before.
- **The message is safe.** At `⌘↵`, Fax saves the message as a Gmail draft (`drafts.create` or `drafts.update`). At the end of the hold, it sends that draft (`drafts.send`). Gmail web and the phone show the draft in Drafts while the hold runs.
- **Quit in the hold.** Fax never sends after it closed. The message stays a draft. `~/Library/Application Support/fax/held.json` keeps the draft id and the time of each held message, with mode 0600 and no subject, address or text. At the next start, a notice says that the message was not sent, and `o` opens Drafts. Sign-out deletes the file.
- **Failed send.** The draft stays. The notice says "Not sent. The message is in Drafts", and `o` or **Open** opens the message again.
- **Why in Fax.** The Gmail API has no method to take back a sent message. So the hold is in Fax only, as in Gmail web, where it is in the browser.
- **Quota.** The save costs 10 units, or 20 for a draft that exists (5 for a list and 15 for the update). The send costs 100. Undo costs nothing.

## Outbox

When a send does not get to Gmail because the Mac has no connection, the message goes into the outbox. This is the same for a new message, the reply box, reply all and a forward, also at the end of the Undo Send hold. The composer closes, and the notice says "No connection. The message waits in the Outbox". The sidebar says `Outbox: 2 messages wait`. When Gmail answers with an error, the send fails as before and the message stays in the composer.

- **Send.** When the connection is back, Fax sends the outbox at the same time as the [offline changes](mail.md#offline-changes): after the next good check, a sync, a good action or a wake from sleep. It sends one message after the other, in their order. The sidebar says `Sending 2 messages…`. A message leaves the outbox when Gmail accepts it. The notice says "Sent" for one message, as after a direct send, and gives the count for more messages. When the connection breaks again, the rest waits.
- **Through a draft.** Each message in the outbox has a Gmail draft. A message whose draft was not saved gets its draft first (`drafts.create`). Fax then sends the draft (`drafts.send`). Before a create, Fax looks for a draft with the `X-Fax-Draft` token of the message, so a create that Gmail may have done does not make a second draft.
- **No double send.** Fax marks a message as sending before the request. If it does not know if Gmail sent it, the message stays, and Fax sends the draft again at the next try. A sent draft is gone from Gmail, so Fax does not send it two times: when Gmail no longer has the draft (HTTP 404) on that try, the message counts as sent. So a draft that you discard in Gmail web while its message waits in the outbox after such a try also counts as sent.
- **Refused.** When Gmail refuses a message, for example a recipient that is not valid, the message stays in the outbox and Fax does not send it again. The status line says `1 message refused by Gmail:` and the first error. The sidebar says `Outbox: 1 not sent`, and the list shows the error.
- **List.** `⇧O` or a click on the line in the sidebar opens the list of the outbox. A row shows the subject, the recipients, the state and the time. `j` and `k` move, and `↵` or **Edit** opens the message in the composer, with its files. Fax does not send it from the outbox any more. It saves as a draft at once, and leaves the outbox when that save works, or when you send or discard it. If the composer closes or Fax quits before a save works, the message stays in the outbox, not sent, and the list shows `Not sent: opened to edit`. Edit opens it again. When Fax does not know if Gmail sent the message, the status line says so: look in Sent before you send it again. A message whose request runs now does not open.
- **Quit.** The outbox is in `mail.sqlite`, with the full message and its files (see [Privacy](privacy.md#local-mail)). After a quit and a start, the messages wait again. Sign-out drops them after a warning.
- **Quota.** A message with a draft costs 100 units for `drafts.send`. A message without a draft costs 5 more for `drafts.list` and 20 for each draft that the list reads, then 10 for `drafts.create`.

## Send later

Press `⌘⇧↵` or click **Send later** next to Send, in the composer or in the reply box. Choose "Tomorrow morning" (08:00), "This afternoon" (13:00, before 13:00 only), "Monday morning" (08:00), or type a date and time as `YYYY-MM-DD HH:MM`. The time is in the time zone of the Mac, and the picker shows the zone. A time in the past is not possible. A notice says "Scheduled for …", and `z` or **Undo** cancels the schedule.

- **The message is a Gmail draft.** Fax saves the message as a draft and keeps the draft id, the time and the From address in `~/Library/Application Support/fax/scheduled.json`, with mode 0600 and no subject, recipient or text. Sign-out deletes the file.
- **Fax sends it.** The Gmail API has no scheduled send. When the time comes and Fax is open, Fax reads the draft (`drafts.get`) and sends it (`drafts.send`). Gmail web and the phone show the message as a draft, not as scheduled.
- **Changed elsewhere.** If you changed, sent or discarded the draft in another app after you scheduled it, Fax does not send it. A notice says "A scheduled message changed in a different client. It was not sent.", and `o` or **Open** opens the draft.
- **Late.** At the start and after the Mac wakes from sleep, Fax sends a message that is late by 15 minutes or less, and the notice says the real time. For a message that is later, Fax asks: send now (`s`), change the time (`t`), or keep as a draft (`d`).
- **Scheduled view.** The sidebar shows Scheduled with the count when a message is scheduled. A row shows the recipient, the subject and the time. `↵` opens the message in the composer and cancels the schedule, as in Gmail web. `t` changes the time, `s` sends now, and `⌫` cancels the schedule. The message then stays a draft.
- **No double send.** Fax marks a message as sending before the request. If it does not know if Gmail sent it, it reads the draft before it tries again. A sent draft is gone from Gmail, so Fax does not send it two times.
- **Quota.** The schedule costs the save of the draft: 10 units, or 20 for a draft that exists. The send costs 160: 60 for `drafts.get` and 100 for `drafts.send`. The Scheduled view reads each message once, for 60 units.
