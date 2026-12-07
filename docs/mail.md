# Mail

## Gmail labels

The sidebar shows Starred, Sent, Trash, Spam and All Mail below the inbox group. All Mail has each thread except spam and trash, as in Gmail. The sidebar lists your own Gmail labels under "Labels", with the colors from Gmail. A click on a label loads its 50 newest threads, archived mail included. Jev does not sort these threads. An open thread shows its labels as pills. Fax reads the label list at each sync, at the same time as the thread list.

- **Create.** Click `+` at "Labels" or press `⇧L`. Type a name, pick a color if you want one, and press Enter. A slash nests a label: `Clients/Acme` shows as "Acme" below "Clients". In the label picker (`l`), type a name that no label has, and the last row creates the label and adds it to the open thread or to the selection, as in Gmail web.
- **Rename.** Point at a label in the sidebar and click the pencil, or open the label and press `⇧R`. You can also change its color. The nested labels get the new name too, as in Gmail web. The new name shows at once. If Gmail refuses it, the old name comes back and the status line says why.
- **Delete.** Click the trash icon of the label, or open the label and press `⇧D`. Fax asks first. Gmail takes the label off each conversation, and the conversations stay. You cannot undo a delete. When the open view is that label, Fax goes to the inbox. Nested labels stay, with their full names.
- Fax refuses an empty name, a name with an empty part between slashes, a name of a Gmail system label such as Inbox, a name that a label has already (in upper or lower case), and names that start with `Fax/`. Fax keeps its categories in the `Fax/*` labels, so it does not show them under "Labels" and you cannot rename or delete them in Fax. If you rename or delete one in Gmail web, Fax makes it again at the next sync.
- A change in Fax shows in Gmail web at once. A change in Gmail web shows in Fax at the next sync (`⌘R`). Each create, rename and delete is one request of 5 quota units. A rename with nested labels is one request for each label.

## Filters

Press `⇧F` or click the funnel at the bottom of the sidebar to see your Gmail filters in plain words, such as "From billing@example.com → Apply the label Receipts, skip the inbox". The list is one request of 1 quota unit. Gmail applies a filter on its server to new mail, so it works in each client and while Fax is closed. Fax asks for the permission `gmail.settings.basic` only to create a Gmail filter for the sender of a smart filter (see [Smart filters](triage.md#smart-filters)). It does not change or delete a filter. Use Gmail on the web for that: Settings › Filters and Blocked Addresses.

A version of Fax before this permission has a token without it. Then Fax says "Fax needs a new permission. Sign in again." and shows the sign-in screen. It keeps the triage answers, the smart filters, the action log and the contacts on your Mac for the next sign-in. Fax saves no draft until you sign in again. A message in the hold of Undo Send, or a message that you schedule, is only in Fax when its save fails this way. So Fax does not show the sign-in screen for it. The send fails and Open brings the message back, or Fax tries the schedule again. The update check does not need the sign-in and continues.

## Search

Press `/` or click the magnifier in the header of the list to open the search field. Enter sends the query to Gmail unchanged, so each Gmail search operator works: `from:`, `to:`, `subject:`, `has:attachment`, `in:`, `label:`, `is:unread`, `older_than:`, `"exact phrase"`, `OR` and the others. The results are a view of their own with the title `Search: <query>`. The field stays open after Enter, so that you can change the query. `Esc` leaves the field, and a second `Esc` goes back to the view before the search. The arrow button in the header does the same.

- **Spam and trash.** As in Gmail web, a search leaves out spam and trash. A query with `in:spam`, `in:trash`, `label:spam`, `label:trash` or `in:anywhere` includes them.
- **Errors.** When Gmail refuses a query, the status line shows the error of Gmail, the field stays open and the list says "Gmail did not accept this search".
- **Jev.** A search does not start Jev.
- **Actions.** Each thread action works in the results. A thread that you archive stays in the results, unless the query has `in:inbox`. A thread that you delete or mark as spam leaves them, unless the query includes the trash or the spam. Other changes, for example a read mark in a search for `is:unread`, show at once, and the thread stays until the next sync.

### Search palette

Press `⌘K` to open the search palette over the window. Type a query. The palette shows the threads that Fax has in memory at once, at each key. After a pause of 300 ms, Fax sends the same query to Gmail unchanged. The results of Gmail go below the local results when they arrive. A row is never shown twice, and no row moves, so the highlighted row stays under the cursor. The line at the bottom says "Searching Gmail…", the number of results from Gmail, or the error of Gmail. A new key drops the request of the old query.

- **Keys.** `↓` / `↑` or `⌃N` / `⌃P` move. `↵` opens the thread. `Tab`, or `↵` on a filter row, completes the filter. `⌘↵` opens the results view `Search: <query>` with all results of Gmail. `Esc` or a second `⌘K` closes the palette, and the focus goes back to where it was.
- **Open.** A thread of the open view opens in place. Another thread opens in the results view of the query, at the top of its list, also when Gmail does not list it. `Esc` on the list then goes back to the view before the search.
- **Filters.** With an empty field, the palette shows the section "Filters": each operator that the local search and Gmail both know, with an example. `↵` or a click puts the operator into the field, with the cursor after the colon. When the last word starts the name of an operator (for example `fr`), the operator row shows above the threads. The first thread keeps the highlight, so `↵` opens it, and `Tab` completes the operator. After an operator, the rows show values from the loaded mail: the senders for `from:` and `to:`, your labels for `label:`, and the values of `in:`, `is:` and `has:`. The operators that apply show as chips below the field. An unknown or invalid operator gets no chip.
- **Marks.** A row marks the words of the sender, the subject and the text line that a word of the query starts.
- **Local matches.** Each word of the query must be the start of a word in the sender, the subject, the snippets or a loaded body, without case and without accents. Threads from the sender come first, then from the subject, then from the text, and then the newest first. The local search knows `from:`, `to:`, `subject:`, `is:unread`, `is:starred`, `has:attachment`, `label:`, `in:inbox`, `in:sent`, `in:starred`, `in:drafts`, `in:spam`, `in:trash` and `in:anywhere`, and `after:` and `before:` with a date as `2026/01/31` or `2026-01-31` (the start of that day in local time. Gmail can use another time zone, so a thread near midnight can differ). A query with another operator, a `-` term, quotes, parentheses or `OR` shows the results of Gmail only, and the palette says so.
- **What is in memory.** The threads of the open view (at most 300) and of the views that you opened before (at most 500). A thread from a sync has its headers and its snippet. Its bodies are in memory only after you opened it. So the local results are good for recent mail. Old mail comes from Gmail.
- **Not in the palette.** The palette does not start Jev, has no thread actions and no commands, and leaves out spam and trash unless the query names them. In the composer and in the reply box, `⌘K` adds a link. Press `Esc` first to leave the reply box. The palette does not open over the composer or a dialog, the feedback dialog included. `⌘⇧I` closes the palette and opens the feedback dialog.
- **Quota.** A Gmail search of the palette is one `threads.list` with `maxResults` 10 (10 units), and 40 units for the headers of each result that Fax does not have in memory: 10 to 410 units. The bodies load only when you open a thread (120 units).

## Older threads

A view loads 50 threads first. When you scroll to 30 rows before the end of the list, or move there with `j` or `↓`, Fax loads the next page of 50 with the `nextPageToken` of Gmail. Loading rows show at the end of the list while it loads. Paging goes on until Gmail sends no token, in the inbox, in each label, in All Mail and in the results of a search. The views of Jev (Action required, Everything else, the categories) show the first page only and do not page.

- **Memory.** The list of thread ids grows with each page, about 100 bytes for each thread. The data of at most 300 threads stays in memory: the first page, the open thread and the threads nearest to the top row in view. The other rows lose their data and show as loading rows. When such a row comes within 30 rows of the top row in view, Fax loads it again (40 units for each thread). The list lays out only the rows in view, so a list of 100,000 threads stays fast.
- **Sync.** `⌘R` and each view change list as many threads as the view has, at least 50 and at most 500, in one request. 500 is the maximum of `maxResults`. The sync then fetches the threads that are new or that changed, in the first page, near your place and among the threads that have data. Rows that are far from your place load when you come near them. So a sync costs 10 units for the list, and 40 for each thread that it fetches, at most about 400 threads.
- **Longer lists.** When the view has more than 500 threads, the threads after the 500 keep their places from the last list. The last thread of the new list that the old list has too marks where the old list goes on. A thread above that place that the new list does not have left the view. So the list has no gap and no thread twice, and the open thread and your place stay. The token for the next page stays the token after the last page. The sync does not see changes after the first 500 threads, until you open the view again.
- **View change.** Fax keeps the page token of the open view only. A view that you open again shows the first 500 threads of its last list at once, and its sync gives a new token.
- **Inbox sections.** Jev sorts the first page of the inbox, the 50 newest threads, as before. The threads of later pages go to the section "Older", in the order of Gmail. So a scroll through old mail starts no Jev request.
- **Actions.** Actions and Undo work on each row that has data, also far down the list. Undo puts a thread back in its place in the list. A page or a reload of rows does not change that place.

## Empty inbox

When a sync of the inbox ends without an error and lists no thread, the list shows **Inbox zero** in place of the rows. It stays while the next check for new mail runs, and goes away when new mail comes. It does not show while the first sync loads (the list shows loading rows), after a sync that failed (the error is in the status line), or in another view. An empty label view or search shows its own text.

## Mail rendering

A WKWebView shows the mail of the open thread. Mail is untrusted, so the view has these rules:

- JavaScript is off.
- A Content-Security-Policy blocks all network loads except `https:` images. An `http:` image does not load.
- **Show images in mails** in the settings (`⌘,`) is on by default. Then an open mail loads its remote `https:` images: `img`, `srcset` and CSS images such as `background-image`. Off, the page permits no remote image. The image button in the thread header hides or shows the images of the open thread only. The setting is `"show_images": false` in `config.json`. A file without the field means on. A change applies to the open thread at once.
- A thread in Spam never loads remote images, with the setting on or off, and has no image button. A thread in Trash follows the setting.
- A closed message and a hidden quote are not in the page. Their images load only when you open them.
- An image request sends no referrer (`no-referrer`). The mail view has its own web view storage that macOS does not save, so an image host gets no cookie of an earlier session.
- A click on a link opens the default browser.
- HTML mail shows on a white page in light mode. In dark mode, a layer over the mail inverts the lightness of each color and keeps its hue: a white background becomes the dark page, dark text becomes light, and a colored button keeps its color family. Images, and a block with a background image together with its text, are above the layer and show their own colors. The layer is CSS of the page (`DARK_FILTER` in `theme.rs`), so it needs no script, does not change the mail, and follows a change of the macOS appearance at once. The colors button (palette icon) in the thread header shows the original colors of the open thread on a white card. A click on it again, or another thread, shows the dark colors. Plain-text mail uses the app colors.
- Limits of dark mode: an image with a transparent background and dark lines, such as a logo, can be hard to see on the dark page. An emoji and a background image that the mail sets through a class of its style sheet are inverted. Mail with its own dark design becomes light. Use the colors button for such mail.
- A `cid:` image shows when it is a PNG, JPEG, GIF or WebP file of at most 5 MB, and the images of one thread together are at most 20 MB. Fax checks the type from the bytes, and puts the image into the page as a `data:` URL before the page loads. An SVG part never goes into the page, because SVG can hold script and links. Fax lists it as an attachment.

## Conversation view

- **Closed messages.** A thread opens with its newest message, its unread messages and its drafts open. In the results of a search, the messages whose sender or text contains each word of the query are also open. Each other message is one row: the sender, the start of its text, a paperclip when it has files, and the date. A click on a row opens the message. A click on the header of an open message closes it, but the last open message stays open. `;` or the button in the thread header opens each message, and when each one is open, closes all but the newest. A closed row has no reply controls. Open the message to answer it, or use `r`, `a` or `f` for the newest message.
- **Recipients.** Below the sender, an open message shows its `to`, `cc` and, on mail that you sent, `bcc` recipients on one line, with `me` for your address and `+N` for the names that do not fit. A click on the line shows each recipient with the address, and a closed row of a message that you sent shows its recipients after your name.
- **Place.** When a thread opens, the view shows the first open message that is unread, or else the newest message. After a click on a control, the view shows that message or that control at the top.
- **Hidden quotes.** Fax hides the quote at the end of a message: the earlier message that a reply quotes, with its attribution line ("On … wrote:"). `•••` shows it below the control and hides it again. Fax finds the quotes of Gmail (`gmail_quote`), Apple Mail (`blockquote type=cite`), Outlook (`#appendonsend`, `#divRplyFwdMsg`, the header block with From and Sent), Yahoo (`yahoo_quoted`) and Thunderbird (`moz-cite-prefix`), and in plain text an attribution line with `>` lines to the end. A quote with text of the author after it or between its parts stays, a forward stays, and a message that is only a quote stays. Reply, reply all and forward quote the complete message.
- **Session only.** Fax keeps the open messages and the open quotes of each thread until it quits. A message that arrives in the open thread is open. No file keeps the state.
- **No script.** The mail view has no JavaScript. Each control is a link with the token of the page, so a mail cannot make a control. A click loads the page again from a `data:` URL whose fragment is the message or the control.

## Attachments

The attachments of a message show as rows below its body: an icon for the type, the name and the size. An image that the mail shows with `cid:` has no row. A calendar file shows once: when an invite has the inline calendar part and an `.ics` file with the same size and bytes, only the file with the name shows. An `.ics` file with other content shows as well. The paperclip button in the thread header and the key `v` open the file list of the thread.

- **Preview** (a click on the row, `↵` in the file list, or `Space` when the filter of the list is empty) shows the file in the Quick Look panel of macOS. In the file list, `↑` and `↓` show the next or the previous file. `↵`, `Space` or `Esc` closes the panel, and a second `Esc` closes the list. The bytes load as for "Open", and the row in the file list shows `Loading…` meanwhile. The panel opens when the file is there. Fax writes the file to a private folder in the temporary folder of macOS (`fax-preview`, mode `0700`, the file `0600`) and removes it when the panel closes, when you go to another file or thread, when the list closes and when Fax quits. Quick Look draws the file in its own process and does not open it with an app, so each type can show, also those that "Open" refuses. With `FAX_PREVIEW_LOG=1` in the environment, Fax writes each step of the panel to stderr, without names and paths. The chips of the files of a new message and of the reply box have a preview too. See [Writing](writing.md#new-messages).
- **Open** (a Command-click on the row, or `⌘O` or the open button of a row in the file list) writes the file to a private folder in the temporary folder of macOS and opens it with the default app. Only pictures, movies, sounds, PDF, text and Office documents without macros, mail and calendar files open. These are the groups that Safari opens after a download with "Open safe files", without archives, HTML and SVG. Fax does not open other files, such as apps, scripts, installers, disk images, `.command`, `.terminal`, shortcuts and archives. Save them and open them in Finder.
- **Save** (the download button of the row, or `⌘↵` in the file list) writes the file to `~/Downloads`. A file with the same name stays: the new one gets a number, as in `report (1).pdf`. A notice shows the name and "Show in Finder" (`⌥⌘R`), and the status line shows the path.
- **Names.** A file name from a mail is not a path. Fax removes directory parts, control and text direction characters, colons and leading dots, and limits the name to 200 bytes.
- **Quarantine.** Fax marks each file that it writes as downloaded from the internet (`com.apple.quarantine`), as Safari does. So Gatekeeper checks an app or an installer when you open it from Finder.
- **Safety.** A row is a link with a random token that each page gets anew. A link in the mail cannot know it, so it cannot open or save a file. The rows are outside the part of the page that holds the mail, so the styles of the mail cannot change or cover them.
- The status line shows `Saving report.pdf…` while the bytes load, and the error if a load fails. The bytes go to the file at once and leave memory.

## Calendar invites

A mail with a calendar invite shows a card below the subject: the title, the time, the place, the organizer and the guests. The card is part of the app, not of the mail page. Fax reads the `text/calendar` part of the mail, or else an `.ics` file of it, and shows its text as text. Fax does not open a link of the invite, does not load anything from it and does not show its description: the mail below the card has the text of the organizer.

- **Answer.** Accept (`⇧A`), Maybe (`⇧T`) and Decline (`⇧N`), or the buttons of the card. The card marks the answer at once. Fax then sets your answer in your primary Google Calendar, and Google Calendar sends it to the organizer. If Google Calendar refuses it, the card shows the answer from before again, and the status line shows the error. While an answer is on its way, the card takes no other answer.
- **Your answer.** When you open the invite, Fax finds its event in your Google Calendar once and marks the answer that the calendar has, also an answer from another app.
- **Time.** The card shows the time in the time zone of your Mac. When the event has another zone, the time in that zone follows in brackets, such as "Thu 10 Dec 2026, 14:30 – 15:00 (08:30 – 09:00 Eastern Standard Time)". Fax gets the offset of the zone from the invite (`VTIMEZONE`), or else from the event in your Google Calendar. When it has neither, the card shows the time of the invite with the name of its zone.
- **No buttons.** The card shows a short note instead of the buttons when the sign-in does not have the calendar permission (sign in again, see [Privacy](privacy.md#calendar-invites)), when the Google Calendar API is off for the Google client (see [Setup](setup.md#google-setup)), when the event is not in your Google Calendar (for example, Gmail did not add it), when the calendar has the event but not as an invite to you, and when the invite changes one event of a series. Then answer in Google Calendar.
- **Kinds.** Only an invite (`METHOD:REQUEST`) has buttons. A cancelled event (`METHOD:CANCEL`) shows the card with the title struck through and no buttons. An answer of a guest (`METHOD:REPLY`), another method, and a calendar file without a method show no card. The part stays a file of the mail.
- **Time.** A time in UTC shows in the time zone of your Mac. A time with a time zone shows in that zone, with its name, such as `10:00 – 11:30 (Europe/Berlin)`. Fax does not convert it.
- **Limits.** Fax reads a calendar part of at most 256 KB and 5,000 lines. It skips a line longer than 8 KB, and shows at most 100 guests (the card names three and counts the others).

## Thread actions

The header of an open thread has buttons for archive, spam, delete, the read mark, labels and the star. Their tooltips name the key. On a row, archive, delete and the read mark show when the pointer is on it. A click on them does not open the thread.

- **Archive** removes `INBOX`. A thread that is not in the inbox has "Move to inbox" instead.
- **Delete** moves the thread to the trash (`threads.trash`). In Trash, the button is "Move to inbox": it takes the thread out of the trash and adds `INBOX`.
- **Report spam** adds `SPAM` and removes `INBOX`. In Spam, the button is "Not spam".
- **Star** puts the star on the newest message, as Gmail does. Unstar removes the star from each message.
- **Labels** (`l`) opens a list of your own labels. Type to filter it. Enter adds or removes the highlighted label, and Esc closes the list.

Each change shows at once. If Gmail refuses it, the thread goes back as it was and the error shows in the status line. After each action, a notice at the bottom of the list offers "Undo" for 6 seconds. Jev does not label a thread again after you archive it, delete it or mark it as spam.

### Offline changes

When a request of an action does not get to Gmail (no network, no DNS, a timeout), the change stays in Fax and waits. The sidebar says `Offline. 3 changes wait`. Archive, move to inbox, delete, restore from Trash, spam, not spam, the read mark, the star and labels wait in this way, also as bulk actions. The read mark of a thread that you open waits too. When Gmail answers with an error, the thread goes back as before.

- **Queue.** Fax keeps the waiting changes in `mail.sqlite` (see [Privacy](privacy.md#local-mail)). After a quit and a start, the changes show again, and a sync does not show the old state of their threads.
- **Move to inbox.** A thread that you moved to the inbox shows in the inbox list at once, above the first thread with an older newest message. Gmail does not list it yet, and a sync does not remove it while its change waits. Undo, or a refusal by Gmail, takes it out of the list. After the change went to Gmail, the next sync lists the thread in the order of Gmail.
- **Send.** After the next good check, a sync, a good action or a wake from sleep, Fax sends the changes one after the other, in their order. The sidebar says `Sending N changes to Gmail…`. A change goes from the queue when Gmail accepts it. When the connection breaks again, the rest waits.
- **Pairs.** A change that cancels a waiting change of the same thread, for example star and then unstar, takes both out of the queue and sends nothing, also after a quit and a start. Fax compares the labels of each message before the first change and after the second.
- **Undo.** Undo of a waiting change takes it out of the queue and sends nothing. When Fax sends the change at that time, it sends the inverse after it.
- **Errors.** When Gmail no longer has the thread (HTTP 404), the change goes without a message. When Gmail refuses a change, the thread goes back as it was and the status line says `2 changes refused by Gmail:` and the first error.
- **Order.** An action on a thread that has a waiting change also waits, so that Gmail gets the changes in the order that you made them.
- **Messages.** A message that you send without a connection waits in the [outbox](writing.md#outbox), and goes to Gmail at the same time.

## Selection and bulk actions

Select several conversations and use the keys of the thread actions on all of them.

- **Select.** `x` selects or deselects the open row. `⇧J` / `⇧K` (or `⇧↓` / `⇧↑`) extend a range from there. They do not open the threads, so they load no bodies and mark nothing as read. `⌘`-click selects or deselects one row, `⇧`-click selects the range to a row, and `⌘A` selects each row of the view that has data. A plain click opens a thread and clears the selection. `Esc` clears it.
- **Rows.** A selected row has a tint and a checked box. The box shows on hover, and on each row while a selection exists.
- **Panel.** While a selection exists, the detail pane shows "N conversations selected" and the actions with their keys. An action that changes none of the selected threads is off and says why, for example "Not in the Inbox". When the view has more pages, the panel says that only the loaded rows are selected.
- **Actions.** `e` archives, `⇧E` moves to the inbox, `#` deletes, `!` reports spam, `⇧I` and `⇧U` mark as read and unread, `s` stars and `l` opens the label picker. Each action changes only the threads that it applies to: archive takes the threads of the inbox, a star and a label go on the threads that do not have them, and when each thread has them, `s` and the label remove them. When each selected thread is in the trash, `#` moves them to the inbox. When each one is spam, `!` marks them as not spam. In the label picker, a dash shows a label that only some of the threads have.
- **Rules.** The selection belongs to the open view. A sync and a next page keep it. A thread that leaves the view leaves the selection. A view change or a new search clears it. In All Mail and in a search, the archived threads stay and stay selected.
- **Undo and failures.** One notice and one Undo cover the whole set. Undo before the requests are done stops the requests that did not go yet. When Gmail refuses some threads, only those go back as they were, and the notice says how many failed, for example "12 conversations archived. 2 failed". The status line has the first error. When the connection is down, the threads that did not go wait in the [offline queue](#offline-changes). Undo takes them out.
