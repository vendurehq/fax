# Notifications and the Dock badge

## New mail

When a sync of the inbox finds a new unread thread, macOS shows a notification with the sender and the subject, and plays the default notification sound. A click on the notification brings Fax to the front, opens the inbox and opens the thread.

- The first sync after the start shows no notification. That mail is not new.
- A thread shows a notification once. A thread that the app knew before does not show one, also when it gets a new message.
- There is no notification for a thread that is open, read, in Spam or in Trash, or whose newest message is from you.
- There is no notification while the Fax window is active and shows the inbox.
- When one sync finds more than 3 new threads, the first 3 show a notification each, and one more notification says how many others came. A click on it opens the inbox.
- Fax asks macOS for the permission the first time it would show a notification, not at the start. If you deny it, Fax shows no error. The settings row (`⌘,`) then says `Off in macOS`. To change the permission, open **System Settings › Notifications › Fax**.
- Fax checks for new mail each 60 seconds while the window is active and each 5 minutes while it is not (see [Sync and Gmail quota](sync-and-quota.md)). The check syncs the open view. So new inbox mail shows a notification only while the inbox (or one of its parts, such as Action required) is the open view.

## Dock badge

The Dock icon shows the count of unread threads in the inbox. With 0, there is no badge. The count changes after each sync, and when you open, archive, delete or mark a thread in Fax.

The count comes from the inbox threads that Fax has loaded: the 50 newest, and more when you scroll. With more unread threads further down, the badge shows fewer than Gmail web. The badge sends no request to Gmail.

## Settings

The settings dialog (`⌘,`) has the row **Notifications** with two controls: **New mail** and **Dock badge**. Both are on by default. Fax saves them in `config.json` as `notify_new_mail` and `dock_badge`.

## Limits

- Only an app bundle with a bundle identifier, such as `Fax.app`, can show notifications. `cargo run`, demo mode, a test build and a screenshot capture show no notification, ask for no permission and set no badge.
- Jev triage does not filter the notifications. Jev sorts a thread after the sync that found it, so the notification cannot wait for it.
- A notification has no actions. To archive or reply, open the thread.
- The sender and the subject go to the notification system of macOS. See [Privacy](privacy.md#notifications).
