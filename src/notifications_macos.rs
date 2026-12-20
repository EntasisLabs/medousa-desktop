//! macOS's notification center. It only knows apps with a bundle, and raises
//! an exception for a bare executable, so every entry point checks first.
use super::{Access, Incoming, Notice};
use block2::{DynBlock, RcBlock};
use objc2::{
    AnyThread, class, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject},
};
use objc2_foundation::{NSBundle, NSDictionary, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
    UNNotificationSettings, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use rndr_core::feed::Sender;
use std::{ptr::NonNull, sync::OnceLock};

const TARGET: &str = "target";
static CLICKS: OnceLock<Sender<Incoming>> = OnceLock::new();

fn bundled() -> bool {
    NSBundle::mainBundle().bundleIdentifier().is_some()
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and this adds no ivars.
    #[unsafe(super(NSObject))]
    #[name = "MedousaNotificationDelegate"]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        /// Show it while Medousa is in front too; what is already on screen
        /// was left out before it got here.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            done: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            done.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            done: &DynBlock<dyn Fn()>,
        ) {
            let info = response.notification().request().content().userInfo();
            let key = NSString::from_str(TARGET);
            let key: &AnyObject = &key;
            let target = info
                .objectForKey(key)
                .and_then(|v| v.downcast::<NSString>().ok());
            if let (Some(target), Some(clicks)) = (target, CLICKS.get()) {
                let _ = clicks.try_send(Incoming::Clicked(target.to_string()));
            }
            done.call(());
        }
    }
);

/// Before the app finishes launching, or a click that launched it is lost.
pub fn install(sender: Sender<Incoming>) -> Access {
    if !bundled() {
        return Access::Unbundled;
    }
    let _ = CLICKS.set(sender.clone());
    // SAFETY: plain NSObject init.
    let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
    UNUserNotificationCenter::currentNotificationCenter()
        .setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center keeps only a weak reference; it lives as long as the app.
    std::mem::forget(delegate);
    check(sender);
    Access::Unasked
}

/// Read the system's setting without asking the person anything.
pub fn check(sender: Sender<Incoming>) {
    if !bundled() {
        return;
    }
    let read = RcBlock::new(move |settings: NonNull<UNNotificationSettings>| {
        // SAFETY: valid for the length of the call.
        let status = unsafe { settings.as_ref() }.authorizationStatus();
        let _ = sender.try_send(Incoming::Access(match status {
            UNAuthorizationStatus::NotDetermined => Access::Unasked,
            UNAuthorizationStatus::Denied => Access::Denied,
            _ => Access::Allowed,
        }));
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .getNotificationSettingsWithCompletionHandler(&read);
}

/// The first one asks for permission; after that the answer comes at once.
pub fn present(notice: &Notice, sender: Sender<Incoming>) {
    if !bundled() {
        return;
    }
    let Ok(target) = serde_json::to_string(&notice.target) else {
        return;
    };
    let id = format!("{}\n{}", notice.target.owner, notice.id);
    let (title, body) = (notice.title.clone(), notice.body.clone());
    let answered = RcBlock::new(move |granted: Bool, _: *mut NSError| {
        let granted = granted.as_bool();
        let _ = sender.try_send(Incoming::Access(if granted {
            Access::Allowed
        } else {
            Access::Denied
        }));
        if granted {
            add(&id, &title, &body, &target);
        }
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(
            UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
            &answered,
        );
}
fn add(id: &str, title: &str, body: &str, target: &str) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let info = NSDictionary::from_slices(
        &[&*NSString::from_str(TARGET)],
        &[&*NSString::from_str(target)],
    );
    // SAFETY: strings are property-list values, as userInfo requires; the cast
    // only forgets their type.
    unsafe {
        let info: Retained<NSDictionary> = Retained::cast_unchecked(info);
        content.setUserInfo(&info);
    }
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(id),
        &content,
        None,
    );
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, None);
}

/// Whether Medousa is the app in front. Called from the window's thread.
pub fn in_front() -> bool {
    // SAFETY: both take no arguments; `isActive` is a BOOL.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        !app.is_null() && msg_send![app, isActive]
    }
}

pub fn open_settings() {
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Run from inside an app bundle to reach the real center. It reads the
    /// system's setting and asks the person nothing.
    #[test]
    #[ignore = "needs to run from an app bundle"]
    fn the_center_answers_without_asking() {
        assert!(bundled(), "copy the test binary into an .app to run this");
        let mut app = rndr_core::App::new();
        let (feed, sender) =
            rndr_core::feed::open::<Incoming>(app.world_mut(), rndr_core::FeedConfig::queue(8));
        assert_eq!(install(sender), Access::Unasked);
        for _ in 0..200 {
            app.update();
            let heard = rndr_core::events::<Incoming>(app.world()).to_vec();
            if let Some(Incoming::Access(access)) = heard.first() {
                println!("access: {access:?}");
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        drop(feed);
        panic!("the notification center never answered");
    }
}
