//! The opt-in debug log (`--debug`, `--debug=<path>`, `ENQUADRE_DEBUG_LOG`): one JSON line per
//! event, appended by one writer thread per process. The core decides what is written and when;
//! this owns the file, the clock and the thread. While the log is off, a call costs one atomic load.

#[cfg(unix)]
use crate::raw::Raw;
use crate::store;
use enquadre_core::{
    Trap,
    config::{self, DebugFlag, Event, Journal, LogRequest, LogTarget, Moment, Platform, QUEUE_CAPACITY, SLOW_IO_US, Summary, Writes},
};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
#[cfg(unix)]
use std::path::PathBuf;

static ENABLED: AtomicBool = AtomicBool::new(false);
static LOGGER: Mutex<Option<Logger>> = Mutex::new(None);

struct Logger {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
    /// Held shared while the log is open, so no other process moves it away.
    _lock: Option<store::Locked>,
}

struct Shared {
    journal: Mutex<Journal>,
    wake: Condvar,
    opened: Instant,
}

/// Flushes the log when `main` returns.
pub struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        shutdown();
    }
}

/// Opens the log if the flag or the variable asks for one. Call it once, before other threads
/// start: it exports the variable for child processes.
pub fn init(flag: Option<&DebugFlag>, role: &str) -> Guard {
    let variable = std::env::var_os(config::DEBUG_VARIABLE);
    if let Some(request) = request(flag, variable.as_deref()) {
        let cwd = std::env::current_dir().ok();
        match target(request, &store::folder(), cwd.as_deref()) {
            Ok(Some(target)) => match Logger::open(&target, role) {
                Ok(logger) => {
                    if target.announce {
                        // SAFETY: `init` runs before the process has a second thread.
                        unsafe { std::env::set_var(config::DEBUG_VARIABLE, &target.path) };
                        eprintln!("Enquadre debug log: {}", target.path.display());
                    }
                    *LOGGER.lock().unwrap() = Some(logger);
                    ENABLED.store(true, Ordering::Relaxed);
                }
                Err(error) => eprintln!("Enquadre debug: could not open {}: {error}", target.path.display()),
            },
            Ok(None) => {}
            Err(trap) => eprintln!("Enquadre debug: {trap}"),
        }
    }
    Guard
}

type Request<'a> = (Option<&'a DebugFlag>, Option<&'a OsStr>);

fn request<'a>(flag: Option<&'a DebugFlag>, variable: Option<&'a OsStr>) -> Option<Request<'a>> {
    (flag.is_some() || variable.is_some()).then_some((flag, variable))
}

fn target((flag, variable): Request, folder: &Path, cwd: Option<&Path>) -> Result<Option<LogTarget>, Trap> {
    let ask = |flag: Option<&DebugFlag>, variable: Option<&OsStr>, folder: &Path, cwd: Option<&Path>| match LogRequest::new(flag, variable) {
        Some(request) => config::log_target(Platform::HOST, &request, folder, cwd),
        None => Ok(None),
    };
    // Not every path is text.
    #[cfg(unix)]
    {
        let named = if let Some(DebugFlag::Path(path)) = flag { Some(path) } else { None };
        let texts = [named.map(|path| path.as_os_str()), variable, Some(folder.as_os_str()), cwd.map(Path::as_os_str)];
        if let Some(raw) = Raw::apart_from_os(&texts.map(Option::unwrap_or_default)) {
            let text = |path: &OsStr| PathBuf::from(raw.os_text(path));
            let flag = named.map(|path| DebugFlag::Path(text(path.as_os_str()))).or(flag.cloned());
            let (variable, cwd) = (variable.map(text), cwd.map(|cwd| text(cwd.as_os_str())));
            let target = ask(flag.as_ref(), variable.as_ref().map(|path| path.as_os_str()), &text(folder.as_os_str()), cwd.as_deref())?;
            return Ok(target.map(|target| LogTarget {
                path: raw.path(target.path),
                previous: raw.path(target.previous),
                lock: target.lock.map(|lock| raw.path(lock)),
                ..target
            }));
        }
    }
    ask(flag, variable, folder, cwd)
}

/// Writes what is queued and ends the log. Call it before `process::exit`; twice is fine.
pub fn shutdown() {
    ENABLED.store(false, Ordering::Relaxed);
    let Some(mut logger) = LOGGER.lock().unwrap().take() else { return };
    let _ = logger.shared.journal.lock().unwrap().close();
    logger.shared.wake.notify_one();
    if let Some(writer) = logger.writer.take() {
        let _ = writer.join();
    }
}

impl Logger {
    fn open(target: &LogTarget, role: &str) -> io::Result<Logger> {
        for path in [Some(&target.path), target.lock.as_ref()].into_iter().flatten() {
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
        }
        let lock = target.lock.as_deref().and_then(|lock| rotate(target, lock));
        let mut file = OpenOptions::new().append(true).create(true).open(&target.path)?;
        let journal = Journal::new(std::process::id(), role, QUEUE_CAPACITY).map_err(io::Error::other)?;
        let shared = Arc::new(Shared { journal: Mutex::new(journal), wake: Condvar::new(), opened: Instant::now() });
        let detail = config::session_detail(crate::site::VERSION, std::env::consts::OS, std::env::consts::ARCH, &target.path)
            .map_err(io::Error::other)?;
        shared.record(Event { kind: "session", name: "start", detail: Some(&detail), ..Event::default() });
        let writer = std::thread::Builder::new().name("debug-log".into()).spawn({
            let shared = Arc::clone(&shared);
            move || shared.write_to(&mut file)
        })?;
        Ok(Logger { shared, writer: Some(writer), _lock: lock })
    }
}

/// Moves a full log aside if no other process has it open, then holds the lock shared.
fn rotate(target: &LogTarget, lock: &Path) -> Option<store::Locked> {
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock).ok()?;
    let alone = target.rotates && lock.try_lock().is_ok();
    let bytes = fs::metadata(&target.path).map_or(0, |file| file.len());
    if config::should_rotate(target, alone, bytes).unwrap_or(false) {
        let _ = fs::remove_file(&target.previous);
        let _ = fs::rename(&target.path, &target.previous);
    }
    if alone {
        let _ = lock.unlock();
    }
    lock.lock_shared().ok()?;
    Some(store::Locked(lock))
}

impl Shared {
    fn now(&self) -> Moment {
        let ts_us = micros(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default());
        Moment { ts_us, mono_us: micros(self.opened.elapsed()) }
    }

    fn record(&self, event: Event) {
        let event = Event { at: self.now(), ..event };
        if self.journal.lock().unwrap().record(&event).unwrap_or(false) {
            self.wake.notify_one();
        }
    }

    fn write_to(&self, file: &mut File) {
        let mut journal = self.journal.lock().unwrap();
        loop {
            let Ok(Writes { chunks, wait_us, done }) = journal.write(self.now()) else { return };
            if !chunks.is_empty() {
                // Never hold up the threads that record while the disk is slow.
                drop(journal);
                let written = chunks.iter().try_for_each(|chunk| file.write_all(chunk.as_bytes()));
                journal = self.journal.lock().unwrap();
                if let Err(error) = written {
                    ENABLED.store(false, Ordering::Relaxed);
                    let _ = journal.abandon();
                    eprintln!("Enquadre debug: stopping after write error: {error}");
                    return;
                }
                if !done {
                    continue;
                }
            }
            if done {
                return;
            }
            journal = match wait_us {
                Some(wait) => self.wake.wait_timeout(journal, Duration::from_micros(wait)).unwrap().0,
                None => self.wake.wait(journal).unwrap(),
            };
        }
    }
}

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

#[cold]
fn emit(event: Event) {
    if let Some(logger) = LOGGER.lock().unwrap().as_ref() {
        logger.shared.record(event);
    }
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Records that `name` happened.
pub fn mark(name: &str) {
    if enabled() {
        emit(Event { kind: "mark", name, ..Event::default() });
    }
}

/// Records a milestone, and with `ENQUADRE_TRACE=1` prints it to stderr too. Wall time puts all of
/// the app's processes on one timeline.
pub fn trace(stage: &str) {
    static PRINTS: OnceLock<bool> = OnceLock::new();
    if *PRINTS.get_or_init(|| std::env::var_os("ENQUADRE_TRACE").is_some_and(|value| value == "1")) {
        let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        eprintln!("enquadre {} {} {stage}", time.as_micros(), std::process::id());
    }
    mark(stage);
}

/// Times what happens until it is finished or dropped.
pub struct Span {
    name: &'static str,
    start: Option<Instant>,
    threshold_us: u64,
}

pub fn span(name: &'static str) -> Span {
    Span { name, start: enabled().then(Instant::now), threshold_us: 0 }
}

/// A span for settings and disk access: logged only when it was slow.
pub fn slow_span(name: &'static str) -> Span {
    Span { threshold_us: SLOW_IO_US, ..span(name) }
}

impl Span {
    /// `detail` runs only when the span is logged.
    pub fn finish_with(mut self, detail: impl FnOnce() -> String) {
        self.end(Some(detail));
    }

    fn end(&mut self, detail: Option<impl FnOnce() -> String>) {
        let Some(start) = self.start.take() else { return };
        let duration = micros(start.elapsed());
        if let Ok(Some(kind)) = config::span_kind(duration, self.threshold_us) {
            let detail = detail.map(|detail| detail());
            emit(Event { kind: &kind, name: self.name, dur_us: Some(duration), detail: detail.as_deref(), ..Event::default() });
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        self.end(None::<fn() -> String>);
    }
}

/// Frame times of one kind of work: slow frames at once, the rest as a summary now and then.
pub struct Frames {
    name: &'static str,
    stats: config::FrameStats,
}

impl Frames {
    pub const fn new(name: &'static str) -> Self {
        Frames { name, stats: config::FrameStats::new() }
    }

    /// Runs `work` as one frame. `detail` describes a slow one.
    pub fn time<T>(&mut self, detail: impl FnOnce() -> String, work: impl FnOnce() -> T) -> T {
        if !enabled() {
            return work();
        }
        let start = Instant::now();
        let out = work();
        let duration = micros(start.elapsed());
        if let Ok((slow, summary)) = self.stats.add(duration) {
            if let Some(summary) = summary {
                self.summarize(summary);
            }
            if slow {
                emit(Event { kind: "slow", name: self.name, dur_us: Some(duration), detail: Some(&detail()), ..Event::default() });
            }
        }
        out
    }

    fn summarize(&self, summary: Summary) {
        emit(Event { kind: "summary", name: self.name, summary: Some(summary), ..Event::default() });
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Some(summary) = self.stats.take() {
            self.summarize(summary);
        }
    }
}

/// What the core answered, or `None` after reporting the bug that stopped it.
pub fn answer<T>(result: Result<T, Trap>) -> Option<T> {
    result.map_err(|trap| eprintln!("Enquadre: internal error: {trap}")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    /// What TEAR found: a log in a folder that isn't text went to one with another name.
    #[cfg(unix)]
    #[test]
    fn a_log_goes_into_a_folder_that_is_not_text() {
        use std::os::unix::ffi::OsStrExt;
        let folder = Path::new(OsStr::from_bytes(b"/app/\xff"));
        let target = target((Some(&DebugFlag::Default), None), folder, None).unwrap().unwrap();
        assert_eq!(target.path.parent(), Some(folder));
    }

    #[test]
    fn a_log_holds_every_event_in_order_and_rotates_when_alone() {
        let folder = tempfile::tempdir().unwrap();
        let target = LogTarget {
            path: folder.path().join("debug.jsonl"),
            previous: folder.path().join("debug.prev.jsonl"),
            lock: Some(folder.path().join("debug.lock")),
            rotates: true,
            announce: false,
        };
        let mut logger = Logger::open(&target, "test").unwrap();
        for i in 0..300 {
            logger.shared.record(Event { kind: "mark", name: "step", dur_us: Some(i), ..Event::default() });
        }
        // Another process has the log open, so it stays.
        let file = OpenOptions::new().write(true).open(&target.path).unwrap();
        file.set_len(17 << 20).unwrap();
        drop(rotate(&target, target.lock.as_deref().unwrap()));
        assert!(!target.previous.exists());
        file.set_len(0).unwrap();

        logger.shared.journal.lock().unwrap().close().unwrap();
        logger.shared.wake.notify_one();
        logger.writer.take().unwrap().join().unwrap();
        let text = fs::read_to_string(&target.path).unwrap();
        let rows: Vec<serde_json::Value> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        let steps: Vec<_> = rows.iter().filter(|row| row["name"] == "step").map(|row| row["dur_us"].as_u64().unwrap()).collect();
        assert!(steps.is_sorted() && steps.last() == Some(&299));
        assert_eq!(rows.last().unwrap()["name"], "end");

        drop(logger);
        file.set_len(17 << 20).unwrap();
        assert!(rotate(&target, target.lock.as_deref().unwrap()).is_some());
        assert!(target.previous.exists() && !target.path.exists());
    }

    /// The log is the file that was asked for, whatever bytes its path has.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn the_log_is_where_it_was_asked_for() {
        use std::{ffi::OsString, os::unix::ffi::OsStringExt};
        let bits = gens::constant_from([&b"/"[..], b"a", b"\xff", b"\xe9t\xe9", "é漢".as_bytes(), "\u{e0ff}".as_bytes(), b" ", b"log.jsonl"]);
        let path = gens::vec(bits, 1..=4).map(|bits| PathBuf::from(OsString::from_vec(bits.concat())));
        let kind = gens::constant_from(["flag", "default", "inherited"]);
        property(gens::tuple((path.clone(), path.clone(), path, kind)), |cx, (named, folder, cwd, kind)| {
            cx.collect(if [&named, &folder, &cwd].iter().all(|path| path.to_str().is_some()) { "text" } else { "not text" });
            let (folder, cwd) = (Path::new("/app").join(folder.strip_prefix("/").unwrap_or(&folder)), Path::new("/cwd").join(cwd.strip_prefix("/").unwrap_or(&cwd)));
            let flag = match kind {
                "flag" => Some(DebugFlag::Path(named.clone())),
                "default" => Some(DebugFlag::Default),
                _ => None,
            };
            let variable = (kind == "inherited").then_some(named.as_os_str());
            let Some(target) = target((flag.as_ref(), variable), &folder, Some(&cwd)).unwrap() else { return prop_assert_eq!(kind, "inherited") };
            let same = |path: &Path| path.components().collect::<PathBuf>();
            if kind == "default" {
                prop_assert_eq!(target.path.parent().map(same), Some(same(&folder)));
            } else {
                prop_assert_eq!(same(&target.path), same(&cwd.join(&named)));
            }
            config::should_rotate(&target, true, 1 << 30).unwrap();
        })
        .cover("not text", 20.)
        .check();
    }

    /// Several processes write one log at once, some with odd names: every line is whole, and each
    /// process's events are there in order.
    #[tear_pbt::test]
    fn processes_share_a_log() {
        let text = gens::one_of(vec![gens::string(), gens::constant_from(["", "a\nb", "\u{0}\u{7f}", "\"}\n{\"", "é漢👩‍👩‍👧"].map(String::from))]);
        let events = gens::vec(gens::tuple((text.clone(), gens::option(text), gens::u32_range(0..=300))), 1..=60);
        property(gens::vec(events, 1..=4), |_cx, processes| {
            let folder = tempfile::tempdir().unwrap();
            let target = LogTarget {
                path: folder.path().join("debug.jsonl"),
                previous: folder.path().join("debug.prev.jsonl"),
                lock: Some(folder.path().join("debug.lock")),
                rotates: true,
                announce: false,
            };
            std::thread::scope(|scope| {
                for (n, events) in processes.iter().enumerate() {
                    let target = &target;
                    scope.spawn(move || {
                        let mut logger = Logger::open(target, &format!("role {n}")).unwrap();
                        for (i, (name, detail, wait)) in events.iter().enumerate() {
                            logger.shared.record(Event { kind: "mark", name, dur_us: Some(i as u64), detail: detail.as_deref(), ..Event::default() });
                            std::thread::sleep(Duration::from_micros((*wait).into()));
                        }
                        logger.shared.journal.lock().unwrap().close().unwrap();
                        logger.shared.wake.notify_one();
                        logger.writer.take().unwrap().join().unwrap();
                    });
                }
            });
            let text = fs::read_to_string(&target.path).unwrap();
            let rows: Vec<serde_json::Value> = text.lines().map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line:?}"))).collect();
            prop_assert!(text.ends_with('\n'));
            for (n, events) in processes.iter().enumerate() {
                let own: Vec<_> = rows.iter().filter(|row| row["role"] == format!("role {n}") && row["kind"] == "mark").collect();
                let order: Vec<_> = own.iter().map(|row| row["dur_us"].as_u64().unwrap()).collect();
                prop_assert_eq!(order, (0..events.len() as u64).collect::<Vec<_>>());
                for (row, (name, detail, _)) in own.iter().zip(events) {
                    prop_assert_eq!(row["name"].as_str(), Some(name.as_str()));
                    prop_assert_eq!(row["detail"].as_str(), detail.as_deref());
                }
            }
        })
        .runs(40)
        .check();
    }
}
