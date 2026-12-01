# Rules for agents

## Look at the UI before you report

Headless tests do not show pixels. If you change the UI, you must look at it.

1. Render the scenes that your change affects, in dark and in light.
2. Open each image and look at it. Look for overlap, clipped text, wrong colors or contrast, bad alignment, wrong spacing and popups in the wrong place. The colors and sizes must match the Vendure design tokens in `src/theme.rs` (`vendurehq/design`, branch `v3`, commit `6ee6cf25ea848d14ac59db84b06d5eef6b8c451b`).
3. Fix what is wrong. Then render again.
4. If your change adds a UI state, add a scene for it, or change a scene.
5. In your report, name each image that you looked at.

## Command

```sh
scripts/screenshot <scene>... [--light | --both] [--out <dir>]
scripts/screenshot all --both
```

The script builds the app, starts it once for each image and writes `<dir>/<scene>-<dark|light>.png`. The default directory is `screenshots/`. Git ignores it. Do not commit images. The exit status is 1 if an image is missing.

A capture runs in the background. Its window is outside all displays, it does not take the focus, and it has no Dock icon. So you can render while the developer works. The command must run outside the agent sandbox, because the sandbox blocks the window server.

To see a scene without a capture, start the app yourself and close it when you are done:

```sh
cargo run -- --demo <scene> [--light]
```

## Scenes

A scene is a named UI state of the app with fixture data. The app reads no configuration, no keychain and no network in a scene.

| Scene | State |
| --- | --- |
| `inbox` | The inbox with both sections, no thread open |
| `thread` | An HTML mail open |
| `thread-text` | A plain-text thread with three messages open |
| `thread-group` | A mail from a Google group: the name of the sender starts with a quote, and the avatar shows the first letter |
| `thread-wide` | The HTML mail open in a window of 1720 × 900 points, with text in the reply box: the parts of the thread view have the same edges |
| `compose-empty` | A new, empty message |
| `compose-filled` | Chips in To and Cc, a subject, a body with each Markdown format, the signature |
| `compose-chips` | Six chips on four lines in To, one with a long address that truncates, and an invalid address in red |
| `compose-long-top` | A long body at the top of its scroll range. The signature is below the visible part |
| `compose-long-middle` | A long body in the middle of its scroll range. The footer cuts the signature |
| `compose-long` | A long body and the signature, scrolled to the end, between the fixed header and footer |
| `compose-link` | The link field (`⌘K`) open below the body, with a URL typed |
| `compose-markdown` | Markdown typed key by key, with `⌘I`, with `⌘K` and no selection, and with `_italic_` and `__bold__` |
| `compose-suggestions` | `an` typed in To, with the suggestions open |
| `compose-discard` | The prompt to discard the message, after `⌘⇧D` |
| `reply` | Text in the reply box of an open thread, with the signature below it |
| `reply-no-signature` | The `reply` scene after `⌘⇧S` removed the signature |
| `thread-actions` | An open thread, with the action buttons in its header |
| `row-hover` | The hover actions of one row, with another thread open |
| `star` | A thread starred with `s`: the star in its row and in the header, and the notice with Undo |
| `notice` | A thread archived with `e`. The next thread is open, and the notice shows |
| `labels` | The label picker (`l`) with `i` typed in the filter |
| `trash` | A thread deleted with `#`, then the Trash view with that thread open |
| `spam` | The Spam view with a spam thread open |
| `loading` | The inbox while a sync loads it and no thread has data: loading rows only |
| `loading-rows` | The inbox while a sync loads it: four rows with data, the other rows load |
| `search-field` | The search field (`/`) with a query typed |
| `search-run` | The results of a search, with the field still open |
| `search` | The results of a search after `Esc`: the title with the query, the back button, a thread open |
| `search-empty` | A search without results |
| `search-refused` | A query that Gmail refused: the field open, the error in the status line |
| `search-archive` | A thread archived with `e` in the results. It stays, and the notice shows |
| `all-mail` | All Mail with an archived thread open |
| `inbox-older` | The inbox with 52 threads, scrolled to the end: the section "Older" |
| `loading-more` | The inbox scrolled to the end while its next page loads |
| `reply-quote-open` | A reply with text, and its quote of the newest message opened with `⌘⇧O` |
| `reply-all` | Reply all (`a`): the composer with the sender in To, the others in Cc, and the quote |
| `reply-older` | Reply all from the control of the first message, with its quote open |
| `forward` | Forward (`f`): empty To, `Fwd:` subject and the open forwarded header block |
| `forward-attachments` | A forward of a mail with attachments: the files of the original as chips |
| `attachments` | A mail with five attachments of different types, one with a long name, below its body. Paperclips in the rows |
| `attachments-list` | The file list (`v`) of that mail |
| `inline-image` | An HTML mail with an inline `cid:` image and one attachment |
| `attachment-busy` | The file list while a save loads its bytes |
| `attachment-saved` | The notice after a save to Downloads, with "Show in Finder" |
| `compose-attachments` | A new message with three files as chips below the body, one with a long name, and the total size |
| `compose-attachments-large` | A new message with files above the limit of Gmail: the total and the note in red |
| `forward-attachments-loading` | A forward whose first file loads and whose other file did not load |
| `forward-inline` | A forward of the HTML mail with an inline image, scrolled to the end: the image in the quote, the other file as a chip |
| `reply-attachments` | Text in the reply box and two files as chips below it |
| `select-one` | One row selected with `x`: the panel for one conversation |
| `select` | Three rows selected with `x` and `⇧J`: the checkboxes, the tint and the panel with the actions |
| `select-labels` | The label picker (`l`) for two selected threads |
| `select-archive` | Two selected threads archived with `e`, and the notice with Undo |
| `select-all-mail` | All Mail with each row selected with `⌘A`, and actions off with their reason |
| `drafts` | The Drafts view with its count, a draft open |
| `drafts-discard` | The prompt of `#` in the Drafts view |
| `draft-thread` | A thread with a draft of a reply: the draft in red, with "Edit draft" |
| `draft-open` | A reply draft opened from Drafts in the composer, with its quote closed |
| `draft-foreign` | A draft from Gmail web with a table and a color, and the warning of the lost formats |
| `draft-saved` | A new message after a save: "Saved" in the footer |
| `draft-retry` | A new message after a failed save: "Not saved. Retry in N s" |
| `draft-changed` | The prompt for a draft that changed in another app |
| `draft-gone` | The prompt for a draft that another app sent or discarded |
| `draft-discard` | The prompt of `⌘⇧D` for a saved draft: Gmail deletes it permanently |
| `reply-draft` | Text in the reply box after a save |
| `smart-view` | The view of the smart filter "Trips", which is on and adds the label Travel, with the flight open |
| `smart-preview` | The view of the smart filter "Money" in preview, with the probabilities of Jev |
| `smart-more` | "More like this" (`m`) on an open thread: the filters and "New smart filter…" |
| `smart-new` | A new smart filter from an open thread, with the suggested description, a name typed and the chip that makes a label with that name |
| `smart-editor` | The editor of "Trips" (`⇧M`): description, example, mode and label |
| `smart-not-this` | "Not this" (`n`) on a wrong match of "Trips": the thread leaves, and the notice with Undo |
| `smart-jev-off` | The smart filters after the Jev key was removed: the section says that they need Jev |
| `smart-log` | The action log of smart filters (`⇧H`): a change that hides mail and a label change |
| `smart-log-undone` | The action log after Enter: the first change is undone |
| `smart-hide-editor` | The editor of "Builds", which skips the inbox and marks as read |
| `smart-gmail-filter` | The Gmail filter for the sender of "Builds" after `⌘⇧G`: the Filters dialog with the new filter |
| `smart-sync-off` | The sync dialog (`⇧Y`) with sync off: where Fax stores the message, and Turn on sync |
| `smart-sync-waiting` | A change from another Mac waits: the line with Review below "Smart filters" |
| `smart-sync-review` | The review of that change: a changed filter and an added filter with a hiding action |
| `smart-sync-conflict` | The review when both Macs changed "Trips": both versions and the choice |
| `smart-sync-unclear` | Two newest sync messages: nothing changed, and the list to review |
| `smart-sync-turn-off` | "Turn off sync" (`t`): the message that goes to the Trash, and the label |
| `label-create` | The label picker with a name that no label has: the row "Create label" |
| `label-created` | That label after Enter: on the thread, in the sidebar, and the notice with Undo |
| `label-new` | The dialog for a new label (`⇧L`) with a nested name and the colors |
| `label-taken` | The dialog for a new label with the name of a label that exists, and the error |
| `label-nested` | Two nested labels below "Clients" in the sidebar, with "Clients" open and its controls |
| `label-rename` | The dialog to rename the open label (`⇧R`), with its color chosen |
| `label-delete` | The dialog that asks before it deletes the open label (`⇧D`) |
| `label-deleted` | The inbox after the delete of the open label, with the notice |
| `filters` | The Filters dialog (`⇧F`) with the filters of the fixture |
| `profile-long` | A long name and a long address of the account at the top left of the sidebar: both truncate |
| `profile-no-name` | An account without a name: only the address, on one line |
| `profile-photo` | The account with a photo: an invented image in a circle, in place of the initial |
| `setup` | The setup screen without a Google client: the steps and the empty fields |
| `setup-filled` | The setup screen with a client ID and a masked secret typed |
| `jev-off` | The inbox without a Jev key: "Jev is off. Add key" in the sidebar |
| `jev-key` | The Jev dialog (`⌘,`) without a key, with a masked key typed |
| `jev-key-saved` | The Jev dialog with a key in the keychain: Remove key |
| `update` | A check with `⌘⇧U` found a newer version: the notice in the sidebar |
| `update-settings` | The settings dialog (`⌘,`) after that check: the version, the automatic check and Check now |
| `update-installing` | The notice while an update downloads and Fax checks it |
| `update-installed` | The notice after the install: Restart |
| `update-link` | An update that Fax cannot install, for example from a read-only place: the reason and the release page |
| `setup-file-settings` | The settings dialog with the Google client (Sign out, Remove) and the setup file (Import, Export) |
| `setup-file-export` | The export of a setup file (`⌘S`): the parts to choose and the warning about the secrets |
| `setup-file-import` | The confirmation of an import (`⌘O`) in the settings: the client ID, the masked secret and key, what it replaces |
| `setup-file-import-setup` | The confirmation of an import on the setup screen: it adds the Google client |
| `setup-file-error` | An import of a file with an unknown field: the error |
| `undo-send` | A new message after `⌘↵` with an Undo Send time of 10 s: the composer closed, and the notice "Sending…" with Undo |
| `undo-send-reopened` | That message after `z`: the composer open again with its content, and the notice |
| `undo-send-failed` | A reply after the hold, whose send failed: the notice "Not sent" with Open |
| `undo-send-quit` | The start after a quit while a message was in the hold: the notice with Open |
| `undo-send-settings` | The settings dialog (`⌘,`) with the Undo Send time 20 s |
| `compose-from` | A new message after `⌘⇧F` chose billing@example.com: the From row and the signature of that address |
| `compose-from-list` | The list of the From addresses (`⌘⇧F`) in a new message, with the second address highlighted |
| `reply-from` | Text in the reply box of a mail to billing@example.com: the From address and its signature |
| `reply-from-list` | The list of the From addresses (`⌘⇧F`) of the reply box |
| `schedule-picker` | The Send later picker (`⌘⇧↵`) of a new message, with a date and time typed: the quick choices, the zone and the line about the limits |
| `schedule-reply-picker` | The Send later picker of the reply box, in a dialog |
| `schedule-notice` | A new message after Send later with "Tomorrow morning": the notice "Scheduled for" with Undo |
| `scheduled` | The Scheduled view with two scheduled messages, one with another From address |
| `scheduled-time` | The picker of a new time (`t`) in the Scheduled view |
| `schedule-late` | The start three hours after the time of a scheduled message: the question "Send now, change the time, or keep as a draft" |
| `schedule-changed` | A scheduled draft that changed in another app, at its time: the notice with Open |
| `thread-collapsed` | A Gmail thread of three messages in All Mail: two closed rows, the newest message open, its quote hidden behind `•••` |
| `thread-expanded` | That thread after `;`: each message open, each quote hidden |
| `thread-quote-open` | That thread after a click on `•••` of the newest message: the quote below the control, at the top of the view |
| `thread-quote-apple` | A reply from Apple Mail (`blockquote type=cite`) with its quote hidden |
| `thread-quote-outlook` | A reply from Outlook (`#divRplyFwdMsg`) with its quote hidden |
| `thread-quote-text` | A plain-text thread with `>` quotes after `;`: each quote hidden |
| `thread-inline-answer` | A plain-text inline answer: the quoted lines and the answers show |
| `thread-forward` | A forward: the forwarded message shows |

`cargo run -- --scenes` lists them.

## Add a scene

Add an entry to `SCENES` in `src/ui/scenes.rs`. A scene is a name and a list of steps:

```rust
Scene {
    name: "compose-cc",
    steps: &[Press("c"), Press("cmd-shift-c")],
},
```

The steps are `Open(thread id)`, `Press(key)`, `Type(text)`, `Body(markdown)`, `Scroll(fraction)`, `Hover(thread id)`, `View(label id)`, `Loading(n)`, `AllMail`, `Older(n)`, `ListEnd`, `More`, `Fail(error)`, `Signature(html)`, `Script(js)`, `Expect(js)`, `Page(js)`, `Click(selector)`, `Add(thread)`, `Sends(markdown, sig)`, `Native(key)`, `Busy(name)`, `Attach(name, size)`, `Fails(name)`, `Link(path)`, `Mail(lines)`, `Filters`, `Filter(id)`, `Setup`, `JevOff`, `Sync(kind)`, `Drafts`, `OpenDraft(id)`, `Save`, `SaveError(error)`, `Elsewhere(gone)`, `UndoSend(seconds)`, `Release`, `Unsent(n)`, `Aliases`, `Clock(seconds)`, `Scheduled`, `Changes(draft id)`, `SetupFile(text)`, `Update(state)`, `Wide`, `Profile(name, address)` and `Photo`. `Hover` shows the hover actions of a row, because a capture has no pointer. `View` opens the view of a Gmail label id, such as `TRASH`. In a scene, a view shows the fixture threads that have its label. `Loading(n)` shows the open view while a sync loads it, with data for its first `n` rows. `AllMail` opens All Mail. `Older(n)` adds `n` older threads to the inbox of the fixture, and Jev has sorted those of the first page. `ListEnd` scrolls the list to its end. `More` shows the open view while its next page loads. `Fail(error)` makes the list of the open view fail with this error, as Gmail answers it. In a scene, a search matches a fixture thread when each word of the query, without its operator, is in the sender, the subject or a body. `Scroll` moves the body of the composer to a fraction of its scroll range, from `0.` to `1.`. `Busy` shows the attachment with this name in the open thread as a save that loads, and sends no request. With a composer open, `Busy` shows the forwarded file with this name as a file whose bytes load. `Attach` adds a demo file with this name and size to the composer, or else to the reply box. `Fails` shows the forwarded file with this name as a file that did not load. `Setup` shows the setup screen, as a start without a Google client does. In demo mode, its Save writes no file. Demo mode has a Jev key in the keychain. `JevOff` removes it, and the dialog (`⌘,`) adds or removes it without the keychain. In demo mode, `⌘O` and a drop show the setup file of `ui/setup_file.rs` and read no file, and an export or an import saves nothing. `SetupFile(text)` imports a setup file with this text, through the parse of `setup_file.rs`. `Wide` makes the window 1720 × 900 points, so that the detail pane is wider than the mail column. Use it as the first step. `Update(state)` shows the update notice as `installing`, `installed` or `link`. In demo mode, a check (`⌘⇧U`) offers the next minor version, Install writes no file and Restart does not quit. `Filters` puts in the two smart filters of `demo.rs`. In demo mode, a filter matches a thread when a word of its description is in the sender, the subject or the body. `Filter(id)` opens the view of a smart filter. `Sync(kind)` turns on the sync of smart filters with the records in memory, not in Gmail, and puts records of another Mac there: `on` (in sync), `remote` (a change waits), `conflict` (both Macs changed "Trips") or `fork` (two newest records). `Drafts` puts the drafts of `demo::drafts` into the Gmail of demo mode and into their threads. `OpenDraft` opens the draft with this id in the composer. `Save` saves the draft of the open composer, or else of the reply box, now. `SaveError` makes each next save fail with this error, or work again with `None`. `Elsewhere` changes the draft of the open composer in another app, or with `true` sends or discards it there. In demo mode, drafts stay in memory. Demo mode starts with Undo Send off. `UndoSend` sets its time, and `Release` ends each hold now. Demo mode has no network, so the send after a hold fails. `Unsent(n)` shows the start after a quit with `n` messages in the hold. `Clock(n)` sets the clock of the app to today 09:30 in the local time zone plus `n` seconds, and runs the checks of the scheduled messages. A scheduled message whose time comes goes to the outbox of demo mode, as `Mail` checks it. `Scheduled` puts the two scheduled drafts of `demo::scheduled` into the Gmail of demo mode and into the schedule, relative to the clock. `View("SCHEDULED")` opens the Scheduled view. `Changes` changes a draft of demo mode as another app does. In a scene and in a test, the schedule stays in memory and writes no file. Demo mode starts without send-as addresses. `Aliases` adds those of `demo::aliases`, and addresses the thread `invoice` to billing@example.com. In demo mode, `⌘⇧A` attaches two fixture files from `demo.rs` and opens no panel. In demo mode, a save writes into `fax-demo/Downloads` in the temporary folder, not into `~/Downloads`. `Signature` sets the signature of the account, or `None` for no signature, as its load from Gmail does. `Profile` sets the name and the address of the account. An empty name is an account without a name. `Photo` shows the invented image of `demo::photo` as the photo of the account. Demo mode starts without a photo, and a test build and a capture send no request for it. `Script` runs JavaScript in the open editor: the composer body, or else the reply box. Keys and text go through the real key handling of the app. When the editor page has the focus, a key with `⌘` goes to GPUI first, as AppKit sends it. The other keys and the text go to the key handler of the editor script. The fixture data is in `src/demo.rs`. All names and addresses in it are invented and use `example.com`. Never put real mail in it.

The test `plays_each_scene` plays each scene headless. Run `cargo test` after you add a scene.

## Check the editor

The composer body and the reply box are one editor: a web view with `contenteditable`, the script `src/editor.js` and the style `src/editor.css`. The check scenes test this script in the real web view. Run them after each change to the editor:

```sh
scripts/check-editor [<scene>...]
```

The script runs each scene whose name starts with `check-`, prints `ok` or `FAIL` for each scene, and exits with status 1 if a check fails. It must run outside the agent sandbox. `scripts/screenshot` also exits with status 1 when a check of a scene fails.

A check scene uses these steps:

- `Expect(js)`: a JavaScript expression in the open editor. A result that is not `true` fails the scene. Write `check || value` to see the value in the failure.
- `Sends(markdown, sig)`: the next send of the open editor must have the HTML and text parts of this Markdown, from `markdown.rs`, and the signature from `signature.rs`. `Sig::Default` is the signature of `demo.rs`, `Sig::Removed` is no signature, and `Sig::Edited(text)` is an edited signature that contains the text.
- `Native(key)`: a real AppKit key event, such as `cmd-b`, or `text:` and the characters. It tests the key path from AppKit through GPUI to the page.
- `Link(path)`: a click on a control of the mail view, such as `reply-all/contract-0`, `expand/contract-0`, `collapse/contract-2` or `quote/q-gmail-2`. The step adds `fax:` and the token of the page.
- `Page(js)`: a JavaScript expression in the mail view. It must give `true` within 5 seconds and then stay `true` for 1 second. `R` is the shadow root of the first mail. The mail view has JavaScript off for the mail. A script of the app runs all the same.
- `Click(selector)`: a click on the element of this CSS selector in the mail view, once: in the shadow root of the first mail, or else in the page.
- `Add(thread)`: adds the thread of this function of `demo.rs` to the fixture, such as `demo::hostile`, and syncs the open view.
- `Mail(lines)`: the next mail that demo mode would send must contain each line: a header such as `To: …` or `threadId: …`, or a part of the body. A line with a `!` prefix must not be in it. Demo mode sends nothing.

| Scene | Checks |
| --- | --- |
| `check-rules` | Each Markdown input rule, typed key by key, and its output |
| `check-keys` | `⌘B`, `⌘I`, `⌘K` with and without a selection, `⌘Z`, `⌘⇧Z`, `⌘A`, Tab, Shift-Tab and Escape |
| `check-output` | The output of a body with each format |
| `check-output-long` | The output of a long body |
| `check-signature-edited` | A signature that the user edited is sent as edited |
| `check-signature-removed` | `⌘⇧S` removes the signature, and the mail has none |
| `check-signature-deleted` | A signature that the user selected and deleted is not sent, and its empty card goes away |
| `check-signature-late` | A signature that arrives after the composer opened goes at the end |
| `check-signature-late-removed` | A late signature does not go in after `⌘⇧S` |
| `check-hostile-signature` | A signature with script, `onerror`, a `javascript:` link, an iframe, a meta refresh, a form and `</script>` runs no script and keeps its text |
| `check-csp` | The page runs no injected script and cannot navigate or open a window |
| `check-paste` | Pasted HTML loses its styles and hostile parts. Pasted text keeps its lines |
| `check-reply` | The parts of a reply, `⌘⇧S`, and the signature after a send and in the next thread |
| `check-native-keys` | Real key events: text, `⌘B`, an input rule, Enter, `⌘K` and `⌘↵` |
| `check-reply-all` | The recipients, subject, thread, `In-Reply-To`, `References` and quote of a reply all |
| `check-reply-older` | A reply to an older message has its headers and its quote, not those of the newest message |
| `check-forward` | The subject, empty recipients, thread, header block and original of a forward |
| `check-quote` | A hostile quote runs no script, loses its hostile parts and loads no remote image |
| `check-attachments` | The files of a new message go with it: the names as they are, the types and the sizes, and no inline part |
| `check-reply-attachments` | A reply sends the files of the reply box, and not the files of the original |
| `check-quote-image` | The inline image of a forwarded quote shows from a `data:` URL and goes as a part with its `Content-ID` |
| `check-quote-image-removed` | A forward without its quote sends no part for the image |
| `check-drop` | A dropped file, a `file:` URL in text and a `file:` URL in HTML do not go into the page. Dropped text does |
| `check-draft-round-trip` | A saved draft opens again with each format of the editor, its recipients, its subject and its signature. The sent mail has no `X-Fax-Draft` header |
| `check-draft-signature-edited` | An edited signature stays edited after a save and an open |
| `check-draft-signature-removed` | A draft without signature opens without signature |
| `check-draft-signature-deleted` | A signature that the user selected and deleted leaves no empty card, and the draft has no signature, as after `⌘⇧S` |
| `check-draft-quote` | A reply all draft keeps its quote and the open state of the quote |
| `check-draft-import` | A draft from Gmail web goes through the clean step of pasted HTML |
| `check-draft-hostile` | A hostile draft runs no script, loses its hostile parts and loads no remote image |
| `check-from` | A change of the From address replaces a signature that the user did not edit, also with none. The mail has `From` and no `Reply-To` |
| `check-from-reply` | A reply goes from the address that got the message, with its signature, in its thread. A removed signature does not come back with another address |
| `check-from-signature` | An edited signature stays with another From address. The mail has `From` and `Reply-To` of that address |
| `check-undo-send` | Undo of a send in the hold brings back each part and the signature, and the send after the hold has them |
| `check-undo-send-reply` | A reply in the hold goes into its thread, with its `In-Reply-To` header |
| `check-mail-view` | A mail cannot move the mail view to another page with a `data:`, `about:blank` or `file:` link or a meta refresh. The CSP blocks a remote image and a style from a `data:` URL, a `cid:` image shows, script does not run, and the `•••` control works |
| `check-mail-large` | A page of 12.7 MB loads as a `data:` URL at its anchor, with its inline image |
| `check-mail-huge` | A page of 38.9 MB, too large for a `data:` URL, loads with `load_html` at its top, with its four inline images |
| `check-schedule` | A reply sent later goes at its time with its `From` address, in its thread, with its `In-Reply-To` header, and without the `X-Fax-Draft` header |

`⌘C`, `⌘X` and `⌘V` from the pasteboard have no check, because a check would change the pasteboard of the developer. `check-paste` calls the paste function of the script directly.

## Limits of the capture

- The image is the window as macOS shows it, with the mail web view and the traffic lights. A process can capture its own window without the Screen Recording permission.
- An image has 2560 × 1600 pixels on a Retina display. The window has 1280 × 800 points.
- The traffic lights are grey, because a capture never makes its app active. This is not a defect of the app.
- A capture can show a hover state when the real pointer is over the position of the hidden window. Use `Hover` for the hover state of a row.
- GPUI does not draw a window outside the displays on its own. The capture draws a frame after each step and while it settles (`draw` in `src/ui/scenes.rs`).
- The dates in the list are relative to today. The text of an older date changes each day.
- Before a step, a scene waits until the page of the open editor is ready. In a capture, the app prints the time from the start of the composer to the ready page.
- macOS reports a window outside all displays as occluded, and WebKit then stops to paint. In a capture only, the app calls the private WebKit method `_setWindowOcclusionDetectionEnabled:` on each editor web view, and hides and shows it once (`keep_painting` in `src/editor.rs`). The app never calls it outside a capture.
- A capture must never take the focus of the system. If it does, it gets the keys that the developer types. wry activates the app each time it makes a web view (`lb-wry` `wkwebview/mod.rs`, also for a child web view). So a capture has four barriers, all in `src/focus_guard.rs`. The app outside a capture does not use them.
  1. The activation policy is `Prohibited`. `main.rs` sets it before the first window opens.
  2. `activate` and `activateIgnoringOtherApps:` of the app do nothing.
  3. The window returns `NO` for `canBecomeKeyWindow` and `canBecomeMainWindow`.
  4. The capture starts no other app. A link in a mail does not open the browser, and an attachment does not open or show in Finder (`in_capture`). Another app would take the focus, and the check below cannot see that.
- After each frame, the capture makes sure that the app is not active and that its window is not key or main. If it is, the app hides, prints `fax: capture took the focus at step <n>` (0 is before the first step) and exits with status 1. `scripts/screenshot` and `scripts/check-editor` then stop at once and do not start the next scene.
- `Native(key)` sends the event directly to the window with `performKeyEquivalent:` and `sendEvent:`. It does not post an event to the system.
- A capture window is never active, so GPUI sends it no focus events. The editor takes the keys when the app focuses it, and not only in its focus event.
- The headless tests have no web view. There, the editor is a GPUI text area, so `cargo test` does not test `editor.js`. Only the check scenes test it.
- The capture uses `CGWindowListCreateImage`. macOS marks it as deprecated. If a future macOS removes it, the command fails with "macOS gave no image".
- If a scene does not finish in 20 seconds, the app prints the step where it stopped and exits with status 1.

## Builds and CI

- `scripts/build-app` builds and signs `dist/Fax.app`. `README.md` lists its variables. Do not run the bundle in an agent session: it opens a visible window. Check it with `codesign --verify`, `plutil -lint` and a listing.
- A build can carry a Google client from `FAX_GOOGLE_CLIENT_ID` and `FAX_GOOGLE_CLIENT_SECRET` at compile time (`option_env!` in `src/config.rs`). Never print these values, and never put a Jev key into a build.
- `.github/workflows/ci.yml` runs `cargo test`, `cargo clippy --all-targets -- -D warnings` and a release build as three parallel jobs (`test`, `clippy` and `release-build`), on each pull request and each push to `main`. Each job has a cache of the cargo registry and the compiled dependencies (`Swatinem/rust-cache`). Only a push to `main` saves it. Pin each action by its commit SHA.
