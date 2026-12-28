//! What stays behind: after a drag was dropped, a text deleted, a save finished late, and in the next editor.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{Action, Command, Editor, Effect, Format, HEADER, Held, PreviewMode, Scene, Settings, ShapeTool, Slider, Tool, TrayItem, View, pixel},
    model::{Document, Kind, Pt, Rect, pt},
};
use std::{collections::BTreeSet, ffi::c_void, time::Duration};
use tear_pbt::prelude::*;

unsafe extern "C" {
    fn enq_edit_new(width: u32, height: u32, prefs: *const u8, prefs_len: usize, settings: *const u8, settings_len: usize, now: u64) -> u64;
    fn enq_edit_free(handle: u64) -> bool;
    fn enq_edit_update(handle: u64, now: u64, json: *const u8, len: usize, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_edit_scene(handle: u64, output: bool, sink: abi::Sink, context: *mut c_void) -> bool;
}

/// Something a person does in a small window.
#[derive(Clone, Debug)]
enum Do {
    Draw { tool: Tool, shape: ShapeTool, from: (i32, i32), to: (i32, i32) },
    Write { at: (i32, i32), text: &'static str },
    Pick { at: (i32, i32) },
    Paste { at: (i32, i32), side: u32 },
    Act(Action),
    /// Drags a slider the tray or the picker shows and ends it with this.
    Slide { slider: Slider, to: (i32, i32), end: End },
    Key(&'static str),
    Hex(&'static str),
}

#[derive(Clone, Copy, Debug)]
enum End { Release, Escape, Outside, Act(Action) }

fn spot() -> Gen<(i32, i32)> {
    gens::tuple((gens::i32_range(-10..=70), gens::i32_range(-10..=50)))
}

fn drawing() -> Gen<Do> {
    let tool = gens::constant_from([
        Tool::Pen, Tool::Arrow, Tool::Shapes, Tool::Shapes, Tool::Highlight, Tool::Redact, Tool::Redact, Tool::Step, Tool::Spotlight,
    ]);
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    gens::tuple((tool, shape, spot(), spot())).map(|(tool, shape, from, to)| Do::Draw { tool, shape, from, to })
}

fn any_tool() -> Gen<Action> {
    gens::constant_from([
        Tool::Select, Tool::Select, Tool::Pen, Tool::Highlight, Tool::Arrow, Tool::Shapes, Tool::Text, Tool::Redact, Tool::Crop, Tool::Frame, Tool::Frame,
        Tool::Step, Tool::ColorPicker,
    ])
    .map(|tool| Action::Tool { tool })
}

fn button() -> Gen<Action> {
    gens::frequency([
        (6, any_tool()),
        (3, gens::u32_range(0..=0xff_ffff).map(|color| Action::Color { color })),
        (3, gens::constant_from([Action::EditFill { on: true }, Action::EditFill { on: false }, Action::ClearFill])),
        (3, gens::constant_from([Action::Picker, Action::Picker, Action::SampleColor, Action::SampleColor])),
        (2, style().map(|style| Action::Style { style })),
        (1, gens::bool().map(|on| Action::Outside { on })),
        (1, gens::constant_from([Format::Png, Format::Jpeg, Format::Webp]).map(|format| Action::SetFormat { format })),
        (2, gens::tuple((gens::constant_from([Slider::Size, Slider::Strength]), gens::i64_range(-4..=4))).map(|(slider, delta)| Action::Adjust { slider, delta })),
        (4, gens::constant_from([
            Action::Undo, Action::Undo, Action::Redo, Action::Copy, Action::Save, Action::Rotate, Action::Flip, Action::Duplicate, Action::Delete, Action::Forward,
            Action::Backward, Action::Shadow, Action::FrameOn, Action::Fit, Action::CropDone, Action::GradientStop { stop: 1 },
        ])),
        (1, background().map(|background| Action::Background { background })),
    ])
}

fn sliding() -> Gen<Do> {
    let slider = gens::constant_from([Slider::Size, Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius, Slider::Hue, Slider::Shade]);
    let end = gens::frequency([
        (4, gens::constant(End::Release)), (3, gens::constant(End::Escape)), (1, gens::constant(End::Outside)),
        (1, gens::constant_from([Action::Undo, Action::Copy, Action::Rotate, Action::Fit]).map(End::Act)),
    ]);
    let to = gens::tuple((gens::i32_range(-10..=110), gens::i32_range(-10..=110)));
    gens::tuple((slider, to, end)).map(|(slider, to, end)| Do::Slide { slider, to, end })
}

fn anything() -> Gen<Do> {
    gens::frequency([
        (5, drawing()),
        (2, gens::tuple((spot(), gens::constant_from(["a", "Hé\n日", "", " "]))).map(|(at, text)| Do::Write { at, text })),
        (2, spot().map(|at| Do::Pick { at })),
        (1, gens::tuple((spot(), gens::u32_range(1..=20))).map(|(at, side)| Do::Paste { at, side })),
        (8, button().map(Do::Act)),
        (5, sliding()),
        (2, gens::constant_from(["escape", "left", "tab", "v", "p", "i"]).map(Do::Key)),
        (1, gens::constant_from(["#12ab", "0f0f0f", "fff", "x"]).map(Do::Hex)),
    ])
}

/// A window and the last preferences line it stored.
struct Window {
    stage: Stage,
    line: String,
}

impl Window {
    fn new(settings: Settings) -> Self {
        let mut stage = Stage::new(60, 40);
        stage.editor = Editor::new(60, 40, "", &settings, Duration::ZERO).unwrap().unwrap();
        let mut window = Self { stage, line: String::new() };
        window.send(Command::Viewport { width: 900., height: 700., scale: 1. });
        window
    }

    fn note(&mut self) {
        for effect in &self.stage.view.effects {
            if let Effect::StorePrefs { line } = effect {
                self.line = line.clone();
            }
        }
    }

    fn send(&mut self, command: Command) -> &View {
        self.stage.now += Duration::from_millis(50);
        self.stage.send(command);
        self.note();
        &self.stage.view
    }

    fn act(&mut self, action: Action) -> &View {
        self.send(Command::Act { action })
    }

    fn key(&mut self, key: &str) -> &View {
        self.send(Command::Key { key: key.into(), ctrl: false, shift: false, alt: false, text: (key.len() == 1).then(|| key.into()) })
    }

    fn on(&self, at: (i32, i32)) -> Pt {
        self.stage.on(at.0 as f32, at.1 as f32)
    }

    fn covered(&self) -> bool {
        self.stage.view.discard.is_some() || self.stage.view.ocr.is_some() || self.stage.view.shortcuts
    }

    /// Whether the slider is on screen.
    fn has(&self, slider: Slider) -> bool {
        if matches!(slider, Slider::Hue | Slider::Shade) {
            return self.stage.view.picker.is_some();
        }
        self.stage.view.tray.iter().any(|item| matches!(item, TrayItem::Slider { slider: s, .. } if *s == slider))
    }

    /// Whether there is a button for `action` now.
    fn offers(&self, action: &Action) -> bool {
        let view = &self.stage.view;
        let has = |test: fn(&TrayItem) -> bool| view.tray.iter().any(test);
        let colors = has(|item| matches!(item, TrayItem::Swatches { .. }));
        match action {
            Action::Color { .. } => colors,
            Action::EditFill { .. } => has(|item| matches!(item, TrayItem::Ink { .. })),
            Action::ClearFill => has(|item| matches!(item, TrayItem::Swatches { clear: Some(_), .. })),
            Action::Picker => colors || view.tool == Tool::Frame,
            Action::SampleColor => view.picker.is_some(),
            Action::GradientStop { .. } => view.picker.as_ref().is_some_and(|picker| picker.gradient.as_ref().is_some_and(|g| g.active)),
            Action::Style { .. } | Action::Outside { .. } => has(|item| matches!(item, TrayItem::Redact { .. })),
            Action::Adjust { slider, .. } => self.has(*slider),
            Action::Shadow | Action::FrameOn | Action::Background { .. } => view.tool == Tool::Frame,
            Action::CropDone => view.tool == Tool::Crop,
            Action::Forward | Action::Backward => has(|item| matches!(item, TrayItem::Arrange)),
            _ => true,
        }
    }

    fn slide(&mut self, slider: Slider, to: (i32, i32)) {
        let bounds = Rect { x: 0., y: 0., w: 100., h: 100. };
        self.send(Command::Slide { slider, at: pt(50., 50.), bounds });
        self.send(Command::Move { at: pt(to.0 as f32, to.1 as f32), held: Held::Left, shift: false });
    }

    fn perform(&mut self, step: &Do) {
        if self.covered() {
            self.key("escape");
        }
        match step {
            Do::Draw { tool, shape, from, to } => {
                self.act(Action::Tool { tool: *tool });
                if *tool == Tool::Shapes {
                    self.act(Action::Shape { shape: *shape });
                }
                let (a, b) = (self.on(*from), self.on(*to));
                self.send(Command::Press { at: a, clicks: 1 });
                self.send(Command::Move { at: b, held: Held::Left, shift: false });
                self.send(Command::Release { at: b });
            }
            Do::Write { at, text } => {
                self.act(Action::Tool { tool: Tool::Text });
                let at = self.on(*at);
                self.send(Command::Press { at, clicks: 1 });
                self.send(Command::Release { at });
                self.send(Command::InsertText { text: (*text).into(), range: None });
            }
            Do::Pick { at } => {
                self.act(Action::Tool { tool: Tool::Select });
                let at = self.on(*at);
                self.send(Command::Press { at, clicks: 1 });
                self.send(Command::Release { at });
            }
            Do::Paste { at, side } => {
                let at = self.on(*at);
                let pixels = picture(*side, *side, 9);
                self.stage.layer(*side, *side, &pixels, Some(at));
                self.note();
            }
            Do::Act(action) => {
                if self.offers(action) {
                    self.act(*action);
                }
            }
            Do::Slide { slider, to, end } => {
                if !self.has(*slider) {
                    return;
                }
                self.slide(*slider, *to);
                let at = pt(to.0 as f32, to.1 as f32);
                match end {
                    End::Release => _ = self.send(Command::Release { at }),
                    End::Escape => _ = self.key("escape"),
                    End::Outside => _ = self.send(Command::Move { at, held: Held::None, shift: false }),
                    End::Act(action) => _ = self.act(*action),
                }
                self.send(Command::Release { at });
            }
            Do::Key(key) => _ = self.key(key),
            Do::Hex(text) => {
                if self.stage.view.picker.is_some() {
                    self.send(Command::PressHex);
                    self.send(Command::PastedHex { text: (*text).into() });
                    self.key("enter");
                }
            }
        }
    }
}

fn unreminded() -> Settings {
    Settings { confirm_discard: false, ..settings() }
}

fn swatch(view: &View) -> Option<Option<u32>> {
    view.tray.iter().find_map(|item| if let TrayItem::Swatches { current, .. } = item { Some(*current) } else { None })
}

#[tear_pbt::test]
fn the_stored_line_is_never_behind() {
    // Sliders and sampling often come last, for nothing stores the line after them.
    let sample = gens::constant([Action::Picker, Action::SampleColor, Action::Copy].map(Do::Act).to_vec());
    let last = gens::frequency([(2, gens::constant(vec![])), (4, sliding().map(|slide| vec![slide])), (2, sample)]);
    property((gens::vec(anything(), 0..=12), last), |cx, (steps, last)| {
        let mut window = Window::new(unreminded());
        for step in steps.iter().chain(&last) {
            window.perform(step);
        }
        window.key("escape");
        cx.collect(if window.line.is_empty() { "defaults" } else { "stored" });
        let mut next = Stage::new(60, 40);
        next.editor = Editor::new(60, 40, &window.line, &settings(), Duration::ZERO).unwrap().unwrap();
        next.send(Command::Viewport { width: 900., height: 700., scale: 1. });
        let tool = window.stage.view.tool;
        if !matches!(tool, Tool::Crop | Tool::Frame | Tool::ColorPicker) {
            cx.collect("tool");
            prop_assert_eq!(next.view.tool, tool);
        }
        prop_assert_eq!((next.view.format, next.view.shape_tool), (window.stage.view.format, window.stage.view.shape_tool));
        // Nothing selected, so the tray is about the next drawing.
        window.act(Action::Tool { tool: Tool::Crop });
        // The line doesn't keep Outside: hiding all but a box is never the start.
        window.act(Action::Outside { on: false });
        prop_assert_eq!(tools(&mut next), tools(&mut window.stage));
    })
    .cover("stored", 60.)
    .cover("tool", 40.)
    .check();
}

#[tear_pbt::test]
fn a_dropped_drag_leaves_nothing_behind() {
    let way = gens::vec(spot(), 1..=3);
    let grab = gens::frequency([
        (3, gens::tuple((gens::usize_range(0..=1), gens::i32_range(-10..=110))).map(Err)),
        (3, spot().map(|at| Ok(Some(at)))),
        // On a handle of the selection, if it has one.
        (3, gens::constant(Ok(None))),
    ]);
    property((gens::vec(anything(), 0..=6), gens::option(any_tool()), grab, way), |cx, (steps, tool, grab, way)| {
        let prepared = || {
            let mut window = Window::new(unreminded());
            for step in &steps {
                window.perform(step);
            }
            if let Some(action) = tool { window.act(action); }
            // Finishes a text, which any press would.
            if window.stage.view.text.is_some() { window.key("escape"); }
            window
        };
        let (mut window, mut still) = (prepared(), prepared());
        if window.covered() || window.stage.view.picker.is_some() || window.stage.view.tool == Tool::ColorPicker { return }
        let mut selects = true;
        match grab {
            Err((which, to)) => {
                let shown = window.stage.view.tray.iter().filter_map(|item| if let TrayItem::Slider { slider, .. } = item { Some(*slider) } else { None });
                let shown: Vec<_> = shown.collect();
                if shown.is_empty() { return }
                let slider = shown[which % shown.len()];
                window.slide(slider, (to, 0));
                cx.collect("slider");
            }
            Ok(at) => {
                let handle = window.stage.view.overlay.handles.last().copied();
                let at = at.map_or(handle.unwrap_or(pt(450., 420.)), |at| window.on(at));
                window.send(Command::Press { at, clicks: 1 });
                if window.stage.view.text.is_some() { return }
                if window.stage.document().shapes.len() > still.stage.document().shapes.len() {
                    selects = false;
                    cx.collect("drawing");
                } else {
                    // The same click without the drag.
                    still.send(Command::Press { at, clicks: 1 });
                    still.send(Command::Release { at });
                }
                for to in way {
                    let at = window.on(to);
                    window.send(Command::Move { at, held: Held::Left, shift: false });
                }
                if window.stage.document() != still.stage.document() && selects { cx.collect("moving") }
            }
        }
        let held = window.stage.view.cursor;
        window.key("escape");
        prop_assert_eq!(window.stage.document(), still.stage.document(), "{held:?}");
        prop_assert_eq!(window.stage.view.preview, PreviewMode::None);
        window.send(Command::Release { at: pt(400., 400.) });
        let bare = |window: &mut Window| {
            let mut view = window.send(Command::Move { at: pt(400., 60.), held: Held::None, shift: false }).clone();
            (view.revision, view.wake) = (0, None);
            view
        };
        let (a, b) = (bare(&mut window), bare(&mut still));
        // A press that starts a drawing takes the selection away. With nothing held, Escape does, too.
        if selects && a.selected == b.selected {
            prop_assert_eq!(a, b);
        } else {
            prop_assert_eq!((a.tool, a.can_undo, a.can_redo, a.unsaved, a.image), (b.tool, b.can_undo, b.can_redo, b.unsaved, b.image));
        }
        // Without a selection, the tray is about the next drawing.
        window.act(Action::Tool { tool: Tool::Crop });
        still.act(Action::Tool { tool: Tool::Crop });
        prop_assert_eq!(tools(&mut window.stage), tools(&mut still.stage));
    })
    .cover("slider", 10.)
    .cover("drawing", 15.)
    .cover("moving", 5.)
    .check();
}

#[tear_pbt::test]
fn the_newest_save_counts_whenever_it_finishes() {
    #[derive(Clone, Copy, Debug)]
    enum Event { Save(Action), Edit(Action), Finish { which: usize, ok: bool } }
    let event = gens::frequency([
        (4, gens::constant_from([Action::Save, Action::SaveAs]).map(Event::Save)),
        (4, gens::constant_from([Action::Rotate, Action::Flip, Action::Shadow, Action::FrameOn, Action::Undo, Action::Undo, Action::Redo]).map(Event::Edit)),
        (4, gens::tuple((gens::usize_range(0..=5), gens::u8_range(0..=4).map(|v| v > 0))).map(|(which, ok)| Event::Finish { which, ok })),
    ]);
    property(gens::vec(event, 4..=20), |cx, events| {
        let mut stage = Stage::new(60, 40);
        let mut waiting: Vec<(u64, bool, Document)> = vec![];
        let mut saved = (0, stage.document());
        for event in events {
            match event {
                Event::Edit(action) => _ = stage.act(action),
                Event::Save(action) => {
                    let document = stage.document();
                    for effect in &stage.act(action).effects {
                        if let Effect::SaveImage { snapshot, ask, .. } = effect { waiting.push((*snapshot, *ask, document.clone())) }
                    }
                }
                Event::Finish { which, ok } => {
                    if waiting.is_empty() { continue }
                    let (snapshot, ask, document) = waiting.remove(which % waiting.len());
                    stage.send(Command::ImageSaved { snapshot, ask, ok });
                    if ok {
                        cx.collect(if snapshot > saved.0 { "in order" } else { "late" });
                        if snapshot > saved.0 { saved = (snapshot, document) }
                    }
                }
            }
            prop_assert_eq!(stage.view.unsaved, stage.document() != saved.1, "{event:?}");
        }
    })
    .cover("in order", 40.)
    .cover("late", 10.)
    .check();
}

#[tear_pbt::test]
fn the_magnifier_follows_the_image_under_a_still_pointer() {
    let change = gens::frequency([
        (3, gens::constant_from([Action::Zoom { direction: 1 }, Action::Zoom { direction: -1 }, Action::Fit, Action::Actual])),
        (3, gens::constant_from([Action::Rotate, Action::Flip, Action::Undo, Action::Redo, Action::Reset])),
    ]).map(|action| Command::Act { action });
    let wheel = gens::tuple((gens::i32_range(-60..=60), gens::i32_range(-60..=60), gens::bool()))
        .map(|(dx, dy, ctrl)| Command::Wheel { dx: dx as f32, dy: dy as f32, ctrl });
    let window = gens::tuple((gens::i32_range(300..=900), gens::i32_range(300..=700)))
        .map(|(w, h)| Command::Viewport { width: w as f32, height: h as f32, scale: 1. });
    let step = gens::frequency([(5, change), (3, wheel), (1, window), (1, gens::constant(Command::Tick))]);
    property((gens::vec(gens::option(spot()), 1..=2), gens::bool(), gens::vec(step, 1..=6)), |cx, (moves, sampling, steps)| {
        let mut window = Window::new(unreminded());
        window.perform(&Do::Draw { tool: Tool::Shapes, shape: ShapeTool::Rectangle, from: (5, 5), to: (30, 30) });
        if sampling { window.act(Action::SampleColor) } else { window.act(Action::Tool { tool: Tool::ColorPicker }) };
        window.stage.desk.screen = Some(window.stage.shown());
        for at in moves.into_iter().flatten() {
            let at = window.on(at);
            window.send(Command::Move { at, held: Held::None, shift: false });
        }
        for step in steps {
            // A picture pasted from the clipboard, with nowhere to put it given.
            if matches!(step, Command::Tick) {
                window.stage.layer(20, 20, &picture(20, 20, 7), None);
            } else {
                window.send(step.clone());
            }
            // The new image is composed after the command.
            let image = window.stage.shown();
            if let Some(loupe) = &window.stage.view.loupe {
                let (r, sample) = (window.stage.view.image, loupe.sample);
                let x = (sample.at.x - r.x) / r.w * image.width as f32;
                let y = (sample.at.y - r.y) / r.h * image.height as f32;
                prop_assert_eq!((sample.x as f32, sample.y as f32), (x.floor(), y.floor()), "{step:?}");
                let there = pixel(&image.pixels, image.width, image.height, sample.x.into(), sample.y.into()).unwrap();
                prop_assert_eq!(Some(sample.color), there, "{step:?}");
                cx.collect("shown");
            }
            window.stage.desk.screen = Some(image);
        }
    })
    .cover("shown", 15.)
    .check();
}

#[tear_pbt::test]
fn a_deleted_drawing_comes_back_as_it_was() {
    let more = gens::vec(gens::frequency([
        (3, gens::constant_from(["b", "日本", "\n"]).map(|text| Command::InsertText { text: text.into(), range: None })),
        (1, gens::constant(Command::MarkText { text: "漢".into(), range: None, selected: None })),
        (1, gens::constant(Command::Act { action: Action::Color { color: 0x12_34_56 } })),
        (1, gens::constant(Command::Act { action: Action::Adjust { slider: Slider::Size, delta: 2 } })),
    ]), 0..=3);
    property((gens::vec(anything(), 1..=6), gens::option(spot()), more), |cx, (steps, reopen, more)| {
        let mut window = Window::new(unreminded());
        for step in &steps {
            window.perform(step);
        }
        if let Some(at) = reopen {
            window.act(Action::Tool { tool: Tool::Text });
            let at = window.on(at);
            window.send(Command::Press { at, clicks: 1 });
            window.send(Command::Release { at });
        }
        if window.stage.view.text.is_some() {
            for command in more {
                window.send(command);
            }
        }
        let Some(i) = window.stage.view.selected else { return };
        let shown = window.stage.document();
        let typing = window.stage.view.text.as_ref().map(|text| text.text.clone());
        window.act(Action::Delete);
        let mut left = shown.clone();
        left.shapes.remove(i as usize);
        prop_assert_eq!(window.stage.document(), left);
        prop_assert!(window.stage.view.text.is_none() && window.stage.view.selected.is_none());
        if typing.is_some_and(|text| text.trim().is_empty()) { return }
        cx.collect("deleted");
        window.act(Action::Undo);
        prop_assert_eq!(window.stage.document(), shown);
    })
    .cover("deleted", 30.)
    .check();
}

#[tear_pbt::test]
fn swatches_and_the_picker_change_what_they_show() {
    let end = gens::constant_from([End::Release, End::Escape, End::Outside, End::Act(Action::Undo), End::Act(Action::Redo)]);
    let mix = gens::tuple((gens::constant_from([Slider::Hue, Slider::Shade]), spot(), end)).map(|(slider, to, end)| Do::Slide { slider, to, end });
    let step = gens::frequency([(4, anything()), (2, gens::constant(Do::Act(Action::Picker))), (2, mix)]);
    property((gens::vec(step, 0..=10), gens::u32_range(0..=0xff_ffff)), |cx, (steps, color)| {
        let mut window = Window::new(unreminded());
        for step in &steps {
            window.perform(step);
            let view = &window.stage.view;
            let (Some(picker), Some(Some(current))) = (&view.picker, swatch(view)) else { continue };
            cx.collect("picker");
            prop_assert_eq!(picker.color, current, "{step:?}");
        }
        if window.stage.view.tool == Tool::Frame {
            window.stage.view.picker.is_none().then(|| window.act(Action::Picker));
        }
        let view = window.stage.view.clone();
        let there = swatch(&view).is_some();
        if window.covered() || !(there || view.tool == Tool::Frame) { return }
        let before = window.stage.document();
        window.act(Action::Color { color });
        let after = window.stage.document();
        if there {
            prop_assert_eq!(swatch(&window.stage.view), Some(Some(color)));
        } else {
            prop_assert_eq!(&after.shapes, &before.shapes);
        }
        for (i, (new, old)) in after.shapes.iter().zip(&before.shapes).enumerate() {
            prop_assert!(new == old || view.selected == Some(i as u64), "shape {i} changed");
        }
        window.act(Action::Picker);
        cx.collect("chosen");
        prop_assert_eq!(window.stage.view.picker.as_ref().map(|picker| picker.color), Some(color));
    })
    .cover("picker", 25.)
    .cover("chosen", 30.)
    .check();
}

#[tear_pbt::test]
fn a_reminder_answered_elsewhere_goes_away() {
    property((gens::u64_range(0..=30_000), gens::u64_range(0..=30_000), gens::bool()), |cx, (first, then, copy)| {
        let mut stage = Stage::new(60, 40);
        let asks = Settings { exports: 9, star_answered: false, ..settings() };
        stage.send(Command::Settings { settings: asks.clone() });
        stage.now += Duration::from_millis(first);
        if stage.send(Command::Tick).star { cx.collect("showing") }
        let view = stage.send(Command::Settings { settings: Settings { star_answered: true, ..asks } }).clone();
        prop_assert!(!view.star && !view.effects.contains(&Effect::AnswerStar));
        stage.now += Duration::from_millis(then);
        if copy { stage.send(Command::ImageCopied { request: 0, ok: true }); }
        prop_assert!(!stage.send(Command::Tick).star);
        prop_assert!(!stage.send(Command::Close).effects.contains(&Effect::AnswerStar));
    })
    .cover("showing", 30.)
    .check();
}

#[tear_pbt::test]
fn editors_side_by_side_do_not_notice_each_other() {
    property((gens::vec(gens::tuple((anything(), anything())), 1..=8), gens::bool()), |_, (steps, look)| {
        let (mut one, mut other, mut again) = (Window::new(unreminded()), Window::new(unreminded()), Window::new(unreminded()));
        for (step, noise) in &steps {
            one.perform(step);
            other.perform(noise);
            if look {
                one.stage.editor.view().unwrap();
                one.stage.output();
                one.stage.shown();
            }
        }
        for (step, _) in &steps {
            again.perform(step);
        }
        prop_assert_eq!(&one.stage.view, &again.stage.view);
        prop_assert_eq!(one.stage.editor.output().unwrap(), again.stage.editor.output().unwrap());
    })
    .check();
}

#[tear_pbt::test]
fn pictures_are_kept_as_long_as_undo_can_show_them() {
    let step = gens::frequency([
        (5, gens::tuple((spot(), gens::u32_range(1..=9))).map(|(at, side)| Do::Paste { at, side })),
        // Too far away for any canvas.
        (1, gens::constant(Do::Paste { at: (900_000, 900_000), side: 3 })),
        (6, gens::constant_from([Action::Undo, Action::Undo, Action::Undo, Action::Redo, Action::Delete, Action::Duplicate, Action::Rotate]).map(Do::Act)),
        (2, drawing()),
        (1, spot().map(|at| Do::Pick { at })),
    ]);
    property(gens::vec(step, 1..=14), |cx, steps| {
        let mut window = Window::new(unreminded());
        let mut pasted = 0;
        for step in &steps {
            window.perform(step);
            pasted += u64::from(matches!(step, Do::Paste { .. }));
        }
        let mut seen = BTreeSet::new();
        for action in [Action::Undo, Action::Redo] {
            for _ in 0..40 {
                for shape in window.stage.document().shapes {
                    if let Kind::Image { layer, .. } = shape.kind { seen.insert(layer); }
                }
                window.act(action);
            }
        }
        for id in 0..=pasted + 1 {
            let kept = window.stage.editor.layer(id).unwrap();
            prop_assert_eq!(kept.is_some(), seen.contains(&id), "layer {id} of {pasted}");
            if let Some(layer) = kept {
                prop_assert_eq!(layer.pixels.len(), layer.width as usize * layer.height as usize * 4);
            }
        }
        if seen.len() > 1 { cx.collect("several") }
        if (seen.len() as u64) < pasted { cx.collect("forgotten") }
    })
    .cover("several", 20.)
    .cover("forgotten", 20.)
    .check();
}

#[tear_pbt::test]
fn a_later_crop_cuts_what_the_crop_tool_shows() {
    let paste = || gens::vec(gens::tuple((spot(), gens::u32_range(1..=20))), 0..=2);
    let corners = || gens::tuple((gens::i32_range(0..=100), gens::i32_range(0..=100), gens::i32_range(0..=100), gens::i32_range(0..=100)));
    let turns = gens::vec(gens::bool(), 0..=3);
    property((paste(), corners(), paste(), turns, corners()), |cx, (first, one, then, turns, two)| {
        let mut window = Window::new(unreminded());
        let crop = |window: &mut Window, (x0, y0, x1, y1): (i32, i32, i32, i32)| {
            window.act(Action::Tool { tool: Tool::Crop });
            let whole = (window.stage.shown(), window.stage.editor.scene().unwrap().layout.visible);
            for (handle, x, y) in [(2, x0.max(x1), y0.max(y1)), (0, x0.min(x1), y0.min(y1))] {
                let from = window.stage.view.overlay.handles[handle];
                let r = window.stage.view.image;
                let to = pt((r.x + r.w * x as f32 / 100.).round(), (r.y + r.h * y as f32 / 100.).round());
                window.stage.drag(from, to);
            }
            whole
        };
        for (at, side) in first { window.perform(&Do::Paste { at, side }) }
        crop(&mut window, one);
        window.act(Action::CropDone);
        let cropped = window.stage.document().crop.is_some();
        for (at, side) in then { window.perform(&Do::Paste { at, side }) }
        for flip in turns { window.act(if flip { Action::Flip } else { Action::Rotate }); }
        let before = window.stage.document();
        let (whole, canvas) = crop(&mut window, two);
        let after = window.stage.editor.output().unwrap();
        if after.document == before { return }
        if cropped { cx.collect("twice") }
        let cut = window.stage.output();
        let seen = after.layout.visible;
        let (dx, dy) = ((seen.x - canvas.x) as i64, (seen.y - canvas.y) as i64);
        for y in 0..cut.height {
            for x in 0..cut.width {
                let (px, py) = (i64::from(x) + dx, i64::from(y) + dy);
                let inside = px >= 0 && py >= 0 && px < i64::from(whole.width) && py < i64::from(whole.height);
                let old = if inside { at(&whole, px as u32, py as u32) } else { [0; 4] };
                let new = at(&cut, x, y);
                prop_assert!(new == old || new[3] == 0 && old[3] == 0, "{new:?} for {old:?} at {x} {y}");
            }
        }
    })
    .cover("twice", 40.)
    .check();
}

/// `json` with its number at `which` written as `literal`.
fn with_number(json: &str, which: usize, literal: &str) -> Option<String> {
    let (mut spans, mut start, mut quoted) = (vec![], None, false);
    for (i, c) in json.char_indices() {
        quoted ^= c == '"';
        let digit = !quoted && matches!(c, '0'..='9' | '-' | '.' | 'e' | '+') && (start.is_some() || c != 'e');
        match (digit, start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => { spans.push(from..i); start = None }
            _ => {}
        }
    }
    let span = spans.get(which.checked_rem(spans.len())?)?.clone();
    Some(format!("{}{literal}{}", &json[..span.start], &json[span.end..]))
}

#[tear_pbt::test]
fn no_number_spoils_the_editor() {
    let bounds = Rect { x: 10., y: 60., w: 100., h: 50. };
    let commands = move |(x, y): (i32, i32)| {
        let at = pt(450. + x as f32, 420. + y as f32);
        vec![
            Command::Viewport { width: 900., height: 700., scale: 1. },
            Command::Wheel { dx: 3., dy: 4., ctrl: false },
            Command::Wheel { dx: 3., dy: 4., ctrl: true },
            Command::Press { at, clicks: 1 },
            Command::Move { at, held: Held::Left, shift: false },
            Command::Move { at, held: Held::Left, shift: true },
            Command::Release { at },
            Command::Slide { slider: Slider::Size, at, bounds },
            Command::Slide { slider: Slider::Hue, at, bounds },
            Command::Slide { slider: Slider::Shade, at, bounds },
            Command::Slide { slider: Slider::Padding, at, bounds },
            Command::SliderBounds { slider: Slider::Size, bounds },
            Command::OcrButton { inset: 4. },
            Command::Act { action: Action::Adjust { slider: Slider::Size, delta: 1 } },
            Command::Act { action: Action::Adjust { slider: Slider::Radius, delta: -1 } },
            Command::Act { action: Action::Quality { step: 5 } },
            Command::Act { action: Action::Zoom { direction: 1 } },
            Command::Act { action: Action::Aspect { index: 2 } },
        ]
    };
    let literal = gens::constant_from(["1e39", "-1e39", "3.5e38", "-3.4e38", "1e999", "1e-60", "-0.0", "0", "16777217", "9223372036854775807", "-9223372036854775808", "1.0"]);
    let step = gens::tuple((spot(), gens::usize_range(0..=17), gens::usize_range(0..=5), gens::option(literal)));
    let before = gens::vec(gens::tuple((gens::constant_from([Tool::Pen, Tool::Shapes, Tool::Redact, Tool::Step, Tool::Select, Tool::Frame, Tool::Crop]), spot(), spot())), 0..=4);
    property((before, gens::bool(), gens::vec(step, 1..=8)), |cx, (before, picker, steps)| {
        let settings = serde_json::to_vec(&unreminded()).unwrap();
        let (editor, _) = abi::call(|_, _| unsafe { enq_edit_new(60, 40, b"".as_ptr(), 0, settings.as_ptr(), settings.len(), 0) });
        let raw = |json: &str| {
            let (ok, out) = abi::call(|sink, context| unsafe { enq_edit_update(editor, 0, json.as_ptr(), json.len(), sink, context) });
            ok.then(|| serde_json::from_slice::<View>(&out).unwrap())
        };
        let send = |command: Command| raw(&serde_json::to_string(&command).unwrap()).unwrap();
        let document = || {
            let (_, out) = abi::call(|sink, context| unsafe { enq_edit_scene(editor, true, sink, context) });
            serde_json::from_slice::<Scene>(&out).unwrap().document
        };
        let near = |(x, y): (i32, i32)| pt(420. + x as f32, 398. + y as f32);
        let draw = |tool, from, to| {
            send(Command::Act { action: Action::Tool { tool } });
            send(Command::Press { at: near(from), clicks: 1 });
            send(Command::Move { at: near(to), held: Held::Left, shift: false });
            send(Command::Release { at: near(to) });
        };
        send(Command::Viewport { width: 900., height: 700., scale: 1. });
        for (tool, from, to) in before {
            draw(tool, from, to);
        }
        if picker { send(Command::Act { action: Action::Picker }); }
        for (at, which, number, literal) in steps {
            let json = serde_json::to_string(&commands(at)[which]).unwrap();
            let changed = literal.and_then(|literal| with_number(&json, number, literal));
            let odd = changed.is_some();
            let json = changed.unwrap_or(json);
            if let Some(view) = raw(&json) {
                if odd { cx.collect("accepted") }
                let r = view.image;
                prop_assert!(r.w > 0. && r.h > 0. && view.scale > 0. && [r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()), "{json}: {r:?}");
            }
            let document = document();
            prop_assert_eq!(document.echo().unwrap().as_ref(), Some(&document), "{json}");
        }
        // The window comes back, and draws where the pointer is.
        send(Command::Release { at: pt(0., 0.) });
        send(Command::Viewport { width: 900., height: 700., scale: 1. });
        send(Command::Act { action: Action::Tool { tool: Tool::Select } });
        send(Command::Act { action: Action::Reset });
        if document().frame.enabled { send(Command::Act { action: Action::FrameOn }); }
        let view = send(Command::Act { action: Action::Fit });
        if (view.width, view.height) == (60, 40) {
            cx.collect("drawn");
            let count = document().shapes.len();
            draw(Tool::Highlight, (10, 10), (30, 25));
            let Kind::Highlight { rect } = document().shapes[count].kind else { panic!("not drawn") };
            prop_assert!((rect.w - 20.).abs() < 0.6 && (rect.h - 15.).abs() < 0.6, "{rect:?}");
        }
        prop_assert!(abi::call(|_, _| unsafe { enq_edit_free(editor) }).0);
    })
    .cover("accepted", 50.)
    .cover("drawn", 60.)
    .check();
}

#[tear_pbt::test]
fn a_scaled_display_shows_whole_pixels() {
    let scale = gens::constant_from([1., 1.25, 1.5, 1.75, 2., 2.25, 3.]);
    let window = gens::tuple((gens::i32_range(200..=1600), gens::i32_range(200..=1000)));
    let side = || gens::u32_range(1..=700);
    let dot = || gens::tuple((gens::u32_range(0..=699), gens::u32_range(0..=699)));
    let pan = gens::tuple((gens::i32_range(-90..=90), gens::i32_range(-90..=90)));
    property((scale, window, side(), side(), pan, dot(), dot()), |cx, (scale, (w, h), width, height, pan, a, b)| {
        let mut stage = Stage::blank(width, height);
        let whole = |v: f32| (v * scale - (v * scale).round()).abs() < 0.01;
        let fitted = stage.send(Command::Viewport { width: w as f32, height: h as f32, scale }).clone();
        let r = fitted.image;
        prop_assert!([r.x, r.y, r.w, r.h].into_iter().all(whole), "{r:?} at {scale}");
        prop_assert!(r.w * scale < width as f32 + 0.01 && r.h * scale < height as f32 + 0.01, "enlarged: {r:?}");
        let full = |view: &View| (view.image.w * scale - width as f32).abs() < 0.01 && (view.image.h * scale - height as f32).abs() < 0.01;
        if full(&fitted) { cx.collect("fits") } else { cx.collect("smaller") }

        stage.act(Action::Actual);
        stage.act(Action::Tool { tool: Tool::Pen });
        stage.send(Command::Wheel { dx: pan.0 as f32, dy: pan.1 as f32, ctrl: false });
        let r = stage.view.image;
        prop_assert!(full(&stage.view) && stage.view.zoom_label == "100%", "{r:?} {}", stage.view.zoom_label);
        prop_assert!([r.x, r.y].into_iter().all(whole), "{r:?} at {scale}");

        // The middle of a painted pixel, as a mouse gives it.
        let near = |(x, y): (u32, u32)| (x % width, y % height);
        let middle = |(x, y): (u32, u32)| pt(r.x + (x as f32 + 0.5) / scale, r.y + (y as f32 + 0.5) / scale);
        let (a, b) = (near(a), near(b));
        stage.act(Action::Tool { tool: Tool::Highlight });
        let (from, to) = (middle(a), middle(b));
        stage.drag(from, to);
        if let Some(shape) = stage.document().shapes.first() {
            cx.collect("drawn");
            let Kind::Highlight { rect } = shape.kind else { panic!("{shape:?}") };
            let expected = (a.0.min(b.0) as f32 + 0.5, a.1.min(b.1) as f32 + 0.5, a.0.abs_diff(b.0) as f32, a.1.abs_diff(b.1) as f32);
            let off = [rect.x - expected.0, rect.y - expected.1, rect.w - expected.2, rect.h - expected.3];
            prop_assert!(off.iter().all(|v| v.abs() < 0.02), "{rect:?} for {expected:?}");
        }
        stage.desk.screen = Some(enquadre_core::render::Image { width, height, pixels: picture(width, height, 1) });
        stage.act(Action::Tool { tool: Tool::ColorPicker });
        let view = stage.send(Command::Move { at: from, held: Held::None, shift: false });
        if from.y > HEADER {
            cx.collect("sampled");
            let sample = view.loupe.as_ref().unwrap().sample;
            prop_assert_eq!((sample.x, sample.y), a);
        }
    })
    .cover("fits", 10.)
    .cover("smaller", 10.)
    .cover("drawn", 40.)
    .cover("sampled", 40.)
    .check();
}
