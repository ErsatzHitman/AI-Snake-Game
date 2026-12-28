//! A small window and the things a person does in it.

use super::*;
use enquadre_core::edit::{Effect, Format, ShapeTool, Slider};

/// Something a person does in a small window.
#[derive(Clone, Debug)]
pub enum Do {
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
pub enum End { Release, Escape, Outside, Act(Action) }

pub fn spot() -> Gen<(i32, i32)> {
    gens::tuple((gens::i32_range(-10..=70), gens::i32_range(-10..=50)))
}

pub fn drawing() -> Gen<Do> {
    let tool = gens::constant_from([
        Tool::Pen, Tool::Arrow, Tool::Shapes, Tool::Shapes, Tool::Highlight, Tool::Redact, Tool::Redact, Tool::Step, Tool::Spotlight,
    ]);
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    gens::tuple((tool, shape, spot(), spot())).map(|(tool, shape, from, to)| Do::Draw { tool, shape, from, to })
}

pub fn any_tool() -> Gen<Action> {
    gens::constant_from([
        Tool::Select, Tool::Select, Tool::Pen, Tool::Highlight, Tool::Arrow, Tool::Shapes, Tool::Text, Tool::Redact, Tool::Crop, Tool::Frame, Tool::Frame,
        Tool::Step, Tool::ColorPicker,
    ])
    .map(|tool| Action::Tool { tool })
}

pub fn button() -> Gen<Action> {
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

pub fn sliding() -> Gen<Do> {
    let slider = gens::constant_from([Slider::Size, Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius, Slider::Hue, Slider::Shade]);
    let end = gens::frequency([
        (4, gens::constant(End::Release)), (3, gens::constant(End::Escape)), (1, gens::constant(End::Outside)),
        (1, gens::constant_from([Action::Undo, Action::Copy, Action::Rotate, Action::Fit]).map(End::Act)),
    ]);
    let to = gens::tuple((gens::i32_range(-10..=110), gens::i32_range(-10..=110)));
    gens::tuple((slider, to, end)).map(|(slider, to, end)| Do::Slide { slider, to, end })
}

pub fn anything() -> Gen<Do> {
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
pub struct Window {
    pub stage: Stage,
    pub line: String,
}

impl Window {
    pub fn new(settings: Settings) -> Self {
        let mut stage = Stage::new(60, 40);
        stage.editor = Editor::new(60, 40, "", &settings, Duration::ZERO).unwrap().unwrap();
        let mut window = Self { stage, line: String::new() };
        window.send(Command::Viewport { width: 900., height: 700., scale: 1. });
        window
    }

    pub fn note(&mut self) {
        for effect in &self.stage.view.effects {
            if let Effect::StorePrefs { line } = effect {
                self.line = line.clone();
            }
        }
    }

    pub fn send(&mut self, command: Command) -> &View {
        self.stage.now += Duration::from_millis(50);
        self.stage.send(command);
        self.note();
        &self.stage.view
    }

    pub fn act(&mut self, action: Action) -> &View {
        self.send(Command::Act { action })
    }

    pub fn key(&mut self, key: &str) -> &View {
        self.send(Command::Key { key: key.into(), ctrl: false, shift: false, alt: false, text: (key.len() == 1).then(|| key.into()) })
    }

    pub fn on(&self, at: (i32, i32)) -> Pt {
        self.stage.on(at.0 as f32, at.1 as f32)
    }

    pub fn covered(&self) -> bool {
        self.stage.view.discard.is_some() || self.stage.view.ocr.is_some() || self.stage.view.shortcuts
    }

    /// Whether the slider is on screen.
    pub fn has(&self, slider: Slider) -> bool {
        if matches!(slider, Slider::Hue | Slider::Shade) {
            return self.stage.view.picker.is_some();
        }
        self.stage.view.tray.iter().any(|item| matches!(item, TrayItem::Slider { slider: s, .. } if *s == slider))
    }

    /// Whether there is a button for `action` now.
    pub fn offers(&self, action: &Action) -> bool {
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

    pub fn slide(&mut self, slider: Slider, to: (i32, i32)) {
        let bounds = Rect { x: 0., y: 0., w: 100., h: 100. };
        self.send(Command::Slide { slider, at: pt(50., 50.), bounds });
        self.send(Command::Move { at: pt(to.0 as f32, to.1 as f32), held: Held::Left, shift: false });
    }

    pub fn perform(&mut self, step: &Do) {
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
