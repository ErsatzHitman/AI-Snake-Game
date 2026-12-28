//! Messages between the app's processes. Integers are little-endian, images raw RGBA.
//!
//! - [`EditorInput`], over a child's stdin: an image for the editor or the save dialog, then the
//!   word to show it. A capture can prepare its editor while the area is still being selected.
//! - [`Report`], over a pipe of its own: what a child asks the process that started it to do. Copies
//!   go that way because on Linux the clipboard belongs to a running process: an editor that
//!   copied and closed would take the image with it. Stdout stays free for libraries that print.

use enquadre_core::{capture::Rect, render::Image};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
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

fn get_image(input: &mut impl Read) -> io::Result<Image> {
    let (width, height) = (get_u32(input)?, get_u32(input)?);
    let bytes = (u64::from(width) * u64::from(height)).checked_mul(4).ok_or(ErrorKind::InvalidData)?;
    Ok(Image { width, height, pixels: get_bytes(input, bytes)? })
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
    Saved(String),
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
            Self::Text(text) | Self::Saved(text) => put_text(&mut bytes, text),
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
            [b'P'] => Self::Saved(get_text(input).ok()?),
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
mod tests {
    use super::*;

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
}
