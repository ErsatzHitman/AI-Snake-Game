//! Bindings to the `capture` package: the capture screen behind one [`Session`], and what happens
//! before and after it. See `core/pkg/capture` for the behavior.
//!
//! The app adds each frozen screenshot, passes on input, and shows the frames [`Session::render`]
//! draws. A [`Reply`] says what to do next.

use crate::raw::{OneAtATime, Sink, Trap, call, collected};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    ffi::c_void,
    path::{Path, PathBuf},
};

/// A pixel of a captured image, from its top-left corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

/// Pixels from `left` and `top` up to, but not including, `right` and `bottom`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self { left, top, right, bottom }
    }

    pub const fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    pub const fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

/// What the capture screen's buttons do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Copy,
    Save,
    Edit,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Buttons {
    #[default]
    Labeled,
    IconOnly,
}

/// The saved switches of the capture screen. W, M and G flip them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toggles {
    pub snap: bool,
    /// The magnifier.
    pub loupe: bool,
    pub guides: bool,
}

impl Default for Toggles {
    fn default() -> Self {
        Self { snap: true, loupe: true, guides: false }
    }
}

/// How the capture screen starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub toggles: Toggles,
    pub buttons: Buttons,
    /// Quick copy or save: finishing a selection replies `Quick` instead of showing the bar.
    pub instant: bool,
    /// X11: the pointer stops at the last pixel, so a drag there reaches the edge.
    pub last_pixel_is_edge: bool,
    /// Wayland: a click selects the output even when snapping is off.
    pub click_output: bool,
    /// Keep the screenshot lighter outside the selection, as on Windows.
    pub light_dim: bool,
    /// Letters are pressed plain and shortcuts with Command, as on a Mac.
    pub mac_keys: bool,
}

/// A display inside a captured image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Monitor {
    /// The display, in image pixels.
    pub area: Rect,
    /// Where the action bar may go.
    pub work: Rect,
    /// Image pixels per logical pixel.
    #[serde(serialize_with = "scale")]
    pub scale: f32,
}

/// JSON has no NaN or infinity. The core takes 1 for what is no number.
fn scale<S: serde::Serializer>(scale: &f32, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_f32(if scale.is_finite() { *scale } else { 1. })
}

/// A captured image: one display, or a whole desktop with several.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Output {
    pub width: i32,
    pub height: i32,
    /// None means one display at scale 1.
    pub monitors: Vec<Monitor>,
    /// What a click selects, front to back: see [`display_targets`] and [`desktop_targets`].
    pub targets: Vec<Rect>,
    /// The region R brings back, if it was on this output.
    pub last: Option<Rect>,
}

impl Output {
    /// An image of one display, whose only target is all of it.
    pub fn display(width: i32, height: i32, scale: f32) -> Self {
        let full = Rect::new(0, 0, width, height);
        Self { width, height, monitors: vec![Monitor { area: full, work: full, scale }], targets: vec![full], last: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Down,
    Move,
    Up,
    RightDown,
    RightUp,
}

/// A key press. `key` is `Escape`, `Enter`, `Tab`, `Space`, `Left`, `Right`, `Up`, `Down` or the text
/// the key types.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPress {
    pub key: String,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// The Super or Windows key; Command on a Mac.
    pub logo: bool,
}

/// What an event did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Response {
    Ignored,
    /// Only the pointer moved.
    Cursor,
    /// The selection, highlight or bar changed.
    Redraw,
    /// A button was chosen: act on the selection and close.
    Done { action: Action },
    /// A selection was made with `instant`: run the quick actions on it and close.
    Quick,
    /// Copy the color of this pixel and close.
    PickColor { at: Point },
    /// Close without a capture.
    Cancel,
}

/// What an event did and what the app does next.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    pub response: Response,
    /// The output the selection is on.
    pub output: u32,
    /// Render `output`, or every output when `all` is set.
    pub redraw: bool,
    pub all: bool,
    /// Done and Quick: the pixels to take from `output` with [`Session::crop`].
    pub selection: Option<Rect>,
    /// PickColor: the color as `#RRGGBB`.
    pub color: Option<String>,
    /// The switches, when a key flipped one: save them for the next capture.
    pub toggles: Option<Toggles>,
    /// A button is held: keep the pointer until it is released.
    pub captured: bool,
    /// The pointer is on the action bar: show an arrow instead of a crosshair.
    pub on_bar: bool,
}

/// The placed action bar and its buttons, in image pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BarLayout {
    pub frame: Rect,
    pub copy: Rect,
    pub save: Rect,
    pub edit: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub output: u32,
    pub cursor: Point,
    /// The highlighted rect: the selection, the drag, or the target under the pointer.
    pub live: Option<Rect>,
    pub dragging: bool,
    pub selected: bool,
    pub bar: Option<BarLayout>,
    pub hot: Option<Action>,
    pub focus: Option<Action>,
    pub pressed: Option<Action>,
    pub toggles: Toggles,
}

unsafe extern "C" {
    fn enq_capture_new(options: *const u8, len: usize) -> u64;
    fn enq_capture_free(handle: u64) -> bool;
    fn enq_capture_add(handle: u64, output: *const u8, output_len: usize, pixels: *const u8, pixels_len: usize) -> bool;
    fn enq_capture_pointer(handle: u64, output: u32, event: u32, x: i32, y: i32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_key(handle: u64, press: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_keysym(handle: u64, sym: u32, shift: bool, ctrl: bool, alt: bool, logo: bool, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_space_up(handle: u64) -> bool;
    fn enq_capture_lost_pointer(handle: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_state(handle: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_render(handle: u64, output: u32, fresh: bool, out: *mut u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_crop(handle: u64, output: u32, left: i32, top: i32, right: i32, bottom: i32, out: *mut u8, len: usize) -> bool;
    fn enq_capture_set_prompt(handle: u64, shown: bool) -> bool;
    fn enq_capture_warm(handle: u64) -> bool;
    fn enq_capture_countdown_sprite(scale: f32, seconds: u8, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_logo(px: i32, color: u32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_countdown(seconds: u8, tick: bool, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_countdown_place(x: i32, y: i32, scale: f32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_display_targets(json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_desktop_targets(json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_portal_crops(json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_orient(
        pixels: *const u8, pixels_len: usize, width: i32, height: i32, transform: u32,
        logical_width: i32, logical_height: i32, out: *mut u8, out_len: usize,
    ) -> u32;
    fn enq_capture_file_name(stem: *const u8, stem_len: usize, ext: *const u8, ext_len: usize, n: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_capture_hex(color: u32, sink: Sink, context: *mut c_void) -> bool;
}

/// What a call emits as JSON. `None` when the core refuses it.
fn told<T: DeserializeOwned>(f: impl FnOnce(Sink, *mut c_void) -> bool) -> Result<Option<T>, Trap> {
    let (ok, out) = collected(f)?;
    Ok(ok.then(|| serde_json::from_slice(&out).expect("the core emits valid JSON")))
}

fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("the arguments are JSON")
}

/// One use of the capture screen. Everything it takes and tells is in image pixels of an output, which
/// goes by its place in the order added.
#[derive(Debug)]
pub struct Session {
    handle: u64,
    /// Of each output.
    sizes: Vec<(i32, i32)>,
    _alone: OneAtATime,
}

impl Session {
    pub fn new(options: Options) -> Result<Self, Trap> {
        let options = json(&options);
        let handle = call(|| unsafe { enq_capture_new(options.as_ptr(), options.len()) })?;
        assert_ne!(handle, 0, "the core refused its own options");
        Ok(Self { handle, sizes: vec![], _alone: OneAtATime::default() })
    }

    /// Adds a frozen screenshot as RGBA rows, which the core copies. The selection starts on the first.
    /// False when the size is off (no pixels, over 65535 on a side, or not what `pixels` holds).
    pub fn add(&mut self, output: &Output, pixels: &[u8]) -> Result<bool, Trap> {
        let size = (output.width, output.height);
        let output = json(output);
        let added = call(|| unsafe { enq_capture_add(self.handle, output.as_ptr(), output.len(), pixels.as_ptr(), pixels.len()) })?;
        if added {
            self.sizes.push(size);
        }
        Ok(added)
    }

    /// A pointer event at a pixel of `output`. Hovering or pressing on another output moves the
    /// selection there.
    pub fn pointer(&mut self, output: u32, event: Pointer, x: i32, y: i32) -> Result<Reply, Trap> {
        self.reply(|handle, sink, context| unsafe { enq_capture_pointer(handle, output, event as u32, x, y, sink, context) })
    }

    pub fn key(&mut self, press: &KeyPress) -> Result<Reply, Trap> {
        let press = json(press);
        self.reply(|handle, sink, context| unsafe { enq_capture_key(handle, press.as_ptr(), press.len(), sink, context) })
    }

    /// A key press as an X11 or Wayland keysym; the key of `held` is unused.
    pub fn keysym(&mut self, sym: u32, held: &KeyPress) -> Result<Reply, Trap> {
        self.reply(|handle, sink, context| unsafe {
            enq_capture_keysym(handle, sym, held.shift, held.ctrl, held.alt, held.logo, sink, context)
        })
    }

    /// Space released: a drag goes back to moving its corner.
    pub fn space_up(&mut self) -> Result<(), Trap> {
        call(|| unsafe { enq_capture_space_up(self.handle) }).map(drop)
    }

    /// The platform took the pointer away mid-press: drops the drag or button press.
    pub fn lost_pointer(&mut self) -> Result<Reply, Trap> {
        self.reply(|handle, sink, context| unsafe { enq_capture_lost_pointer(handle, sink, context) })
    }

    pub fn state(&self) -> Result<State, Trap> {
        told(|sink, context| unsafe { enq_capture_state(self.handle, sink, context) }).map(|state| state.expect("the handle is open"))
    }

    /// Draws the frame of `output` into `frame`: its opaque RGBA pixels as the last call left them, or
    /// anything when `fresh`. Returns the rects that changed, or `None` when there is no such output or
    /// `frame` isn't its size.
    pub fn render(&mut self, output: u32, fresh: bool, frame: &mut [u8]) -> Result<Option<Vec<Rect>>, Trap> {
        told(|sink, context| unsafe {
            enq_capture_render(self.handle, output, fresh, frame.as_mut_ptr(), frame.len(), sink, context)
        })
    }

    /// The captured pixels in `area` of `output` as opaque RGBA, or `None` when it isn't inside.
    pub fn crop(&self, output: u32, area: Rect) -> Result<Option<Vec<u8>>, Trap> {
        // Nothing is allocated for a rect larger than the output.
        let (width, height) = self.sizes.get(output as usize).copied().unwrap_or_default();
        if !(1..=width).contains(&area.width()) || !(1..=height).contains(&area.height()) {
            return Ok(None);
        }
        let mut out = vec![0; area.width() as usize * area.height() as usize * 4];
        let Rect { left, top, right, bottom } = area;
        let ok = call(|| unsafe { enq_capture_crop(self.handle, output, left, top, right, bottom, out.as_mut_ptr(), out.len()) })?;
        Ok(ok.then_some(out))
    }

    /// Shows or hides the prompt that asks for a click while another app keeps the keyboard.
    pub fn set_prompt(&mut self, shown: bool) -> Result<(), Trap> {
        call(|| unsafe { enq_capture_set_prompt(self.handle, shown) }).map(drop)
    }

    /// Prepares the action bar, once the first frame is on its way: its shadow takes a few
    /// milliseconds that the first selection would wait for.
    pub fn warm(&mut self) -> Result<(), Trap> {
        call(|| unsafe { enq_capture_warm(self.handle) }).map(drop)
    }

    fn reply(&mut self, f: impl FnOnce(u64, Sink, *mut c_void) -> bool) -> Result<Reply, Trap> {
        told(|sink, context| f(self.handle, sink, context)).map(|reply| reply.expect("the handle is open"))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_capture_free(self.handle) });
    }
}

/// A small picture with straight alpha. `inset` is the margin around its content for a shadow: the
/// content starts that far right and down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sprite {
    pub width: u32,
    pub height: u32,
    pub inset: u32,
    pub rgba: Vec<u8>,
}

fn sprite(f: impl FnOnce(Sink, *mut c_void) -> bool) -> Result<Sprite, Trap> {
    let (_, mut out) = collected(f)?;
    let int = |at: usize| u32::from_le_bytes(out[at..at + 4].try_into().unwrap());
    let (width, height, inset) = (int(0), int(4), int(8));
    out.drain(..12);
    Ok(Sprite { width, height, inset, rgba: out })
}

/// The countdown's panel with the seconds left.
pub fn countdown_sprite(scale: f32, seconds: u8) -> Result<Sprite, Trap> {
    sprite(|sink, context| unsafe { enq_capture_countdown_sprite(scale, seconds, sink, context) })
}

/// The app's mark at `px` square, up to 1024, in the color `0xRRGGBB`.
pub fn logo(px: u32, color: u32) -> Result<Sprite, Trap> {
    sprite(|sink, context| unsafe { enq_capture_logo(px.min(1024) as i32, color, sink, context) })
}

/// What the capture delay does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CountdownStep {
    /// Show this many seconds left, and tick again a second later.
    Show { seconds: u8 },
    /// Close the panel if it shows, wait `after_ms`, then capture.
    Capture { after_ms: u32 },
}

pub fn countdown_start(seconds: u8) -> Result<CountdownStep, Trap> {
    told(|sink, context| unsafe { enq_capture_countdown(seconds, false, sink, context) }).map(Option::unwrap)
}

/// The step a second after `seconds` were left.
pub fn countdown_tick(seconds: u8) -> Result<CountdownStep, Trap> {
    told(|sink, context| unsafe { enq_capture_countdown(seconds, true, sink, context) }).map(Option::unwrap)
}

/// Where the countdown's panel goes, without its shadow, for a pointer.
pub fn countdown_place(pointer: Point, scale: f32) -> Result<Point, Trap> {
    told(|sink, context| unsafe { enq_capture_countdown_place(pointer.x, pointer.y, scale, sink, context) }).map(Option::unwrap)
}

fn ask<T: DeserializeOwned>(
    input: &impl Serialize,
    f: unsafe extern "C" fn(*const u8, usize, Sink, *mut c_void) -> bool,
) -> Result<Option<T>, Trap> {
    let input = json(input);
    told(|sink, context| unsafe { f(input.as_ptr(), input.len(), sink, context) })
}

/// The targets of an image of one display: its windows, front to back, then all of it. `windows` and
/// `display` are in the window system's coordinates, with `scale` image pixels to each.
pub fn display_targets(windows: &[Rect], display: Rect, scale: f32) -> Result<Vec<Rect>, Trap> {
    #[derive(Serialize)]
    struct Windows<'a> {
        windows: &'a [Rect],
        display: Rect,
        scale: f32,
    }
    let scale = if scale.is_finite() { scale } else { 1. };
    ask(&Windows { windows, display, scale }, enq_capture_display_targets).map(Option::unwrap_or_default)
}

/// A window of a tree listed in order: each is followed by its children, one deeper, front to back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreeWindow {
    pub area: Rect,
    /// 0 for a top-level window.
    pub depth: u32,
}

/// The targets of an image of the whole desktop, all in its coordinates: the innermost windows first,
/// then the displays.
pub fn desktop_targets(windows: &[TreeWindow], displays: &[Rect], desktop: Rect) -> Result<Vec<Rect>, Trap> {
    #[derive(Serialize)]
    struct Tree<'a> {
        windows: &'a [TreeWindow],
        displays: &'a [Rect],
        desktop: Rect,
    }
    ask(&Tree { windows, displays, desktop }, enq_capture_desktop_targets).map(Option::unwrap_or_default)
}

/// An output as a Wayland compositor lays it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputLayout {
    /// Its place in the desktop, in logical pixels.
    pub logical: Rect,
    /// The pixels of its mode, as the user sees it.
    pub native_width: i32,
    pub native_height: i32,
}

/// Where each output is in a `width` x `height` screenshot of the whole desktop. Resize a rect of
/// another size than the output's mode to it. `None` when the screenshot doesn't match the layout, as
/// when the user shares only a window.
pub fn portal_crops(outputs: &[OutputLayout], width: i32, height: i32) -> Result<Option<Vec<Rect>>, Trap> {
    #[derive(Serialize)]
    struct Desktop<'a> {
        outputs: &'a [OutputLayout],
        width: i32,
        height: i32,
    }
    ask(&Desktop { outputs, width, height }, enq_capture_portal_crops).map(Option::flatten)
}

/// Turns the RGBA pixels of a frame by a `wl_output.transform` for an output of the `logical` size,
/// unless the compositor already did. Returns the size and pixels, or `None` for a bad transform or
/// size.
pub fn orient_frame(
    pixels: &[u8],
    (width, height): (i32, i32),
    transform: u32,
    logical: (i32, i32),
) -> Result<Option<(i32, i32, Vec<u8>)>, Trap> {
    let mut out = vec![0; pixels.len()];
    let turned = call(|| unsafe {
        enq_capture_orient(
            pixels.as_ptr(), pixels.len(), width, height, transform, logical.0, logical.1, out.as_mut_ptr(), out.len(),
        )
    })?;
    Ok(match turned {
        1 => Some((width, height, out)),
        2 => Some((height, width, out)),
        _ => None,
    })
}

/// The name to try `n`th for a saved capture, from 1: "stem.ext", "stem (2).ext"...
pub fn numbered_name(stem: &str, ext: &str, n: u64) -> Result<String, Trap> {
    let (_, out) = collected(|sink, context| unsafe {
        enq_capture_file_name(stem.as_ptr(), stem.len(), ext.as_ptr(), ext.len(), n, sink, context)
    })?;
    Ok(String::from_utf8(out).expect("the core emits UTF-8"))
}

/// The first numbered name in `folder` that is free. A dangling symlink counts as taken. Still create
/// the file with `create_new`, because another save can take the name in between; then ask again.
pub fn free_path(folder: &Path, stem: &str, ext: &str) -> Result<PathBuf, Trap> {
    let mut n = 1;
    loop {
        let path = folder.join(numbered_name(stem, ext, n)?);
        if std::fs::symlink_metadata(&path).is_err() {
            return Ok(path);
        }
        n += 1;
    }
}

/// What the editor calls an image that has no file name.
pub const CAPTURE: &str = "Capture";
pub const CLIPBOARD: &str = "Clipboard image";

/// The name the editor shows for an image opened from `path`.
pub fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| CAPTURE.to_owned(), |name| name.to_string_lossy().into_owned())
}

/// The color `0xRRGGBB` as uppercase `#RRGGBB`.
pub fn format_hex(color: u32) -> Result<String, Trap> {
    let (_, out) = collected(|sink, context| unsafe { enq_capture_hex(color, sink, context) })?;
    Ok(String::from_utf8(out).expect("the core emits UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(width: i32, height: i32) -> Vec<u8> {
        (0..width * height).flat_map(|i| [(i % 251) as u8, (i / 7 % 256) as u8, (i * 3 % 256) as u8, 0]).collect()
    }

    fn session(options: Options) -> (Session, Vec<u8>) {
        let mut session = Session::new(options).unwrap();
        let pixels = pattern(400, 300);
        let mut output = Output::display(400, 300, 1.);
        output.targets.insert(0, Rect::new(30, 40, 130, 120));
        output.last = Some(Rect::new(10, 20, 210, 160));
        assert!(session.add(&output, &pixels).unwrap());
        (session, pixels)
    }

    fn key(key: &str) -> KeyPress {
        KeyPress { key: key.into(), ..Default::default() }
    }

    #[test]
    fn a_drag_shows_the_bar_and_its_button_finishes() {
        let (mut s, pixels) = session(Options::default());
        s.pointer(0, Pointer::Down, 50, 60).unwrap();
        let reply = s.pointer(0, Pointer::Move, 350, 200).unwrap();
        assert!(reply.redraw && reply.captured && reply.response == Response::Redraw);
        s.pointer(0, Pointer::Up, 350, 200).unwrap();
        let state = s.state().unwrap();
        assert!(state.selected && state.live == Some(Rect::new(50, 60, 350, 200)));
        let save = state.bar.unwrap().save;
        s.pointer(0, Pointer::Down, save.left, save.top).unwrap();
        let reply = s.pointer(0, Pointer::Up, save.left, save.top).unwrap();
        assert_eq!(reply.response, Response::Done { action: Action::Save });
        let area = reply.selection.unwrap();
        let crop = s.crop(reply.output, area).unwrap().unwrap();
        assert_eq!(crop.len(), 300 * 140 * 4);
        let at = (60 * 400 + 50) * 4;
        assert_eq!(crop[..4], [pixels[at], pixels[at + 1], pixels[at + 2], 255]);
    }

    #[test]
    fn frames_change_only_where_they_say() {
        let (mut s, _) = session(Options { toggles: Toggles { guides: true, ..Default::default() }, ..Default::default() });
        let mut frame = vec![0; 400 * 300 * 4];
        assert_eq!(s.render(0, true, &mut frame).unwrap(), Some(vec![Rect::new(0, 0, 400, 300)]));
        for (x, y) in [(20, 30), (60, 80), (64, 83), (390, 290)] {
            s.pointer(0, Pointer::Move, x, y).unwrap();
            let before = frame.clone();
            let changed = s.render(0, false, &mut frame).unwrap().unwrap();
            assert!(!changed.is_empty());
            for (i, (a, b)) in before.chunks(4).zip(frame.chunks(4)).enumerate() {
                let (x, y) = (i as i32 % 400, i as i32 / 400);
                assert!(a == b || changed.iter().any(|r| x >= r.left && x < r.right && y >= r.top && y < r.bottom));
            }
        }
        assert_eq!(s.render(0, false, &mut frame).unwrap(), Some(vec![]));
        assert!(frame.chunks(4).all(|p| p[3] == 255));
    }

    /// The app takes the screenshot on one thread and shows it on another.
    #[test]
    fn a_session_moves_to_another_thread() {
        let mut s = std::thread::spawn(|| session(Options::default()).0).join().unwrap();
        assert!(s.pointer(0, Pointer::Move, 60, 80).unwrap().redraw);
        assert_eq!(s.state().unwrap().live, Some(Rect::new(30, 40, 130, 120)));
        assert!(s.render(0, true, &mut vec![0; 400 * 300 * 4]).unwrap().is_some());
    }

    #[test]
    fn keys_tell_what_to_save_and_copy() {
        let (mut s, pixels) = session(Options::default());
        let reply = s.key(&key("w")).unwrap();
        assert_eq!(reply.toggles, Some(Toggles { snap: false, loupe: true, guides: false }));
        s.pointer(0, Pointer::Move, 7, 1).unwrap();
        let reply = s.key(&key("C")).unwrap();
        assert_eq!(reply.response, Response::PickColor { at: Point { x: 7, y: 1 } });
        let at = 407 * 4;
        let color = u32::from_be_bytes([0, pixels[at], pixels[at + 1], pixels[at + 2]]);
        assert_eq!(reply.color, Some(format_hex(color).unwrap()));
        s.key(&key("r")).unwrap();
        let reply = s.key(&KeyPress { ctrl: true, ..key("e") }).unwrap();
        assert_eq!(reply.response, Response::Done { action: Action::Edit });
        assert_eq!(reply.selection, Some(Rect::new(10, 20, 210, 160)));
        // Shift+Tab as X11 has it.
        s.keysym(0xFE20, &KeyPress::default()).unwrap();
        assert_eq!(s.state().unwrap().focus, Some(Action::Edit));
        assert_eq!(s.key(&key("Escape")).unwrap().response, Response::Cancel);
    }

    #[test]
    fn nothing_traps_on_bad_input() {
        let mut s = Session::new(Options::default()).unwrap();
        for (width, height, len) in [(0, 0, 0), (-1, -4, 16), (2, 2, 15), (i32::MAX, i32::MAX, 4), (65536, 1, 65536 * 4)] {
            assert!(!s.add(&Output::display(width, height, 1.), &vec![0; len]).unwrap());
        }
        let wild = Rect::new(i32::MIN, i32::MIN, i32::MAX, i32::MAX);
        let output = Output {
            monitors: vec![Monitor { area: wild, work: wild, scale: 1e30 }],
            targets: vec![wild, Rect::new(9, 9, -9, -9)],
            last: Some(wild),
            ..Output::display(9, 7, 1.)
        };
        assert!(s.add(&output, &[1; 9 * 7 * 4]).unwrap());
        for at in [i32::MIN, -1, 0, 8, i32::MAX] {
            for event in [Pointer::Move, Pointer::Down, Pointer::Move, Pointer::Up, Pointer::RightDown, Pointer::RightUp] {
                s.pointer(0, event, at, at.wrapping_neg()).unwrap();
                s.pointer(u32::MAX, event, at, at).unwrap();
                s.keysym(0xFF53, &KeyPress { ctrl: true, shift: true, ..Default::default() }).unwrap();
                assert!(s.render(0, false, &mut [0; 9 * 7 * 4]).unwrap().is_some());
            }
        }
        s.set_prompt(true).unwrap();
        s.warm().unwrap();
        s.lost_pointer().unwrap();
        assert_eq!(s.render(0, true, &mut []).unwrap(), None);
        assert_eq!(s.render(7, true, &mut [0; 4]).unwrap(), None);
        assert_eq!(s.crop(0, wild).unwrap(), None);
        assert_eq!(s.crop(0, Rect::new(5, 5, 10, 6)).unwrap(), None);
        assert_eq!(display_targets(&[wild], wild, f32::NAN).unwrap(), []);
        assert_eq!(portal_crops(&[], 1, 1).unwrap(), None);
        assert_eq!(orient_frame(&[0; 4], (1, 1), 8, (1, 1)).unwrap(), None);
        assert_eq!(orient_frame(&[0; 4], (-1, i32::MAX), 1, (0, 0)).unwrap(), None);
        // Neither a wrong handle nor broken JSON does anything.
        let refused = collected(|sink, context| unsafe { enq_capture_state(12345, sink, context) }).unwrap();
        assert_eq!(refused, (false, vec![]));
        let bad = b"{\"toggles\":\xff";
        assert_eq!(call(|| unsafe { enq_capture_new(bad.as_ptr(), bad.len()) }).unwrap(), 0);
        let refused = collected(|sink, context| unsafe { enq_capture_key(s.handle, bad.as_ptr(), bad.len(), sink, context) }).unwrap();
        assert!(!refused.0);
    }

    #[test]
    fn a_scale_that_is_no_number_counts_as_one() {
        for scale in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut s = Session::new(Options::default()).unwrap();
            assert!(s.add(&Output::display(3, 2, scale), &[9; 24]).unwrap());
        }
    }

    /// It once asked for 17 GB, which ends the app.
    #[test]
    fn a_wild_crop_allocates_nothing() {
        let (s, _) = session(Options::default());
        assert_eq!(s.crop(0, Rect::new(0, 0, 65535, 65535)).unwrap(), None);
        assert_eq!(s.crop(1, Rect::new(0, 0, 65535, 65535)).unwrap(), None);
    }

    #[test]
    fn sprites_come_with_straight_alpha() {
        let panel = countdown_sprite(2., 5).unwrap();
        assert_eq!((panel.width, panel.height, panel.inset), (128, 128, 24));
        assert_eq!(panel.rgba.len(), 128 * 128 * 4);
        let mark = logo(32, 0xe07a95).unwrap();
        assert_eq!((mark.width, mark.height, mark.inset), (32, 32, 0));
        let solid = mark.rgba.chunks(4).find(|p| p[3] == 255).unwrap();
        assert_eq!(solid, [0xe0, 0x7a, 0x95, 255]);
        // An edge pixel has the color too, only thinner.
        let edge = mark.rgba.chunks(4).find(|p| (64..200).contains(&p[3])).unwrap();
        assert!(edge[0].abs_diff(0xe0) < 4 && edge[2].abs_diff(0x95) < 4);
        for scale in [f32::NAN, f32::INFINITY, -1.] {
            countdown_sprite(scale, 255).unwrap();
        }
        logo(u32::MAX, u32::MAX).unwrap();
    }

    #[test]
    fn the_countdown_ends_with_the_capture() {
        let mut step = countdown_start(2).unwrap();
        let mut shown = vec![];
        while let CountdownStep::Show { seconds } = step {
            shown.push(seconds);
            step = countdown_tick(seconds).unwrap();
        }
        assert_eq!((shown, step), (vec![2, 1], CountdownStep::Capture { after_ms: 80 }));
        assert_eq!(countdown_place(Point { x: 5, y: 6 }, 1.5).unwrap(), Point { x: 35, y: 36 });
    }

    #[test]
    fn targets_and_outputs() {
        let display = Rect::new(100, 0, 300, 200);
        let targets = display_targets(&[Rect::new(50, 50, 200, 90)], display, 1.).unwrap();
        assert_eq!(targets, [Rect::new(0, 50, 100, 90), Rect::new(0, 0, 200, 200)]);
        let window = |area, depth| TreeWindow { area, depth };
        let tree = [window(Rect::new(0, 0, 200, 200), 0), window(Rect::new(50, 50, 150, 150), 1)];
        let targets = desktop_targets(&tree, &[display], Rect::new(0, 0, 300, 200)).unwrap();
        assert_eq!(targets, [tree[1].area, tree[0].area, display]);
        let layout = OutputLayout { logical: Rect::new(0, 0, 1093, 614), native_width: 1366, native_height: 768 };
        assert_eq!(portal_crops(&[layout], 1366, 768).unwrap(), Some(vec![Rect::new(0, 0, 1366, 768)]));
        assert_eq!(portal_crops(&[layout], 800, 600).unwrap(), None);
        let pixels: Vec<u8> = [1, 2].into_iter().flat_map(|v| [v, v, v, 255]).collect();
        let (w, h, turned) = orient_frame(&pixels, (2, 1), 2, (2, 1)).unwrap().unwrap();
        assert_eq!((w, h, turned[0], turned[4]), (2, 1, 2, 1));
        assert_eq!(orient_frame(&pixels, (2, 1), 1, (1, 2)).unwrap().unwrap().0, 1);
    }

    #[test]
    fn free_path_skips_taken_names() {
        let folder = std::env::temp_dir().join(format!("enquadre-free-path-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        assert_eq!(free_path(&folder, "shot", "png").unwrap(), folder.join("shot.png"));
        std::fs::write(folder.join("shot.png"), b"").unwrap();
        std::fs::write(folder.join("shot (2).png"), b"").unwrap();
        assert_eq!(free_path(&folder, "shot", "png").unwrap(), folder.join("shot (3).png"));
        assert_eq!(free_path(&folder, "shot", "jpg").unwrap(), folder.join("shot.jpg"));
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(file_name(Path::new("/tmp/a b.png")), "a b.png");
        assert_eq!(file_name(Path::new("/")), CAPTURE);
    }
}
