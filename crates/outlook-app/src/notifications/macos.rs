use std::sync::atomic::{AtomicU64, Ordering};

use block2::{DynBlock, RcBlock};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::Bool;
use objc2::{AnyThread, define_class};
use objc2_foundation::{NSBundle, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification,
    UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationSound,
    UNUserNotificationCenter, UNUserNotificationCenterDelegate,
};
use security_framework::os::macos::code_signing::{Flags, SecCode, SecRequirement};

use super::Notice;

pub(super) fn available() -> bool {
    let bundle = NSBundle::mainBundle();
    let Some(identifier) = bundle.bundleIdentifier() else {
        return false;
    };
    if identifier.to_string() != "com.thuongtin.outlook-desktop"
        || !bundle.bundlePath().to_string().ends_with(".app")
    {
        return false;
    }
    let Ok(requirement) = "identifier \"com.thuongtin.outlook-desktop\"".parse::<SecRequirement>()
    else {
        return false;
    };
    SecCode::for_self(Flags::empty())
        .and_then(|code| code.check_validity(Flags::empty(), &requirement))
        .is_ok()
}

define_class!(
    // SAFETY: NSObject is subclassable. The delegate has no ivars, implements
    // the exact generated protocol signature, and calls the completion block once.
    #[unsafe(super(NSObject))]
    #[name = "OutlookDesktopNotificationDelegate"]
    struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            completion: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            completion.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }
    }
);

thread_local! {
    // Notification Center keeps its delegate weakly. This slot lives on the GUI thread.
    static DELEGATE: Retained<Delegate> = {
        let delegate = Delegate::new();
        UNUserNotificationCenter::currentNotificationCenter()
            .setDelegate(Some(objc2::runtime::ProtocolObject::from_ref(&*delegate)));
        delegate
    };
}

impl Delegate {
    fn new() -> Retained<Self> {
        // SAFETY: This class has no custom ivars; NSObject's initializer is sufficient.
        unsafe { objc2::msg_send![super(Self::alloc().set_ivars(())), init] }
    }
}

const OPTIONS: UNAuthorizationOptions =
    UNAuthorizationOptions::Alert.union(UNAuthorizationOptions::Sound);

pub(super) fn authorize() {
    DELEGATE.with(|_| {});
    let complete = RcBlock::new(|_granted: Bool, _error: *mut NSError| {});
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(OPTIONS, &complete);
}

pub(super) fn send(
    notice: Notice,
    sound: bool,
    test: bool,
    report: impl Fn(Result<(), &'static str>) + Send + Sync + 'static,
) {
    autoreleasepool(|_| {
        if test {
            DELEGATE.with(|_| {});
            let report = std::sync::Arc::new(report);
            let complete = RcBlock::new(move |granted: Bool, error: *mut NSError| {
                if !error.is_null() {
                    report(Err("macOS could not check notification permission."));
                } else if granted.as_bool() {
                    submit(&notice, sound, report.clone());
                } else {
                    report(Err(
                        "Allow Outlook Desktop notifications in System Settings.",
                    ));
                }
            });
            UNUserNotificationCenter::currentNotificationCenter()
                .requestAuthorizationWithOptions_completionHandler(OPTIONS, &complete);
        } else {
            submit(&notice, sound, std::sync::Arc::new(report));
        }
    });
}

fn submit(
    notice: &Notice,
    sound: bool,
    report: std::sync::Arc<impl Fn(Result<(), &'static str>) + Send + Sync + 'static>,
) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = format!(
        "outlook-{}-{}-{}",
        outlook_scheduler::scheduler::now_epoch_ms(),
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&notice.title));
    content.setBody(&NSString::from_str(&notice.body));
    if sound {
        content.setSound(Some(&UNNotificationSound::defaultSound()));
    }
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(&id),
        &content,
        None,
    );
    let complete = RcBlock::new(move |error: *mut NSError| {
        report(if error.is_null() {
            Ok(())
        } else {
            Err("macOS could not submit the notification. Check System Settings.")
        });
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .addNotificationRequest_withCompletionHandler(&request, Some(&complete));
}
