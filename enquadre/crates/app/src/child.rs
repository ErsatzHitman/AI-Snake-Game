//! The app's own processes: starting them, listening to them, and the one capture at a time.
//!
//! Each role is a process, as in `config::Command`. The tray, or a `--capture` that a desktop
//! shortcut started, is the coordinator: it holds the clipboard, plays the sounds and runs the
//! after-capture command for the children that report to it (see `report`).

use crate::{
    files, log,
    output::{self, Clip},
    platform,
    report::{self, EditorInput, Handoff, Report},
    store,
};
use enquadre_core::{
    capture::{CAPTURE, Rect},
    config::{Region, Trigger},
    render::Image,
};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions, TryLockError},
    io::{self, PipeReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Mutex, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};

const DELAY: &str = "ENQUADRE_CAPTURE_DELAY";
const REGIONS: &str = "ENQUADRE_REGIONS";

// ---- Starting

fn command(args: &[&str]) -> io::Result<Command> {
    let mut command = Command::new(platform::executable()?);
    command.args(args).env_remove(report::PIPE).env_remove(DELAY).env_remove(REGIONS);
    Ok(command)
}

/// Starts `Enquadre <args>` on its own: the countdown, the settings, the welcome window. Wait for
/// it on another thread, for example with [`on_exit`].
pub fn spawn_plain(args: &[&str]) -> Option<Child> {
    started(args, command(args).and_then(|mut command| command.spawn())).inspect(let_forward)
}

/// Windows lets only the process that had the last input open a window in front, or pass that on.
fn let_forward(child: &Child) {
    rune::allow_foreground(Some(child.id()));
}

fn started<T>(args: &[&str], result: io::Result<T>) -> Option<T> {
    result.map_err(|error| eprintln!("Could not start {}: {error}", args.join(" "))).ok()
}

/// Runs `done` once `child` has ended.
pub fn on_exit(mut child: Child, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let _ = child.wait();
        done();
    });
}

/// Starts `Enquadre <args>` with a stdin to write to and a pipe for its reports.
fn spawn(args: &[&str], env: &[(&str, String)]) -> Option<(Child, PipeReader)> {
    let start = || {
        let (reader, writer) = io::pipe()?;
        let mut command = command(args)?;
        command.stdin(Stdio::piped()).envs(env.iter().map(|(name, value)| (name, value)));
        // Closing this process's end lets the reader see the child's exit.
        let child = spawn_with_pipe(&mut command, &File::from(owned(writer)))?;
        let_forward(&child);
        Ok((child, reader))
    };
    started(args, start())
}

#[cfg(unix)]
fn owned(writer: io::PipeWriter) -> std::os::fd::OwnedFd {
    writer.into()
}

#[cfg(windows)]
fn owned(writer: io::PipeWriter) -> std::os::windows::io::OwnedHandle {
    writer.into()
}

/// Starts `command` with `pipe` inherited under the same number.
#[cfg(unix)]
fn spawn_with_pipe(command: &mut Command, pipe: &File) -> io::Result<Child> {
    use std::os::{fd::AsRawFd, unix::process::CommandExt};
    let fd = pipe.as_raw_fd();
    command.env(report::PIPE, fd.to_string());
    // SAFETY: `fcntl` may be called between `fork` and `exec`.
    unsafe {
        command.pre_exec(move || match libc::fcntl(fd, libc::F_SETFD, 0) {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command.spawn()
}

#[cfg(windows)]
fn spawn_with_pipe(command: &mut Command, pipe: &File) -> io::Result<Child> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    // A child started meanwhile would inherit the pipe too and keep it open.
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ALONE.lock().unwrap();
    let handle = pipe.as_raw_handle();
    command.env(report::PIPE, (handle as isize).to_string());
    let inherit = |flags| match unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flags) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    };
    inherit(HANDLE_FLAG_INHERIT)?;
    let child = command.spawn();
    let _ = inherit(0);
    child
}

/// Does what a child reports until it ends. `finished` runs when its capture screen closes.
fn listen(mut child: Child, mut reports: PipeReader, mut finished: impl FnMut() + Send + 'static, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        while let Some(report) = Report::read(&mut reports) {
            match report {
                Report::SelectionFinished => finished(),
                Report::Region { monitor, area } => {
                    LAST.lock().unwrap().get_or_insert_default().insert(monitor, area);
                }
                report => output::take(report),
            }
        }
        // After something this version doesn't know the child must not wait for its reader.
        drop(reports);
        let _ = child.wait();
        finished();
        done();
    });
}

/// Opens an editor on `image`, from the coordinator. `done` runs when the editor has ended.
pub fn edit(image: Image, name: &str, done: impl FnOnce() + Send + 'static) {
    let handoff = Handoff::new(image, name, platform::cursor().unwrap_or_default());
    if let Some((mut child, reports)) = spawn(&["--editor"], &[]) {
        let stdin = child.stdin.take();
        listen(child, reports, || {}, done);
        if let Some(Err(error)) = stdin.map(|mut stdin| handoff.write(&mut stdin)) {
            eprintln!("Could not send the image to its window: {error}");
        }
    }
}

/// Starts `--open`, the editor on a file chosen in a dialog.
pub fn open_image(done: impl FnOnce() + Send + 'static) {
    if let Some((child, reports)) = spawn(&["--open"], &[]) {
        listen(child, reports, || {}, done);
    }
}

// ---- One capture at a time

/// The capture in progress: from the delay, through the screenshot, to the end of the selection.
/// Dropping it lets the next one start, so an open editor never blocks a capture.
pub struct CaptureGuard(#[allow(dead_code, reason = "held for its lock")] Option<store::Locked>);

/// `None` while another process is capturing.
pub fn begin_capture() -> Option<CaptureGuard> {
    begin_capture_at(&store::file("capture.lock"))
}

fn begin_capture_at(path: &Path) -> Option<CaptureGuard> {
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    // Without a lock file, two captures at once are better than none.
    let Ok(file) = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path) else {
        return Some(CaptureGuard(None));
    };
    match file.try_lock() {
        Ok(()) => Some(CaptureGuard(Some(store::Locked(file)))),
        Err(TryLockError::WouldBlock) => None,
        Err(TryLockError::Error(_)) => Some(CaptureGuard(None)),
    }
}

/// The last area on each monitor, while the coordinator lives.
static LAST: Mutex<Option<HashMap<String, Rect>>> = Mutex::new(None);

/// Starts `--capture` from the tray, unless one is running. `delay` replaces the saved one.
/// `done` runs once the capture screen and all it did has ended.
pub fn start_capture(trigger: Trigger, delay: Option<u8>, done: impl FnOnce() + Send + 'static) {
    let Some(guard) = begin_capture() else { return };
    let args: &[&str] = match trigger {
        Trigger::Main => &["--capture"],
        Trigger::Copy => &["--capture", "--copy"],
        Trigger::Save => &["--capture", "--save"],
    };
    let mut env = Vec::new();
    if let Some(delay) = delay {
        env.push((DELAY, delay.to_string()));
    }
    if let Some(regions) = LAST.lock().unwrap().as_ref() {
        env.push((REGIONS, serde_json::to_string(regions).unwrap_or_default()));
    }
    if let Some((child, reports)) = spawn(args, &env) {
        let mut guard = Some(guard);
        listen(child, reports, move || drop(guard.take()), done);
    }
}

/// The selecting part of a `--capture` process.
pub struct Selection(Option<CaptureGuard>);

/// Waits for `child` to end, and says how long that took. Stops it when it takes longer than `limit`:
/// a window can't close while its graphics are still being set up, which can take many seconds.
fn ends_within(child: &mut Child, limit: Duration) -> Option<Duration> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if !matches!(child.try_wait(), Ok(None)) {
            return Some(start.elapsed());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

impl Selection {
    /// `None` when another process is already capturing: then exit.
    pub fn begin() -> Option<Selection> {
        // The tray holds the lock for the captures it starts.
        if report::has_listener() { Some(Selection(None)) } else { begin_capture().map(|guard| Selection(Some(guard))) }
    }

    /// Waits out the delay: with a countdown by the pointer, or where no window can go there
    /// (Wayland), by just waiting. Blocks; call it before any window opens.
    pub fn wait_delay(&self) {
        let asked = std::env::var(DELAY).ok();
        let saved = store::load().delay;
        let seconds = log::answer(enquadre_core::config::capture_delay(asked.as_deref(), saved)).unwrap_or(saved);
        if seconds == 0 {
            return;
        }
        let countdown = if platform::is_wayland() { None } else { spawn_plain(&["--countdown", &seconds.to_string()]) };
        let Some(mut child) = countdown else { return std::thread::sleep(Duration::from_secs(seconds.into())) };
        let delay = Duration::from_secs(seconds.into());
        let left = ends_within(&mut child, delay + Duration::from_secs(1)).map_or(Duration::ZERO, |took| delay.saturating_sub(took));
        // It ended too soon if it could not open.
        std::thread::sleep(left);
        // About five frames for the compositor to take the countdown off the screen.
        std::thread::sleep(Duration::from_millis(80));
    }

    /// The area used last on `monitor`, for R.
    pub fn last_region(&self, monitor: &str) -> Option<Rect> {
        if report::has_listener() {
            let regions: HashMap<String, Rect> = serde_json::from_str(&std::env::var(REGIONS).ok()?).ok()?;
            return regions.get(monitor).copied();
        }
        let region = store::load().region.filter(|region| region.name == monitor)?;
        Some(Rect::new(region.left, region.top, region.right, region.bottom))
    }

    /// Remembers `area` for R. Call it before the selection ends, so the next capture knows it.
    pub fn remember_region(&self, monitor: &str, area: Rect) {
        // Without a listener, or when it has quit meanwhile, the settings keep it.
        if report::send(&Report::Region { monitor: monitor.to_owned(), area }).is_ok() {
            return;
        }
        let Rect { left, top, right, bottom } = area;
        let region = Region { name: monitor.to_owned(), left, top, right, bottom };
        if let Err(error) = store::update(|settings| settings.region = Some(region)) {
            eprintln!("Could not remember the capture region: {error}");
        }
    }
}

impl Drop for Selection {
    /// The capture screen has closed. This process may still copy, save or wait for a command.
    fn drop(&mut self) {
        if self.0.take().is_none() {
            let _ = report::send(&Report::SelectionFinished);
        }
    }
}

// ---- Editors prepared by a capture

/// An editor started while the area is still being selected, so it is ready when the selection
/// is. Dropping it unused closes its input, and the editor exits without showing anything.
pub struct PreparedEditor {
    process: u32,
    input: mpsc::SyncSender<EditorInput>,
    /// Answers with the newest image when the editor didn't take everything.
    writer: JoinHandle<Option<Handoff>>,
    prepared: Option<Rect>,
}

impl PreparedEditor {
    pub fn start() -> Option<PreparedEditor> {
        let editor = PreparedEditor::of(spawn_forwarding("--capture-editor")?)?;
        log::trace("child-prepared");
        Some(editor)
    }

    fn of(mut child: Child) -> Option<PreparedEditor> {
        let mut stdin = child.stdin.take()?;
        // One waiting preview is enough; a full pipe must never hold up the selection.
        let (input, inputs) = mpsc::sync_channel::<EditorInput>(1);
        let writer = std::thread::spawn(move || {
            let (mut is_alive, mut newest) = (true, None);
            for input in inputs {
                is_alive = is_alive && input.write(&mut stdin).is_ok();
                if let EditorInput::Prepare(handoff) = input {
                    newest = Some(handoff);
                }
            }
            newest.filter(|_| !is_alive)
        });
        let process = child.id();
        on_exit(child, || {});
        Some(PreparedEditor { process, input, writer, prepared: None })
    }

    /// Hands over what is selected so far. Never blocks: while an earlier one is still being
    /// written, this one is skipped.
    pub fn prepare(&mut self, image: Image, area: Rect, anchor: (i32, i32)) {
        if self.input.try_send(EditorInput::Prepare(Handoff::new(image, CAPTURE, anchor))).is_ok() {
            self.prepared = Some(area);
        }
    }

    /// Shows the editor on `image`. Blocks until the editor has it, or answers with what an editor that
    /// has crashed or was stopped didn't take.
    pub fn show(self, image: impl FnOnce() -> Image, area: Rect, anchor: (i32, i32), input_time: u32) -> Option<Handoff> {
        let PreparedEditor { process, input, writer, prepared } = self;
        if prepared != Some(area) {
            let _ = input.send(EditorInput::Prepare(Handoff::new(image(), CAPTURE, anchor)));
        }
        rune::allow_foreground(Some(process));
        let _ = input.send(EditorInput::Show(input_time));
        drop(input);
        let unsent = writer.join().ok().flatten();
        log::trace("handoff-sent");
        unsent
    }
}

/// Starts `--save`, the save dialog, on a captured image. Blocks until it has the image.
pub fn ask_where_to_save(image: Image, anchor: (i32, i32)) {
    hand_to("--save", &Handoff::new(image, CAPTURE, anchor));
}

/// Starts an editor on a captured image that a prepared one didn't take.
pub fn edit_capture(capture: &Handoff) {
    hand_to("--editor", capture);
}

fn hand_to(window: &str, capture: &Handoff) {
    let Some(mut child) = spawn_forwarding(window) else { return };
    let_forward(&child);
    if let Some(Err(error)) = child.stdin.take().map(|mut stdin| capture.write(&mut stdin)) {
        eprintln!("Could not send the capture to its window: {error}");
    }
    on_exit(child, || {});
}

/// A child of a capture: it reports to the capture's own coordinator, or to nobody.
fn spawn_forwarding(arg: &str) -> Option<Child> {
    let start = || {
        let mut command = command(&[arg])?;
        command.stdin(Stdio::piped());
        match report::pipe() {
            Some(pipe) => spawn_with_pipe(&mut command, &pipe.lock().unwrap()),
            None => command.spawn(),
        }
    };
    started(&[arg], start())
}

/// `--hold-clipboard`: takes text from stdin, says "1" on stdout once it is on the clipboard, and
/// keeps it there until another app copies something.
pub fn hold_clipboard() {
    let mut text = String::new();
    if io::Read::read_to_string(&mut io::stdin(), &mut text).is_err() || text.is_empty() {
        return;
    }
    if let Err(error) = platform::copy(&Clip::Text(text)) {
        return eprintln!("Could not copy to the clipboard. {error}");
    }
    let mut out = io::stdout();
    let _ = io::Write::write_all(&mut out, b"1").and_then(|()| io::Write::flush(&mut out));
    platform::wait_until_replaced();
}

/// Copies text from a window that is about to close or can't own a clipboard (the desktop command
/// in Settings on Wayland): a `--hold-clipboard` process keeps it. Blocks for a moment.
pub fn copy_text_detached(text: &str) -> bool {
    if !cfg!(target_os = "linux") {
        return output::copy_here(&Clip::Text(text.to_owned()));
    }
    let hold = || -> io::Result<bool> {
        let mut child = command(&["--hold-clipboard"])?.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        io::Write::write_all(&mut child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?, text.as_bytes())?;
        let mut answer = [0];
        let held = io::Read::read_exact(&mut child.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?, &mut answer).is_ok();
        on_exit(child, || {});
        Ok(held && answer == *b"1")
    };
    hold().unwrap_or(false)
}

/// Reads the image a file holds, for `Enquadre <image>`.
pub fn read_image(path: &Path) -> Option<Image> {
    files::open(path).map_err(|error| eprintln!("Could not open {}: {error}", path.display())).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[cfg(unix)]
    #[test]
    fn a_child_that_does_not_end_is_stopped() {
        let start = |seconds: &str| Command::new("sleep").arg(seconds).spawn().unwrap();
        let mut stuck = start("60");
        assert_eq!(ends_within(&mut stuck, Duration::from_millis(100)), None);
        assert!(!stuck.wait().unwrap().success());
        // The child runs before `ends_within` looks at the clock, on a busy machine for a while.
        let begun = Instant::now();
        assert!(ends_within(&mut start("0.1"), Duration::from_secs(20)).is_some_and(|took| took <= begun.elapsed()));
        assert!(begun.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn only_one_process_captures_at_a_time() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("deep/capture.lock");
        let first = begin_capture_at(&path).unwrap();
        assert!(begin_capture_at(&path).is_none());
        drop(first);
        assert!(begin_capture_at(&path).is_some());
        // An unusable lock file doesn't stop captures.
        assert!(begin_capture_at(folder.path()).is_some());
    }

    /// The pipe reaches the child under the number it is told, and nothing else keeps it open.
    #[cfg(unix)]
    #[test]
    fn a_child_reports_over_its_own_pipe() {
        let (mut reader, writer) = io::pipe().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "printf F > /dev/fd/$ENQUADRE_REPORT_FD; echo noise"]).stdout(Stdio::null());
        let mut child = spawn_with_pipe(&mut command, &File::from(owned(writer))).unwrap();
        assert_eq!(Report::read(&mut reader), Some(Report::SelectionFinished));
        assert_eq!(Report::read(&mut reader), None);
        assert!(child.wait().unwrap().success());
    }

    /// Children that start and report at the same time: each reader gets its own child's reports, all
    /// of them, and the end as soon as that child is gone, whatever the others do.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn children_report_only_to_their_own_reader() {
        let child = gens::tuple((gens::vec(crate::report::tests::any_report(), 0..=5), gens::option(gens::usize_range(0..=400))));
        property(gens::vec(child, 1..=5), |cx, children| {
            let folder = tempfile::tempdir().unwrap();
            // This one was there before and stays: it must not hold the others' pipes open.
            let (_, writer) = io::pipe().unwrap();
            let mut long = spawn_with_pipe(Command::new("sleep").arg("30"), &File::from(owned(writer))).unwrap();
            std::thread::scope(|scope| {
                for (n, (reports, cut)) in children.iter().enumerate() {
                    let file = folder.path().join(n.to_string());
                    cx.collect(if cut.is_some() { "cut" } else { "whole" });
                    scope.spawn(move || {
                        let mut bytes = Vec::new();
                        let mut whole = 0;
                        for report in reports {
                            report.write(&mut bytes).unwrap();
                            whole += usize::from(cut.is_none_or(|cut| bytes.len() <= cut));
                        }
                        bytes.truncate(cut.unwrap_or(usize::MAX));
                        std::fs::write(&file, bytes).unwrap();
                        let (mut reader, writer) = io::pipe().unwrap();
                        let mut command = Command::new("sh");
                        command.args(["-c", "cat \"$1\" > /dev/fd/$ENQUADRE_REPORT_FD", "sh"]).arg(&file);
                        let mut child = spawn_with_pipe(&mut command, &File::from(owned(writer))).unwrap();
                        for report in &reports[..whole] {
                            assert_eq!(Report::read(&mut reader).as_ref(), Some(report));
                        }
                        assert_eq!(Report::read(&mut reader), None);
                        assert!(child.wait().unwrap().success());
                    });
                }
            });
            assert!(long.try_wait().unwrap().is_none(), "the readers waited for another child");
            long.kill().unwrap();
            long.wait().unwrap();
        })
        .cover("whole", 20.)
        .cover("cut", 20.)
        .runs(40)
        .check();
    }

    /// Captures begin and end in any order, asked for by several processes: one at a time.
    #[tear_pbt::test]
    fn captures_take_turns() {
        property(gens::vec(gens::tuple((bool::arbitrary(), gens::usize_range(0..=2))), 1..=30), |cx, steps| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("capture.lock");
            let mut held: [Option<CaptureGuard>; 3] = [None, None, None];
            for (begins, who) in steps {
                if !begins {
                    held[who] = None;
                    continue;
                }
                let is_free = held.iter().all(Option::is_none);
                let guard = begin_capture_at(&path);
                prop_assert_eq!(guard.is_some(), is_free);
                cx.collect(if is_free { "began" } else { "refused" });
                held[who] = guard.or(held[who].take());
            }
        })
        .cover("began", 20.)
        .cover("refused", 20.)
        .check();
    }

    /// A child of another version may say things this one doesn't know, and a lot of them. It is still
    /// heard to its end, and then the next capture may begin.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_child_that_talks_nonsense_comes_to_its_end() {
        let start = gens::constant_from([&b"X"[..], b"F", b"FX", b"R", b"", b"R\x01\0\0\0\x02\0\0\0\x03\0\0\0\x04\0\0\0\x01\0\0\0mZ", b"P\xff\xff\xff\xff"]);
        property(gens::tuple((start, gens::constant_from([0, 1, 1000, 65_536, 200_000]))), |cx, (start, more)| {
            cx.collect(if more > 65_535 { "more than a pipe holds" } else { "little" });
            let folder = tempfile::tempdir().unwrap();
            let file = folder.path().join("said");
            std::fs::write(&file, [start, &vec![b'Z'; more][..]].concat()).unwrap();
            let (reader, writer) = io::pipe().unwrap();
            let mut command = Command::new("sh");
            command.args(["-c", "cat \"$1\" > /dev/fd/$ENQUADRE_REPORT_FD 2> /dev/null", "sh"]).arg(&file);
            let child = spawn_with_pipe(&mut command, &File::from(owned(writer))).unwrap();
            let (tell, told) = mpsc::channel();
            let finished = tell.clone();
            listen(child, reader, move || _ = finished.send("finished"), move || _ = tell.send("done"));
            let mut last = "";
            while last != "done" {
                last = told.recv_timeout(Duration::from_secs(10)).expect("the child is still waited for");
            }
        })
        .cover("more than a pipe holds", 20.)
        .runs(30)
        .check();
    }

    #[cfg(unix)]
    fn lines(file: &Path) -> Vec<String> {
        std::fs::read_to_string(file).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// Not a test by itself: `a_slow_command_holds_up_nothing` runs it as a tray.
    #[cfg(unix)]
    #[test]
    fn a_tray() {
        let Some(folder) = std::env::var_os("TEST_TRAY").map(std::path::PathBuf::from) else { return };
        store::update(|settings| {
            settings.sound = false;
            settings.after = Some(format!("sh {}", folder.join("after").display()));
        })
        .unwrap();
        let (reader, writer) = io::pipe().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "cat \"$1\" > /dev/fd/$ENQUADRE_REPORT_FD", "sh"]).arg(folder.join("said"));
        let child = spawn_with_pipe(&mut command, &File::from(owned(writer))).unwrap();
        let (tell, told) = mpsc::channel();
        listen(child, reader, || {}, move || _ = tell.send(()));
        let is_free = told.recv_timeout(Duration::from_secs(3)).is_ok();
        let saves: usize = std::env::var("TEST_SAVES").unwrap().parse().unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while is_free && lines(&folder.join("started")).len() < saves && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        output::finish();
        let _ = std::fs::remove_dir_all(store::folder());
        assert!(is_free, "waits for the command");
    }

    /// Whatever a window says after a save is heard while the after-capture command still runs, the tray
    /// can quit meanwhile, and each command gets its file.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_slow_command_holds_up_nothing() {
        let after = gens::vec(gens::constant_from([Report::SelectionFinished, Report::Region { monitor: "a".into(), area: Rect::new(1, 2, 3, 4) }, Report::Shutter]), 0..=3);
        property(gens::vec(after, 0..=4), |cx, saves| {
            cx.collect(if saves.is_empty() { "no save" } else { "saves" });
            let folder = tempfile::tempdir().unwrap();
            let place = folder.path().display();
            let mut said = Vec::new();
            for (n, reports) in saves.iter().enumerate() {
                Report::Saved(format!("/{n}.png").into()).write(&mut said).unwrap();
                reports.iter().for_each(|report| report.write(&mut said).unwrap());
            }
            std::fs::write(folder.path().join("said"), said).unwrap();
            let waits = format!("echo >> {place}/started; for i in $(seq 500); do [ -e {place}/go ] && break; sleep 0.02; done; echo \"$1\" >> {place}/ran\n");
            std::fs::write(folder.path().join("after"), waits).unwrap();
            let out = Command::new(std::env::current_exe().unwrap()).args(["child::tests::a_tray", "--exact"]).env("TEST_TRAY", folder.path()).env("TEST_SAVES", saves.len().to_string()).output().unwrap();
            std::fs::write(folder.path().join("go"), "").unwrap();
            prop_assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
            let end = Instant::now() + Duration::from_secs(5);
            let mut ran = Vec::new();
            while ran.len() < saves.len() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(5));
                ran = lines(&folder.path().join("ran"));
            }
            ran.sort();
            prop_assert_eq!(ran, (0..saves.len()).map(|n| format!("/{n}.png")).collect::<Vec<_>>());
        })
        .cover("saves", 50.)
        .runs(25)
        .check();
    }

    /// What TEAR found: a child that wrote more than a pipe holds after an unknown word was waited for
    /// without end.
    #[cfg(unix)]
    #[test]
    fn an_unknown_word_ends_the_talk() {
        let (reader, writer) = io::pipe().unwrap();
        let mut command = Command::new("sh");
        command.args(["-c", "head -c 300000 /dev/zero > /dev/fd/$ENQUADRE_REPORT_FD 2> /dev/null"]);
        let child = spawn_with_pipe(&mut command, &File::from(owned(writer))).unwrap();
        let (tell, told) = mpsc::channel();
        listen(child, reader, || {}, move || _ = tell.send(()));
        told.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    /// The editor that was prepared may be gone by the time the capture is ready: crashed, or stopped
    /// for its memory. Then the capture comes back, so that it can open in another one.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn a_dead_editor_gives_the_capture_back() {
        // A pipe takes up to 64 KiB that nobody will read, and `head` up to as much more than it was told.
        // Images are larger than all that.
        let area = |n: usize| Rect::new(0, 0, 200 + n as i32, 800);
        let image = |n: usize| Image { width: 200 + n as u32, height: 800, pixels: vec![n as u8; (200 + n) * 800 * 4] };
        let reads = gens::constant_from(["all", "all", "0", "1", "70000", "200000"]);
        property(gens::tuple((reads, gens::vec(gens::usize_range(0..=3), 0..=4), gens::usize_range(0..=3), bool::arbitrary())), |cx, (reads, prepared, last, waits)| {
            let folder = tempfile::tempdir().unwrap();
            let got = folder.path().join("got");
            let script = if reads == "all" { "cat > \"$1\"" } else { "head -c $2 > /dev/null" };
            let child = Command::new("sh").args(["-c", script, "sh"]).arg(&got).arg(reads).stdin(Stdio::piped()).spawn().unwrap();
            let mut editor = PreparedEditor::of(child).unwrap();
            for n in prepared {
                editor.prepare(image(n), area(n), (1, 2));
                if waits {
                    std::thread::sleep(Duration::from_millis(3));
                }
            }
            let back = editor.show(|| image(last), area(last), (1, 2), 7);
            if let Some(handoff) = back {
                cx.collect("came back");
                prop_assert!(reads != "all", "the editor had it");
                prop_assert_eq!((handoff.image, handoff.anchor), (image(last), (1, 2)));
                return;
            }
            cx.collect("shown");
            prop_assert_eq!(reads, "all", "the capture is lost");
            let mut shown = None;
            let end = Instant::now() + Duration::from_secs(5);
            while shown.is_none() && Instant::now() < end {
                let bytes = std::fs::read(&got).unwrap_or_default();
                let mut input = &bytes[..];
                let mut latest = None;
                while let Some(message) = EditorInput::read(&mut input) {
                    match message {
                        EditorInput::Prepare(handoff) => latest = Some(handoff.image),
                        EditorInput::Show(time) => shown = latest.take().filter(|_| time == 7),
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            prop_assert_eq!(shown, Some(image(last)));
        })
        .cover("came back", 20.)
        .cover("shown", 20.)
        .runs(60)
        .check();
    }

    #[cfg(unix)]
    #[test]
    fn a_capture_survives_an_editor_that_is_gone() {
        let mut child = Command::new("true").stdin(Stdio::piped()).spawn().unwrap();
        while child.try_wait().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let image = || Image { width: 200, height: 200, pixels: vec![9; 160_000] };
        let back = PreparedEditor::of(child).unwrap().show(image, Rect::new(0, 0, 200, 200), (3, 4), 7).unwrap();
        assert_eq!((back.image, back.anchor), (image(), (3, 4)));
    }
}
