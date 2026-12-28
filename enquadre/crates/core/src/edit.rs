//! Bindings to the `edit` package: an editor window without the window.
//!
//! [`Editor`] owns the document, its history, the tools and the layers' pixels. The app forwards
//! pointer, wheel and key events as [`Command`]s, draws the [`View`] that each returns, and carries
//! out its [`Effect`]s in order. It composes an image from [`Editor::scene`] whenever
//! [`View::revision`] grew, and sends [`Command::Tick`] after [`View::wake`].
//!
//! See `core/pkg/edit` for the behavior; the comments here cover only what the app needs.

use crate::{
    model::{Background, Document, Frame, Layout, Orient, Pt, Rect, RedactStyle, Size},
    raw::{OneAtATime, Sink, Trap, call, collected},
    render::Job,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{ffi::c_void, ops::Range, time::Duration};

unsafe extern "C" {
    fn enq_edit_new(width: u32, height: u32, prefs: *const u8, prefs_len: usize, settings: *const u8, settings_len: usize, now: u64) -> u64;
    fn enq_edit_free(handle: u64) -> bool;
    fn enq_edit_view(handle: u64, sink: Sink, context: *mut c_void) -> bool;
    fn enq_edit_update(handle: u64, now: u64, json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_edit_add_layer(
        handle: u64, now: u64, width: u32, height: u32, pixels: *const u8, len: usize, dropped: bool, x: f32, y: f32,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_edit_scene(handle: u64, output: bool, sink: Sink, context: *mut c_void) -> bool;
    fn enq_edit_layer(handle: u64, id: u64, sink: Sink, context: *mut c_void) -> u64;
    fn enq_edit_text_marks(handle: u64, json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_edit_pixel(pixels: *const u8, len: usize, width: u32, height: u32, x: i64, y: i64) -> i64;
    fn enq_edit_loupe(pixels: *const u8, len: usize, width: u32, height: u32, x: u32, y: u32, out: *mut u32, out_len: usize) -> bool;
    fn enq_edit_preferred_size(width: u32, height: u32, scale: f32, sink: Sink, context: *mut c_void);
    fn enq_edit_catalog(sink: Sink, context: *mut c_void);
    fn enq_edit_text_offset(text: *const u8, len: usize, offset: u64, from_utf16: bool) -> u64;
}

/// Height of the header, which the app draws. The stage starts below it.
pub const HEADER: f32 = 52.;
/// Side of the squares at [`Overlay::handles`].
pub const HANDLE: f32 = 9.;
/// Pixels along each side of the color picker's magnifier.
pub const LOUPE_SPAN: usize = 11;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Step,
    Select,
    Pen,
    Highlight,
    Arrow,
    Shapes,
    Text,
    Redact,
    Crop,
    Frame,
    Spotlight,
    ColorPicker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShapeTool {
    Rectangle,
    Circle,
    Line,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OcrEngine {
    /// The operating system's text recognition, or Tesseract.
    System,
    Paddle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Slider {
    Size,
    Strength,
    Padding,
    Radius,
    /// The color picker's hue bar and its saturation and value square.
    Hue,
    Shade,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiscardChoice {
    Cancel,
    Discard,
}

/// What buttons do. Colors are `0xRRGGBB`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Action {
    Tool { tool: Tool },
    Shape { shape: ShapeTool },
    Paste,
    /// Recognizes the text in the image and copies it.
    CopyText,
    ReadText { engine: OcrEngine },
    Undo,
    Redo,
    Copy,
    Save,
    SaveAs,
    FormatMenu,
    SetFormat { format: Format },
    /// Steps JPEG quality by this many points.
    Quality { step: i64 },
    Shortcuts,
    Repository,
    StarGitHub,
    StarDismiss,
    /// In when positive, else out.
    Zoom { direction: i64 },
    Fit,
    Actual,
    Rotate,
    Flip,
    Reset,
    Color { color: u32 },
    /// Whether swatches change the fill (or text background) instead of the stroke.
    EditFill { on: bool },
    ClearFill,
    /// Opens or closes the custom color picker.
    Picker,
    CopyColor { color: u32 },
    SampleColor,
    Style { style: RedactStyle },
    Outside { on: bool },
    GradientStop { stop: u64 },
    Aspect { index: u64 },
    CropDone,
    Background { background: Background },
    FrameOn,
    Shadow,
    Forward,
    Backward,
    Duplicate,
    Delete,
    /// Moves a slider by keyboard steps.
    Adjust { slider: Slider, delta: i64 },
}

/// The parts of the app's settings the editor reads. Send them again when they change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub ask_save: bool,
    pub confirm_discard: bool,
    pub quality: u8,
    /// The engine chosen earlier, if any.
    pub ocr_engine: Option<OcrEngine>,
    /// Whether PaddleOCR is installed; `None` where it isn't available.
    pub paddle: Option<bool>,
    /// Copies and saves so far, across sessions.
    pub exports: u32,
    pub star_answered: bool,
}

/// The mouse button held during a move.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Held {
    None,
    Left,
    Other,
}

/// `start` to `end`, not past it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

impl From<Range<usize>> for Span {
    fn from(range: Range<usize>) -> Self {
        Self { start: range.start as u64, end: range.end as u64 }
    }
}

impl From<Span> for Range<usize> {
    fn from(span: Span) -> Self {
        span.start as usize..span.end as usize
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextSize {
    pub text: String,
    pub font_size: f32,
    pub size: Size,
}

/// One event. Positions and sizes are the window's logical pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// [`View::wake`] passed.
    Tick,
    /// `scale` is device pixels per logical pixel.
    Viewport { width: f32, height: f32, scale: f32 },
    Settings { settings: Settings },
    /// The left button went down on the stage, for the `clicks`th time in a row.
    Press { at: Pt, clicks: u32 },
    /// Send moves of a drag from anywhere, even outside the window.
    Move { at: Pt, held: Held, shift: bool },
    /// The left button went up, wherever that was.
    Release { at: Pt },
    /// The pointer went down on a slider painted at `bounds`.
    Slide { slider: Slider, at: Pt, bounds: Rect },
    /// A slider moved on screen, perhaps while it's dragged.
    SliderBounds { slider: Slider, bounds: Rect },
    /// The wheel, with 20 pixels to a line.
    Wheel { dx: f32, dy: f32, ctrl: bool },
    /// A key by its lowercase name (`"a"`, `"]"`, `"escape"`, `"left"`). `ctrl` is also Command.
    /// `text` is what the key types, if anything. When [`View::handled`] is false, let the platform
    /// type the key.
    Key { key: String, ctrl: bool, shift: bool, alt: bool, text: Option<String> },
    /// Text from the platform's input method. Ranges are UTF-16 offsets.
    InsertText { text: String, range: Option<Span> },
    MarkText { text: String, range: Option<Span>, selected: Option<Span> },
    UnmarkText,
    PastedText { text: String },
    PastedHex { text: String },
    /// The pointer went down on the color picker's hex field.
    PressHex,
    /// The hex field lost the keyboard to another control.
    BlurHex,
    Act { action: Action },
    Discard { choice: DiscardChoice },
    /// Closes the text recognition question.
    DismissOcr,
    /// The OCR button's distance from the window's right edge to its left edge.
    OcrButton { inset: f32 },
    ImageCopied { request: u64, ok: bool },
    /// Closing the save dialog isn't a success.
    ImageSaved { snapshot: u64, ask: bool, ok: bool },
    TextRead { request: u64, engine: OcrEngine, text: Option<String>, error: Option<String> },
    /// Shows a short notice.
    Confirm { label: String },
    /// The window's own close button.
    Close,
    /// [`Editor`] sends this one itself.
    Answer { sizes: Vec<TextSize>, caret: Option<u64>, color: Option<u32> },
}

/// What the app must do after a command.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Effect {
    /// Give the editor, and not one of its controls, the keyboard.
    FocusEditor,
    FocusHex,
    FocusNext,
    FocusPrevious,
    /// Drop the platform input method's composition.
    ResetIme,
    /// Store the preferences line for the next editor.
    StorePrefs { line: String },
    /// Copy the [`Editor::output`], then send [`Command::ImageCopied`].
    CopyImage { request: u64 },
    /// Save the [`Editor::output`], in a dialog when `ask`, then send [`Command::ImageSaved`].
    SaveImage { snapshot: u64, format: Format, ask: bool },
    /// Call [`Editor::add_layer`] with the clipboard's image, if it has one.
    PasteImage,
    /// Send the clipboard's text as [`Command::PastedText`] or [`Command::PastedHex`].
    PasteText,
    PasteHex,
    /// Recognize the [`Editor::output`]'s text, installing PaddleOCR first when `download`, then
    /// send [`Command::TextRead`].
    ReadText { request: u64, engine: OcrEngine, download: bool },
    /// Put `text` on the clipboard, then send [`Command::Confirm`] with `done` or `failed`.
    CopyText { text: String, done: String, failed: String },
    /// Open the project's page, whose address belongs to the build.
    OpenRepository,
    SetQuality { quality: u8 },
    SetOcrEngine { engine: OcrEngine },
    /// Add one to the stored count of copies and saves.
    CountExport,
    /// Remember that the star reminder was answered.
    AnswerStar,
    CloseWindow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cursor {
    Arrow,
    /// Hidden: draw the pointer icon of [`LoupeView`].
    None,
    Crosshair,
    IBeam,
    OpenHand,
    ClosedHand,
    ResizeLeftRight,
    ResizeUpDown,
    ResizeUpLeftDownRight,
    ResizeUpRightDownLeft,
}

/// How to compose the image quickly during a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PreviewMode {
    None,
    /// Only the frame changes: keep the image composed without it, and repaint around it.
    Frame,
    /// Compose a small version.
    Composite,
}

/// Everything the window shows, in its logical pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct View {
    /// What to do now, in order.
    pub effects: Vec<Effect>,
    asks: Asks,
    /// Milliseconds until the editor needs a [`Command::Tick`].
    pub wake: Option<u64>,
    /// Whether the last key did something, so the platform must not type it.
    pub handled: bool,

    /// The composed image is stale when this grew.
    pub revision: u64,
    pub preview: PreviewMode,
    /// Size of the composed image in pixels.
    pub width: u32,
    pub height: u32,
    /// Where to draw it, and logical pixels per output pixel.
    pub image: Rect,
    pub scale: f32,
    pub frame: Frame,
    /// Whether the image casts a shadow on the stage.
    pub shadow: bool,
    pub cursor: Cursor,
    pub overlay: Overlay,
    /// The text being typed.
    pub text: Option<TextView>,
    /// The color under the pointer, while the color picker shows its magnifier.
    pub loupe: Option<LoupeView>,

    pub tool: Tool,
    pub shape_tool: ShapeTool,
    pub selected: Option<u64>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub unsaved: bool,
    pub size_label: String,
    pub zoom_label: String,
    /// Whether the image is fitted to the stage.
    pub fitted: bool,
    pub tray: Vec<TrayItem>,
    pub picker: Option<PickerView>,
    pub format: Format,
    pub format_label: String,
    pub format_menu: bool,
    pub quality: u8,
    /// Whether the Copy button says Copied.
    pub copied: bool,
    pub notice: Option<NoticeView>,
    pub shortcuts: bool,
    pub discard: Option<DiscardChoice>,
    pub ocr: Option<OcrView>,
    pub star: bool,
}

/// Questions that [`Editor`] answers with the [`Host`].
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Asks {
    texts: Vec<TextRun>,
    caret: Option<CaretAsk>,
    pixel: Option<PixelAsk>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct TextRun {
    text: String,
    font_size: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct CaretAsk {
    text: String,
    at: Pt,
    font_size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
struct PixelAsk {
    x: u32,
    y: u32,
}

/// Boxes over the image. Handles are the centers of [`HANDLE`]-sized squares.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overlay {
    pub crop: Option<CropView>,
    /// Around the selected shape.
    pub outline: Option<Rect>,
    pub handles: Vec<Pt>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CropView {
    pub rect: Rect,
    /// Darkened parts of the image.
    pub dims: Vec<Rect>,
    /// One pixel wide lines at the crop's thirds.
    pub guides: Vec<Rect>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextView {
    pub text: String,
    pub font_size: f32,
    pub color: u32,
    /// The text's top-left corner. A point `p` of the measured text is at `origin + p * scale`.
    pub origin: Pt,
    pub scale: f32,
    /// UTF-8 ranges, and the same in UTF-16 for the platform.
    pub selected: Span,
    pub marked: Option<Span>,
    pub selected_utf16: Span,
    pub marked_utf16: Option<Span>,
    /// The conversion clause to underline more strongly.
    pub clause: Option<Span>,
    /// Whether the platform's text input is on.
    pub input: bool,
}

/// The caret and composition underlines: see [`Editor::text_marks`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextMarks {
    pub marked: Vec<Rect>,
    pub clause: Vec<Rect>,
    pub caret: Rect,
}

/// A color under the color picker, at pixel (`x`, `y`) of the composed image.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub at: Pt,
    pub x: u32,
    pub y: u32,
    pub color: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LoupeView {
    pub sample: Sample,
    pub hex: String,
    /// Black or white, for the marked cell and the pointer icon.
    pub marker: u32,
    /// The panel's top-left corner.
    pub at: Pt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoticeView {
    pub label: String,
    pub tick: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OcrView {
    pub choice: OcrEngine,
    pub error: Option<String>,
    pub installed: bool,
    /// The panel's left edge.
    pub left: f32,
}

/// Hue, saturation and value, each 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hsv {
    pub h: f32,
    pub s: f32,
    pub v: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickerView {
    pub hsv: Hsv,
    pub color: u32,
    /// The color of the hue alone.
    pub hue: u32,
    pub hex: String,
    pub focused: bool,
    pub select_all: bool,
    pub invalid: bool,
    /// Frame backgrounds only.
    pub gradient: Option<GradientView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientView {
    pub active: bool,
    /// What the Solid and Gradient buttons set.
    pub solid: Background,
    pub gradient: Background,
    /// The stop the picker changes.
    pub stop: u64,
    /// What the rotate button sets.
    pub rotated: Option<Background>,
}

/// The tray's items, left to right.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TrayItem {
    /// Buttons of [`Catalog::shapes`].
    Shapes,
    Label { text: String },
    Hint { text: String },
    Divider,
    /// Two buttons: what the swatches change.
    Ink { ink: String, fill: String, editing_fill: bool },
    /// The palette and the custom color, with a tick on the `current` one. `clear` is the tip of the
    /// clear button, if it shows.
    Swatches { current: Option<u32>, dark_tick: bool, custom: bool, clear: Option<String> },
    Slider { slider: Slider, label: String, position: f32, value: String },
    Redact { style: RedactStyle, outside: bool },
    /// Forward, backward, duplicate and delete buttons.
    Arrange,
    Aspects { index: u64 },
    CropSize { text: String },
    CropDone,
    FrameOn { on: bool },
    Backgrounds { background: Background },
    Shadow { on: bool },
    Color { color: u32, hex: String, rgb: String },
    CopyHex { color: u32 },
}

/// What to compose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub document: Document,
    pub orient: Orient,
    pub layout: Layout,
    pub framed: bool,
    /// Whether the result is the source image unchanged.
    pub source_only: bool,
}

impl From<Scene> for Job {
    fn from(scene: Scene) -> Self {
        Self { document: scene.document, layout: scene.layout, framed: scene.framed }
    }
}

/// Pixels of an image layer, as the renderer keeps them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layer {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolInfo {
    pub tool: Tool,
    pub icon: String,
    pub label: String,
    /// The number key, if it has one, and the letter key.
    pub number: String,
    pub letter: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShapeInfo {
    pub shape: ShapeTool,
    pub icon: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactInfo {
    pub style: RedactStyle,
    pub icon: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatInfo {
    pub format: Format,
    pub label: String,
    pub extension: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyHelp {
    pub label: String,
    pub keys: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyGroup {
    pub title: String,
    pub rows: Vec<KeyHelp>,
}

/// The editor's fixed tables, in the order the window shows them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    pub tools: Vec<ToolInfo>,
    pub shapes: Vec<ShapeInfo>,
    pub redact_styles: Vec<RedactInfo>,
    pub formats: Vec<FormatInfo>,
    pub aspects: Vec<String>,
    pub colors: Vec<u32>,
    /// The keyboard shortcuts sheet, with Windows key names.
    pub shortcuts: Vec<KeyGroup>,
}

impl Catalog {
    pub fn new() -> Result<Self, Trap> {
        let ((), out) = collected(|sink, context| unsafe { enq_edit_catalog(sink, context) })?;
        Ok(parse(&out))
    }
}

/// What the editor asks while it handles a command.
pub trait Host {
    /// The size of `text` as the renderer lays it out.
    fn text_size(&mut self, text: &str, font_size: f32) -> Size;
    /// The UTF-8 offset closest to `at`, relative to the text's top-left corner.
    fn text_index_at(&mut self, text: &str, at: Pt, font_size: f32) -> usize;
    /// The color (see [`pixel`]) of the composed image on screen.
    fn pixel(&mut self, x: u32, y: u32) -> Option<u32>;
}

/// An editor window's state. Every `now` is a time since any fixed moment.
pub struct Editor(u64, OneAtATime);

fn parse<T: DeserializeOwned>(json: &[u8]) -> T {
    serde_json::from_slice(json).expect("the core emits valid JSON")
}

fn ms(now: Duration) -> u64 {
    u64::try_from(now.as_millis()).unwrap_or(u64::MAX)
}

impl Editor {
    /// An editor for a `width` x `height` image, or `None` for an impossible size. `prefs` is the
    /// line that an earlier editor stored, or empty.
    pub fn new(width: u32, height: u32, prefs: &str, settings: &Settings, now: Duration) -> Result<Option<Self>, Trap> {
        let settings = serde_json::to_vec(settings).expect("settings are JSON");
        let handle = call(|| unsafe {
            enq_edit_new(width, height, prefs.as_ptr(), prefs.len(), settings.as_ptr(), settings.len(), ms(now))
        })?;
        if handle == 0 {
            return Ok(None);
        }
        let mut editor = Self(handle, OneAtATime::default());
        if !cfg!(windows) {
            // Until the header is painted: without Windows's window buttons it sits further right.
            editor.send(now, &Command::OcrButton { inset: 380. })?;
        }
        Ok(Some(editor))
    }

    /// Runs a command. `None` when it holds a number that isn't finite; then nothing changed.
    pub fn update(&mut self, now: Duration, command: &Command, host: &mut impl Host) -> Result<Option<View>, Trap> {
        let view = self.send(now, command)?;
        view.map(|view| self.answered(now, view, host)).transpose()
    }

    /// The view as of the last command, with its effects.
    pub fn view(&self) -> Result<View, Trap> {
        let (_, out) = collected(|sink, context| unsafe { enq_edit_view(self.0, sink, context) })?;
        Ok(parse(&out))
    }

    /// Adds a picture on top where it was `dropped`, else in the middle of the view. `None` when
    /// `pixels` isn't straight RGBA of that size.
    pub fn add_layer(
        &mut self, now: Duration, width: u32, height: u32, pixels: &[u8], dropped: Option<Pt>, host: &mut impl Host,
    ) -> Result<Option<View>, Trap> {
        let at = dropped.unwrap_or_default();
        let (ok, out) = collected(|sink, context| unsafe {
            enq_edit_add_layer(
                self.0, ms(now), width, height, pixels.as_ptr(), pixels.len(), dropped.is_some(), at.x, at.y, sink, context,
            )
        })?;
        if !ok {
            return Ok(None);
        }
        self.answered(now, parse(&out), host).map(Some)
    }

    fn send(&mut self, now: Duration, command: &Command) -> Result<Option<View>, Trap> {
        let json = serde_json::to_vec(command).expect("commands are JSON");
        let (ok, out) = collected(|sink, context| unsafe {
            enq_edit_update(self.0, ms(now), json.as_ptr(), json.len(), sink, context)
        })?;
        Ok(ok.then(|| parse(&out)))
    }

    /// Answers the view's questions. An answer can lead to another question, but not to many.
    fn answered(&mut self, now: Duration, mut view: View, host: &mut impl Host) -> Result<View, Trap> {
        for _ in 0..4 {
            if view.asks == Asks::default() {
                break;
            }
            let asks = std::mem::take(&mut view.asks);
            let sizes = asks.texts.into_iter().map(|TextRun { text, font_size }| {
                let size = host.text_size(&text, font_size);
                let size = if size.w.is_finite() && size.h.is_finite() { size } else { Size::default() };
                TextSize { text, font_size, size }
            });
            let answer = Command::Answer {
                sizes: sizes.collect(),
                caret: asks.caret.map(|ask| host.text_index_at(&ask.text, ask.at, ask.font_size) as u64),
                color: asks.pixel.and_then(|ask| host.pixel(ask.x, ask.y)),
            };
            let Some(next) = self.send(now, &answer)? else { break };
            view = next;
        }
        Ok(view)
    }

    /// What the window shows: the whole canvas while cropping.
    pub fn scene(&self) -> Result<Scene, Trap> {
        self.composed(false)
    }

    /// What Copy, Save and text recognition use.
    pub fn output(&self) -> Result<Scene, Trap> {
        self.composed(true)
    }

    fn composed(&self, output: bool) -> Result<Scene, Trap> {
        let (_, out) = collected(|sink, context| unsafe { enq_edit_scene(self.0, output, sink, context) })?;
        Ok(parse(&out))
    }

    /// The pixels of an image shape's layer, turned back to source orientation. An id's pixels
    /// never change, but it can go away with its undo steps.
    pub fn layer(&self, id: u64) -> Result<Option<Layer>, Trap> {
        let (size, pixels) = collected(|sink, context| unsafe { enq_edit_layer(self.0, id, sink, context) })?;
        Ok((size != 0).then_some(Layer { width: (size >> 32) as u32, height: size as u32, pixels }))
    }

    /// Places the caret and the composition's underlines. `marked` and `clause` are the boxes of
    /// [`TextView::marked`] and [`TextView::clause`] in the measured text, and `caret` the top of
    /// the line at the end of [`TextView::selected`]. `None` unless a text is being typed.
    pub fn text_marks(&self, marked: &[Rect], clause: &[Rect], caret: Pt) -> Result<Option<TextMarks>, Trap> {
        #[derive(Serialize)]
        struct Boxes<'a> {
            marked: &'a [Rect],
            clause: &'a [Rect],
            caret: Pt,
        }
        let json = serde_json::to_vec(&Boxes { marked, clause, caret }).expect("boxes are JSON");
        let (ok, out) = collected(|sink, context| unsafe {
            enq_edit_text_marks(self.0, json.as_ptr(), json.len(), sink, context)
        })?;
        Ok(ok.then(|| parse(&out)))
    }
}

impl Drop for Editor {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_edit_free(self.0) });
    }
}

/// Logical window size that shows an image at 100% with the editor around it, before clamping to
/// the work area.
pub fn preferred_size(width: u32, height: u32, scale: f32) -> Result<Size, Trap> {
    let ((), out) = collected(|sink, context| unsafe { enq_edit_preferred_size(width, height, scale, sink, context) })?;
    Ok(parse(&out))
}

/// The color at (`x`, `y`) of a straight RGBA image as `0xRRGGBB`, with translucent pixels blended
/// over the stage. `None` outside the image.
pub fn pixel(pixels: &[u8], width: u32, height: u32, x: i64, y: i64) -> Result<Option<u32>, Trap> {
    let color = call(|| unsafe { enq_edit_pixel(pixels.as_ptr(), pixels.len(), width, height, x, y) })?;
    Ok(u32::try_from(color).ok())
}

/// The colors around (`x`, `y`) for the color picker's magnifier, row by row.
pub fn loupe(pixels: &[u8], width: u32, height: u32, x: u32, y: u32) -> Result<Option<[u32; LOUPE_SPAN * LOUPE_SPAN]>, Trap> {
    let mut out = [0; LOUPE_SPAN * LOUPE_SPAN];
    let ok = call(|| unsafe {
        enq_edit_loupe(pixels.as_ptr(), pixels.len(), width, height, x, y, out.as_mut_ptr(), out.len())
    })?;
    Ok(ok.then_some(out))
}

/// The UTF-8 offset of a UTF-16 one. Inside a surrogate pair is the pair's start.
pub fn offset_from_utf16(text: &str, offset: usize) -> Result<usize, Trap> {
    call(|| unsafe { enq_edit_text_offset(text.as_ptr(), text.len(), offset as u64, true) }).map(|at| at as usize)
}

/// The UTF-16 offset of a UTF-8 one.
pub fn offset_to_utf16(text: &str, offset: usize) -> Result<usize, Trap> {
    call(|| unsafe { enq_edit_text_offset(text.as_ptr(), text.len(), offset as u64, false) }).map(|at| at as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Rgb, pt};

    const NOW: Duration = Duration::from_secs(1);

    /// Fixed-width text, and pixels colored by their position.
    struct Fake;

    impl Host for Fake {
        fn text_size(&mut self, text: &str, font_size: f32) -> Size {
            Size { w: text.chars().count() as f32 * font_size / 2., h: font_size * 1.25 }
        }

        fn text_index_at(&mut self, text: &str, at: Pt, font_size: f32) -> usize {
            let n = (at.x / (font_size / 2.)).round().max(0.) as usize;
            text.char_indices().nth(n).map_or(text.len(), |(i, _)| i)
        }

        fn pixel(&mut self, x: u32, y: u32) -> Option<u32> {
            Some(x << 16 | y)
        }
    }

    fn settings() -> Settings {
        Settings { ask_save: false, confirm_discard: true, quality: 90, ocr_engine: None, paddle: Some(false), exports: 0, star_answered: false }
    }

    /// A 400 x 300 image at 100% with its corner at (300, 318).
    fn editor() -> Editor {
        let mut e = Editor::new(400, 300, "", &settings(), NOW).unwrap().unwrap();
        run(&mut e, Command::Viewport { width: 1000., height: 800., scale: 1. });
        e
    }

    fn run(e: &mut Editor, command: Command) -> View {
        let view = e.update(NOW, &command, &mut Fake).unwrap().expect("the core takes the command");
        assert_eq!(view.asks, Asks::default());
        view
    }

    fn act(e: &mut Editor, action: Action) -> View {
        run(e, Command::Act { action })
    }

    fn key(e: &mut Editor, key: &str) -> View {
        run(e, Command::Key { key: key.into(), ctrl: false, shift: false, alt: false, text: None })
    }

    fn on(x: f32, y: f32) -> Pt {
        pt(300. + x, 318. + y)
    }

    fn draw(e: &mut Editor, from: Pt, to: Pt) -> View {
        run(e, Command::Press { at: from, clicks: 1 });
        run(e, Command::Move { at: to, held: Held::Left, shift: false });
        run(e, Command::Release { at: to })
    }

    #[test]
    fn edit_draws_undoes_and_saves_through_the_bindings() {
        let mut e = editor();
        let view = draw(&mut e, on(10., 20.), on(90., 70.));
        assert_eq!((view.selected, view.can_undo, view.unsaved), (Some(0), true, true));
        assert_eq!(view.overlay.handles, [on(10., 20.), on(90., 70.)]);
        let scene = e.scene().unwrap();
        assert_eq!(scene.document.shapes[0].kind, Kind::Arrow { a: pt(10., 20.), b: pt(90., 70.) });
        assert_eq!(scene.document.shapes[0].color, Rgb { r: 0xff, g: 0x3b, b: 0x30 });
        let view = act(&mut e, Action::Save);
        assert!(view.effects.contains(&Effect::SaveImage { snapshot: 1, format: Format::Png, ask: false }));
        let view = run(&mut e, Command::ImageSaved { snapshot: 1, ask: false, ok: true });
        assert_eq!((view.unsaved, view.wake), (false, Some(1600)));
        assert_eq!(view.notice, Some(NoticeView { label: "Saved".into(), tick: true }));
        let view = act(&mut e, Action::Undo);
        assert!(view.unsaved && view.can_redo && e.output().unwrap().source_only);
    }

    #[test]
    fn edit_asks_the_host_for_text_and_pixels() {
        let mut e = editor();
        key(&mut e, "x");
        run(&mut e, Command::Press { at: on(100., 100.), clicks: 1 });
        run(&mut e, Command::Release { at: on(100., 100.) });
        let view = run(&mut e, Command::InsertText { text: "日本語".into(), range: None });
        // The host says the text is 30 wide and 25 high.
        let outline = view.overlay.outline.unwrap();
        assert!(outline.w > 30. && outline.h > 25.);
        run(&mut e, Command::Press { at: on(111., 100.), clicks: 1 });
        let text = run(&mut e, Command::Release { at: on(111., 100.) }).text.unwrap();
        assert_eq!((text.selected, text.selected_utf16), (Span { start: 3, end: 3 }, Span { start: 1, end: 1 }));
        let marks = e.text_marks(&[], &[], pt(10., 0.)).unwrap().unwrap();
        assert_eq!(marks.caret, Rect { x: 411., y: text.origin.y, w: 2., h: 25. });

        key(&mut e, "escape");
        key(&mut e, "i");
        let view = run(&mut e, Command::Move { at: on(5., 7.), held: Held::None, shift: false });
        assert_eq!((view.cursor, view.loupe.unwrap().sample.color), (Cursor::None, 0x050007));
        assert_eq!(e.text_marks(&[], &[], pt(0., 0.)).unwrap(), None);
    }

    #[test]
    fn edit_layers_keep_their_pixels() {
        let mut e = editor();
        act(&mut e, Action::Rotate);
        let pixels = [255, 0, 0, 255, 0, 0, 255, 255];
        let view = e.add_layer(NOW, 2, 1, &pixels, None, &mut Fake).unwrap().unwrap();
        assert_eq!((view.tool, view.selected), (Tool::Select, Some(0)));
        let Kind::Image { layer, .. } = e.scene().unwrap().document.shapes[0].kind else { panic!("not an image") };
        let stored = e.layer(layer).unwrap().unwrap();
        assert_eq!(stored, Layer { width: 1, height: 2, pixels: vec![0, 0, 255, 255, 255, 0, 0, 255] });
        assert_eq!(e.layer(layer + 1).unwrap(), None);
        assert!(e.add_layer(NOW, 2, 2, &pixels, None, &mut Fake).unwrap().is_none());
        assert!(e.add_layer(NOW, 0, 0, &[], Some(pt(f32::NAN, 0.)), &mut Fake).unwrap().is_none());
        assert!(e.add_layer(NOW, 2, 1, &pixels, Some(pt(f32::NAN, f32::INFINITY)), &mut Fake).unwrap().is_some());
    }

    #[test]
    fn edit_every_command_and_action_reaches_the_core() {
        use Action as A;
        let actions = [
            A::Tool { tool: Tool::Frame }, A::Shape { shape: ShapeTool::Circle }, A::Paste, A::CopyText,
            A::ReadText { engine: OcrEngine::Paddle }, A::Undo, A::Redo, A::Copy, A::Save, A::SaveAs, A::FormatMenu,
            A::SetFormat { format: Format::Jpeg }, A::Quality { step: i64::MIN }, A::Shortcuts, A::Repository, A::StarGitHub,
            A::StarDismiss, A::Zoom { direction: i64::MAX }, A::Fit, A::Actual, A::Rotate, A::Flip, A::Reset,
            A::Color { color: u32::MAX }, A::EditFill { on: true }, A::ClearFill, A::Picker, A::CopyColor { color: 1 },
            A::SampleColor, A::Style { style: RedactStyle::Blur }, A::Outside { on: true }, A::GradientStop { stop: u64::MAX },
            A::Aspect { index: u64::MAX }, A::CropDone,
            A::Background { background: Background::Solid { color: Rgb { r: 1, g: 2, b: 3 } } },
            A::Background { background: Background::Gradient { from: 1, to: 2, angle: u16::MAX } }, A::FrameOn, A::Shadow, A::Forward,
            A::Backward, A::Duplicate, A::Delete, A::Adjust { slider: Slider::Radius, delta: i64::MIN },
        ];
        let full = Rect { x: 0., y: 0., w: f32::MAX, h: f32::MAX };
        let span = Some(Span { start: u64::MAX, end: 0 });
        let commands = [
            Command::Tick, Command::Viewport { width: f32::MAX, height: -1., scale: f32::MIN_POSITIVE },
            Command::Settings { settings: Settings { exports: u32::MAX, ocr_engine: Some(OcrEngine::System), ..settings() } },
            Command::Press { at: pt(f32::MAX, f32::MAX), clicks: u32::MAX }, Command::Move { at: pt(f32::MIN, 1.), held: Held::Left, shift: true },
            Command::Release { at: pt(0., f32::MIN) }, Command::Slide { slider: Slider::Hue, at: pt(1., 1.), bounds: full },
            Command::SliderBounds { slider: Slider::Shade, bounds: Rect::default() }, Command::Wheel { dx: 1., dy: f32::MAX, ctrl: true },
            Command::InsertText { text: "\0é".into(), range: span }, Command::MarkText { text: "a".into(), range: span, selected: span },
            Command::UnmarkText, Command::PastedText { text: "a\r\n".into() }, Command::PastedHex { text: "#".into() }, Command::PressHex,
            Command::BlurHex, Command::Discard { choice: DiscardChoice::Cancel }, Command::DismissOcr, Command::OcrButton { inset: f32::MAX },
            Command::ImageCopied { request: u64::MAX, ok: true }, Command::ImageSaved { snapshot: 9, ask: true, ok: true },
            Command::TextRead { request: 0, engine: OcrEngine::Paddle, text: None, error: Some("x".into()) },
            Command::Confirm { label: String::new() }, Command::Close,
        ];
        let mut e = editor();
        for action in actions {
            draw(&mut e, on(10., 10.), on(50., 40.));
            act(&mut e, action);
        }
        for command in commands {
            run(&mut e, command);
            draw(&mut e, on(10., 10.), on(50., 40.));
        }
        assert_eq!(e.view().unwrap().asks, Asks::default());
    }

    #[test]
    fn edit_bad_input_is_refused_without_a_trap() {
        assert!(Editor::new(0, 10, "", &settings(), NOW).unwrap().is_none());
        assert!(Editor::new(10, u32::MAX, "", &settings(), NOW).unwrap().is_none());
        let mut e = editor();
        let before = e.view().unwrap();
        assert!(e.update(NOW, &Command::Press { at: pt(f32::NAN, 0.), clicks: 1 }, &mut Fake).unwrap().is_none());
        for json in [&b""[..], b"{", b"\"Nope\"", b"\xff", &[b'['; 100_000]] {
            let sent = collected(|sink, context| unsafe { enq_edit_update(e.0, 0, json.as_ptr(), json.len(), sink, context) });
            assert_eq!(sent.unwrap(), (false, vec![]));
            assert_eq!(call(|| unsafe { enq_edit_new(1, 1, json.as_ptr(), json.len(), json.as_ptr(), json.len(), 0) }).unwrap(), 0);
        }
        assert_eq!(e.view().unwrap(), before);
        assert!(!call(|| unsafe { enq_edit_free(12345) }).unwrap());
    }

    struct Bitmap {
        width: usize,
        pixels: Vec<[u8; 4]>,
    }

    impl Bitmap {
        fn at(&self, x: usize, y: usize) -> [u8; 4] {
            self.pixels[y * self.width + x]
        }

        fn size(&self) -> (usize, usize) {
            (self.width, self.pixels.len() / self.width)
        }

        fn flipped(&self) -> Vec<[u8; 4]> {
            self.pixels.chunks(self.width).flat_map(|row| row.iter().rev().copied()).collect()
        }

        fn rotated(&self) -> Vec<[u8; 4]> {
            let (w, h) = self.size();
            (0..w).flat_map(|y| (0..h).map(move |x| self.at(y, h - 1 - x))).collect()
        }
    }

    /// An editor with the renderer that shows it. Every source pixel has its own color.
    struct Stage {
        editor: Editor,
        renderer: crate::render::Renderer,
        source: Vec<u8>,
        size: (u32, u32),
    }

    impl Stage {
        fn new(width: u32, height: u32) -> Self {
            let source = (0..height).flat_map(|y| (0..width).flat_map(move |x| [x as u8, y as u8, 90, 255])).collect();
            let mut editor = Editor::new(width, height, "", &settings(), NOW).unwrap().unwrap();
            // Room for the image at 100%.
            run(&mut editor, Command::Viewport { width: 3000., height: 3000., scale: 1. });
            let renderer = crate::render::Renderer::new(FONT).unwrap().unwrap();
            Self { editor, renderer, source, size: (width, height) }
        }

        fn paint(&mut self, job: &Job, preview: bool) -> Bitmap {
            for shape in &job.document.shapes {
                if let Kind::Image { layer, .. } = shape.kind {
                    let Layer { width, height, pixels } = self.editor.layer(layer).unwrap().unwrap();
                    self.renderer.add_layer(layer, width, height, &pixels).unwrap();
                }
            }
            let (w, h) = self.size;
            let paint = if preview { self.renderer.preview(&self.source, w, h, job) } else { self.renderer.compose(&self.source, w, h, job) };
            let image = paint.unwrap().unwrap();
            Bitmap { width: image.width as usize, pixels: image.pixels.as_chunks::<4>().0.to_vec() }
        }

        fn output(&mut self) -> Bitmap {
            let job = self.editor.output().unwrap().into();
            self.paint(&job, false)
        }

        /// The window position of a point of the composed image.
        fn at(&self, x: f32, y: f32) -> Pt {
            let view = self.editor.view().unwrap();
            pt(view.image.x + x * view.scale, view.image.y + y * view.scale)
        }

        fn drag(&mut self, from: (f32, f32), to: (f32, f32)) {
            let (from, to) = (self.at(from.0, from.1), self.at(to.0, to.1));
            draw(&mut self.editor, from, to);
        }

        fn paste(&mut self, width: u32, height: u32, color: [u8; 4], x: f32, y: f32) {
            let at = self.at(x, y);
            let pixels = color.repeat((width * height) as usize);
            self.editor.add_layer(NOW, width, height, &pixels, Some(at), &mut Fake).unwrap().unwrap();
        }
    }

    const FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");
    const RED: [u8; 4] = [255, 0, 0, 255];

    #[test]
    fn edit_layers_grow_the_canvas_and_paint_where_they_were_dropped() {
        let mut stage = Stage::new(20, 10);
        let source = stage.output();
        stage.paste(30, 4, RED, 10., 5.);
        let pasted = stage.output();
        assert_eq!(pasted.size(), (30, 10));
        assert_eq!((pasted.at(0, 0), pasted.at(29, 4)), ([0; 4], RED));
        stage.drag((10., 5.), (3., -1.));
        let moved = stage.output();
        assert_eq!(moved.size(), (37, 13));
        assert_eq!((moved.at(0, 0), moved.at(36, 12)), (RED, [0; 4]));
        act(&mut stage.editor, Action::Undo);
        assert_eq!(stage.output().pixels, pasted.pixels);
        act(&mut stage.editor, Action::Undo);
        assert_eq!(stage.output().pixels, source.pixels);
    }

    #[test]
    fn edit_growing_a_layer_never_uncovers_the_cropped_source() {
        let mut stage = Stage::new(40, 30);
        key(&mut stage.editor, "c");
        stage.drag((40., 30.), (30., 20.));
        stage.drag((0., 0.), (10., 10.));
        act(&mut stage.editor, Action::CropDone);
        assert_eq!(stage.output().size(), (20, 10));
        stage.paste(6, 6, RED, 20., 10.);
        let out = stage.output();
        assert_eq!(out.size(), (23, 13));
        assert_eq!((out.at(22, 0), out.at(22, 12), out.at(0, 0)), ([0; 4], RED, [10, 10, 90, 255]));
        act(&mut stage.editor, Action::Rotate);
        assert_eq!(stage.output().pixels, out.rotated());
    }

    #[test]
    fn edit_half_pixel_layer_moves_survive_flips_and_turns() {
        let mut stage = Stage::new(200, 120);
        stage.paste(24, 20, [250, 0, 250, 255], 70., 60.);
        stage.drag((70., 60.), (70.5, 60.5));
        let before = stage.output();
        act(&mut stage.editor, Action::Flip);
        let flipped = stage.output();
        assert_eq!(flipped.pixels, before.flipped());
        act(&mut stage.editor, Action::Rotate);
        assert_eq!(stage.output().pixels, flipped.rotated());
    }

    #[test]
    fn edit_frame_previews_keep_the_content_and_the_size() {
        let mut stage = Stage::new(100, 60);
        let source = stage.output();
        let view = act(&mut stage.editor, Action::Tool { tool: Tool::Frame });
        let bounds = Rect { x: 0., y: 0., w: 64., h: 10. };
        let slide = Command::Slide { slider: Slider::Padding, at: pt(20., 5.), bounds };
        let sliding = run(&mut stage.editor, slide);
        assert_eq!((sliding.preview, sliding.frame.padding), (PreviewMode::Frame, 20.));
        assert!(sliding.revision > view.revision);
        let mut job: Job = stage.editor.scene().unwrap().into();
        // A small capture's preview is the output itself, and its content the source.
        assert_eq!(stage.paint(&job, true).pixels, stage.output().pixels);
        assert_eq!(stage.output().size(), (sliding.width as usize, sliding.height as usize));
        job.framed = false;
        job.layout.padding = 0.;
        assert_eq!(stage.paint(&job, true).pixels, source.pixels);
    }

    #[test]
    fn edit_painted_arrow_pixels_hit_the_arrow() {
        for turned in [false, true] {
            let mut stage = Stage::new(200, 200);
            if turned {
                act(&mut stage.editor, Action::Rotate);
                act(&mut stage.editor, Action::Flip);
            }
            act(&mut stage.editor, Action::Color { color: 0xff00ff });
            stage.drag((20., 20.), (150., 100.));
            let scene = stage.editor.output().unwrap();
            let out = stage.output();
            let mut solid = 0;
            for (i, _) in out.pixels.iter().enumerate().filter(|(_, p)| **p == [255, 0, 255, 255]) {
                let p = pt((i % 200) as f32 + 0.5, (i / 200) as f32 + 0.5);
                let p = scene.orient.inv(p).unwrap().unwrap();
                assert_eq!(scene.document.shapes[0].hit(p, 0., Size::default()).unwrap(), Some(true), "{p:?}");
                solid += 1;
            }
            assert!(solid > 300);
        }
    }

    #[test]
    fn edit_works_on_another_thread() {
        let mut e = editor();
        std::thread::spawn(move || {
            draw(&mut e, on(10., 20.), on(90., 70.));
            assert_eq!(e.scene().unwrap().document.shapes.len(), 1);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn edit_reads_colors_and_offsets() {
        let pixels = [0xe0, 0x7a, 0x95, 0xff, 0, 0xff, 0, 0];
        assert_eq!(pixel(&pixels, 2, 1, 0, 0).unwrap(), Some(0xe07a95));
        assert_eq!(pixel(&pixels, 2, 1, 1, 0).unwrap(), Some(0x171719));
        assert_eq!(pixel(&pixels, 2, 1, i64::MAX, i64::MIN).unwrap(), None);
        let cells = loupe(&pixels, 2, 1, 0, 0).unwrap().unwrap();
        assert_eq!((cells[60], cells[0]), (0xe07a95, 0x171719));
        assert_eq!(loupe(&pixels, 3, 1, 0, 0).unwrap(), None);
        assert_eq!(offset_from_utf16("a日😀b", 3).unwrap(), 4);
        assert_eq!(offset_to_utf16("a日😀b", 8).unwrap(), 4);
        assert_eq!(preferred_size(1200, 600, 1.).unwrap(), Size { w: 1424., h: 880. });
    }

    #[test]
    fn edit_catalog_matches_the_types() {
        let catalog = Catalog::new().unwrap();
        assert_eq!(catalog.tools[0].tool, Tool::Select);
        assert_eq!((catalog.tools.len(), catalog.shapes.len(), catalog.redact_styles.len()), (12, 3, 3));
        assert_eq!(catalog.aspects, ["Free", "1:1", "4:3", "16:9", "9:16"]);
        // The gradient button starts from the renderer's own preset colors.
        let mut e = editor();
        for (i, preset) in crate::render::presets().unwrap().iter().enumerate() {
            act(&mut e, Action::Tool { tool: Tool::Frame });
            act(&mut e, Action::Background { background: Background::Preset { index: i as u64 } });
            let gradient = act(&mut e, Action::Picker).picker.unwrap().gradient.unwrap();
            let expected = Background::Gradient { from: preset.blobs[0].color, to: preset.blobs[1].color, angle: 135 };
            assert_eq!(gradient.gradient, expected);
        }
    }
}
