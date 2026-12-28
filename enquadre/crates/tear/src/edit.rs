//! A person edits a small picture: random gestures, keys and buttons against the real editor and
//! renderer.
//!
//! The model is an undo history made only of what came out of the editor. It knows which commands
//! may change the document, how many undo steps they make and what the simple ones do. Everything
//! else is an invariant of the state after each command.

use enquadre_core::{
    Trap,
    edit::{Action, Command, DiscardChoice, Editor, Effect, Format, Held, Host as Desk, OcrEngine, PreviewMode, Scene, Settings, ShapeTool, Slider, Span, Tool, View},
    model::{Background, Document, Kind, Pt, Rect, RedactStyle, Rgb, Shape, Size, pt},
    render::{Image, Renderer},
};
use serde::{Deserialize, Serialize};
use std::{hash::{DefaultHasher, Hash, Hasher}, time::Duration};
use tear_host::{Choice, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World, expect_eq, g};

const FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");
const SIZES: [(u32, u32); 5] = [(48, 36), (30, 50), (64, 64), (1, 1), (7, 90)];

/// What the person does next. Points are in pixels of the image on the stage.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Step {
    /// Picks a tool afresh and drags once across the image.
    Draw { tool: Tool, shape: ShapeTool, from: (i32, i32), to: (i32, i32), shift: bool },
    /// Clicks shape `of` (modulo their number) with Select, holding the pointer still.
    Pick { of: usize },
    /// Presses and releases without moving, near a handle if there is one.
    Still { near: usize, off: (i32, i32) },
    /// Drags the selection, or one of its handles.
    Carry { by: (i32, i32) },
    Stretch { handle: usize, to: (i32, i32) },
    /// Drags a corner of the crop.
    Crop { corner: usize, to: (i32, i32) },
    /// Clicks with the Text tool.
    Write { at: (i32, i32), text: String },
    Layer { width: u32, height: u32, color: u8, dropped: Option<(i32, i32)> },
    /// Undoes everything, then redoes everything.
    Rewind,
    /// Single events, in any order.
    Press { at: (i32, i32), clicks: u32 },
    Move { at: (i32, i32), held: Held, shift: bool },
    Release { at: (i32, i32) },
    Slide { slider: Slider, to: u32 },
    Send { command: Command },
}

/// The state after one command.
#[derive(Clone, Debug, Serialize)]
struct Report {
    view: View,
    shown: Scene,
    output: Scene,
    /// Hashes of the composed output, of it turned and mirrored, and of the image on the stage.
    image: u64,
    turned: u64,
    mirrored: u64,
    stage: u64,
}

struct App {
    editor: Editor,
    fonts: Fonts,
    source: Vec<u8>,
    size: (u32, u32),
    now: Duration,
    /// What the last step sent, each with the state after it.
    trail: Vec<(Option<Command>, Report)>,
    /// The state after the last step.
    last: Report,
    /// Mistakes in the state that need the app to see.
    fault: Option<Failure>,
    /// The planted bug: every undo goes back twice.
    forgets: bool,
}

struct Fonts {
    renderer: Renderer,
    screen: Option<Image>,
}

impl Desk for Fonts {
    fn text_size(&mut self, text: &str, font_size: f32) -> Size {
        self.renderer.text_size(text, font_size).unwrap().unwrap_or_default()
    }

    fn text_index_at(&mut self, text: &str, at: Pt, font_size: f32) -> usize {
        self.renderer.text_index_at(text, at, font_size).unwrap().unwrap_or(0)
    }

    fn pixel(&mut self, x: u32, y: u32) -> Option<u32> {
        let image = self.screen.as_ref()?;
        enquadre_core::edit::pixel(&image.pixels, image.width, image.height, x.into(), y.into()).unwrap()
    }
}

fn trapped(trap: Trap) -> Failure {
    Failure::assert("trap", trap.to_string())
}

fn hash(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn turned(image: &Image) -> Image {
    let (w, h) = (image.width as usize, image.height as usize);
    let pixels = (0..w).flat_map(|y| (0..h).flat_map(move |x| image.pixels[((h - 1 - x) * w + y) * 4..][..4].iter().copied()));
    Image { width: image.height, height: image.width, pixels: pixels.collect() }
}

fn mirrored(image: &Image) -> Image {
    let row = image.width as usize * 4;
    let pixels = image.pixels.chunks(row).flat_map(|line| line.chunks(4).rev().flatten().copied());
    Image { pixels: pixels.collect(), ..*image }
}

fn hashed(image: &Image) -> u64 {
    hash(&(image.width, image.height, &image.pixels))
}

impl App {
    fn new(size: (u32, u32), forgets: bool) -> Result<Self, Failure> {
        let settings = Settings {
            ask_save: false, confirm_discard: true, quality: 90, ocr_engine: None, paddle: Some(false), exports: 4, star_answered: false,
        };
        let (w, h) = size;
        let source = (0..h).flat_map(|y| (0..w).flat_map(move |x| [(x * 5) as u8, (y * 5) as u8, 90, 255])).collect();
        let mut editor = Editor::new(w, h, "", &settings, Duration::ZERO).map_err(trapped)?.expect("a possible size");
        let mut fonts = Fonts { renderer: Renderer::new(FONT).map_err(trapped)?.expect("the bundled font"), screen: None };
        let command = Command::Viewport { width: 1000., height: 800., scale: 1. };
        let view = editor.update(Duration::ZERO, &command, &mut fonts).map_err(trapped)?.expect("a finite command");
        let scene = editor.scene().map_err(trapped)?;
        let blank = Report {
            view, shown: scene.clone(), output: scene, image: 0, turned: 0, mirrored: 0, stage: 0,
        };
        let mut app = Self { editor, fonts, source, size, now: Duration::ZERO, trail: vec![], last: blank, fault: None, forgets };
        app.last = app.report(app.last.view.clone())?;
        Ok(app)
    }

    fn compose(&mut self, scene: &Scene) -> Result<Image, Failure> {
        for shape in &scene.document.shapes {
            if let Kind::Image { layer, .. } = shape.kind {
                let stored = self.editor.layer(layer).map_err(trapped)?;
                let stored = stored.ok_or_else(|| Failure::assert("layer-lost", format!("layer {layer} is shown but gone")))?;
                if !self.fonts.renderer.has_layer(layer).map_err(trapped)? {
                    self.fonts.renderer.add_layer(layer, stored.width, stored.height, &stored.pixels).map_err(trapped)?;
                }
            }
        }
        let image = self.fonts.renderer.compose(&self.source, self.size.0, self.size.1, &scene.clone().into()).map_err(trapped)?;
        image.ok_or_else(|| Failure::assert("refused", "the renderer refused the editor's scene"))
    }

    fn report(&mut self, view: View) -> Result<Report, Failure> {
        let shown = self.editor.scene().map_err(trapped)?;
        let output = self.editor.output().map_err(trapped)?;
        let stage = self.compose(&shown)?;
        let image = if shown == output { stage.clone() } else { self.compose(&output)? };
        expect_eq!("view-size", (view.width, view.height), (stage.width, stage.height));
        if output.source_only && image.pixels != self.source {
            return Err(Failure::assert("source-only", "the output isn't the source"));
        }
        let report = Report {
            image: hashed(&image), turned: hashed(&turned(&image)), mirrored: hashed(&mirrored(&image)), stage: hashed(&stage),
            view, shown, output,
        };
        self.fonts.screen = Some(stage);
        Ok(report)
    }

    fn send(&mut self, command: Command) -> Result<View, Failure> {
        self.now += Duration::from_millis(400);
        if self.forgets && matches!(command, Command::Act { action: Action::Undo }) {
            self.editor.update(self.now, &command, &mut self.fonts).map_err(trapped)?;
        }
        let view = self.editor.update(self.now, &command, &mut self.fonts).map_err(trapped)?;
        let Some(view) = view else { return Err(Failure::assert("refused-command", format!("{command:?}"))) };
        // Reading the state again must not change it.
        expect_eq!("stable-view", self.editor.view().map_err(trapped)?, view);
        self.last = self.report(view.clone())?;
        self.trail.push((Some(command), self.last.clone()));
        Ok(view)
    }

    fn act(&mut self, action: Action) -> Result<View, Failure> {
        self.send(Command::Act { action })
    }

    /// The window position of a pixel corner of the image on the stage.
    fn on(&self, at: (i32, i32)) -> Pt {
        let view = &self.last.view;
        let k = pixel(view);
        pt(view.image.x + at.0 as f32 * k.w, view.image.y + at.1 as f32 * k.h)
    }

    /// Closes whatever covers the stage.
    fn uncover(&mut self) -> Result<(), Failure> {
        if self.last.view.shortcuts {
            self.act(Action::Shortcuts)?;
        }
        if self.last.view.discard.is_some() {
            self.send(Command::Discard { choice: DiscardChoice::Cancel })?;
        }
        if self.last.view.ocr.is_some() {
            self.send(Command::DismissOcr)?;
        }
        Ok(())
    }

    fn drag(&mut self, from: Pt, to: Pt, shift: bool) -> Result<(), Failure> {
        self.send(Command::Press { at: from, clicks: 1 })?;
        self.send(Command::Move { at: to, held: Held::Left, shift })?;
        self.send(Command::Release { at: to })?;
        Ok(())
    }

    fn perform(&mut self, step: Step) -> Result<(), Failure> {
        match step {
            Step::Draw { tool, shape, from, to, shift } => {
                self.uncover()?;
                self.act(Action::Tool { tool: Tool::Frame })?;
                if tool == Tool::Shapes { self.act(Action::Shape { shape })? } else { self.act(Action::Tool { tool })? };
                let (from, to) = (self.on(from), self.on(to));
                self.drag(from, to, shift)?;
            }
            Step::Pick { of } => {
                self.uncover()?;
                self.act(Action::Tool { tool: Tool::Frame })?;
                self.act(Action::Tool { tool: Tool::Select })?;
                let Some(at) = self.spot(of)? else { return Ok(()) };
                self.drag(at, at, false)?;
            }
            Step::Still { near, off } => {
                self.uncover()?;
                let handles = &self.last.view.overlay.handles;
                let at = if handles.is_empty() { self.on(off) } else { handles[near % handles.len()] };
                let at = pt(at.x + off.0 as f32, at.y + off.1 as f32);
                self.drag(at, at, false)?;
            }
            Step::Carry { by } => {
                self.uncover()?;
                let Some(of) = self.last.view.selected else { return Ok(()) };
                self.act(Action::Tool { tool: Tool::Select })?;
                let Some(at) = self.spot(of as usize)? else { return Ok(()) };
                self.drag(at, pt(at.x + by.0 as f32, at.y + by.1 as f32), false)?;
            }
            Step::Stretch { handle, to } => {
                self.uncover()?;
                let handles = &self.last.view.overlay.handles;
                if handles.is_empty() || self.last.view.tool == Tool::Crop { return Ok(()) }
                let (from, to) = (handles[handle % handles.len()], self.on(to));
                self.drag(from, to, false)?;
            }
            Step::Crop { corner, to } => {
                self.uncover()?;
                self.act(Action::Tool { tool: Tool::Crop })?;
                let (from, to) = (self.last.view.overlay.handles[corner % 4], self.on(to));
                self.drag(from, to, false)?;
            }
            Step::Write { at, text } => {
                self.uncover()?;
                self.act(Action::Tool { tool: Tool::Text })?;
                let at = self.on(at);
                self.drag(at, at, false)?;
                self.send(Command::InsertText { text, range: None })?;
            }
            Step::Layer { width, height, color, dropped } => {
                let pixels: Vec<u8> = (0..width * height).flat_map(|i| [color, i as u8, 200, 255]).collect();
                let at = dropped.map(|at| self.on(at));
                self.now += Duration::from_millis(400);
                let view = self.editor.add_layer(self.now, width, height, &pixels, at, &mut self.fonts).map_err(trapped)?;
                let Some(view) = view else { return Err(Failure::assert("layer-refused", "pixels of the right size")) };
                self.last = self.report(view)?;
                self.trail.push((None, self.last.clone()));
            }
            // The test asks for exactly the steps it knows.
            Step::Rewind => {
                while self.last.view.can_undo && self.trail.len() < 1000 {
                    self.act(Action::Undo)?;
                }
                self.act(Action::Undo)?;
                while self.last.view.can_redo && self.trail.len() < 2000 {
                    self.act(Action::Redo)?;
                }
                self.act(Action::Redo)?;
            }
            Step::Press { at, clicks } => _ = self.send(Command::Press { at: self.on(at), clicks })?,
            Step::Move { at, held, shift } => _ = self.send(Command::Move { at: self.on(at), held, shift })?,
            Step::Release { at } => _ = self.send(Command::Release { at: self.on(at) })?,
            Step::Slide { slider, to } => {
                let bounds = Rect { x: 0., y: 60., w: 100., h: 20. };
                self.send(Command::Slide { slider, at: pt(to as f32, 65.), bounds })?;
            }
            Step::Send { command } => _ = self.send(command)?,
        }
        Ok(())
    }

    /// The window position of a point on shape `of`, if there is one.
    fn spot(&self, of: usize) -> Result<Option<Pt>, Failure> {
        let scene = &self.last.shown;
        if scene.document.shapes.is_empty() {
            return Ok(None);
        }
        let shape = &scene.document.shapes[of % scene.document.shapes.len()];
        let at = scene.orient.fwd(anchor(shape)).map_err(trapped)?.expect("finite points");
        let (visible, padding) = (scene.layout.visible, scene.layout.padding);
        let view = &self.last.view;
        let at = pt(at.x - visible.x + padding, at.y - visible.y + padding);
        let k = pixel(view);
        Ok(Some(pt(view.image.x + at.x * k.w, view.image.y + at.y * k.h)))
    }
}

/// A source point that belongs to the shape. Text stays upright, so only its origin counts.
fn anchor(shape: &Shape) -> Pt {
    match &shape.kind {
        Kind::Pen { points } => points[0],
        Kind::Arrow { a, .. } | Kind::Line { a, .. } => *a,
        Kind::Text { at, .. } | Kind::Step { at, .. } => *at,
        Kind::Circle { rect, .. } | Kind::Rectangle { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, .. } | Kind::Spotlight { rect }
        | Kind::Image { rect, .. } => pt(rect.x, rect.y + rect.h / 2.),
    }
}

struct EditorHost;

impl Host for EditorHost {
    type App = App;
    type Action = Step;
    type Reply = ();
    type Snap = serde_json::Value;

    fn open(&self, ctx: &HostCtx) -> Result<App, Failure> {
        App::new(SIZES[(ctx.seed % 7) as usize % SIZES.len()], ctx.bug.is_some())
    }

    fn act(&self, app: &mut App, step: Step, _ctx: &HostCtx) -> Result<(), Failure> {
        app.trail.clear();
        if let Err(fault) = app.perform(step) {
            app.fault = Some(fault);
        }
        Ok(())
    }

    fn observe(&self, app: &App, _ctx: &HostCtx) -> Option<serde_json::Value> {
        let view = &app.last.view;
        Some(serde_json::json!({
            "tool": view.tool, "selected": view.selected, "text": view.text, "document": app.last.output.document,
            "undo": view.can_undo, "redo": view.can_redo, "size": view.size_label, "zoom": view.zoom_label,
        }))
    }
}

/// The history as a person would tell it.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Model {
    before: Option<Report>,
    /// The documents undo can reach, with their pixels.
    steps: Vec<(Document, u64)>,
    at: usize,
    saved: Option<Document>,
    saves: Vec<(u64, Document)>,
    /// The newest save that finished.
    newest: u64,
    /// The text recognition under way.
    reading: Option<u64>,
    /// The pointer is down.
    held: bool,
    /// Where the gesture was pressed on the stage, and whether the pointer moved since.
    pressed: Option<Pt>,
    moved: bool,
    seen: std::collections::BTreeSet<&'static str>,
}

fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Whether a shape is worth keeping: see `Shape.is_visible`.
fn keeps(shape: &Shape) -> bool {
    let long = |a: &Pt, b: &Pt| (a.x - b.x).hypot(a.y - b.y) >= 2.;
    match &shape.kind {
        Kind::Pen { .. } | Kind::Step { .. } => true,
        Kind::Text { text, .. } => !blank(text),
        Kind::Arrow { a, b } | Kind::Line { a, b } => long(a, b),
        Kind::Image { .. } => true,
        Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, .. }
        | Kind::Spotlight { rect } => rect.w >= 2. && rect.h >= 2.,
    }
}

/// Commands that never touch the document.
fn looks_only(command: &Command) -> bool {
    use Action as A;
    match command {
        Command::Act { action } => matches!(
            action,
            A::Zoom { .. } | A::Fit | A::Actual | A::FormatMenu | A::SetFormat { .. } | A::Quality { .. } | A::Shortcuts | A::Repository
                | A::Picker | A::GradientStop { .. } | A::CopyColor { .. } | A::SampleColor | A::EditFill { .. } | A::StarDismiss | A::Paste
        ),
        Command::Wheel { .. } | Command::Viewport { .. } | Command::Tick | Command::Settings { .. } | Command::SliderBounds { .. }
        | Command::Confirm { .. } | Command::OcrButton { .. } | Command::ImageCopied { .. } | Command::ImageSaved { .. }
        | Command::UnmarkText | Command::BlurHex | Command::PressHex | Command::DismissOcr | Command::Discard { .. } | Command::Close
        | Command::TextRead { .. } => true,
        Command::Move { held, .. } => *held == Held::None,
        _ => false,
    }
}

/// Whether a sheet or a question lies over the stage and the tray.
fn covered(view: &View) -> bool {
    view.shortcuts || view.discard.is_some() || view.ocr.is_some()
}

/// Commands that only look, but aim the pointer's next color elsewhere, so they finish its gesture.
fn finishes(command: &Command) -> bool {
    use Action as A;
    matches!(
        command,
        Command::PressHex | Command::Act { action: A::SampleColor | A::Picker | A::EditFill { .. } | A::GradientStop { .. } }
    )
}

/// Whether Enter reads the text or finishes the crop, which ends a gesture.
fn runs_something(before: &View) -> bool {
    let hex = before.picker.as_ref().is_some_and(|picker| picker.focused);
    !hex && before.discard.is_none() && (before.ocr.is_some() || (before.tool == Tool::Crop && before.text.is_none()))
}

/// Commands the pointer's gesture survives.
fn keeps_gesture(command: &Command, before: &View) -> bool {
    match command {
        Command::Move { held, .. } => *held == Held::Left,
        command if finishes(command) => false,
        Command::Act { action } => looks_only(command) || matches!(action, Action::Delete if before.selected.is_none()),
        Command::InsertText { .. } | Command::MarkText { .. } | Command::PastedText { .. } => true,
        Command::PastedHex { .. } => before.picker.is_none(),
        // An arrow key moves the selection, as a step of its own.
        Command::Key { key, .. } if matches!(key.as_str(), "left" | "down") => {
            before.selected.is_none() || before.text.is_some() || before.discard.is_some() || before.ocr.is_some() || before.tool == Tool::ColorPicker
        }
        Command::Key { key, .. } => key != "escape" && !(matches!(key.as_str(), "enter" | "space") && runs_something(before)),
        other => looks_only(other),
    }
}

impl Model {
    fn start(report: &Report) -> Self {
        Self {
            before: Some(report.clone()),
            steps: vec![(report.output.document.clone(), report.image)],
            saved: Some(report.output.document.clone()),
            ..Self::default()
        }
    }

    fn push(&mut self, document: &Document, image: u64) {
        if self.steps[self.at].0 != *document {
            self.steps.truncate(self.at + 1);
            self.steps.push((document.clone(), image));
            self.at += 1;
        }
    }

    /// The unfinished text or gesture becomes a step, without a shape that shows nothing.
    fn settle(&mut self, before: &Report) -> Result<(), Failure> {
        let mut document = before.output.document.clone();
        let mut image = before.image;
        let drawn = document.shapes.len() > self.steps[self.at].0.shapes.len();
        let index = if before.view.text.is_some() { before.view.selected.map(|i| i as usize) } else { drawn.then(|| document.shapes.len() - 1) };
        if let Some(index) = index && !keeps(&document.shapes[index]) {
            document.shapes.remove(index);
            image = 0;
        }
        // Holding still leaves a picture where it is, even off the canvas.
        if self.held && self.moved && let Some(placed) = placed(&before.output, before.view.selected)? {
            document = placed;
            image = 0;
        }
        self.push(&document, image);
        Ok(())
    }

    fn follow(&mut self, command: Option<&Command>, after: &Report) -> Result<(), Failure> {
        let before = self.before.take().expect("a state to compare with");
        let from = self.at;
        let typing = before.view.text.is_some();
        let busy = typing || self.held;
        let document = &after.output.document;
        let name = command.map_or("Layer".into(), |command| format!("{command:?}"));

        if let Some(Command::Move { at, held: Held::Left, .. }) = command {
            self.moved |= self.pressed.is_some_and(|pressed| pressed != *at);
        }
        match command {
            Some(Command::Act { action: Action::Undo }) => {
                if typing { self.settle(&before)? }
                self.at = self.at.saturating_sub(1);
                self.held = false;
                self.seen.insert(if self.at + 1 < self.steps.len() { "undo" } else { "undo-nothing" });
            }
            Some(Command::Act { action: Action::Redo }) => {
                if typing { self.settle(&before)? }
                if self.at + 1 < self.steps.len() {
                    self.at += 1;
                    self.seen.insert("redo");
                }
                self.held = false;
            }
            Some(Command::Act { action: Action::Delete }) if before.view.selected.is_some() => {
                // What was typed is a step of its own.
                if typing { self.settle(&before)? }
                let mut left = before.output.document.clone();
                left.shapes.remove(before.view.selected.unwrap() as usize);
                expect_eq!("delete", document, &left);
                self.held = false;
                self.push(document, after.image);
                self.seen.insert("delete");
            }
            Some(command) if looks_only(command) && !(self.held && (finishes(command) || matches!(command, Command::Move { .. }))) => {
                expect_eq!("view-only-document", document, &before.output.document);
                expect_eq!("view-only-pixels", after.image, before.image);
                expect_eq!("view-only-selection", after.view.selected, before.view.selected);
            }
            // With something open, Escape closes that and finishes the gesture instead.
            Some(Command::Key { key, .. }) if key == "escape" && self.held && !typing && !covered(&before.view)
                && before.view.picker.is_none() && !before.view.format_menu =>
            {
                self.held = false;
                self.seen.insert("cancel");
            }
            _ => {
                let same_text = match (&before.view.text, &after.view.text) {
                    (Some(_), Some(_)) => before.view.selected == after.view.selected
                        && document.shapes.len() == before.output.document.shapes.len()
                        // A click elsewhere may start another text in the place of an empty one.
                        && (!matches!(command, Some(Command::Press { .. })) || *document == before.output.document),
                    (None, _) => true,
                    (Some(_), None) => false,
                };
                let survives = command.is_some_and(|command| keeps_gesture(command, &before.view));
                let release = matches!(command, Some(Command::Release { .. } | Command::Move { .. }));
                if busy && (!same_text || (self.held && !survives && !release && !typing)) {
                    self.settle(&before)?;
                    if self.held { self.seen.insert("interrupted-gesture"); }
                }
                match command {
                    Some(Command::Slide { .. }) => {
                        (self.held, self.pressed, self.moved) = (!covered(&before.view), None, false);
                    }
                    Some(Command::Press { at, .. }) => {
                        (self.pressed, self.moved) = (Some(*at), false);
                        self.held = !covered(&before.view);
                    }
                    Some(_) if survives => {}
                    _ => self.held = false,
                }
                if !self.held && after.view.text.is_none() {
                    self.push(document, after.image);
                }
            }
        }
        if !self.held && after.view.text.is_none() {
            let (expected, image) = &self.steps[self.at];
            expect_eq!("document", document, expected);
            if *image != 0 {
                expect_eq!("pixels", after.image, *image);
            }
            self.steps[self.at].1 = after.image;
            // Resizing may make a drawing tiny; drawing one may not, and text is never empty.
            let new = self.at.checked_sub(1).map_or(0, |i| self.steps[i].0.shapes.len());
            let copied = matches!(command, Some(Command::Act { action: Action::Duplicate | Action::Redo | Action::Undo }));
            let drawn = self.at != from && !copied;
            let ghost = |(i, shape): (usize, &Shape)| !keeps(shape) && (drawn && i >= new || matches!(shape.kind, Kind::Text { .. }));
            if let Some(i) = document.shapes.iter().enumerate().position(ghost) {
                return Err(Failure::assert("ghost", format!("shape {i} shows nothing after {name}")));
            }
        }
        if after.view.text.is_none() {
            expect_eq!("can-undo", after.view.can_undo, self.at > 0);
            expect_eq!("can-redo", after.view.can_redo, self.at + 1 < self.steps.len());
        }

        if after.view.text.is_some() && !self.held {
            // Unfinished text already counts as a step, unless it's new and empty.
            let mut finished = self.clone();
            finished.settle(after)?;
            expect_eq!("can-undo-typing", after.view.can_undo, finished.at > 0);
            expect_eq!("can-redo-typing", after.view.can_redo, finished.at + 1 < finished.steps.len());
        }

        for effect in &after.view.effects {
            if let Effect::SaveImage { snapshot, .. } = effect {
                self.saves.push((*snapshot, document.clone()));
            }
            if let Effect::ReadText { request, .. } = effect {
                self.reading = Some(*request);
            }
        }
        if let Some(Command::TextRead { .. }) = command {
            self.reading = None;
        }
        if after.view.ocr.is_some() {
            self.seen.insert("question");
        }
        if let Some(Command::ImageSaved { snapshot, ok, .. }) = command
            && let Some(i) = self.saves.iter().position(|save| save.0 == *snapshot)
        {
            let save = self.saves.remove(i);
            if *ok && save.0 > self.newest {
                (self.newest, self.saved) = (save.0, Some(save.1));
                self.seen.insert("saved");
            }
        }
        expect_eq!("unsaved", after.view.unsaved, Some(document) != self.saved.as_ref());

        // A quick preview belongs to a slider in progress.
        if !self.held {
            expect_eq!("preview-stays", after.view.preview, PreviewMode::None);
        }

        if let Some(Command::Act { action }) = command
            && !busy
        {
            predicted(action, &before, after)?;
        }
        invariants(&before, after, &name)?;
        self.before = Some(after.clone());
        Ok(())
    }
}

/// The document once the picture being dragged is let go: on whole pixels, on a canvas that holds it.
/// `None` when the selection isn't a picture that moved.
fn placed(scene: &Scene, selected: Option<u64>) -> Result<Option<Document>, Failure> {
    let Some(i) = selected.map(|i| i as usize) else { return Ok(None) };
    let mut document = scene.document.clone();
    let Kind::Image { layer, .. } = document.shapes[i].kind else { return Ok(None) };
    let (low, high) = corners(&points(scene, &document.shapes[i])?);
    let round = |v: f32| v.abs().round().copysign(v);
    // The side of a resize that stays is on a whole pixel already.
    let span = |low: f32, high: f32| {
        let size = round(high - low).max(1.);
        let off = |v: f32| (v - round(v)).abs();
        (if off(high) + 0.01 < off(low) { round(high) - size } else { round(low) }, size)
    };
    let ((x, w), (y, h)) = (span(low.x, high.x), span(low.y, high.y));
    let whole = oriented(scene);
    let seen = document.crop.unwrap_or(Rect { x: 0., y: 0., w: whole.0, h: whole.1 });
    let (left, top) = (seen.x.min(x), seen.y.min(y));
    let canvas = Rect { x: left, y: top, w: (seen.x + seen.w).max(x + w) - left, h: (seen.y + seen.h).max(y + h) - top };
    if canvas != seen {
        document.crop = (canvas != Rect { x: 0., y: 0., w: whole.0, h: whole.1 }).then_some(canvas);
    }
    let back = |p: Pt| scene.orient.inv(p).map_err(trapped).map(|p| p.expect("finite points"));
    let (low, high) = corners(&[back(pt(x, y))?, back(pt(x + w, y + h))?]);
    document.shapes[i].kind = Kind::Image { rect: Rect { x: low.x, y: low.y, w: high.x - low.x, h: high.y - low.y }, layer };
    Ok(Some(document))
}

/// The document's size after its turns.
fn oriented(scene: &Scene) -> (f32, f32) {
    let o = scene.orient;
    if o.turns % 2 == 1 { (o.height, o.width) } else { (o.width, o.height) }
}

fn turned_rect(r: Option<Rect>, h: f32) -> Option<Rect> {
    r.map(|r| Rect { x: h - r.y - r.h, y: r.x, w: r.h, h: r.w })
}

/// Whether the renderer draws the document from whole pixels only, alike in every orientation.
fn whole(document: &Document) -> bool {
    !document.frame.enabled && document.shapes.iter().all(|shape| {
        let round = |r: &Rect| [r.x, r.y, r.w, r.h].iter().all(|v| v.fract() == 0.);
        match &shape.kind {
            Kind::Image { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, style: RedactStyle::Black, .. } => round(rect),
            _ => false,
        }
    })
}

/// What simple actions do when nothing else is going on.
fn predicted(action: &Action, before: &Report, after: &Report) -> Result<(), Failure> {
    let (old, new) = (&before.output, &after.output);
    let mut expected = old.document.clone();
    let selected = before.view.selected.map(|i| i as usize);
    match action {
        Action::Rotate => {
            let (_, h) = oriented(old);
            expected.turns = (expected.turns + 1) % 4;
            expected.crop = turned_rect(expected.crop, h);
            expected.source_clip = turned_rect(expected.source_clip, h);
            if whole(&old.document) {
                expect_eq!("rotated-pixels", after.image, before.turned);
            }
        }
        Action::Flip => {
            let (w, _) = oriented(old);
            let mirror = |r: Option<Rect>| r.map(|r| Rect { x: w - r.x - r.w, ..r });
            expected.crop = mirror(expected.crop);
            expected.source_clip = mirror(expected.source_clip);
            expected.flip = !expected.flip;
            expected.turns = (4 - expected.turns) % 4;
            if whole(&old.document) {
                expect_eq!("mirrored-pixels", after.image, before.mirrored);
            }
        }
        Action::Reset => (expected.turns, expected.flip, expected.crop, expected.source_clip) = (0, false, None, None),
        Action::Forward | Action::Backward => {
            let Some(i) = selected else {
                expect_eq!("reorder-nothing", new.document, expected);
                return Ok(());
            };
            let to = if *action == Action::Forward { (i + 1).min(expected.shapes.len() - 1) } else { i.saturating_sub(1) };
            expected.shapes.swap(i, to);
            expect_eq!("reorder-selection", after.view.selected, Some(to as u64));
        }
        Action::Duplicate => {
            let Some(i) = selected else {
                expect_eq!("duplicate-nothing", new.document, expected);
                return Ok(());
            };
            let last = expected.shapes.len();
            expect_eq!("duplicate-count", new.document.shapes.len(), last + 1);
            expect_eq!("duplicate-others", &new.document.shapes[..last], &expected.shapes[..]);
            expect_eq!("duplicate-selection", after.view.selected, Some(last as u64));
            let (a, b) = (place(old, &old.document.shapes[i])?, place(new, &new.document.shapes[last])?);
            if !near(b.x - a.x, 10.) || !near(b.y - a.y, 10.) {
                return Err(Failure::assert("duplicate-offset", format!("{a:?} to {b:?}")));
            }
            return Ok(());
        }
        Action::Shadow => expected.frame.shadow = !expected.frame.shadow,
        Action::FrameOn => expected.frame.enabled = !expected.frame.enabled,
        Action::Background { background } => {
            if !matches!(background, Background::Preset { index } if *index >= 10) {
                expected.frame.enabled = true;
                expected.frame.background = *background;
            }
        }
        Action::Color { color } if before.view.tool != Tool::Frame && before.view.tool != Tool::ColorPicker => {
            let filling = before.view.tray.iter().any(|item| matches!(item, enquadre_core::edit::TrayItem::Ink { editing_fill: true, .. }));
            if filling { return Ok(()) }
            // Boxes that hide or light have no color.
            if let Some(i) = selected && !matches!(expected.shapes[i].kind, Kind::Redact { .. } | Kind::Spotlight { .. } | Kind::Image { .. }) {
                expected.shapes[i].color = Rgb { r: (color >> 16) as u8, g: (color >> 8) as u8, b: *color as u8 };
            }
        }
        Action::Tool { tool: Tool::Frame } => expected.frame.enabled = true,
        Action::Tool { .. } | Action::CropDone | Action::Copy | Action::Save | Action::SaveAs | Action::Shape { .. } => {}
        _ => return Ok(()),
    }
    expect_eq!("predicted", new.document, expected);
    Ok(())
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.02
}

/// The document as the image shows it, so shapes compare in the pointer's space.
fn points(scene: &Scene, shape: &Shape) -> Result<Vec<Pt>, Failure> {
    let points = match &shape.kind {
        Kind::Pen { points } => points.clone(),
        Kind::Arrow { a, b } | Kind::Line { a, b } => vec![*a, *b],
        Kind::Text { at, .. } | Kind::Step { at, .. } => vec![*at],
        Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, .. }
        | Kind::Spotlight { rect } | Kind::Image { rect, .. } => vec![pt(rect.x, rect.y), pt(rect.x + rect.w, rect.y + rect.h)],
    };
    points.into_iter().map(|p| Ok(scene.orient.fwd(p).map_err(trapped)?.expect("finite points"))).collect()
}

fn corners(points: &[Pt]) -> (Pt, Pt) {
    let low = |f: fn(&Pt) -> f32| points.iter().map(f).fold(f32::INFINITY, f32::min);
    let high = |f: fn(&Pt) -> f32| points.iter().map(f).fold(f32::NEG_INFINITY, f32::max);
    (pt(low(|p| p.x), low(|p| p.y)), pt(high(|p| p.x), high(|p| p.y)))
}

/// The top left of the shape's own points as the image shows it.
fn place(scene: &Scene, shape: &Shape) -> Result<Pt, Failure> {
    Ok(corners(&points(scene, shape)?).0)
}

/// The size of a pixel of the image on the stage.
fn pixel(view: &View) -> Size {
    Size { w: view.image.w / view.width as f32, h: view.image.h / view.height as f32 }
}

/// The point of the image under a window position.
fn under(report: &Report, at: Pt) -> Pt {
    let (view, layout, k) = (&report.view, &report.shown.layout, pixel(&report.view));
    pt(
        (at.x - view.image.x) / k.w + layout.visible.x - layout.padding,
        (at.y - view.image.y) / k.h + layout.visible.y - layout.padding,
    )
}

/// What a whole drag did, given the state it started from.
fn judged(step: &Step, trail: &[(Option<Command>, Report)], start: &Report) -> Result<(), Failure> {
    let Some(p) = trail.iter().rposition(|(c, _)| matches!(c, Some(Command::Press { .. }))) else { return Ok(()) };
    let (Some(Command::Press { at: from, .. }), pressed) = &trail[p] else { return Ok(()) };
    let Some((Some(Command::Move { at: to, .. }), _)) = trail.get(p + 1) else { return Ok(()) };
    let Some((_, after)) = trail.get(p + 2) else { return Ok(()) };
    let before = if p == 0 { start } else { &trail[p - 1].1 };
    let (old, new) = (&before.output.document, &after.output.document);
    let on_stage = from.y > 52.;
    let slack = 0.05 / before.view.scale;
    let close = |a: Pt, b: Pt| (a.x - b.x).abs() <= slack && (a.y - b.y).abs() <= slack;
    let fail = |what: &str, message: String| Err(Failure::assert(what, format!("{message}: {:?} to {:?}", old.shapes, new.shapes)));
    match step {
        Step::Draw { tool, shape, shift, .. } => {
            let (a, mut b) = (under(before, *from), under(before, *to));
            let square = *tool == Tool::Shapes && (*shape == ShapeTool::Circle || (*shift && *shape == ShapeTool::Rectangle));
            if square {
                let side = (b.x - a.x).abs().max((b.y - a.y).abs());
                b = pt(a.x + side.copysign(b.x - a.x), a.y + side.copysign(b.y - a.y));
            }
            let long = matches!((tool, shape), (Tool::Arrow, _) | (Tool::Shapes, ShapeTool::Line));
            let size = if long { (a.x - b.x).hypot(a.y - b.y) } else { (a.x - b.x).abs().min((a.y - b.y).abs()) };
            let kept = matches!(tool, Tool::Pen | Tool::Step) || size >= 2.;
            if (size - 2.).abs() < slack && !matches!(tool, Tool::Pen | Tool::Step) {
                return Ok(());
            }
            if !on_stage || !kept {
                expect_eq!("draws-nothing", new, old);
                return Ok(());
            }
            expect_eq!("draws-one", new.shapes.len(), old.shapes.len() + 1);
            expect_eq!("draws-on-top", &new.shapes[..old.shapes.len()], &old.shapes[..]);
            expect_eq!("draw-selects", after.view.selected, Some(old.shapes.len() as u64));
            let (low, high) = corners(&points(&after.output, new.shapes.last().unwrap())?);
            let (from, to) = if *tool == Tool::Step { (a, a) } else { corners(&[a, b]) };
            if !close(low, from) || !close(high, to) {
                return fail("draws-there", format!("{low:?} {high:?} for {from:?} {to:?}"));
            }
        }
        Step::Pick { of } => {
            expect_eq!("click-changes", new, old);
            let of = (of % old.shapes.len()) as u64;
            let clipped = old.source_clip.is_some() && old.shapes[of as usize].crop_with_source;
            if on_stage && !clipped && after.view.selected.is_none_or(|i| i < of) {
                return fail("click-selects", format!("{:?} for shape {of}", after.view.selected));
            }
        }
        Step::Still { .. } => {
            // These place something with a click, and a click beside the crop starts another.
            let places = matches!(before.view.tool, Tool::Pen | Tool::Step | Tool::Text);
            let outside = before.view.tool == Tool::Crop && pressed.view.cursor == enquadre_core::edit::Cursor::Crosshair;
            // A click with the pipette gives the color to the selection.
            let sampling = before.view.tool == Tool::ColorPicker;
            if !places && !outside && !sampling {
                expect_eq!("still-pointer", new, old);
            }
        }
        Step::Carry { .. } if pressed.view.cursor == enquadre_core::edit::Cursor::ClosedHand => {
            let Some(i) = pressed.view.selected.map(|i| i as usize) else { return Ok(()) };
            expect_eq!("carries", new.shapes.len(), old.shapes.len());
            let picture = matches!(old.shapes[i].kind, Kind::Image { .. });
            let (a, b) = (points(&before.output, &old.shapes[i])?, points(&after.output, &new.shapes[i])?);
            let k = pixel(&before.view);
            let (dx, dy) = ((to.x - from.x) / k.w, (to.y - from.y) / k.h);
            let slack = if picture { 0.51 + slack } else { slack };
            if a.iter().zip(&b).any(|(a, b)| (b.x - a.x - dx).abs() > slack || (b.y - a.y - dy).abs() > slack) {
                return fail("carries-by", format!("{dx} {dy}"));
            }
        }
        Step::Stretch { handle, .. } if on_stage => {
            let handles = &before.view.overlay.handles;
            let n = handles.len();
            let h = handle % n;
            // Corners in the same place can't be told apart.
            if handles.iter().enumerate().any(|(i, other)| i != h && near(other.x, handles[h].x) && near(other.y, handles[h].y)) {
                return Ok(());
            }
            let i = before.view.selected.expect("handles belong to a selection") as usize;
            let fixed = under(before, handles[(h + n / 2) % n]);
            let there = points(&after.output, &new.shapes[i])?;
            let (low, high) = corners(&there);
            if (fixed.x - low.x).abs().min((fixed.x - high.x).abs()) > slack || (fixed.y - low.y).abs().min((fixed.y - high.y).abs()) > slack {
                return fail("stretch-anchor", format!("{fixed:?} moved"));
            }
            let free = matches!(old.shapes[i].kind, Kind::Image { .. } | Kind::Circle { .. });
            let to = under(before, *to);
            if !free && ((to.x - low.x).abs().min((to.x - high.x).abs()) > slack || (to.y - low.y).abs().min((to.y - high.y).abs()) > slack) {
                return fail("stretch-reaches", format!("{to:?}"));
            }
        }
        Step::Crop { corner, .. } if on_stage => {
            let handles = &before.view.overlay.handles;
            let fixed = under(before, handles[(corner + 2) % 4]);
            let (w, h) = oriented(&after.output);
            let crop = new.crop.unwrap_or(Rect { x: 0., y: 0., w, h });
            let small = (handles[0].x - handles[2].x).abs() < 28. || (handles[0].y - handles[2].y).abs() < 28.;
            let edge = |v: f32, lo: f32, size: f32| (v - lo).abs().min((v - lo - size).abs()) <= slack;
            if !small && (!edge(fixed.x, crop.x, crop.w) || !edge(fixed.y, crop.y, crop.h)) {
                return fail("crop-anchor", format!("{fixed:?} of {crop:?}"));
            }
        }
        _ => {}
    }
    Ok(())
}

/// What holds after every command.
fn invariants(before: &Report, after: &Report, name: &str) -> Result<(), Failure> {
    let (view, document) = (&after.view, &after.output.document);
    let fail = |what: &str, message: String| Err(Failure::assert(what, format!("{message} after {name}")));
    if view.selected.is_some_and(|i| i >= document.shapes.len() as u64) {
        return fail("selection", format!("{:?} of {}", view.selected, document.shapes.len()));
    }
    if view.revision < before.view.revision {
        return fail("revision-back", format!("{} to {}", before.view.revision, view.revision));
    }
    if after.stage != before.stage && view.revision == before.view.revision {
        return fail("stale-stage", "the image on the stage changed without a new revision".into());
    }
    for shape in &document.shapes {
        if let Kind::Circle { rect, .. } = shape.kind && !near(rect.w, rect.h) {
            return fail("circle", format!("{rect:?} isn't round"));
        }
    }
    expect_eq!("echo", document.echo().map_err(trapped)?.as_ref(), Some(document));
    if document.turns > 3 {
        return fail("turns", document.turns.to_string());
    }
    let (w, h) = oriented(&after.output);
    if let Some(crop) = document.crop {
        if [crop.x, crop.y, crop.w, crop.h].iter().any(|v| v.fract() != 0.) || crop.w < 1. || crop.h < 1. {
            return fail("crop-pixels", format!("{crop:?}"));
        }
        if crop == (Rect { x: 0., y: 0., w, h }) {
            return fail("crop-whole", "a crop that cuts nothing".into());
        }
    }
    let padding = if document.frame.enabled { document.frame.padding.round() } else { 0. };
    let visible = document.crop.unwrap_or(Rect { x: 0., y: 0., w, h });
    expect_eq!("layout", (after.output.layout.visible, after.output.layout.padding), (visible, padding));
    if let Some(text) = &view.text {
        let Some(Shape { kind: Kind::Text { text: typed, .. }, .. }) = view.selected.and_then(|i| document.shapes.get(i as usize)) else {
            return fail("typing", format!("no text is selected but {:?} is typed", text.text));
        };
        expect_eq!("typed", &text.text, typed);
        for span in [Some(text.selected), text.marked, text.clause].into_iter().flatten() {
            if typed.get(span.start as usize..span.end as usize).is_none() {
                return fail("text-range", format!("{span:?} of {typed:?}"));
            }
        }
    }
    Ok(())
}

pub struct Session;

fn point() -> tear_host::GenDesc {
    g::tuple([g::frequency([(6, g::int(0, 50)), (1, g::int(-30, 90))]), g::frequency([(6, g::int(0, 50)), (1, g::int(-30, 90))])])
}

fn tagged(name: &str, fields: Vec<(&str, tear_host::GenDesc)>) -> Choice<Step> {
    Choice::generated(name, g::object([(name, g::object(fields))]))
}

fn send(command: Command) -> Choice<Step> {
    Choice::exact(Step::Send { command })
}

fn act(action: Action) -> Choice<Step> {
    send(Command::Act { action })
}

fn key(key: &str, shift: bool) -> Choice<Step> {
    send(Command::Key { key: key.into(), ctrl: false, shift, alt: false, text: None })
}

const DRAWN: [Tool; 7] = [Tool::Pen, Tool::Highlight, Tool::Arrow, Tool::Shapes, Tool::Redact, Tool::Spotlight, Tool::Step];
const TEXTS: [&str; 8] = ["a", "日本", "😀", "x\ny", " ", "", "e\u{301}", "Hi there"];

impl Test for Session {
    type State = Model;
    type Action = Step;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "edit-session".into(),
            description: Some("random editing sessions keep an exact undo history and a sane state".into()),
            max_steps: Some(24),
            bug: Some("forgets-a-step".into()),
            services: None,
            hosts: vec!["editor".into()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: None,
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("editor", EditorHost)
    }

    fn state(&self) -> Model {
        Model::default()
    }

    fn choices(&self, w: &World<'_, Model>) -> Vec<Choice<Step>> {
        let app = w.app::<App>("editor");
        let view = &app.last.view;
        let shapes = &app.last.output.document.shapes;
        let chosen = view.selected.and_then(|i| shapes.get(i as usize));
        let texts = || g::element(TEXTS);
        let mut choices = vec![
            act(Action::Undo).weight(3),
            act(Action::Redo).weight(2),
            act(Action::Zoom { direction: 1 }),
            act(Action::Zoom { direction: -1 }),
            act(Action::Fit),
            act(Action::Actual),
            act(Action::Picker),
            act(Action::FormatMenu),
            act(Action::Shortcuts),
            act(Action::EditFill { on: true }),
            act(Action::SampleColor),
            tagged("Send", vec![("command", g::object([("Wheel", g::object([("dx", g::int(-40, 40)), ("dy", g::int(-40, 40)), ("ctrl", g::boolean()), ]))]))]),
            tagged("Send", vec![("command", g::object([("Viewport", g::object([("width", g::int(0, 1500)), ("height", g::int(0, 1200)), ("scale", g::int(1, 3))]))]))]),
            key("escape", false),
        ];
        if w.state.held {
            choices.push(tagged("Move", vec![("at", point()), ("held", g::frequency([(6, g::constant(Held::Left)), (1, g::constant(Held::None))])), ("shift", g::boolean())]).weight(12));
            choices.push(tagged("Release", vec![("at", point())]).weight(4));
            choices.push(key("escape", false).weight(5));
            choices.push(act(Action::SampleColor).weight(2));
        }
        choices.extend([
            tagged("Press", vec![("at", point()), ("clicks", g::int(1, 2))]).weight(3),
            tagged("Slide", vec![("slider", g::element([Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius, Slider::Hue, Slider::Shade])), ("to", g::int(0, 100))]),
        ]);
        let draw = vec![
            ("tool", g::element(DRAWN)), ("shape", g::element([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line])),
            ("from", point()), ("to", point()), ("shift", g::boolean()),
        ];
        choices.extend([
            tagged("Draw", draw).weight(10),
            tagged("Write", vec![("at", point()), ("text", texts())]).weight(3),
            tagged("Crop", vec![("corner", g::int(0, 3)), ("to", point())]).weight(3),
            tagged("Layer", vec![("width", g::int(1, 30)), ("height", g::int(1, 30)), ("color", g::int(0, 255)), ("dropped", g::option(point()))]).weight(3),
            act(Action::Rotate).weight(2),
            act(Action::Flip).weight(2),
            act(Action::Reset),
            act(Action::FrameOn),
            act(Action::Shadow),
            act(Action::Background { background: Background::Gradient { from: 1, to: 0xffffff, angle: 400 } }),
            act(Action::Background { background: Background::Preset { index: 4 } }),
            act(Action::Save).weight(2),
            act(Action::Copy),
            act(Action::CopyText),
            act(Action::Style { style: RedactStyle::Black }),
            act(Action::Style { style: RedactStyle::Blur }),
            act(Action::Outside { on: true }),
            act(Action::ClearFill),
            act(Action::SetFormat { format: Format::Webp }),
            act(Action::ReadText { engine: OcrEngine::System }),
            tagged("Send", vec![("command", g::object([("Act", g::object([("action", g::object([("Color", g::object([("color", g::int(0, 0xff_ffff))]))]))]))]))]),
            tagged("Send", vec![("command", g::object([("Act", g::object([("action", g::object([("Aspect", g::object([("index", g::int(0, 5))]))]))]))]))]),
            tagged("Send", vec![("command", g::object([("Act", g::object([("action", g::object([("Tool", g::object([("tool", g::element([
                Tool::Select, Tool::Crop, Tool::Frame, Tool::ColorPicker, Tool::Text, Tool::Arrow, Tool::Step, Tool::Shapes,
            ]))]))]))]))]))]).weight(4),
            tagged("Send", vec![("command", g::object([("Act", g::object([("action", g::object([("Adjust", g::object([
                ("slider", g::element([Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius])), ("delta", g::int(-3, 3)),
            ]))]))]))]))]),
        ]);
        choices.push(tagged("Still", vec![("near", g::int(0, 7)), ("off", g::tuple([g::int(-5, 5), g::int(-5, 5)]))]).weight(4));
        if w.state.steps.len() > 1 {
            choices.push(Choice::exact(Step::Rewind));
        }
        for (snapshot, _) in w.state.saves.iter().rev().take(3) {
            choices.push(send(Command::ImageSaved { snapshot: *snapshot, ask: false, ok: true }));
        }
        if let Some(request) = w.state.reading {
            let read = |text: Option<&str>, error: Option<&str>| {
                let (text, error) = (text.map(String::from), error.map(String::from));
                send(Command::TextRead { request, engine: OcrEngine::System, text, error })
            };
            choices.extend([read(None, Some("no engine")).weight(4), read(Some("found"), None)]);
        }
        if view.ocr.is_some() || view.discard.is_some() {
            choices.extend([key("enter", false).weight(2), key("tab", false), key("escape", false).weight(2)]);
        }
        if !shapes.is_empty() {
            choices.push(tagged("Pick", vec![("of", g::int(0, 9))]).weight(6));
        }
        if chosen.is_some() {
            choices.extend([
                tagged("Carry", vec![("by", g::tuple([g::int(-20, 20), g::int(-20, 20)]))]).weight(4),
                tagged("Stretch", vec![("handle", g::int(0, 3)), ("to", point())]).weight(4),
                act(Action::Duplicate).weight(3),
                act(Action::Delete).weight(2),
                act(Action::Forward).weight(3),
                act(Action::Backward).weight(3),
                key("left", false).weight(2),
                key("down", true).weight(2),
            ]);
        }
        if view.picker.is_some() {
            choices.extend([
                send(Command::PressHex),
                send(Command::BlurHex),
                tagged("Send", vec![("command", g::object([("PastedHex", g::object([("text", g::element(["#12ab", "0f0f0f", "fff", "x"]))]))]))]).weight(2),
                tagged("Slide", vec![("slider", g::element([Slider::Hue, Slider::Shade])), ("to", g::int(0, 100))]).weight(3),
                act(Action::GradientStop { stop: 1 }),
                key("enter", false),
            ]);
        }
        if view.text.is_some() {
            choices.extend([
                tagged("Send", vec![("command", g::object([("InsertText", g::object([("text", texts()), ("range", g::constant(None::<Span>))]))]))]).weight(6),
                tagged("Send", vec![("command", g::object([("MarkText", g::object([("text", texts()), ("range", g::constant(None::<Span>)), ("selected", g::constant(None::<Span>))]))]))]).weight(4),
                act(Action::FrameOn).weight(3),
                act(Action::Shadow).weight(3),
                act(Action::Undo).weight(6),
                act(Action::Redo).weight(3),
                tagged("Slide", vec![("slider", g::element([Slider::Size, Slider::Padding, Slider::Hue])), ("to", g::int(0, 100))]).weight(3),
                act(Action::Color { color: 0x12_3456 }).weight(3),
                key("backspace", false).weight(3),
                key("left", false).weight(3),
                key("enter", false),
            ]);
        }
        choices
    }

    fn act(&self, w: &mut World<'_, Model>, step: Step) -> Result<(), Failure> {
        w.send("editor", step);
        Ok(())
    }

    fn reply(&self, w: &mut World<'_, Model>, sent: &Sent, _reply: serde_json::Value) -> Result<(), Failure> {
        let app = w.apps.get("editor").and_then(|app| app.downcast_ref::<App>()).expect("the editor");
        if w.state.before.is_none() {
            *w.state = Model::start(&App::new(app.size, false)?.last);
        }
        let start = w.state.before.clone().expect("a state to compare with");
        let step: Step = sent.decode()?;
        let interrupts = (w.state.held || start.view.text.is_some()) && matches!(step, Step::Still { .. } | Step::Stretch { .. });
        if !interrupts {
            judged(&step, &app.trail, &start)?;
        }
        for (command, report) in &app.trail {
            w.state.follow(command.as_ref(), report)?;
        }
        if let Some(fault) = &app.fault {
            return Err(fault.clone());
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, Model>) -> Result<(), Failure> {
        for tag in &w.state.seen {
            w.collect(*tag);
        }
        let app = w.app::<App>("editor");
        w.collect(match app.last.output.document.shapes.len() { 0 => "no shapes", 1 => "one shape", 2..=4 => "some shapes", _ => "many shapes" });
        if app.last.output.document.crop.is_some() { w.collect("cropped") }
        if app.last.output.document.turns > 0 { w.collect("turned") }
        if app.last.view.text.is_some() { w.collect("typing") }
        if app.last.view.selected.is_some() { w.collect("selected") }
        if app.last.output.document.shapes.iter().any(|s| matches!(s.kind, Kind::Image { .. })) { w.collect("picture") }
        Ok(())
    }
}
