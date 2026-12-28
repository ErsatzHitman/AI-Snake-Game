//! Settings asks a running tray to do the update, because the tray is what must be replaced: a line each
//! way over a socket on macOS and Linux, a window message and a file for the answer on Windows.

use enquadre_core::update::{Release, TrayDispatch, tray_reply};

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as os;
#[cfg(windows)]
use windows as os;

/// An update another process asked this tray for.
pub struct Request {
    pub release: Release,
    answer: os::Answer,
}

impl Request {
    /// Tells the waiting window how it went. It doesn't matter if the user closed that meanwhile.
    pub fn reply(self, result: Result<(), &str>) {
        if let Some(reply) = crate::log::answer(tray_reply(result)) {
            self.answer.send(&reply);
        }
    }
}

/// Starts to take requests from Settings windows. `take` runs on a thread of its own and must not block:
/// while an update runs, it answers "An update is already in progress." Call it once `tray.lock` is held,
/// which is what tells Settings that a tray runs; this takes the lock if nobody has it.
pub fn serve(take: impl Fn(Request) + Send + 'static) {
    os::serve(Box::new(take));
}

/// Takes no more requests. Call it before the exit that ends an update.
pub fn stop_serving() {
    os::stop();
}

/// Has the running tray install `release`, which takes a while. `Ok(true)`: it did, so this process
/// should exit. `Ok(false)`: no tray runs, so this process may install it itself.
pub fn ask_tray(release: &Release) -> Result<bool, String> {
    finished(os::ask(release))
}

fn finished(answer: TrayDispatch) -> Result<bool, String> {
    match answer {
        TrayDispatch::Completed => Ok(true),
        TrayDispatch::NoTray => Ok(false),
        TrayDispatch::Error { error } => Err(error),
        TrayDispatch::Send | TrayDispatch::Retry => Err("The update failed in the Enquadre tray.".to_owned()),
    }
}

/// The dispatch for something that went wrong here.
fn trouble(error: impl ToString) -> TrayDispatch {
    TrayDispatch::Error { error: error.to_string() }
}
