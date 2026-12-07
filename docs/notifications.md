# Notifications, sounds and the Dock badge

## New mail

When a sync of the inbox finds new mail, macOS shows a notification with the sender and the subject of the newest message, and plays the default notification sound. With the sound for new mail on (see [Sounds](#sounds)), Fax plays its own sound and the notification is silent. New mail is a thread whose newest message is unread, is in the inbox, is not from you (no `SENT` label) and was not known to Fax before this sync. So a new thread and a reply in a thread that Fax knows both show a notification. A click on the notification brings Fax to the front, opens the inbox and opens the thread.

- The first sync of the inbox after the start shows no notification. That mail is not new. A label view shows no notification before it.
- A message shows a notification once. A label change or a read in another client is no new mail.
- There is no notification for a thread that is open or in Spam or Trash.
- A thread far down the list, below the first 50, has no message data in Fax. When it comes into the first 50 with a changed history id and an unread newest message from another person, Fax counts that message as new. A label change in another client on such an unread thread can thus show a notification.
- There is no notification while the Fax window is active and shows the inbox.
- When one sync finds new mail in more than 3 threads, the first 3 show a notification each, and one more notification says how many others came. A click on it opens the inbox.
- Fax asks macOS for permission the first time it has a notification or a nonzero Dock count to show. If you deny it, the settings row (`⌘,`) says `Off in macOS`. To change the permission, open **System Settings › Notifications › Fax**.
- Fax checks for new mail each 60 seconds while the window is active and each 5 minutes while it is not. While the IMAP signal runs (**Instant new mail** in the settings), Gmail tells Fax about new inbox mail at once, and the check runs each 10 minutes (see [Sync and Gmail quota](sync-and-quota.md)). The check syncs the open view. While a label view is open (such as Starred, Sent or one of your labels), its history sync also finds new inbox mail and shows the notification. While All Mail or a search is open, there is no notification: their sync lists the threads of the view only. The new mail then shows a notification when it is still unread at the next sync of the inbox. When Gmail has no history from the last sync on, or when a sync has too many changes, the sync of a label view lists its threads and the new inbox mail shows no notification until the inbox syncs.

## Only for Action required

With **Only for Action required** on, new mail shows a notification only when Jev puts the thread in **Action required** (see [Triage](triage.md)). The sound for new mail follows the same rule. The option is off by default.

- Jev sorts a thread after the sync that found it. So the notification waits for the answer of Jev, usually a few seconds. When Jev answers, the thread must still be new mail: unread, in the inbox and not open. Otherwise there is no notification.
- When Jev sorted the newest message before the end of the sync, the notification shows at once.
- **Jev is off** (no Jev key): each new mail shows a notification, as with the option off. The settings row then says `Jev is off, so all new mail notifies`. Fax does not hide mail that it cannot sort.
- **Jev fails** for a thread (an error of the Jev API): the thread shows a notification. A failure of Jev must not hide mail that needs you.
- **Another view is open**: Jev sorts the inbox only. New inbox mail that the sync of a label view finds shows a notification at once.
- A sign-out drops the threads that wait for Jev.

## Sounds

Fax can play a short system sound of macOS:

- **New mail**: the sound "Tink" when a sync finds new mail. It plays once for each sync that finds new mail, also while the window is active and shows the inbox (then there is no notification). With **Only for Action required** on and Jev on, it plays only for mail that Jev puts in **Action required**. While it is on, the notifications for new mail are silent, so that you hear one sound.
- **Sent**: the sound "Pop" when a message goes out. It plays when Gmail accepted the send: after the Undo Send time, not when you press `⌘↵`. A message that you take back with `Z`, or a send that fails, plays no sound. A scheduled message (send later) plays no sound when it goes out: it goes out at a time when you may not be at the Mac, and its notice in the app tells you.

Both sounds are off by default. When you turn a sound on, it plays once, so that you hear it. Fax plays the sounds through AppKit (`NSSound`) at the system volume. A test build and a screenshot capture play no sound.

## Dock badge

The Dock icon shows the count of unread threads in the inbox. With 0, there is no badge. Fax uses the stored inbox at startup. The count changes after each sync, and when you open, archive, delete or mark a thread in Fax.

The count comes from the inbox threads that Fax has loaded: the 50 newest, and more when you scroll. With more unread threads further down, the badge shows fewer than Gmail web. The badge sends no request to Gmail.

Turn on **Badge app icon** in **System Settings › Notifications › Fax**. Fax asks macOS for badge permission when it first has a count to show. If you already allowed notifications, macOS keeps your choice and does not prompt again. If the badge stays off, check **Badge app icon** in System Settings.

## Settings

The settings page (`⌘,`) has the row **Notifications** in **General** with two controls: **New mail** and **Dock badge**. Both are on by default. Below them is **Only for Action required**, off by default. Fax saves them in `config.json` as `notify_new_mail`, `dock_badge` and `notify_action_only`.

The row **Sounds** below it has two controls: **New mail** and **Sent**. Both are off by default. Fax saves them in `config.json` as `sound_new_mail` and `sound_sent`.

## Limits

- Only an app bundle with a bundle identifier, such as `Fax.app`, can show notifications. `cargo run`, demo mode, a test build and a screenshot capture show no notification, ask for no permission and set no badge.
- Without **Only for Action required**, Jev triage does not filter the notifications. With it, a notification waits for Jev (see above).
- When several threads wait for Jev, each one shows its own notification and plays its own sound when Jev answers.
- A notification has no actions. To archive or reply, open the thread.
- The sender and the subject go to the notification system of macOS. See [Privacy](privacy.md#notifications).
