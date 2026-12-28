//! The Dock icon, which every process of the app shows or hides for itself. A change in one tells the
//! others.

use crate::site;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSWindowStyleMask};
use objc2_core_foundation::{CFDictionary, CFNotificationCenter, CFNotificationName, CFNotificationSuspensionBehavior, CFString};
use std::{
    ffi::c_void,
    ptr::null,
    sync::{Once, OnceLock},
};

type OnChange = Box<dyn Fn() + Send + Sync>;

fn change() -> objc2_core_foundation::CFRetained<CFString> {
    CFString::from_str(&format!("{}.dock-icon", site::APP_ID))
}

pub fn dock_icon_changed() {
    if let Some(center) = CFNotificationCenter::darwin_notify_center() {
        // SAFETY: a Darwin notification carries a name and nothing else.
        unsafe { center.post_notification(Some(&change()), null(), None, true) };
    }
}

pub fn on_dock_icon_change(f: impl Fn() + Send + Sync + 'static) {
    static CHANGED: OnceLock<OnChange> = OnceLock::new();
    static REGISTERED: Once = Once::new();
    unsafe extern "C-unwind" fn handle(
        _: *mut CFNotificationCenter,
        _: *mut c_void,
        _: *const CFNotificationName,
        _: *const c_void,
        _: *const CFDictionary,
    ) {
        if let Some(changed) = CHANGED.get() {
            changed();
        }
    }
    let _ = CHANGED.set(Box::new(f));
    REGISTERED.call_once(|| {
        let Some(center) = CFNotificationCenter::darwin_notify_center() else { return };
        // SAFETY: the observer is a static's address, only used to tell observers apart, and `handle` has
        // the signature the center calls.
        unsafe {
            center.add_observer(
                (&raw const CHANGED).cast(),
                Some(handle),
                Some(&change()),
                null(),
                CFNotificationSuspensionBehavior::DeliverImmediately,
            );
        }
    });
}

/// Without a Dock icon there is nothing to bring a minimized window back with, so windows can't be
/// minimized then.
pub fn show_dock_icon(show: bool) {
    let Some(main) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main);
    let was_active = app.isActive();
    for window in app.windows().iter() {
        let style = window.styleMask();
        let mut wanted = style;
        if !show {
            if window.isMiniaturized() {
                window.deminiaturize(None);
            }
            wanted.remove(NSWindowStyleMask::Miniaturizable);
        } else if style.contains(NSWindowStyleMask::Titled) {
            wanted.insert(NSWindowStyleMask::Miniaturizable);
        }
        if wanted != style {
            window.setStyleMask(wanted);
        }
    }
    let policy = if show { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
    if app.activationPolicy() != policy {
        app.setActivationPolicy(policy);
    }
    // Changing the policy takes the focus away.
    if was_active {
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}
