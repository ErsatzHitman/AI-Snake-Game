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
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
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

/// As [`start`], after all that was given to this before.
pub fn in_order(work: impl FnOnce() + Send + 'static) {
    static QUEUE: Mutex<VecDeque<Box<dyn FnOnce() + Send>>> = Mutex::new(VecDeque::new());
    static TURN: Mutex<()> = Mutex::new(());
    QUEUE.lock().unwrap_or_else(PoisonError::into_inner).push_back(Box::new(work));
    start(|| {
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let work = QUEUE.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        if let Some(work) = work {
            work();
        }
    });
}

/// Waits for started work.
pub fn wait() {
    drop(ENDED.wait_while(RUNNING.lock().unwrap(), |running| *running > 0).unwrap());
}

/// Waits for started work and sounds, then ends the log. `main` calls it; so must whatever exits
/// the process some other way.
pub fn finish() {
    wait();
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

/// Counts copies and saves, so a slow command's link can't replace what came after it. The lock is
/// held while something goes on the clipboard: a copy that takes long is newer from its start.
struct Turns(Mutex<u64>);

static TURNS: Turns = Turns(Mutex::new(0));

impl Turns {
    /// Does a copy, and says which turn it was if it worked.
    fn copy(&self, copy: impl FnOnce() -> bool) -> Option<u64> {
        let mut turn = self.0.lock().unwrap();
        *turn += 1;
        copy().then_some(*turn)
    }

    /// The turn of a save.
    fn save(&self) -> u64 {
        let mut turn = self.0.lock().unwrap();
        *turn += 1;
        *turn
    }

    /// Copies the link that belongs to `turn`, unless there was a newer one.
    fn link(&self, turn: u64, copy: impl FnOnce() -> bool) {
        let newest = self.0.lock().unwrap();
        if *newest == turn {
            copy();
        }
    }
}

/// This process put something on the clipboard and, on Linux, takes it along when it exits.
static OWNS_CLIPBOARD: AtomicBool = AtomicBool::new(false);

/// False, after telling why, when the clipboard refused.
fn set(clip: &Clip) -> bool {
    let span = log::span("clipboard.set");
    let result = platform::copy(clip);
    span.finish_with(|| match clip {
        Clip::Image(image) => format!("image {}x{} ok={}", image.width, image.height, result.is_ok()),
        Clip::Text(text) => format!("text len={} ok={}", text.len(), result.is_ok()),
    });
    if let Err(error) = &result {
        notify(&format!("Could not copy to the clipboard. {error}"));
        return false;
    }
    OWNS_CLIPBOARD.store(true, Ordering::SeqCst);
    true
}

/// Copies from this process. False, after telling why, when the clipboard refused. An image also
/// runs the after-capture command, whose link then replaces it.
pub fn copy_here(clip: &Clip) -> bool {
    copy_quick(clip, false)
}

fn copy_quick(clip: &Clip, quick: bool) -> bool {
    let Some(turn) = place(clip, quick) else { return false };
    if let Clip::Image(image) = clip {
        after_capture(turn, |command| files::run_on_image(command, image));
    }
    true
}

/// The copy without the command; its turn if it worked.
fn place(clip: &Clip, quick: bool) -> Option<u64> {
    let turn = TURNS.copy(|| set(clip))?;
    sound::play(Cue::Done);
    if let (Clip::Image(image), true) = (clip, quick) {
        notify_done(&format!("Copied {} × {}", image.width, image.height));
    }
    Some(turn)
}

/// The Copy of any window: through the listener, which outlives this process, or from here.
/// True once the clipboard (or the listener) has it.
pub fn copy(clip: Clip) -> bool {
    deliver(clip, false)
}

fn deliver(clip: Clip, quick: bool) -> bool {
    hand_over(clip, quick, report::send, copy_quick)
}

/// Gives `clip` to the listener with `send`. Without one, or when it quit while this window stayed open,
/// the copy is made `here`.
fn hand_over(clip: Clip, quick: bool, send: impl FnOnce(&Report) -> std::io::Result<()>, here: impl FnOnce(&Clip, bool) -> bool) -> bool {
    let report = match clip {
        Clip::Image(image) if quick => Report::QuickCopy(image),
        Clip::Image(image) => Report::Copy(image),
        Clip::Text(text) => Report::Text(text),
    };
    if send(&report).is_ok() {
        return true;
    }
    let clip = match report {
        Report::Copy(image) | Report::QuickCopy(image) => Clip::Image(image),
        Report::Text(text) => Clip::Text(text),
        _ => return false,
    };
    here(&clip, quick)
}

/// Whether this process, not its listener, has made copies.
pub fn owns_clipboard() -> bool {
    OWNS_CLIPBOARD.load(Ordering::SeqCst)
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
    if cfg!(target_os = "linux") && owns_clipboard() {
        sound::flush();
        platform::wait_until_replaced();
    }
}

/// Does what a child asked for. An after-capture command runs on its own thread, so what the child says
/// next need not wait for it. Neither does quitting: it may be a program that stays open.
pub fn take(report: Report) {
    let image = |image, quick| {
        let clip = Clip::Image(image);
        if let (Some(turn), Clip::Image(image)) = (place(&clip, quick), clip) {
            std::thread::spawn(move || after_capture(turn, |command| files::run_on_image(command, &image)));
        }
    };
    match report {
        Report::Copy(copied) => image(copied, false),
        Report::QuickCopy(copied) => image(copied, true),
        Report::Text(text) => drop(copy_quick(&Clip::Text(text), false)),
        Report::Shutter => sound::play(Cue::Shutter),
        Report::Saved(path) => {
            let turn = place_save();
            std::thread::spawn(move || after_capture(turn, |command| files::run(command, &path)));
        }
        Report::SelectionFinished | Report::Region { .. } => {}
    }
}

/// Runs the after-capture command, if there is one, and copies the link it prints unless a copy or
/// save came after its own `turn`.
fn after_capture(turn: u64, run: impl FnOnce(&str) -> Result<Option<String>, String>) {
    let Some(command) = log::answer(store::load().command()).flatten() else { return };
    match run(&command) {
        Ok(Some(link)) => TURNS.link(turn, || set(&Clip::Text(link))),
        Ok(None) => {}
        Err(error) => notify(&log::answer(config::command_failed(&error)).unwrap_or(error)),
    }
}

// ---- Saves

fn place_save() -> u64 {
    sound::play(Cue::Done);
    TURNS.save()
}

fn saved_here(path: &Path) {
    after_capture(place_save(), |command| files::run(command, path));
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
    use std::sync::atomic::AtomicU64;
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

    /// Editors copy and save at once, each with a command that takes its time to print a link: nothing
    /// replaces what came after it, and the last one's link arrives.
    #[tear_pbt::test]
    fn no_link_replaces_something_newer() {
        let time = || gens::u64_range(0..=3);
        // A save or a copy, when it starts, how long the clipboard takes and how long the command.
        let job = gens::tuple((bool::arbitrary(), time(), time(), gens::option(time())));
        property(gens::vec(job, 1..=5), |cx, jobs| {
            let sleep = |millis| std::thread::sleep(std::time::Duration::from_millis(millis));
            let turns = Turns(Mutex::new(0));
            // The turns whose image or link went on the clipboard.
            let clipboard = Mutex::new(Vec::new());
            let ends = std::thread::scope(|scope| {
                let jobs = jobs.iter().map(|&(is_save, start, copying, link)| {
                    let (turns, clipboard) = (&turns, &clipboard);
                    scope.spawn(move || {
                        sleep(start);
                        let mut own = None;
                        let turn = if is_save {
                            turns.save()
                        } else {
                            let turn = turns.copy(|| {
                                sleep(copying);
                                let mut clipboard = clipboard.lock().unwrap();
                                own = Some(clipboard.len());
                                clipboard.push(0);
                                true
                            });
                            turn.unwrap()
                        };
                        if let Some(own) = own {
                            clipboard.lock().unwrap()[own] = turn;
                        }
                        let Some(link) = link else { return (turn, false) };
                        sleep(link);
                        turns.link(turn, || {
                            sleep(copying);
                            clipboard.lock().unwrap().push(turn);
                            true
                        });
                        (turn, true)
                    })
                });
                let jobs: Vec<_> = jobs.collect();
                jobs.into_iter().map(|job| job.join().unwrap()).collect::<Vec<_>>()
            });
            let clipboard = clipboard.into_inner().unwrap();
            let mut order: Vec<_> = ends.iter().map(|(turn, _)| *turn).collect();
            order.sort_unstable();
            prop_assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "turns {order:?}");
            prop_assert!(clipboard.is_sorted(), "{clipboard:?}");
            let last = ends.iter().max().unwrap();
            cx.collect(if last.1 { "link" } else { "no link" });
            prop_assert!(!last.1 || clipboard.last() == Some(&last.0), "{clipboard:?} after {ends:?}");
        })
        .cover("link", 20.)
        .runs(100)
        .check();
    }

    /// A child that another test is just starting may still have the reading end.
    #[cfg(unix)]
    fn until_nobody_reads(writer: &std::io::PipeWriter) {
        let start = std::time::Instant::now();
        // macOS says that a pipe is closed only to who asks whether it can be written.
        let mut poll = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(writer), events: libc::POLLOUT, revents: 0 };
        while poll.revents & (libc::POLLERR | libc::POLLHUP) == 0 {
            assert!(start.elapsed() < std::time::Duration::from_secs(10), "somebody still reads");
            std::thread::sleep(std::time::Duration::from_millis(1));
            // SAFETY: one valid entry.
            unsafe { libc::poll(&mut poll, 1, 0) };
        }
    }

    /// The tray quits at any time while a window stays open: each copy arrives there or is made here.
    #[tear_pbt::test]
    fn a_copy_arrives_without_the_tray() {
        let image = gens::constant_from([0, 1, 200]).map(|side: u32| Image { width: side, height: side, pixels: vec![side as u8; (side * side * 4) as usize] });
        let clip = gens::one_of(vec![image.map(Clip::Image), gens::string().map(Clip::Text)]);
        let copies = gens::vec(gens::tuple((clip, bool::arbitrary())), 1..=6);
        property(gens::tuple((copies, gens::usize_range(0..=6))), |cx, (copies, heard)| {
            let heard = heard.min(copies.len());
            cx.collect(if heard < copies.len() { "quit" } else { "stayed" });
            let (mut reader, mut writer) = std::io::pipe().unwrap();
            let tray = std::thread::spawn(move || (0..heard).map(|_| Report::read(&mut reader).unwrap()).collect::<Vec<_>>());
            let mut tray = Some(tray);
            let mut told = Vec::new();
            let mut here = Vec::new();
            for (n, (clip, quick)) in copies.iter().enumerate() {
                if n == heard {
                    told = tray.take().unwrap().join().unwrap();
                    #[cfg(unix)]
                    until_nobody_reads(&writer);
                }
                let worked = hand_over(clip.clone(), *quick, |report| report.write(&mut writer), |clip, quick| {
                    here.push((clip.clone(), quick));
                    true
                });
                prop_assert!(worked, "copy {n} is lost");
            }
            let told = tray.map_or(told, |tray| tray.join().unwrap()).into_iter().map(|report| match report {
                Report::Copy(image) => (Clip::Image(image), false),
                Report::QuickCopy(image) => (Clip::Image(image), true),
                Report::Text(text) => (Clip::Text(text), false),
                odd => panic!("{odd:?}"),
            });
            let plain = |(clip, quick): (Clip, bool)| (clip.clone(), quick && matches!(clip, Clip::Image(_)));
            prop_assert_eq!(told.chain(here).map(plain).collect::<Vec<_>>(), copies.into_iter().map(plain).collect::<Vec<_>>());
        })
        .cover("quit", 20.)
        .cover("stayed", 5.)
        .check();
    }

    /// What TEAR found, one after the other: a link after a save, and one during a copy.
    #[test]
    fn an_older_link_is_dropped() {
        let turns = Turns(Mutex::new(0));
        let copied = turns.copy(|| true).unwrap();
        let saved = turns.save();
        turns.link(copied, || panic!("a save came after it"));
        let mut is_linked = false;
        turns.link(saved, || {
            is_linked = true;
            true
        });
        assert!(is_linked);
        std::thread::scope(|scope| {
            let (started, start) = std::sync::mpsc::channel();
            let turns = &turns;
            scope.spawn(move || {
                turns.copy(|| {
                    started.send(()).unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    true
                })
            });
            start.recv().unwrap();
            turns.link(saved, || panic!("a copy has begun"));
        });
    }

    /// What TEAR found: an open editor couldn't copy once the tray had quit.
    #[test]
    fn a_copy_is_made_here_when_the_tray_is_gone() {
        let clip = Clip::Text("a".into());
        let gone = |_: &Report| Err(std::io::ErrorKind::BrokenPipe.into());
        let mut made = None;
        assert!(hand_over(clip.clone(), true, gone, |clip, quick| {
            made = Some((clip.clone(), quick));
            true
        }));
        assert_eq!(made, Some((clip, true)));
        assert!(!hand_over(Clip::Text("a".into()), false, gone, |_, _| false));
    }
}
