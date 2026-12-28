//! macOS.

mod dock;
mod ocr;
mod screen;

use super::{Error, Result, common};
use crate::site;
use enquadre_core::config::Trigger;
use std::{
    ffi::OsStr,
    path::Path,
    process,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::channel,
    },
    thread,
    time::{Duration, Instant},
};

pub use common::{copy, local_time, paste_image, play, set_start_at_login, starts_at_login, wait_for_pid};
pub use dock::{dock_icon_changed, on_dock_icon_change, show_dock_icon};
pub use ocr::recognize;
pub use screen::{cursor, shoot, snap_targets};

/// Rune hands the message to the system in the background. A capture's process ends right after this, so
/// wait for the system to have it.
pub fn notify(message: &str) -> Result<()> {
    if !rune_notify::available() {
        // Only an app bundle has notifications.
        return Err(Error::Unsupported);
    }
    let until = Instant::now() + Duration::from_secs(2);
    let left = || until.saturating_duration_since(Instant::now());
    let (answer, allowed) = channel();
    rune_notify::request_permission(move |permission| _ = answer.send(permission));
    if !allowed.recv_timeout(left()).is_ok_and(|permission| permission.is_allowed()) {
        return Err("Notifications are off for Enquadre in System Settings.".to_owned().into());
    }
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let id = format!("{}-{}", process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    if !rune_notify::post(&rune_notify::Notification::new(id.as_str(), site::NAME).body(message)) {
        return Err(Error::Unsupported);
    }
    while !left().is_zero() {
        let (answer, delivered) = channel();
        let id = id.clone();
        rune_notify::delivered(move |all| _ = answer.send(all.iter().any(|one| one.id == id)));
        if delivered.recv_timeout(left()).unwrap_or(true) {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

pub fn is_wayland() -> bool {
    false
}

/// The pasteboard keeps copies itself.
pub fn wait_until_replaced() {}

pub fn reveal(path: &Path) -> Result<()> {
    common::launch("open", &["-R"], path.as_os_str())
}

pub fn open(target: &OsStr) -> Result<()> {
    common::launch("open", &[], target)
}

/// The tray's shortcuts always work here.
pub fn desktop_command(_trigger: Trigger) -> Option<String> {
    None
}
