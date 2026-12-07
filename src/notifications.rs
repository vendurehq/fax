//! The calls to macOS for new mail: the notifications of
//! `UNUserNotificationCenter` and the count on the Dock icon. `ui/notify.rs`
//! decides what to show. See `docs/notifications.md`.
//!
//! `UNUserNotificationCenter` stops the process when the app has no bundle
//! identifier, as with `cargo run`. A test build and a capture must not ask
//! macOS for the permission or show a notification. So each function does
//! nothing when `available` is false.

use std::ptr::NonNull;
use std::sync::{LazyLock, Mutex, OnceLock};

use block2::RcBlock;
use gpui_kit::base::async_util::{Receiver, Sender, unbounded};
use objc2::rc::Retained;
use objc2::runtime::{Bool, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSettings, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};

use crate::focus_guard;

/// The identifier of the notification that counts the threads above the limit.
pub const MORE: &str = "more";

/// One notification: the identifier is the thread id, or `MORE`.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub body: String,
}

/// True when the app can call the notification center and the Dock: an app
/// bundle with a bundle identifier, not a test build and not a capture.
pub fn available() -> bool {
    static BUNDLED: OnceLock<bool> = OnceLock::new();
    if cfg!(test) || focus_guard::in_capture() {
        return false;
    }
    *BUNDLED.get_or_init(|| NSBundle::mainBundle().bundleIdentifier().is_some())
}

/// Set the delegate that gets the clicks on a notification. The receiver gets
/// the identifier of each clicked notification. `None` when the app cannot
/// show notifications. Call it once, on the main thread.
pub fn install() -> Option<Receiver<String>> {
    if !available() {
        return None;
    }
    let (sender, clicks) = unbounded();
    let delegate = FaxNotificationDelegate::new(sender);
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center keeps a weak reference. The delegate must live as long as the app.
    std::mem::forget(delegate);
    Some(clicks)
}

/// Show the notes, with the default sound when `sound` is true. The first
/// time, macOS asks the user for the permission. When the user denies it,
/// nothing shows and there is no error. The calls can wait for the notification
/// service, so do not call this on the main thread.
pub fn post(notes: Vec<Note>, sound: bool) {
    if !available() || notes.is_empty() {
        return;
    }
    let notes = Mutex::new(Some(notes));
    let then = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        let Some(notes) = notes.lock().ok().and_then(|mut notes| notes.take()) else {
            return;
        };
        // SAFETY: the center gives a valid object for the time of the call.
        match unsafe { settings.as_ref() }.authorizationStatus() {
            UNAuthorizationStatus::NotDetermined => ask(notes, sound),
            UNAuthorizationStatus::Denied => {}
            _ => add(notes, sound),
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&then);
}

/// Ask for the permission, then show the notes if the user gave it.
fn ask(notes: Vec<Note>, sound: bool) {
    let notes = Mutex::new(Some(notes));
    request_authorization(move |granted| {
        if granted
            && let Some(notes) = notes.lock().ok().and_then(|mut notes| notes.take())
        {
            add(notes, sound);
        }
    });
}

fn request_authorization(then: impl Fn(bool) + 'static) {
    let finished = RcBlock::new(move |granted: Bool, _: *mut NSError| then(granted.as_bool()));
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge,
            &finished,
        );
}

fn add(notes: Vec<Note>, sound: bool) {
    let center = UNUserNotificationCenter::currentNotificationCenter();
    for note in notes {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(&note.title));
        content.setBody(&NSString::from_str(&note.body));
        if sound {
            content.setSound(Some(&UNNotificationSound::defaultSound()));
        }
        // A new notification with the same identifier replaces the old one.
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(&note.id),
            &content,
            None,
        );
        center.addNotificationRequest_withCompletionHandler(&request, None);
    }
}

/// Send `true` to `answer` when macOS blocks the notifications of Fax, else
/// `false`. It does not ask for the permission. Do not call it on the main
/// thread.
pub fn blocked(answer: Sender<bool>) {
    if !available() {
        return;
    }
    let then = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: the center gives a valid object for the time of the call.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = answer.try_send(status == UNAuthorizationStatus::Denied);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&then);
}

#[derive(Default)]
enum BadgePermission {
    #[default]
    Unrequested,
    Pending,
    Answered,
}

#[derive(Default)]
struct Badge {
    count: usize,
    permission: BadgePermission,
}

impl Badge {
    /// True when the first nonzero count needs to request permission.
    fn update(&mut self, count: usize, apply: impl FnOnce(usize)) -> bool {
        self.count = count;
        match self.permission {
            BadgePermission::Unrequested if count > 0 => {
                self.permission = BadgePermission::Pending;
                true
            }
            BadgePermission::Pending => false,
            _ => {
                apply(count);
                false
            }
        }
    }

    fn authorized(&mut self, granted: bool, apply: impl FnOnce(usize)) {
        self.permission = BadgePermission::Answered;
        if granted {
            apply(self.count);
        }
    }
}

/// Show `count` on the Dock icon. 0 removes the badge.
pub fn set_badge(count: usize) {
    if !available() {
        return;
    }

    static BADGE: LazyLock<Mutex<Badge>> = LazyLock::new(Mutex::default);
    let request = BADGE.lock().is_ok_and(|mut badge| badge.update(count, apply_badge));
    if request {
        // Ask also on an upgrade from Fax versions that requested alerts and sound only.
        request_authorization(|granted| {
            eprintln!("fax: badge authorized={granted}");
            if let Ok(mut badge) = BADGE.lock() {
                badge.authorized(granted, apply_badge);
            }
        });
    }
}

fn apply_badge(count: usize) {
    let finished = RcBlock::new(move |error: *mut NSError| {
        eprintln!("fax: badge count={count} applied={}", error.is_null());
    });
    // Fax.app requires macOS 13, the first version with setBadgeCount.
    UNUserNotificationCenter::currentNotificationCenter()
        .setBadgeCount_withCompletionHandler(count as isize, Some(&finished));
}

define_class!(
    // SAFETY: `NSObject` has no requirements for a subclass, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Sender<String>]
    struct FaxNotificationDelegate;

    unsafe impl NSObjectProtocol for FaxNotificationDelegate {}

    unsafe impl UNUserNotificationCenterDelegate for FaxNotificationDelegate {
        // macOS can call it on a thread that is not the main thread. The
        // channel takes the identifier to the main thread.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn clicked(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &block2::DynBlock<dyn Fn()>,
        ) {
            let id = response.notification().request().identifier().to_string();
            let _ = self.ivars().try_send(id);
            done.call(());
        }
    }
);

impl FaxNotificationDelegate {
    fn new(sender: Sender<String>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(sender);
        // SAFETY: `init` is the designated initializer of `NSObject`.
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::{Badge, Note, available, post, set_badge};

    #[test]
    fn the_badge_uses_the_latest_count_after_authorization() {
        let mut badge = Badge::default();
        let mut shown = vec![];
        assert!(badge.update(3, |count| shown.push(count)));
        assert!(!badge.update(0, |count| shown.push(count)));
        assert!(shown.is_empty());
        badge.authorized(true, |count| shown.push(count));
        assert_eq!(shown, [0]);
        assert!(!badge.update(2, |count| shown.push(count)));
        assert_eq!(shown, [0, 2]);
    }

    #[test]
    fn a_test_build_calls_no_notification_center_and_no_dock() {
        assert!(!available());
        // Without the guard, these calls would stop the test process: it has no bundle.
        post(vec![Note {
            id: "t1".into(),
            title: "Ann Lee".into(),
            body: "Subject".into(),
        }], true);
        set_badge(3);
    }
}
