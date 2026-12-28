//! What only the operating system can do.
//!
//! The contract:
//! - One function per service, the same on every system. `linux/`, `windows/` and `macos/` each
//!   export all of them; `common.rs` has the ones Rune already does everywhere.
//! - Everything here blocks unless it says otherwise. Call it on a worker thread, never from a view
//!   or a handler. No function needs an event loop.
//! - What a system can't do answers [`Error::Unsupported`]; the caller hides it or says so. An error's
//!   text is for the user, in the original's words, without a leading "Could not".
//! - No decisions: what to snap to, name, retry or show is the core's or the caller's business.
//! - "The desktop" is the window system's own coordinates: pixels on Windows and X11, points on macOS,
//!   logical pixels on Wayland. Images are straight RGBA, rows packed, in physical pixels.

use crate::output::Clip;
use enquadre_core::{
    capture::{self, Rect},
    config::{LocalTime, Trigger},
    render::Image,
};
use std::{
    fmt, io,
    path::{Path, PathBuf},
    time::Duration,
};

mod common;
#[cfg(any(windows, target_os = "macos", test))]
mod pixels;
#[cfg(target_os = "linux")]
#[path = "linux/mod.rs"]
mod os;
#[cfg(target_os = "macos")]
#[path = "macos/mod.rs"]
mod os;
#[cfg(windows)]
#[path = "windows/mod.rs"]
mod os;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// This system, or this session (Wayland, a sandbox), has no such thing.
    Unsupported,
    Failed(String),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Unsupported => f.write_str("This system doesn't support it."),
            Error::Failed(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Error::Failed(error.to_string())
    }
}

impl From<String> for Error {
    fn from(why: String) -> Self {
        Error::Failed(why)
    }
}

/// A picture of one screen, or of the whole desktop where that is what the system gives (Windows).
/// The capture screen opens one window over each.
#[derive(Clone, Debug, PartialEq)]
pub struct Shot {
    /// The monitor's name, the same next time: the last area is kept under it.
    pub name: String,
    pub image: Image,
    /// Where it is on the desktop.
    pub area: Rect,
    /// Image pixels per unit of `area`.
    pub scale: f32,
    /// Every monitor on it, in image pixels.
    pub monitors: Vec<capture::Monitor>,
}

/// Takes the screenshot: the monitor under the pointer on X11 and macOS, every output on Wayland, the
/// whole desktop on Windows. `cursor` draws the pointer into it.
pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    os::shoot(cursor)
}

/// What a click selects on `shot`, front to back, in its pixels: visible windows, then monitors (the
/// core's `display_targets` or `desktop_targets`). Just the monitors where windows can't be listed.
pub fn snap_targets(shot: &Shot) -> Result<Vec<Rect>> {
    os::snap_targets(shot)
}

/// The pointer's place on the desktop. Quick. `None` where apps can't know it (Wayland).
pub fn cursor() -> Option<(i32, i32)> {
    os::cursor()
}

/// Whether windows of the capture screen open hidden, for [`cover`] to show.
pub fn covers() -> bool {
    cfg!(target_os = "linux") && !is_wayland()
}

/// Puts a window of the capture screen over the screen called `name` at `area`, above panels and docks
/// too, and gives it the keyboard. From `on_window`, on the UI thread; quick.
pub fn cover(window: &rune::WindowHandle, name: &str, area: Rect) {
    #[cfg(target_os = "linux")]
    os::cover(window, name, area);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (name, area);
        window.focus();
    }
}

/// The X11 server's clock, by which a window manager tells whether a new window may take the keyboard.
/// Zero elsewhere.
pub fn input_time() -> u32 {
    #[cfg(target_os = "linux")]
    return os::input_time();
    #[cfg(not(target_os = "linux"))]
    0
}

/// Whether this is a Wayland session: no windows at chosen places, no global shortcuts, no pointer.
/// Quick.
pub fn is_wayland() -> bool {
    os::is_wayland()
}

// ---- Clipboard

/// Puts `clip` on the clipboard, and returns once it is there. On Linux this process then serves it, so
/// it is gone when the process ends: see [`wait_until_replaced`].
pub fn copy(clip: &Clip) -> Result<()> {
    os::copy(clip)
}

/// Copies an image that already is a PNG file, as it is: faster than [`copy`].
pub fn copy_png(file: Vec<u8>) -> Result<()> {
    common::copy_png(file)
}

/// Waits until another app replaces what [`copy`] put on the clipboard. At once where copies outlive
/// the process (Windows, macOS).
pub fn wait_until_replaced() {
    os::wait_until_replaced();
}

/// The image on the clipboard, if there is one.
pub fn paste_image() -> Result<Option<Image>> {
    os::paste_image()
}

// ---- Shell

/// Shows a short notification titled "Enquadre". It outlives this process.
pub fn notify(message: &str) -> Result<()> {
    os::notify(message)
}

pub fn starts_at_login() -> bool {
    os::starts_at_login()
}

pub fn set_start_at_login(on: bool) -> Result<()> {
    os::set_start_at_login(on)
}

/// Shows a file selected in the file manager, or its folder where that is all there is.
pub fn reveal(path: &Path) -> Result<()> {
    os::reveal(path)
}

/// Opens an `https://` address in the browser, for processes without a window. A handler has
/// `tx.open_url`.
pub fn open_url(url: &str) -> Result<()> {
    if !url.starts_with("https://") {
        return Err(Error::Unsupported);
    }
    os::open(url.as_ref())
}

/// Windows: draws this process's native menus dark, like the app's windows. Once the app runs; quick. Does
/// nothing elsewhere.
pub fn dark_menus() {
    #[cfg(windows)]
    os::dark_menus();
}

/// macOS: shows or hides this process's Dock icon, and lets its windows be minimized only with one.
/// On the main thread, once the windows are open and after each change; `AppHandle::set_dock_icon`
/// alone leaves the windows as they are. Does nothing elsewhere.
pub fn show_dock_icon(show: bool) {
    #[cfg(target_os = "macos")]
    os::show_dock_icon(show);
    #[cfg(not(target_os = "macos"))]
    let _ = show;
}

/// Tells the app's other processes that the Dock icon setting was saved.
pub fn dock_icon_changed() {
    #[cfg(target_os = "macos")]
    os::dock_icon_changed();
}

/// Calls `f` after another process, or this one, has saved it. Once per process, on the main thread;
/// `f` should only post to the app.
pub fn on_dock_icon_change(f: impl Fn() + Send + Sync + 'static) {
    #[cfg(target_os = "macos")]
    os::on_dock_icon_change(f);
    #[cfg(not(target_os = "macos"))]
    drop(f);
}

/// The command to bind in the desktop's keyboard settings. `None` where the tray has shortcuts of its
/// own or this copy can't be started by path.
pub fn desktop_command(trigger: Trigger) -> Option<String> {
    os::desktop_command(trigger)
}

// ---- Media

/// Reads the text in `image` with the system's engine (on Linux, `tesseract`), line by line. The image
/// already has the size the core's `ocr_size` asks for.
pub fn recognize(image: &Image) -> Result<Vec<String>> {
    os::recognize(image)
}

/// Plays a 48 kHz 16-bit stereo WAV. Answers how long it goes on in the background, or `None` when it has
/// already ended.
pub fn play(wav: &[u8]) -> Result<Option<Duration>> {
    os::play(wav)
}

// ---- Processes and time

/// This program, to start it again.
pub fn executable() -> io::Result<PathBuf> {
    std::env::current_exe().map(place)
}

/// Where a program is that the system says runs from `path`.
fn place(path: PathBuf) -> PathBuf {
    // What Linux adds once a package manager has put a new version there, or removed this one.
    #[cfg(target_os = "linux")]
    if !path.exists() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        if let Some(plain) = path.as_os_str().as_bytes().strip_suffix(b" (deleted)") {
            return std::ffi::OsString::from_vec(plain.to_vec()).into();
        }
    }
    path
}

/// Waits up to 15 seconds for a process to end, so an updated copy can take its place.
pub fn wait_for_pid(pid: u32) {
    if pid != 0 && pid != std::process::id() {
        os::wait_for_pid(pid, Duration::from_secs(15));
    }
}

/// The time on the wall, for file names.
pub fn local_time() -> Option<LocalTime> {
    os::local_time()
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    use crate::files;
    use enquadre_core::render::Format;

    /// The screen as the system's own tool takes it.
    fn reference(path: &Path) -> Image {
        #[cfg(target_os = "macos")]
        let done = std::process::Command::new("screencapture").args(["-x", "-m"]).arg(path).status();
        #[cfg(windows)]
        let done = std::os::windows::process::CommandExt::creation_flags(&mut std::process::Command::new("powershell"), 0x0800_0000) // No console.
            .args(["-NoProfile", "-Command"])
            .arg(format!(
                "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
                 $all = [Windows.Forms.SystemInformation]::VirtualScreen; \
                 $image = New-Object Drawing.Bitmap $all.Width, $all.Height; \
                 [Drawing.Graphics]::FromImage($image).CopyFromScreen($all.Location, [Drawing.Point]::Empty, $all.Size); \
                 $image.Save('{}')",
                path.display()
            ))
            .status();
        assert!(done.unwrap().success());
        files::open(path).unwrap()
    }

    /// Set `SHOTS` to a folder to keep the pictures.
    #[test]
    #[ignore = "needs a desktop, and replaces the clipboard"]
    fn the_desktop_is_captured_copied_and_read() {
        let scratch = tempfile::tempdir().unwrap();
        let folder = std::env::var_os("SHOTS").map_or(scratch.path().to_owned(), PathBuf::from);
        let expected = reference(&folder.join("reference.png"));
        let shot = shoot(false).unwrap().remove(0);
        files::save(&shot.image, &folder.join("shot.png"), Format::Png, 100).unwrap();

        assert_eq!((shot.image.width, shot.image.height), (expected.width, expected.height));
        let pixels = shot.image.pixels.chunks_exact(4).zip(expected.pixels.chunks_exact(4));
        let differ = pixels.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 2)).count();
        // A clock or a console may have moved on in between.
        assert!(differ * 20 < expected.pixels.len() / 4, "{differ} pixels differ");
        assert!(shot.image.pixels.chunks_exact(4).any(|pixel| pixel != &shot.image.pixels[..4]), "one color only");
        assert!(shoot(true).is_ok() && cursor().is_some());

        let targets = snap_targets(&shot).unwrap();
        println!("targets: {targets:?}\nmonitors: {:?}", shot.monitors);
        assert!(targets.iter().all(|target| target.width() > 0 && target.height() > 0), "{targets:?}");

        copy(&Clip::Image(shot.image.clone())).unwrap();
        assert_eq!(paste_image().unwrap(), Some(shot.image.clone()));
        println!("text: {:?}", recognize(&shot.image));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod place_tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    use tear_pbt::prelude::*;

    /// A program is where it was started, also after its file was replaced or removed, whatever it is called.
    #[tear_pbt::test]
    fn a_program_knows_its_place() {
        let name = gens::vec(gens::constant_from([&b"a"[..], b" (deleted)", b" ", b"\xff", "é".as_bytes()]), 1..=3).map(|bits| OsString::from_vec(bits.concat()));
        property(gens::tuple((name, gens::constant_from(["there", "replaced", "removed"]))), |cx, (name, now)| {
            cx.collect(now);
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join(&name);
            if now != "removed" {
                std::fs::write(&path, "").unwrap();
            }
            let mut told = path.clone().into_os_string();
            if now != "there" {
                told.push(" (deleted)");
            }
            prop_assert_eq!(place(told.into()), path);
        })
        .check();
    }

    #[test]
    fn a_removed_program_is_not_called_deleted() {
        assert_eq!(place("/no/such/Enquadre (deleted)".into()), Path::new("/no/such/Enquadre"));
    }
}
