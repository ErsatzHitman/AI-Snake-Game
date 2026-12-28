//! Nothing happens behind the person's back: what the window doesn't show doesn't change, what can't be styled makes
//! no undo step, what only the host has to say changes nothing, and the document stays in its ranges.

mod edit_support;

use edit_support::{window::*, *};
use enquadre_core::{
    edit::{Action, Command, DiscardChoice, Effect, Held, PreviewMode, Settings, ShapeTool, Slider, Tool, TrayItem, View},
    model::{Document, Kind, Rect, RedactStyle, Rgb, Shape, Size, pt},
};
use tear_pbt::prelude::*;

fn quiet() -> Settings {
    Settings { confirm_discard: false, ..settings() }
}

fn stroke(key: &str, ctrl: bool) -> Command {
    Command::Key { key: key.into(), ctrl, shift: false, alt: false, text: None }
}

/// An outline is where its stroke is, and within reach of the pointer on both sides of it. Nowhere else.
#[tear_pbt::test]
fn an_outline_is_hit_all_along_its_stroke() {
    let place = || gens::i32_range(-20..=20);
    let side = || gens::i32_range(0..=40);
    property((place(), place(), side(), side(), gens::i32_range(1..=12), gens::i32_range(0..=7)), |cx, (x, y, w, h, size, tolerance)| {
        let rect = Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 };
        let shape = Shape { kind: Kind::Rectangle { rect, fill: None }, crop_with_source: false, color: Rgb { r: 0, g: 0, b: 0 }, size: size as f32 };
        // In half pixels, so that everything is whole.
        let reach = size + 2 * tolerance;
        let open = w.min(h) > reach;
        cx.collect(if open { "open" } else { "all stroke" });
        let far = |v: i32, side: i32| -v.min(2 * side - v);
        // Where something begins or ends, and one half pixel beside it.
        let edges = |side: i32| {
            let ends = [0, 2 * side, reach, -reach, 2 * side - reach, 2 * side + reach, side];
            ends.into_iter().flat_map(|v| [v - 1, v, v + 1]).collect::<std::collections::BTreeSet<_>>()
        };
        for py in edges(h) {
            for px in edges(w) {
                // How far outside the box, and how far inside when negative.
                let away = far(px, w).max(far(py, h));
                let at = pt(rect.x + px as f32 / 2., rect.y + py as f32 / 2.);
                let hit = shape.hit(at, tolerance as f32, Size::default()).unwrap().unwrap();
                // The inner edge isn't the stroke's any more, as in the original.
                prop_assert_eq!(hit, away <= reach && !(open && away <= -reach), "at {at:?}, {away} half pixels from the outline of {rect:?} with reach {reach}");
            }
        }
    })
    .cover("all stroke", 20.)
    .cover("open", 20.)
    .check();
}

/// Keys that work on the selection need one that is on screen.
#[tear_pbt::test]
fn keys_never_change_a_drawing_that_does_not_look_selected() {
    let tools = gens::frequency([
        (3, gens::constant(Action::Picker)),
        (3, gens::constant(Action::SampleColor)),
        (3, any_tool()),
        (2, gens::constant(Action::Tool { tool: Tool::ColorPicker })),
        (2, button()),
    ]);
    let keys = gens::constant_from([("left", false), ("down", false), ("delete", false), ("backspace", false), ("d", true), ("]", true), ("[", true)]);
    let drawings = gens::vec(gens::frequency([(4, drawing()), (1, anything())]), 1..=3);
    property((drawings, gens::vec(tools, 0..=5), keys), |cx, (drawings, tools, (key, ctrl))| {
        let mut window = Window::new(quiet());
        for step in drawings.iter().cloned().chain(tools.into_iter().map(Do::Act)) {
            window.perform(&step);
        }
        let view = &window.stage.view;
        if view.overlay.outline.is_some() || view.text.is_some() || window.covered() { return }
        cx.collect("nothing selected");
        if view.tool == Tool::ColorPicker { cx.collect("color picker") }
        let before = window.stage.document();
        window.send(stroke(key, ctrl));
        prop_assert_eq!(window.stage.document(), before);
    })
    .cover("nothing selected", 15.)
    .cover("color picker", 5.)
    .check();
}

/// The styles of a drawing, as the tray lists them.
fn styles(view: &View) -> Vec<&TrayItem> {
    view.tray.iter().filter(|item| matches!(item, TrayItem::Swatches { .. } | TrayItem::Slider { .. } | TrayItem::Redact { .. })).collect()
}

/// Undo never takes back something nobody could see.
#[tear_pbt::test]
fn a_style_a_drawing_does_not_have_makes_no_undo_step() {
    #[derive(Clone, Copy, Debug)]
    enum Of { Tool(Tool, ShapeTool), Text, Picture }
    let of = gens::constant_from([
        Of::Tool(Tool::Pen, ShapeTool::Line), Of::Tool(Tool::Arrow, ShapeTool::Line), Of::Tool(Tool::Shapes, ShapeTool::Rectangle),
        Of::Tool(Tool::Shapes, ShapeTool::Circle), Of::Tool(Tool::Shapes, ShapeTool::Line), Of::Tool(Tool::Highlight, ShapeTool::Line),
        Of::Tool(Tool::Redact, ShapeTool::Line), Of::Tool(Tool::Spotlight, ShapeTool::Line), Of::Tool(Tool::Step, ShapeTool::Line), Of::Text, Of::Picture,
    ]);
    let change = gens::one_of([
        gens::u32_range(0..=0xff_ffff).map(|color| Action::Color { color }),
        gens::tuple((gens::constant_from([Slider::Size, Slider::Strength]), gens::constant_from([-4, 4, 9]))).map(|(slider, delta)| Action::Adjust { slider, delta }),
        gens::constant_from([RedactStyle::Black, RedactStyle::Blur]).map(|style| Action::Style { style }),
        gens::constant_from([Action::ClearFill, Action::EditFill { on: true }, Action::Outside { on: true }]),
    ]);
    property((of, gens::vec(change, 1..=5)), |cx, (of, changes)| {
        let mut window = Window::new(quiet());
        match of {
            Of::Tool(tool, shape) => window.perform(&Do::Draw { tool, shape, from: (5, 5), to: (40, 30) }),
            Of::Text => {
                window.perform(&Do::Write { at: (5, 5), text: "a" });
                window.key("escape");
            }
            Of::Picture => window.perform(&Do::Paste { at: (20, 20), side: 9 }),
        }
        prop_assert!(window.stage.view.selected.is_some());
        for change in changes {
            let (before, seen) = (window.stage.document(), window.stage.view.clone());
            window.act(change);
            if window.stage.document() == before { continue }
            cx.collect("changed");
            prop_assert!(styles(&window.stage.view) != styles(&seen), "{change:?} changed {of:?} unseen");
        }
    })
    .cover("changed", 30.)
    .check();
}

/// What the host reports on its own, or a look that ends where it began.
fn news() -> Gen<Vec<Command>> {
    let twice = |action| vec![Command::Act { action }, Command::Act { action }];
    gens::constant_from([
        vec![Command::Tick],
        vec![Command::Settings { settings: quiet() }],
        vec![Command::Viewport { width: 900., height: 700., scale: 1. }],
        vec![Command::Viewport { width: 300., height: 900., scale: 2. }, Command::Viewport { width: 900., height: 700., scale: 1. }],
        vec![Command::SliderBounds { slider: Slider::Size, bounds: Rect { x: 3., y: 3., w: 3., h: 3. } }],
        vec![Command::OcrButton { inset: 90. }],
        vec![Command::Confirm { label: "Copied text".into() }],
        vec![Command::ImageCopied { request: 0, ok: true }],
        vec![Command::ImageSaved { snapshot: 99, ask: false, ok: true }],
        vec![Command::UnmarkText, Command::BlurHex],
        vec![Command::Move { at: pt(1., 1.), held: Held::None, shift: true }, Command::Release { at: pt(9., 90.) }],
        vec![Command::Act { action: Action::CopyColor { color: 7 } }],
        vec![Command::Act { action: Action::StarDismiss }],
        vec![Command::Act { action: Action::Paste }],
        twice(Action::Shortcuts),
        twice(Action::FormatMenu),
    ])
}

fn still(view: &View) -> View {
    let mut view = view.clone();
    (view.revision, view.wake, view.notice, view.copied, view.handled, view.loupe) = (0, None, None, false, false, None);
    view.effects.clear();
    view
}

#[tear_pbt::test]
fn news_from_the_host_changes_nothing_the_person_did() {
    let steps = gens::vec(gens::tuple((anything(), gens::frequency([(1, gens::constant(vec![])), (2, news())]))), 1..=10);
    property(steps, |cx, steps| {
        let (mut quiet_one, mut busy) = (Window::new(quiet()), Window::new(quiet()));
        for window in [&mut quiet_one, &mut busy] {
            window.act(Action::Fit); // stores the preferences for the first time
        }
        for (step, news) in &steps {
            quiet_one.perform(step);
            busy.perform(step);
            // The pipette follows the pointer.
            if busy.stage.view.tool == Tool::ColorPicker || busy.covered() { continue }
            for command in news {
                cx.collect("news");
                busy.send(command.clone());
            }
            let at = pt(500., 400.);
            for window in [&mut quiet_one, &mut busy] {
                window.send(Command::Move { at, held: Held::None, shift: false });
            }
            prop_assert_eq!(busy.stage.document(), quiet_one.stage.document(), "after {news:?}");
            prop_assert_eq!(still(&busy.stage.view), still(&quiet_one.stage.view), "after {news:?}");
        }
        prop_assert_eq!(&busy.line, &quiet_one.line);
        while quiet_one.stage.view.can_undo {
            prop_assert!(busy.stage.view.can_undo);
            quiet_one.act(Action::Undo);
            busy.act(Action::Undo);
            prop_assert_eq!(busy.stage.document(), quiet_one.stage.document());
        }
        prop_assert!(!busy.stage.view.can_undo);
    })
    .cover("news", 60.)
    .check();
}

/// Only the answer to a question closes the window, and only when it was asked.
#[tear_pbt::test]
fn an_answer_without_a_question_closes_nothing() {
    property(gens::vec(anything(), 0..=5), |cx, steps| {
        let mut window = Window::new(settings());
        for step in &steps {
            window.perform(step);
        }
        let asked = window.stage.view.discard.is_some();
        let before = window.stage.view.clone();
        let view = window.send(Command::Discard { choice: DiscardChoice::Discard });
        prop_assert_eq!(view.effects.contains(&Effect::CloseWindow), asked);
        if before.unsaved && !asked { cx.collect("unsaved") }
    })
    .cover("unsaved", 30.)
    .check();
}

fn in_range(cx: &mut PropCx, document: &Document, size: (f32, f32), typing: bool) {
    let whole = |v: f32| v.fract() == 0.;
    prop_assert!(document.turns < 4);
    let (w, h) = if document.turns % 2 == 1 { (size.1, size.0) } else { size };
    for r in document.crop.iter().chain(&document.source_clip) {
        cx.collect("crop");
        prop_assert!([r.x, r.y, r.w, r.h].into_iter().all(whole) && r.w >= 1. && r.h >= 1., "{r:?}");
        prop_assert!(r.w <= 16_384_f32.max(2. * w.max(h)) && r.h <= 16_384_f32.max(2. * w.max(h)), "{r:?}");
    }
    prop_assert!(document.crop != Some(Rect { x: 0., y: 0., w, h }), "a crop to the whole image");
    if let (Some(clip), Some(crop)) = (&document.source_clip, &document.crop) {
        // Pictures only ever extend what a crop left.
        prop_assert!(crop.x <= clip.x && crop.y <= clip.y && crop.x + crop.w >= clip.x + clip.w && crop.y + crop.h >= clip.y + clip.h, "{clip:?} {crop:?}");
    }
    let frame = &document.frame;
    prop_assert!((0. ..=400.).contains(&frame.padding) && whole(frame.padding) && (0. ..=120.).contains(&frame.radius) && whole(frame.radius), "{frame:?}");
    for shape in &document.shapes {
        match &shape.kind {
            Kind::Image { rect, .. } => prop_assert!(rect.w > 0. && rect.h > 0., "{shape:?}"),
            Kind::Text { text, .. } => prop_assert!(typing || !text.trim().is_empty(), "an empty text"),
            Kind::Pen { points } => prop_assert!(!points.is_empty()),
            Kind::Circle { rect, .. } => prop_assert!((rect.w - rect.h).abs() <= 0.01, "{rect:?}"),
            Kind::Redact { strength, .. } => prop_assert!((0. ..=1.).contains(strength)),
            Kind::Step { number, .. } => prop_assert!(*number > 0),
            _ => {}
        }
        prop_assert!(matches!(shape.kind, Kind::Image { .. }) || (1. ..=24.).contains(&shape.size) && whole(shape.size), "{shape:?}");
        prop_assert!(!shape.crop_with_source || matches!(shape.kind, Kind::Image { .. } | Kind::Text { .. }), "{shape:?}");
    }
}

#[tear_pbt::test]
fn the_document_stays_in_its_ranges() {
    let crop = gens::tuple((spot(), spot())).map(|(from, to)| Do::Draw { tool: Tool::Crop, shape: ShapeTool::Line, from, to });
    let aspect = gens::u64_range(0..=6).map(|index| Do::Act(Action::Aspect { index }));
    let turn = gens::constant_from([Action::Rotate, Action::Flip, Action::Reset, Action::Undo, Action::Redo]).map(Do::Act);
    let step = gens::frequency([(6, anything()), (3, crop), (1, aspect), (3, turn)]);
    property(gens::vec(step, 1..=14), |cx, steps| {
        let mut window = Window::new(quiet());
        for step in &steps {
            window.perform(step);
            let view = window.stage.view.clone();
            in_range(cx, &window.stage.document(), (60., 40.), view.text.is_some());
            // Nothing is held between the steps.
            prop_assert_eq!(view.preview, PreviewMode::None);
            let arranged = view.tray.iter().any(|item| matches!(item, TrayItem::Arrange));
            prop_assert_eq!(arranged, view.overlay.outline.is_some(), "{step:?}");
            prop_assert!(view.selected.is_some() == view.overlay.outline.is_some() || view.tool == Tool::ColorPicker, "{step:?}");
        }
    })
    .cover("crop", 40.)
    .check();
}

/// A text shows something when it has a character that isn't white space, in any script.
#[tear_pbt::test]
fn a_text_stays_when_it_shows_something() {
    let blank = gens::constant_from([
        '\t', '\n', '\u{b}', '\u{c}', '\r', ' ', '\u{85}', '\u{a0}', '\u{1680}', '\u{2000}', '\u{2009}', '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}',
    ]);
    // Their neighbours, which aren't.
    let near = gens::constant_from(['\u{8}', '\u{1f}', '!', '\u{84}', '\u{86}', '\u{9f}', '\u{a1}', '\u{180e}', '\u{1fff}', '\u{200b}', '\u{2030}', '\u{2060}', '\u{3001}', '\u{feff}']);
    let any = gens::u32_range(1..=0x10_ffff).map(|c| char::from_u32(c).unwrap_or('x'));
    let letter = gens::frequency([(8, blank), (1, near), (1, any)]);
    property(gens::vec(letter, 0..=4), |cx, letters| {
        let text: String = letters.iter().collect();
        let mut window = Window::new(quiet());
        window.act(Action::Tool { tool: Tool::Text });
        let at = window.on((20, 20));
        window.send(Command::Press { at, clicks: 1 });
        window.send(Command::Release { at });
        window.send(Command::InsertText { text: text.clone(), range: None });
        window.key("escape");
        let shows = letters.iter().any(|c| !c.is_whitespace());
        cx.collect(if shows { "shows" } else { "blank" });
        prop_assert_eq!(window.stage.document().shapes.len(), shows as usize, "{text:?}");
        prop_assert_eq!(window.stage.view.can_undo, shows);
    })
    .cover("shows", 20.)
    .cover("blank", 20.)
    .check();
}

#[tear_pbt::test]
fn the_same_steps_give_the_same_editor() {
    property(gens::vec(anything(), 1..=8), |_, steps| {
        let run = || {
            let mut window = Window::new(quiet());
            for step in &steps {
                window.perform(step);
            }
            (window.stage.document(), window.stage.view, window.line)
        };
        prop_assert!(run() == run());
    })
    .check();
}
