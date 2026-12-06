# Notifications and the Dock badge

## New mail

When a sync of the inbox finds new mail, macOS shows a notification with the sender and the subject of the newest message, and plays the default notification sound. New mail is a thread whose newest message is unread, is in the inbox, is not from you (no `SENT` label) and was not known to Fax before this sync. So a new thread and a reply in a thread that Fax knows both show a notification. A click on the notification brings Fax to the front, opens the inbox and opens the thread.

- The first sync of the inbox after the start shows no notification. That mail is not new. A label view shows no notification before it.
- A message shows a notification once. A label change or a read in another client is no new mail.
- There is no notification for a thread that is open or in Spam or Trash.
- A thread far down the list, below the first 50, has no message data in Fax. When it comes into the first 50 with a changed history id and an unread newest message from another person, Fax counts that message as new. A label change in another client on such an unread thread can thus show a notification.
- There is no notification while the Fax window is active and shows the inbox.
- When one sync finds new mail in more than 3 threads, the first 3 show a notification each, and one more notification says how many others came. A click on it opens the inbox.
- Fax asks macOS for the permission the first time it would show a notification, not at the start. If you deny it, Fax shows no error. The settings row (`⌘,`) then says `Off in macOS`. To change the permission, open **System Settings › Notifications › Fax**.
- Fax checks for new mail each 60 seconds while the window is active and each 5 minutes while it is not. While the IMAP signal runs (**Instant new mail** in the settings), Gmail tells Fax about new inbox mail at once, and the check runs each 10 minutes (see [Sync and Gmail quota](sync-and-quota.md)). The check syncs the open view. While a label view is open (such as Starred, Sent or one of your labels), its history sync also finds new inbox mail and shows the notification. While All Mail or a search is open, there is no notification: their sync lists the threads of the view only. The new mail then shows a notification when it is still unread at the next sync of the inbox. When Gmail has no history from the last sync on, or when a sync has too many changes, the sync of a label view lists its threads and the new inbox mail shows no notification until the inbox syncs.

## Dock badge

The Dock icon shows the count of unread threads in the inbox. With 0, there is no badge. The count changes after each sync, and when you open, archive, delete or mark a thread in Fax.

The count comes from the inbox threads that Fax has loaded: the 50 newest, and more when you scroll. With more unread threads further down, the badge shows fewer than Gmail web. The badge sends no request to Gmail.

## Settings

The settings page (`⌘,`) has the row **Notifications** in **General** with two controls: **New mail** and **Dock badge**. Both are on by default. Fax saves them in `config.json` as `notify_new_mail` and `dock_badge`.

## Limits

- Only an app bundle with a bundle identifier, such as `Fax.app`, can show notifications. `cargo run`, demo mode, a test build and a screenshot capture show no notification, ask for no permission and set no badge.
- Jev triage does not filter the notifications. Jev sorts a thread after the sync that found it, so the notification cannot wait for it.
- A notification has no actions. To archive or reply, open the thread.
- The sender and the subject go to the notification system of macOS. See [Privacy](privacy.md#notifications).
