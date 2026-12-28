//! Keeps a copy on the clipboard once the window has closed. On Linux the copying process serves it, and
//! the toolkit stops doing so when an app ends.

use crate::{
    output::{self, Clip},
    platform,
};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

/// How many copies this process has made.
static COPIES: AtomicUsize = AtomicUsize::new(0);
/// What was on the clipboard when the window closed, after how many copies.
static LAST: Mutex<Option<(usize, Content)>> = Mutex::new(None);

enum Content {
    Png(Vec<u8>),
    Text(Vec<u8>),
}

pub fn copy(clip: Clip) -> bool {
    let copied = output::copy(clip);
    COPIES.fetch_add(copied as usize, SeqCst);
    copied
}

/// Call it while the app still runs. It reads the clipboard, as an after-capture command may have
/// replaced the image with a link.
pub fn at_close() {
    let copies = COPIES.load(SeqCst);
    if !cfg!(target_os = "linux") || copies == 0 || crate::report::has_listener() {
        return;
    }
    let read = rune::clipboard::clipboard_read_format;
    let content = read("image/png").map(Content::Png).or_else(|| read("text/plain;charset=utf-8").map(Content::Text));
    *LAST.lock().unwrap() = content.map(|content| (copies, content));
}

/// Call it when the app has ended. Returns when another app has replaced this process's copy.
pub fn after_close() {
    // A copy may still be on its way.
    output::finish();
    if let Some((copies, content)) = LAST.lock().unwrap().take()
        && copies == COPIES.load(SeqCst)
    {
        // Another app, or a clipboard manager, has it.
        if !rune::clipboard::clipboard_available_formats().is_empty() {
            return;
        }
        let clip = match content {
            Content::Png(file) => enquadre_core::render::decode(&file).ok().flatten().map(Clip::Image),
            Content::Text(text) => String::from_utf8(text).ok().map(Clip::Text),
        };
        if !clip.is_some_and(|clip| platform::copy(&clip).is_ok()) {
            return;
        }
    }
    output::hold_clipboard();
}
