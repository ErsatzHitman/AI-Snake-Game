//! What happens to a finished image: copy, save, sound, notification, after-capture command.
//!
//! Every function here that isn't said to return at once does file, clipboard or process work, so
//! call it on a worker thread; [`start`] is one that [`finish`] waits for. A process with a listener
//! (see `report`) sends copies, saves and sounds there; one without does them itself.

use crate::{
    files, log, platform,
    report::{self, Report},
    sound, store,
};
use enquadre_core::{
    config::{self, Platform, QuickActions},
    media::Cue,
    render::{Format, Image},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clip {
    Image(Image),
    Text(String),
}

// ---- Work the process must not exit in the middle of

static RUNNING: Mutex<usize> = Mutex::new(0);
static ENDED: Condvar = Condvar::new();

/// Runs `work` on its own thread and returns at once. The process waits for it in [`finish`].
pub fn start(work: impl FnOnce() + Send + 'static) {
    struct Running;
    impl Drop for Running {
        fn drop(&mut self) {
            *RUNNING.lock().unwrap() -= 1;
            ENDED.notify_all();
        }
    }
    *RUNNING.lock().unwrap() += 1;
    let running = Running;
    std::thread::spawn(move || {
        let _running = running;
        work();
    });
}

/// Waits for started work and sounds, then ends the log. `main` calls it; so must whatever exits
/// the process some other way.
pub fn finish() {
    drop(ENDED.wait_while(RUNNING.lock().unwrap(), |running| *running > 0).unwrap());
    sound::flush();
    log::shutdown();
}

// ---- Messages

/// Shows a system notification, and prints it for when there is no notification service. Returns at once.
pub fn notify(message: &str) {
    eprintln!("{message}");
    let message = message.to_owned();
    start(move || {
        if let Err(error) = platform::notify(&message) {
            eprintln!("Could not show a notification: {error}");
        }
    });
}

/// Confirms a copy or save, if the settings say so.
pub fn notify_done(message: &str) {
    if log::answer(store::load().confirms(Platform::HOST)).unwrap_or(false) {
        notify(message);
    }
}

fn notify_saved(path: &Path) {
    let name = log::answer(config::file_name(Platform::HOST, path)).unwrap_or_default();
    notify_done(&format!("Saved {name}"));
}

/// The click of a confirmed selection. Returns at once.
pub fn play_shutter() {
    if report::send(&Report::Shutter).is_err() {
        sound::play(Cue::Shutter);
    }
}

// ---- Copies

/// Counts what went on the clipboard, so a slow command's link can't replace a newer copy.
static COPIES: AtomicU64 = AtomicU64::new(0);
/// This process put something on the clipboard and, on Linux, takes it along when it exits.
static OWNS_CLIPBOARD: AtomicBool = AtomicBool::new(false);

/// Which copy this was, or `None`, after telling why, when the clipboard refused.
fn set(clip: &Clip) -> Option<u64> {
    let span = log::span("clipboard.set");
    let result = platform::copy(clip);
    span.finish_with(|| match clip {
        Clip::Image(image) => format!("image {}x{} ok={}", image.width, image.height, result.is_ok()),
        Clip::Text(text) => format!("text len={} ok={}", text.len(), result.is_ok()),
    });
    if let Err(error) = &result {
        notify(&format!("Could not copy to the clipboard. {error}"));
        return None;
    }
    OWNS_CLIPBOARD.store(true, Ordering::SeqCst);
    Some(COPIES.fetch_add(1, Ordering::SeqCst) + 1)
}

/// Copies from this process. False, after telling why, when the clipboard refused. An image also
/// runs the after-capture command, whose link then replaces it.
pub fn copy_here(clip: &Clip) -> bool {
    copy_quick(clip, false)
}

fn copy_quick(clip: &Clip, quick: bool) -> bool {
    let Some(number) = set(clip) else { return false };
    sound::play(Cue::Done);
    if let Clip::Image(image) = clip {
        if quick {
            notify_done(&format!("Copied {} × {}", image.width, image.height));
        }
        after_capture(number, |command| files::run_on_image(command, image));
    }
    true
}

/// The Copy of any window: through the listener, which outlives this process, or from here.
/// True once the clipboard (or the listener) has it.
pub fn copy(clip: Clip) -> bool {
    deliver(clip, false)
}

fn deliver(clip: Clip, quick: bool) -> bool {
    if !report::has_listener() {
        return copy_quick(&clip, quick);
    }
    let report = match clip {
        Clip::Image(image) if quick => Report::QuickCopy(image),
        Clip::Image(image) => Report::Copy(image),
        Clip::Text(text) => Report::Text(text),
    };
    let sent = report::send(&report);
    if let Err(error) = &sent {
        notify(&format!("Could not copy to the tray's clipboard. {error}"));
    }
    sent.is_ok()
}

/// C in the capture screen: copies a sampled `#RRGGBB` color.
pub fn copy_color(hex: String) {
    let message = format!("Copied {hex}");
    if deliver(Clip::Text(hex), false) {
        notify_done(&message);
    }
}

/// For a process with no window left to keep it running: on Linux, serves the last copy until
/// another app takes the clipboard. Call it last, after [`copy`] and the like.
pub fn hold_clipboard() {
    if cfg!(target_os = "linux") && OWNS_CLIPBOARD.load(Ordering::SeqCst) {
        sound::flush();
        platform::wait_until_replaced();
    }
}

/// Does what a child asked for. Blocks while an after-capture command runs.
pub fn take(report: Report) {
    match report {
        Report::Copy(image) => drop(copy_quick(&Clip::Image(image), false)),
        Report::QuickCopy(image) => drop(copy_quick(&Clip::Image(image), true)),
        Report::Text(text) => drop(copy_quick(&Clip::Text(text), false)),
        Report::Shutter => sound::play(Cue::Shutter),
        Report::Saved(path) => saved_here(&path),
        Report::SelectionFinished | Report::Region { .. } => {}
    }
}

/// Runs the after-capture command, if there is one, and copies the link it prints unless something
/// newer than copy `number` is on the clipboard.
fn after_capture(number: u64, run: impl FnOnce(&str) -> Result<Option<String>, String>) {
    let Some(command) = log::answer(store::load().command()).flatten() else { return };
    match run(&command) {
        Ok(Some(link)) if COPIES.load(Ordering::SeqCst) == number => drop(set(&Clip::Text(link))),
        Ok(_) => {}
        Err(error) => notify(&log::answer(config::command_failed(&error)).unwrap_or(error)),
    }
}

// ---- Saves

fn saved_here(path: &Path) {
    sound::play(Cue::Done);
    after_capture(COPIES.load(Ordering::SeqCst), |command| files::run(command, path));
}

/// Tells about a file that was written: the sound and the after-capture command.
pub fn saved(path: &Path) {
    if report::send(&Report::Saved(path.to_owned())).is_err() {
        saved_here(path);
    }
}

/// Saves under a new name in the save folder, without asking or telling.
pub fn save_to_folder(image: &Image, format: Format) -> Result<PathBuf, String> {
    let settings = store::load();
    let folder = log::answer(settings.save_folder(Platform::HOST, &store::home())).unwrap_or_default();
    let stem = log::answer(config::capture_stem(platform::local_time())).unwrap_or_else(|| "Enquadre capture".into());
    let path = files::save_new(image, &folder, &stem, format, settings.quality).map_err(|error| {
        log::answer(config::save_failed(Platform::HOST, &folder, &error.to_string())).unwrap_or_else(|| error.to_string())
    })?;
    record(&path);
    Ok(path)
}

/// Saves at the place chosen in a dialog, replacing what is there.
pub fn save_as(image: &Image, path: &Path, format: Format) -> Result<(), String> {
    files::save(image, path, format, store::load().quality).map_err(|error| error.to_string())?;
    record(path);
    Ok(())
}

/// Remembers the file for "Show last save", and its folder for the next one.
fn record(path: &Path) {
    let change = |settings: &mut config::Settings| {
        log::answer(settings.record_saved(Platform::HOST, path));
    };
    if let Err(error) = store::update(change) {
        eprintln!("Could not remember the save folder: {error}");
    }
}

/// The capture screen's Save when the settings say not to ask.
pub fn direct_save(image: &Image) {
    match save_to_folder(image, Format::Png) {
        Ok(path) => {
            notify_saved(&path);
            saved(&path);
        }
        Err(error) => notify(&error),
    }
}

/// Quick copy and quick save. The after-capture command runs once: on the copy, else on the file.
pub fn quick_finish(image: Image, quick: QuickActions) {
    let path = if quick.save { save_to_folder(&image, Format::Png).map_err(|error| notify(&error)).ok() } else { None };
    if let Some(path) = &path {
        notify_saved(path);
    }
    if quick.copy {
        deliver(Clip::Image(image), true);
    } else if let Some(path) = path {
        saved(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    /// `RUNNING` is one for the process.
    static ALONE: Mutex<()> = Mutex::new(());

    #[test]
    fn exit_waits_for_started_work_even_if_it_panics() {
        let _alone = ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        static DONE: AtomicU64 = AtomicU64::new(0);
        for i in 0..8 {
            start(move || {
                std::thread::sleep(std::time::Duration::from_millis(20));
                DONE.fetch_add(1, Ordering::SeqCst);
                assert!(i != 3, "one job fails");
            });
        }
        finish();
        assert_eq!(DONE.load(Ordering::SeqCst), 8);
        assert_eq!(*RUNNING.lock().unwrap(), 0);
    }

    /// Jobs that start jobs, wait and fail: none is left when the process may exit.
    #[tear_pbt::test]
    fn exit_waits_for_jobs_that_start_jobs() {
        fn job(depth: u8, millis: u64, fails: bool, done: std::sync::Arc<AtomicU64>) {
            start(move || {
                std::thread::sleep(std::time::Duration::from_millis(millis));
                if depth > 0 {
                    job(depth - 1, millis, fails, done.clone());
                }
                done.fetch_add(1, Ordering::SeqCst);
                if fails {
                    // Ends the thread as a panic does, without the message.
                    std::panic::resume_unwind(Box::new(()));
                }
            });
        }
        let jobs = gens::vec(gens::tuple((gens::u8_range(0..=3), gens::u64_range(0..=3), bool::arbitrary())), 0..=8);
        property(jobs, |_cx, jobs| {
            let _alone = ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            let done = std::sync::Arc::new(AtomicU64::new(0));
            for (depth, millis, fails) in &jobs {
                job(*depth, *millis, *fails, done.clone());
            }
            finish();
            prop_assert_eq!(done.load(Ordering::SeqCst), jobs.iter().map(|(depth, ..)| u64::from(*depth) + 1).sum::<u64>());
        })
        .runs(50)
        .check();
    }
}
