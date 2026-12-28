//! Messages between the app's processes. Integers are little-endian, images raw RGBA.
//!
//! - [`EditorInput`], over a child's stdin: an image for the editor or the save dialog, then the
//!   word to show it. A capture can prepare its editor while the area is still being selected.
//! - [`Report`], over a pipe of its own: what a child asks the process that started it to do. Copies
//!   go that way because on Linux the clipboard belongs to a running process: an editor that
//!   copied and closed would take the image with it. Stdout stays free for libraries that print.

use enquadre_core::{capture::Rect, render::Image};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::PathBuf,
    sync::{Mutex, OnceLock},
};

/// Larger than any desktop; keeps a broken stream from asking for all memory.
const MAX_BYTES: u64 = 2 << 30;

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_u32(out, text.len() as u32);
    out.extend_from_slice(text.as_bytes());
}

/// Any path: not every one is text.
#[cfg(unix)]
fn put_path(out: &mut Vec<u8>, path: &OsStr) {
    use std::os::unix::ffi::OsStrExt;
    put_u32(out, path.len() as u32);
    out.extend_from_slice(path.as_bytes());
}

#[cfg(windows)]
fn put_path(out: &mut Vec<u8>, path: &OsStr) {
    use std::os::windows::ffi::OsStrExt;
    let units: Vec<u8> = path.encode_wide().flat_map(u16::to_le_bytes).collect();
    put_u32(out, units.len() as u32);
    out.extend(units);
}

fn put_image(out: &mut impl Write, image: &Image) -> io::Result<()> {
    let mut header = Vec::with_capacity(8);
    put_u32(&mut header, image.width);
    put_u32(&mut header, image.height);
    out.write_all(&header)?;
    out.write_all(&image.pixels)
}

fn get<const N: usize>(input: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn get_u32(input: &mut impl Read) -> io::Result<u32> {
    get(input).map(u32::from_le_bytes)
}

fn get_i32(input: &mut impl Read) -> io::Result<i32> {
    get(input).map(i32::from_le_bytes)
}

fn get_bytes(input: &mut impl Read, len: u64) -> io::Result<Vec<u8>> {
    if len > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len as usize).map_err(io::Error::other)?;
    input.take(len).read_to_end(&mut bytes)?;
    if bytes.len() as u64 == len { Ok(bytes) } else { Err(ErrorKind::UnexpectedEof.into()) }
}

fn get_text(input: &mut impl Read) -> io::Result<String> {
    let len = get_u32(input)?;
    String::from_utf8(get_bytes(input, len.into())?).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

fn get_path(input: &mut impl Read) -> io::Result<OsString> {
    let len = get_u32(input)?;
    let bytes = get_bytes(input, len.into())?;
    #[cfg(unix)]
    return Ok(std::os::unix::ffi::OsStringExt::from_vec(bytes));
    #[cfg(windows)]
    {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        Ok(std::os::windows::ffi::OsStringExt::from_wide(&units))
    }
}

fn get_image(input: &mut impl Read) -> io::Result<Image> {
    let (width, height) = (get_u32(input)?, get_u32(input)?);
    let bytes = (u64::from(width) * u64::from(height)).checked_mul(4).ok_or(ErrorKind::InvalidData)?;
    Ok(Image { width, height, pixels: get_bytes(input, bytes)? })
}

/// Refuses an image whose pixels don't fit its size: the reader would take what follows for pixels.
fn check(image: &Image) -> io::Result<()> {
    let bytes = (u64::from(image.width) * u64::from(image.height)).checked_mul(4);
    if bytes == Some(image.pixels.len() as u64) { Ok(()) } else { Err(ErrorKind::InvalidInput.into()) }
}

/// An image for a window: the name its header shows ("Capture", a file name), the screen point
/// whose monitor it opens on, and on Windows the window to go back to when it closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    pub image: Image,
    pub name: String,
    pub anchor: (i32, i32),
    pub previous: isize,
}

impl Handoff {
    pub fn new(image: Image, name: impl Into<String>, anchor: (i32, i32)) -> Self {
        Handoff { image, name: name.into(), anchor, previous: 0 }
    }

    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        check(&self.image)?;
        let mut header = Vec::with_capacity(24 + self.name.len());
        header.extend_from_slice(&self.anchor.0.to_le_bytes());
        header.extend_from_slice(&self.anchor.1.to_le_bytes());
        header.extend_from_slice(&(self.previous as i64).to_le_bytes());
        put_text(&mut header, &self.name);
        out.write_all(&header)?;
        put_image(out, &self.image)?;
        out.flush()
    }

    /// `None` when the pipe closed without one: the capture ended without needing this window.
    pub fn read(input: &mut impl Read) -> Option<Handoff> {
        let anchor = (get_i32(input).ok()?, get_i32(input).ok()?);
        let previous = i64::from_le_bytes(get(input).ok()?) as isize;
        Some(Handoff { anchor, previous, name: get_text(input).ok()?, image: get_image(input).ok()? })
    }
}

/// What a `--capture-editor` reads: the image as often as the selection changes, then `Show`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorInput {
    Prepare(Handoff),
    /// Show the window, for the X11 input event of this time. Zero means there is none.
    Show(u32),
}

impl EditorInput {
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Prepare(handoff) => {
                check(&handoff.image)?;
                out.write_all(b"P")?;
                handoff.write(out)
            }
            Self::Show(time) => {
                let mut bytes = vec![b'S'];
                put_u32(&mut bytes, *time);
                out.write_all(&bytes)?;
                out.flush()
            }
        }
    }

    pub fn read(input: &mut impl Read) -> Option<Self> {
        match get::<1>(input).ok()? {
            [b'P'] => Handoff::read(input).map(Self::Prepare),
            [b'S'] => get_u32(input).ok().map(Self::Show),
            _ => None,
        }
    }
}

/// What a child asks of the process that started it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    /// Put this image on the clipboard.
    Copy(Image),
    /// The same without an action bar: say "Copied" once the clipboard took it.
    QuickCopy(Image),
    /// The capture screen has closed; the next capture may start while the editor stays open.
    SelectionFinished,
    /// An area was confirmed. The shutter sounds here, so the copy or save that follows can't
    /// overtake it.
    Shutter,
    /// The area used on this monitor, for R on the next capture.
    Region { monitor: String, area: Rect },
    /// Put recognized text on the clipboard.
    Text(String),
    /// An image was saved here.
    Saved(PathBuf),
}

impl Report {
    pub fn write(&self, out: &mut impl Write) -> io::Result<()> {
        let mut bytes = vec![match self {
            Self::Copy(_) => b'C',
            Self::QuickCopy(_) => b'Q',
            Self::SelectionFinished => b'F',
            Self::Shutter => b'S',
            Self::Region { .. } => b'R',
            Self::Text(_) => b'T',
            Self::Saved(_) => b'P',
        }];
        match self {
            Self::Copy(image) | Self::QuickCopy(image) => {
                check(image)?;
                out.write_all(&bytes)?;
                put_image(out, image)?;
                return out.flush();
            }
            Self::Region { monitor, area } => {
                for value in [area.left, area.top, area.right, area.bottom] {
                    bytes.extend_from_slice(&value.to_le_bytes());
                }
                put_text(&mut bytes, monitor);
            }
            Self::Text(text) => put_text(&mut bytes, text),
            Self::Saved(path) => put_path(&mut bytes, path.as_os_str()),
            Self::SelectionFinished | Self::Shutter => {}
        }
        out.write_all(&bytes)?;
        out.flush()
    }

    /// The next report, or `None` at the end.
    pub fn read(input: &mut impl Read) -> Option<Report> {
        Some(match get::<1>(input).ok()? {
            [b'C'] => Self::Copy(get_image(input).ok()?),
            [b'Q'] => Self::QuickCopy(get_image(input).ok()?),
            [b'F'] => Self::SelectionFinished,
            [b'S'] => Self::Shutter,
            [b'R'] => {
                let [left, top, right, bottom] = [(); 4].map(|()| get_i32(input).ok());
                Self::Region { area: Rect::new(left?, top?, right?, bottom?), monitor: get_text(input).ok()? }
            }
            [b'T'] => Self::Text(get_text(input).ok()?),
            [b'P'] => Self::Saved(get_path(input).ok()?.into()),
            _ => return None,
        })
    }
}

/// The variable that names the inherited pipe: a descriptor, or a handle on Windows.
pub const PIPE: &str = "ENQUADRE_REPORT_FD";

static WRITER: OnceLock<Mutex<File>> = OnceLock::new();

/// Takes over the inherited pipe and keeps it from this process's own children (`curl`, `sh`).
/// Call it once, before other threads start.
pub fn init() {
    let Some(raw) = std::env::var_os(PIPE) else { return };
    // SAFETY: `init` runs before the process has a second thread.
    unsafe { std::env::remove_var(PIPE) };
    if let Some(file) = raw.to_str().and_then(adopt) {
        let _ = WRITER.set(Mutex::new(file));
    }
}

#[cfg(unix)]
fn adopt(raw: &str) -> Option<File> {
    use std::os::fd::FromRawFd;
    let fd: i32 = raw.parse().ok().filter(|&fd| fd > 2)?;
    // SAFETY: the parent made this descriptor for this process, and nothing else here knows it.
    unsafe {
        (libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != -1).then(|| File::from_raw_fd(fd))
    }
}

#[cfg(windows)]
fn adopt(raw: &str) -> Option<File> {
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};
    let handle = raw.parse::<isize>().ok().filter(|&handle| handle > 0)? as *mut core::ffi::c_void;
    // SAFETY: as above; a value that isn't a handle makes the call fail.
    unsafe { (SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) != 0).then(|| File::from_raw_handle(handle)) }
}

/// The pipe to the process that started this one, to hand on to an editor.
pub(crate) fn pipe() -> Option<&'static Mutex<File>> {
    WRITER.get()
}

/// Whether the tray (or whatever started this process) takes its copies, saves and sounds.
pub fn has_listener() -> bool {
    WRITER.get().is_some()
}

/// Sends a report. A large image blocks until the listener has read it, so not on the UI thread.
pub fn send(report: &Report) -> io::Result<()> {
    let writer = WRITER.get().ok_or(ErrorKind::NotConnected)?;
    report.write(&mut *writer.lock().unwrap())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    /// Not a test by itself: `only_an_open_pipe_is_a_listener` runs it in a process of its own.
    #[cfg(unix)]
    #[test]
    fn a_window() {
        if std::env::var_os("TEST_WINDOW").is_some() {
            init();
            let sent = send(&Report::Shutter).is_ok();
            let inherited = std::process::Command::new("sh").args(["-c", "(: >&7) 2>/dev/null || (: <&7) 2>/dev/null"]).status().unwrap();
            println!("\nlistener {} sent {sent} child {} named {}", has_listener(), inherited.success(), std::env::var_os(PIPE).is_some());
        }
    }

    /// Whatever the variable holds, a window works: it has a listener only if the number is an open file's
    /// that isn't the terminal's, and what it can't send it does itself.
    #[cfg(unix)]
    #[tear_pbt::test]
    fn only_an_open_pipe_is_a_listener() {
        let raw = gens::constant_from(["7", "7", "7", "07", "+7", " 7", "7 ", "-7", "", "0", "1", "2", "-1", "8", "4000", "2147483647", "2147483648", "99999999999999999999", "x", "7\n"]);
        let open = gens::constant_from(["7>OUT", "7<OUT", "7<>OUT", "7>&-"]);
        property(gens::tuple((raw, open)), |cx, (raw, open)| {
            let folder = tempfile::tempdir().unwrap();
            let out = folder.path().join("out");
            std::fs::write(&out, "").unwrap();
            let line = format!("exec \"$0\" report::tests::a_window --exact --nocapture {}", open.replace("OUT", "\"$OUT\""));
            let run = std::process::Command::new("sh").arg("-c").arg(line).arg(std::env::current_exe().unwrap()).env(PIPE, raw).env("OUT", &out).env("TEST_WINDOW", "").output().unwrap();
            let is_seven = ["7", "07", "+7"].contains(&raw);
            let (has, sends) = (is_seven && open != "7>&-", is_seven && ["7>OUT", "7<>OUT"].contains(&open));
            cx.collect(if sends { "sends" } else if has { "can't send" } else { "none" });
            // One that isn't named stays as it is.
            let child = !has && open != "7>&-";
            let said = String::from_utf8(run.stdout).unwrap();
            prop_assert!(said.contains(&format!("listener {has} sent {sends} child {child} named false")), "{said}");
            prop_assert_eq!(std::fs::read(&out).unwrap(), if sends { &b"S"[..] } else { b"" });
        })
        .cover("sends", 3.)
        .cover("can't send", 1.)
        .cover("none", 20.)
        .runs(60)
        .check();
    }

    #[test]
    fn messages_round_trip() {
        let image = Image { width: 3, height: 2, pixels: (0..24).collect() };
        let handoff = Handoff { previous: 42, ..Handoff::new(image.clone(), "shot.png", (5, -6)) };
        let inputs = [EditorInput::Prepare(handoff.clone()), EditorInput::Show(u32::MAX), EditorInput::Show(0)];
        let reports = [
            Report::Region { monitor: "HDMI 1".into(), area: Rect::new(1, -2, 3, 4) },
            Report::Copy(image.clone()),
            Report::Saved("/tmp/a b.png".into()),
            Report::QuickCopy(image),
            Report::SelectionFinished,
            Report::Text("é\n".into()),
            Report::Shutter,
        ];
        let mut bytes = Vec::new();
        handoff.write(&mut bytes).unwrap();
        inputs.iter().for_each(|input| input.write(&mut bytes).unwrap());
        reports.iter().for_each(|report| report.write(&mut bytes).unwrap());
        let mut input = bytes.as_slice();
        assert_eq!(Handoff::read(&mut input), Some(handoff));
        for sent in &inputs {
            assert_eq!(EditorInput::read(&mut input).as_ref(), Some(sent));
        }
        for sent in &reports {
            assert_eq!(Report::read(&mut input).as_ref(), Some(sent));
        }
        assert_eq!(Report::read(&mut input), None);
    }

    #[test]
    fn a_broken_stream_ends_instead_of_filling_memory() {
        assert_eq!(EditorInput::read(&mut &b"S\0\0\0"[..]), None);
        assert_eq!(Report::read(&mut &b"C\xff\xff\xff\xff\xff\xff\xff\xff"[..]), None);
        assert_eq!(Report::read(&mut &b"C\0\0\x01\0\0\0\x01\0"[..]), None);
        assert_eq!(Report::read(&mut &b"T\xff\xff\xff\xffab"[..]), None);
        assert_eq!(Report::read(&mut &b"?"[..]), None);
    }

    /// Anything one process may tell another.
    #[derive(Clone, Debug, PartialEq)]
    pub(crate) enum Message {
        Input(EditorInput),
        Report(Report),
    }

    impl Message {
        fn write(&self, out: &mut impl Write) -> io::Result<()> {
            match self {
                Self::Input(input) => input.write(out),
                Self::Report(report) => report.write(out),
            }
        }

        /// The next message of the same kind.
        fn read_like(&self, input: &mut impl Read) -> Option<Message> {
            match self {
                Self::Input(_) => EditorInput::read(input).map(Self::Input),
                Self::Report(_) => Report::read(input).map(Self::Report),
            }
        }
    }

    pub(crate) fn any_report() -> Gen<Report> {
        let image = || gens::tuple((gens::u32_range(0..=9), gens::u32_range(0..=9), u8::arbitrary()));
        let image = move || image().map(|(width, height, seed)| Image { width, height, pixels: (0..width * height * 4).map(|i| i as u8 ^ seed).collect() });
        let text = || gens::frequency([(3, gens::string()), (1, gens::constant("é漢👩‍👩‍👧\n\0".repeat(3000)))]);
        let path = gens::frequency([(3, text().map(PathBuf::from)), (1, gens::bytes().map(path_of))]);
        let area = gens::tuple((i32::arbitrary(), i32::arbitrary(), i32::arbitrary(), i32::arbitrary()));
        gens::one_of(vec![
            image().map(Report::Copy),
            image().map(Report::QuickCopy),
            gens::constant_from([Report::SelectionFinished, Report::Shutter]),
            gens::tuple((text(), area)).map(|(monitor, (left, top, right, bottom))| Report::Region { monitor, area: Rect::new(left, top, right, bottom) }),
            text().map(Report::Text),
            path.map(Report::Saved),
        ])
    }

    #[cfg(unix)]
    pub(crate) fn path_of(bytes: Vec<u8>) -> PathBuf {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(bytes).into()
    }

    #[cfg(windows)]
    pub(crate) fn path_of(bytes: Vec<u8>) -> PathBuf {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = bytes.chunks(2).map(|pair| u16::from_le_bytes([pair[0], *pair.last().unwrap()])).collect();
        std::ffi::OsString::from_wide(&units).into()
    }

    fn messages() -> Gen<Vec<Message>> {
        let handoff = gens::tuple((any_report(), gens::string(), i32::arbitrary(), i32::arbitrary(), i64::arbitrary()));
        let input = handoff.map(|(report, name, x, y, previous)| match report {
            Report::Copy(image) | Report::QuickCopy(image) => EditorInput::Prepare(Handoff { previous: previous as isize, ..Handoff::new(image, name, (x, y)) }),
            _ => EditorInput::Show(x as u32),
        });
        let inputs = gens::vec(input.map(Message::Input), 0..=6);
        gens::one_of(vec![inputs, gens::vec(any_report().map(Message::Report), 0..=6)])
    }

    /// Gives a few bytes at a time, as a pipe may.
    struct Drops<'a>(&'a [u8], usize);

    impl Read for Drops<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let len = out.len().min(self.1).min(self.0.len());
            out[..len].copy_from_slice(&self.0[..len]);
            self.0 = &self.0[len..];
            Ok(len)
        }
    }

    #[tear_pbt::test]
    fn a_cut_stream_gives_the_whole_messages_before_the_cut() {
        property(gens::tuple((messages(), gens::usize_range(1..=5000), u16::arbitrary(), gens::option(gens::constant(())))), |cx, (sent, step, cut, whole)| {
            let mut bytes = Vec::new();
            let mut ends = Vec::new();
            for message in &sent {
                message.write(&mut bytes).unwrap();
                ends.push(bytes.len());
            }
            let cut = if whole.is_some() { bytes.len() } else { usize::from(cut) * bytes.len() / 65_535 };
            let mut input = Drops(&bytes[..cut], step);
            let count = ends.iter().filter(|end| **end <= cut).count();
            cx.collect(if count < sent.len() { "cut" } else { "whole" });
            for message in &sent[..count] {
                prop_assert_eq!(message.read_like(&mut input).as_ref(), Some(message));
            }
            if let Some(next) = sent.get(count).or(sent.last()) {
                prop_assert_eq!(next.read_like(&mut input), None);
            }
        })
        .cover("cut", 5.)
        .cover("whole", 20.)
        .check();
    }

    /// Whatever a damaged stream holds is read to its end, and what is read can be sent on.
    #[tear_pbt::test]
    fn a_damaged_stream_ends() {
        let changes = gens::vec(gens::tuple((u16::arbitrary(), gens::one_of(vec![u8::arbitrary(), gens::constant_from([0, 1, 127, 255])]))), 0..=4);
        property(gens::tuple((messages(), gens::bytes(), changes)), |cx, (sent, more, changes)| {
            let mut bytes = Vec::new();
            sent.iter().for_each(|message| message.write(&mut bytes).unwrap());
            bytes.extend(more);
            for (at, value) in changes {
                if let Some(byte) = bytes.len().checked_sub(1).map(|last| usize::from(at) % (last + 1)) {
                    bytes[byte] = value;
                }
            }
            for like in [Message::Report(Report::Shutter), Message::Input(EditorInput::Show(0))] {
                let mut input = bytes.as_slice();
                while let Some(message) = like.read_like(&mut input) {
                    cx.collect("read");
                    let mut again = Vec::new();
                    message.write(&mut again).unwrap();
                    prop_assert_eq!(message.read_like(&mut again.as_slice()), Some(message));
                }
            }
        })
        .cover("read", 20.)
        .check();
    }

    /// An image whose pixels don't fit its size would make the rest of the stream unreadable.
    #[tear_pbt::test]
    fn an_impossible_image_is_not_sent() {
        property(gens::tuple((gens::u32_range(0..=4), gens::u32_range(0..=4), gens::usize_range(0..=80), gens::u8_range(0..=2))), |cx, (width, height, len, kind)| {
            let image = Image { width, height, pixels: vec![7; len] };
            let fits = len == (width * height * 4) as usize;
            cx.collect(if fits { "fits" } else { "doesn't fit" });
            let message = match kind {
                0 => Message::Report(Report::Copy(image)),
                1 => Message::Report(Report::QuickCopy(image)),
                _ => Message::Input(EditorInput::Prepare(Handoff::new(image, "a", (0, 0)))),
            };
            let mut bytes = Vec::new();
            prop_assert_eq!(message.write(&mut bytes).is_ok(), fits);
            prop_assert_eq!(bytes.is_empty(), !fits);
        })
        .cover("fits", 1.)
        .cover("doesn't fit", 50.)
        .check();
    }

    #[test]
    fn an_image_of_the_wrong_length_is_refused_unsent() {
        let image = Image { width: 0, height: 0, pixels: vec![7] };
        let mut bytes = Vec::new();
        assert!(Report::Copy(image.clone()).write(&mut bytes).is_err());
        assert!(EditorInput::Prepare(Handoff::new(image, "a", (0, 0))).write(&mut bytes).is_err());
        assert!(bytes.is_empty());
    }
}
