//! The editor session as the window drives it, with anything a window could send.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{
        Action, Command, DiscardChoice, Editor, Effect, Format, HEADER, Held, OcrEngine, PreviewMode, ShapeTool, Slider, Span, TextSize, Tool,
        TrayItem, View, preferred_size,
    },
    model::{Background, Frame, Rect, Size, pt},
};
use std::{ffi::c_void, time::Duration};
use tear_pbt::prelude::*;

unsafe extern "C" {
    fn enq_edit_new(width: u32, height: u32, prefs: *const u8, prefs_len: usize, settings: *const u8, settings_len: usize, now: u64) -> u64;
    fn enq_edit_free(handle: u64) -> bool;
    fn enq_edit_update(handle: u64, now: u64, json: *const u8, len: usize, sink: abi::Sink, context: *mut c_void) -> bool;
    fn enq_edit_text_marks(handle: u64, json: *const u8, len: usize, sink: abi::Sink, context: *mut c_void) -> bool;
}

fn tool() -> Gen<Tool> {
    gens::constant_from([
        Tool::Step, Tool::Select, Tool::Pen, Tool::Highlight, Tool::Arrow, Tool::Shapes, Tool::Text, Tool::Redact, Tool::Crop, Tool::Frame,
        Tool::Spotlight, Tool::ColorPicker,
    ])
}

fn slider() -> Gen<Slider> {
    gens::constant_from([Slider::Size, Slider::Strength, Slider::Padding, Slider::Radius, Slider::Hue, Slider::Shade])
}

fn engine() -> Gen<OcrEngine> {
    gens::constant_from([OcrEngine::System, OcrEngine::Paddle])
}

fn wild_step() -> Gen<i64> {
    gens::frequency([(6, gens::i64_range(-3..=3)), (1, gens::constant_from([i64::MIN, i64::MIN + 1, i64::MAX, 1 << 40]))])
}

fn wild_index() -> Gen<u64> {
    gens::frequency([(6, gens::u64_range(0..=12)), (1, gens::constant_from([u64::MAX, 1 << 63, 1 << 32]))])
}

fn wild_color() -> Gen<u32> {
    gens::frequency([(4, gens::u32_range(0..=0xff_ffff)), (1, gens::constant_from([u32::MAX, 0x0100_0000]))])
}

fn action() -> Gen<Action> {
    let plain = gens::constant_from([
        Action::Paste, Action::CopyText, Action::Undo, Action::Undo, Action::Redo, Action::Copy, Action::Save, Action::SaveAs,
        Action::FormatMenu, Action::Shortcuts, Action::Repository, Action::StarGitHub, Action::StarDismiss, Action::Fit, Action::Actual,
        Action::Rotate, Action::Rotate, Action::Flip, Action::Reset, Action::ClearFill, Action::Picker, Action::SampleColor, Action::CropDone,
        Action::FrameOn, Action::Shadow, Action::Forward, Action::Backward, Action::Duplicate, Action::Delete,
    ]);
    gens::frequency([
        (8, plain),
        (4, tool().map(|tool| Action::Tool { tool })),
        (1, gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]).map(|shape| Action::Shape { shape })),
        (1, engine().map(|engine| Action::ReadText { engine })),
        (1, gens::constant_from([Format::Png, Format::Jpeg, Format::Webp]).map(|format| Action::SetFormat { format })),
        (1, wild_step().map(|step| Action::Quality { step })),
        (2, wild_step().map(|direction| Action::Zoom { direction })),
        (2, wild_color().map(|color| Action::Color { color })),
        (1, gens::bool().map(|on| Action::EditFill { on })),
        (1, wild_color().map(|color| Action::CopyColor { color })),
        (1, style().map(|style| Action::Style { style })),
        (1, gens::bool().map(|on| Action::Outside { on })),
        (1, wild_index().map(|stop| Action::GradientStop { stop })),
        (1, wild_index().map(|index| Action::Aspect { index })),
        (2, background().map(|background| Action::Background { background })),
        (2, gens::tuple((slider(), wild_step())).map(|(slider, delta)| Action::Adjust { slider, delta })),
    ])
}

fn span() -> Gen<Option<Span>> {
    gens::option(gens::tuple((wild_index(), wild_index())).map(|(start, end)| Span { start, end }))
}

fn key() -> Gen<Command> {
    let name = gens::constant_from([
        "escape", "enter", "space", "tab", "backspace", "delete", "left", "right", "up", "down", "home", "end", "a", "c", "v", "s", "e", "z",
        "y", "d", "]", "[", "0", "1", "=", "+", "-", "f", "r", "?", "/", "#", "", "é", "😀", "f13",
    ]);
    let held = gens::frequency([(5, gens::constant((false, false, false))), (4, gens::tuple((gens::bool(), gens::bool(), gens::bool())))]);
    gens::tuple((name, held, gens::option(words())))
        .map(|(key, (ctrl, shift, alt), text)| Command::Key { key: key.into(), ctrl, shift, alt, text })
}

fn stage_point() -> Gen<enquadre_core::model::Pt> {
    let near = gens::tuple((gens::i32_range(400..=700), gens::i32_range(60..=500))).map(|(x, y)| pt(x as f32, y as f32));
    gens::frequency([(6, near), (1, point(wild))])
}

fn command() -> Gen<Command> {
    let held = gens::frequency([(6, gens::constant(Held::Left)), (2, gens::constant(Held::None)), (1, gens::constant(Held::Other))]);
    let moved = gens::tuple((stage_point(), held, gens::bool())).map(|(at, held, shift)| Command::Move { at, held, shift });
    let window = gens::tuple((wild(), wild(), wild())).map(|(width, height, scale)| Command::Viewport { width, height, scale });
    let answer = gens::tuple((words(), wild(), wild(), wild(), gens::option(wild_index()), gens::option(wild_color())))
        .map(|(text, font_size, w, h, caret, color)| Command::Answer { sizes: vec![TextSize { text, font_size, size: Size { w, h } }], caret, color });
    gens::frequency([
        (6, action().map(|action| Command::Act { action })),
        (6, gens::tuple((stage_point(), gens::u32_range(1..=3))).map(|(at, clicks)| Command::Press { at, clicks })),
        (8, moved),
        (4, stage_point().map(|at| Command::Release { at })),
        (4, key()),
        (3, gens::tuple((words(), span())).map(|(text, range)| Command::InsertText { text, range })),
        (3, gens::tuple((words(), span(), span())).map(|(text, range, selected)| Command::MarkText { text, range, selected })),
        (1, window),
        (2, gens::tuple((wild(), wild(), gens::bool())).map(|(dx, dy, ctrl)| Command::Wheel { dx, dy, ctrl })),
        (2, gens::tuple((slider(), point(wild), rect(wild))).map(|(slider, at, bounds)| Command::Slide { slider, at, bounds })),
        (1, gens::tuple((slider(), rect(wild))).map(|(slider, bounds)| Command::SliderBounds { slider, bounds })),
        (1, words().map(|text| Command::PastedText { text })),
        (1, gens::one_of([words(), gens::constant_from(["#fff", "12 34 56", "#12345678", "abcdef"]).map(String::from)]).map(|text| Command::PastedHex { text })),
        (1, gens::constant_from([Command::Tick, Command::UnmarkText, Command::PressHex, Command::BlurHex, Command::DismissOcr, Command::Close])),
        (1, gens::constant_from([DiscardChoice::Cancel, DiscardChoice::Discard]).map(|choice| Command::Discard { choice })),
        (1, wild().map(|inset| Command::OcrButton { inset })),
        (1, gens::tuple((wild_index(), gens::bool())).map(|(request, ok)| Command::ImageCopied { request, ok })),
        (1, gens::tuple((wild_index(), gens::bool(), gens::bool())).map(|(snapshot, ask, ok)| Command::ImageSaved { snapshot, ask, ok })),
        (1, gens::tuple((wild_index(), engine(), gens::option(words()), gens::option(words())))
            .map(|(request, engine, text, error)| Command::TextRead { request, engine, text, error })),
        (1, words().map(|label| Command::Confirm { label })),
        (1, answer),
    ])
}

/// Commands as a person's gestures give them, and any others between.
fn commands() -> Gen<Vec<Command>> {
    let spot = || gens::tuple((gens::i32_range(420..=660), gens::i32_range(180..=420))).map(|(x, y)| pt(x as f32, y as f32));
    let drag = gens::tuple((tool(), spot(), spot(), command())).map(|(tool, from, to, odd)| {
        vec![
            Command::Act { action: Action::Tool { tool } },
            Command::Press { at: from, clicks: 1 },
            odd,
            Command::Move { at: to, held: Held::Left, shift: false },
            Command::Release { at: to },
        ]
    });
    let write = gens::tuple((spot(), words(), command())).map(|(at, text, odd)| {
        vec![
            Command::Act { action: Action::Tool { tool: Tool::Text } },
            Command::Press { at, clicks: 1 },
            Command::Release { at },
            Command::InsertText { text, range: None },
            odd,
        ]
    });
    let part = gens::frequency([(6, command().map(|command| vec![command])), (2, drag), (2, write)]);
    gens::vec(part, 0..=24).map(|parts| parts.concat())
}

/// What must hold of any view, whatever came before.
fn sound(cx: &mut PropCx, stage: &Stage, view: &View) {
    let scene = stage.editor.output().unwrap();
    let document = &scene.document;
    prop_assert!(view.selected.is_none_or(|i| i < document.shapes.len() as u64), "{:?} of {}", view.selected, document.shapes.len());
    prop_assert!(view.width > 0 && view.height > 0 && view.image.w > 0. && view.image.h > 0. && view.scale > 0.);
    prop_assert!((10..=100).contains(&view.quality));
    prop_assert_eq!(document.echo().unwrap().as_ref(), Some(document));
    if let Some(picker) = &view.picker {
        prop_assert!([picker.hsv.h, picker.hsv.s, picker.hsv.v].iter().all(|v| (0. ..=1.).contains(v)), "{picker:?}");
        prop_assert!(picker.color <= 0xff_ffff && picker.hex.len() <= 7);
    }
    for item in &view.tray {
        if let TrayItem::Slider { position, .. } = item {
            prop_assert!((0. ..=1.).contains(position), "{item:?}");
        }
    }
    let Some(text) = &view.text else { return };
    cx.collect("typing");
    let units = text.text.encode_utf16().count() as u64;
    for (span, wide) in [(Some(text.selected), Some(text.selected_utf16)), (text.marked, text.marked_utf16)] {
        prop_assert_eq!(span.is_some(), wide.is_some());
        let (Some(span), Some(wide)) = (span, wide) else { continue };
        prop_assert!(wide.start <= wide.end && wide.end <= units);
        let covered = text.text.get(span.start as usize..span.end as usize).expect("a range of whole characters");
        prop_assert_eq!(covered.encode_utf16().count() as u64, wide.end - wide.start);
    }
}

#[tear_pbt::test]
fn no_sequence_of_commands_breaks_the_editor() {
    let size = || gens::frequency([(6, gens::u32_range(20..=300)), (1, gens::constant_from([1, 2, 65_535, 16_777_216]))]);
    property((size(), size(), commands()), |cx, (width, height, commands)| {
        let mut stage = Stage::new(1, 1);
        stage.editor = Editor::new(width, height, "", &settings(), Duration::ZERO).unwrap().unwrap();
        stage.view = stage.editor.view().unwrap();
        for command in commands {
            stage.now += Duration::from_millis(700);
            let before = (stage.editor.view().unwrap(), stage.editor.output().unwrap());
            match stage.editor.update(stage.now, &command, &mut stage.desk).unwrap() {
                Some(view) => {
                    prop_assert!(view.revision >= before.0.revision);
                    sound(cx, &stage, &view);
                }
                None => {
                    cx.collect("refused");
                    prop_assert_eq!((stage.editor.view().unwrap(), stage.editor.output().unwrap()), before, "{command:?}");
                }
            }
            if stage.editor.output().unwrap().document.shapes.len() > 1 {
                cx.collect("shapes");
            }
        }
    })
    .cover("typing", 10.)
    .cover("shapes", 20.)
    .cover("refused", 5.)
    .check();
}

#[tear_pbt::test]
fn broken_commands_change_nothing() {
    let commands = gens::vec(mangled(command().map(|command| serde_json::to_vec(&command).unwrap())), 1..=12);
    property((commands, gens::u64_range(0..=u64::MAX)), |cx, (commands, now)| {
        let settings = serde_json::to_vec(&settings()).unwrap();
        let (editor, _) = abi::call(|_, _| unsafe { enq_edit_new(90, 60, b"".as_ptr(), 0, settings.as_ptr(), settings.len(), now) });
        for json in commands {
            let (ok, out) = abi::call(|sink, context| unsafe { enq_edit_update(editor, now, json.as_ptr(), json.len(), sink, context) });
            cx.collect(if ok { "accepted" } else { "refused" });
            prop_assert_eq!(ok, !out.is_empty());
            if ok {
                serde_json::from_slice::<View>(&out).unwrap();
            }
            abi::call(|sink, context| unsafe { enq_edit_text_marks(editor, json.as_ptr(), json.len(), sink, context) });
        }
        prop_assert!(abi::call(|_, _| unsafe { enq_edit_free(editor) }).0);
        let late = b"\"Tick\"";
        prop_assert!(!abi::call(|sink, context| unsafe { enq_edit_update(editor, now, late.as_ptr(), late.len(), sink, context) }).0);
    })
    .cover("accepted", 10.)
    .cover("refused", 40.)
    .check();
}

fn prefs() -> Gen<Vec<u8>> {
    let name = gens::constant_from(["tool", "shape", "color", "highlight", "fill", "text-bg", "size", "strength", "redact", "format", "", "x"]);
    let value = gens::one_of([
        gens::constant_from(["0", "3", "-1", "99999999999999999999", "ffffffff", "zz", "NaN", "inf", "-inf", "1e40", "=", "", "00ff00", "é"]).map(String::from),
        gens::u32_range(0..=u32::MAX).map(|v| format!("{v:x}")),
        words(),
    ]);
    let line = gens::vec(gens::tuple((name, value)).map(|(name, value)| format!("{name}={value}")), 0..=12).map(|pairs| pairs.join(" ").into_bytes());
    mangled(line)
}

#[tear_pbt::test]
fn any_stored_line_opens_an_editor() {
    let side = || gens::constant_from([0, 1, 2, 300, 16_777_216, 16_777_217, u32::MAX]);
    property((prefs(), mangled(gens::constant(serde_json::to_vec(&settings()).unwrap())), side(), side()), |_, (prefs, json, w, h)| {
        let (editor, _) = abi::call(|_, _| unsafe { enq_edit_new(w, h, prefs.as_ptr(), prefs.len(), json.as_ptr(), json.len(), 5) });
        prop_assert_eq!(editor != 0 && abi::call(|_, _| unsafe { enq_edit_free(editor) }).0, editor != 0);
        let line = String::from_utf8_lossy(&prefs);
        let mut stage = Stage::new(300, 200);
        stage.editor = Editor::new(300, 200, &line, &settings(), Duration::ZERO).unwrap().unwrap();
        for tool in [Tool::Pen, Tool::Highlight, Tool::Shapes, Tool::Text] {
            for on in [false, true] {
                stage.act(Action::Tool { tool });
                stage.act(Action::EditFill { on });
                for item in &stage.view.tray {
                    if let TrayItem::Swatches { current: Some(color), .. } = item {
                        prop_assert!(*color <= 0xff_ffff, "{color:x} from {line:?}");
                    }
                }
            }
        }
    })
    .check();
}

/// What the tools would draw with.
fn tools(stage: &mut Stage) -> Vec<Vec<TrayItem>> {
    let mut seen = vec![];
    for tool in [Tool::Pen, Tool::Highlight, Tool::Shapes, Tool::Text, Tool::Redact] {
        for on in [false, true] {
            stage.act(Action::Tool { tool });
            seen.push(stage.act(Action::EditFill { on }).tray.clone());
        }
    }
    seen
}

#[tear_pbt::test]
fn the_next_editor_starts_like_this_one() {
    let choice = gens::frequency([
        (3, tool().map(|tool| Action::Tool { tool })),
        (2, gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]).map(|shape| Action::Shape { shape })),
        (4, wild_color().map(|color| Action::Color { color })),
        (2, gens::bool().map(|on| Action::EditFill { on })),
        (1, gens::constant(Action::ClearFill)),
        (2, style().map(|style| Action::Style { style })),
        (1, gens::constant_from([Format::Png, Format::Jpeg, Format::Webp]).map(|format| Action::SetFormat { format })),
        (3, gens::tuple((gens::constant_from([Slider::Size, Slider::Strength]), wild_step())).map(|(slider, delta)| Action::Adjust { slider, delta })),
    ]);
    property(gens::vec(choice, 1..=14), |cx, choices| {
        let mut stage = Stage::new(300, 200);
        let mut line = String::new();
        for action in choices {
            for effect in &stage.act(action).effects {
                if let Effect::StorePrefs { line: stored } = effect {
                    line = stored.clone();
                }
            }
        }
        cx.collect(if line.is_empty() { "defaults" } else { "stored" });
        let mut next = Stage::new(300, 200);
        next.editor = Editor::new(300, 200, &line, &settings(), Duration::ZERO).unwrap().unwrap();
        next.send(Command::Tick);
        prop_assert_eq!(next.view.format, stage.view.format);
        prop_assert_eq!(next.view.shape_tool, stage.view.shape_tool);
        if !matches!(stage.view.tool, Tool::Crop | Tool::Frame | Tool::ColorPicker) {
            prop_assert_eq!(next.view.tool, stage.view.tool);
        }
        prop_assert_eq!(tools(&mut next), tools(&mut stage));
    })
    .cover("stored", 60.)
    .check();
}

#[tear_pbt::test]
fn zooming_goes_the_way_it_says_and_stays_in_range() {
    let size = || gens::frequency([(4, gens::u32_range(1..=4000)), (2, gens::u32_range(4000..=200_000))]);
    let way = gens::constant_from([
        Command::Act { action: Action::Zoom { direction: 1 } },
        Command::Act { action: Action::Zoom { direction: -1 } },
        Command::Act { action: Action::Fit },
        Command::Act { action: Action::Actual },
        Command::Wheel { dx: 0., dy: 20., ctrl: true },
        Command::Wheel { dx: 0., dy: -20., ctrl: true },
        Command::Wheel { dx: 5., dy: 0., ctrl: true },
        Command::Wheel { dx: 5., dy: -30., ctrl: false },
    ]);
    let window = gens::tuple((gens::i32_range(0..=3000), gens::i32_range(0..=2000), gens::constant_from([1., 1.25, 1.5, 2., 3., 0.01, 100.])));
    property((size(), size(), window, gens::vec(way, 1..=30)), |cx, (w, h, (width, height, scale), ways)| {
        let mut stage = Stage::new(1, 1);
        stage.editor = Editor::new(w, h, "", &settings(), Duration::ZERO).unwrap().unwrap();
        stage.send(Command::Viewport { width: width as f32, height: height as f32, scale });
        let scene = stage.editor.output().unwrap();
        for way in ways {
            let before = stage.view.scale;
            let after = stage.send(way.clone()).scale;
            let slack = before * 1e-3 + 1. / (scale * w.min(h) as f32);
            match way {
                Command::Act { action: Action::Zoom { direction } } => {
                    cx.collect("zoomed");
                    prop_assert!((after - before) * direction as f32 >= -slack, "{before} to {after} by {way:?}");
                }
                Command::Wheel { dy, ctrl: true, .. } => prop_assert!(if dy == 0. { after == before } else { (after - before) * dy >= -slack * dy.abs() }, "{before} to {after} by {way:?}"),
                Command::Wheel { .. } => prop_assert_eq!(after, before),
                Command::Act { action: Action::Fit } => prop_assert!(stage.view.fitted),
                _ => prop_assert!((after * scale - 1.).abs() <= 1. / w.min(h) as f32 + 1e-3, "{after} at {scale}"),
            }
            prop_assert_eq!(stage.editor.output().unwrap(), scene);
        }
    })
    .cover("zoomed", 60.)
    .check();
}

#[tear_pbt::test]
fn a_fitted_image_is_centered_below_the_header() {
    let size = || gens::u32_range(1..=5000);
    let window = gens::tuple((gens::i32_range(300..=3000), gens::i32_range(300..=2000), gens::constant_from([1., 1.25, 1.5, 2.])));
    property((size(), size(), window), |cx, (w, h, (width, height, scale))| {
        let mut stage = Stage::new(1, 1);
        stage.editor = Editor::new(w, h, "", &settings(), Duration::ZERO).unwrap().unwrap();
        stage.send(Command::Viewport { width: width as f32, height: height as f32, scale });
        let r = stage.view.image;
        let one = 1.01 / scale;
        prop_assert!(r.x >= -one && r.y >= HEADER && r.x + r.w <= width as f32 + one && r.y + r.h <= height as f32 + one, "{r:?}");
        prop_assert!((r.x + r.w / 2. - width as f32 / 2.).abs() <= one, "{r:?} isn't centered");
        prop_assert!(stage.view.scale <= 1. / scale + 1e-3 || w.min(h) == 1);
        cx.collect(if stage.view.scale < 0.99 / scale { "shrunk" } else { "whole" });
        // The device's pixels don't blur the edges.
        for edge in [r.x, r.y, r.w, r.h] {
            prop_assert!(((edge * scale) - (edge * scale).round()).abs() < 0.01, "{r:?}");
        }
    })
    .cover("shrunk", 10.)
    .check();
}

#[tear_pbt::test]
fn a_new_window_has_room_for_its_image() {
    property((gens::u32_range(0..=u32::MAX), gens::u32_range(0..=4000), wild()), |_, (w, h, scale)| {
        let size = preferred_size(w, h, scale).unwrap();
        prop_assert!((1080. ..=1600.).contains(&size.w) && (700. ..=1040.).contains(&size.h), "{size:?}");
    })
    .check();
}

#[tear_pbt::test]
fn the_crop_view_dims_exactly_what_the_crop_drops() {
    let drag = || gens::tuple((gens::i32_range(-40..=340), gens::i32_range(-40..=240), gens::i32_range(-40..=340), gens::i32_range(-40..=240)));
    property((gens::u64_range(0..=4), gens::vec(drag(), 1..=4), gens::u8_range(0..=3)), |cx, (aspect, drags, turns)| {
        let mut stage = Stage::new(300, 200);
        for _ in 0..turns {
            stage.act(Action::Rotate);
        }
        stage.act(Action::Tool { tool: Tool::Crop });
        stage.act(Action::Aspect { index: aspect });
        for (x0, y0, x1, y1) in drags {
            let (from, to) = (stage.on(x0 as f32, y0 as f32), stage.on(x1 as f32, y1 as f32));
            stage.drag(from, to);
            let view = &stage.view;
            let crop = view.overlay.crop.clone().expect("a crop");
            let area = |r: &Rect| f64::from(r.w) * f64::from(r.h);
            let left = view.image.x.min(crop.rect.x);
            let top = view.image.y.min(crop.rect.y);
            let right = (view.image.x + view.image.w).max(crop.rect.x + crop.rect.w);
            let bottom = (view.image.y + view.image.h).max(crop.rect.y + crop.rect.h);
            let whole = f64::from(right - left) * f64::from(bottom - top);
            let covered = crop.dims.iter().map(area).sum::<f64>() + area(&crop.rect);
            prop_assert!((covered - whole).abs() <= whole * 1e-3 + 1., "{covered} of {whole}: {crop:?}");
            // Copy gives what the crop frames.
            let output = stage.editor.output().unwrap();
            prop_assert!((output.layout.visible.w * view.image.w / view.width as f32 - crop.rect.w).abs() < 0.1 && (output.layout.visible.h * view.image.h / view.height as f32 - crop.rect.h).abs() < 0.1);
            if output.document.crop.is_some() {
                cx.collect("cropped");
            }
        }
    })
    .cover("cropped", 50.)
    .check();
}

#[tear_pbt::test]
fn a_locked_aspect_survives_every_crop() {
    let step = gens::tuple((gens::usize_range(0..=8), gens::i32_range(-150..=150), gens::i32_range(-150..=150)));
    property((gens::u64_range(1..=4), gens::vec(step, 1..=5)), |cx, (aspect, steps)| {
        let ratio = [1., 4. / 3., 16. / 9., 9. / 16.][aspect as usize - 1];
        let mut stage = Stage::new(400, 300);
        stage.act(Action::Tool { tool: Tool::Crop });
        stage.act(Action::Aspect { index: aspect });
        for (grab, dx, dy) in steps {
            let crop = stage.view.overlay.crop.clone().unwrap().rect;
            let from = stage.view.overlay.handles.get(grab).copied().unwrap_or(pt(crop.x + crop.w / 2., crop.y + crop.h / 2.));
            stage.drag(from, pt(from.x + dx as f32, from.y + dy as f32));
            let r = stage.document().crop.unwrap_or(Rect { x: 0., y: 0., w: 400., h: 300. });
            // Whole pixels bend the ratio by up to one on each side, and a crop is never empty.
            cx.collect(if grab == 8 { "moved" } else { "resized" });
            prop_assert!((r.w - r.h * ratio).abs() <= 1. + ratio || r.w == 1. || r.h == 1., "{r:?} for {ratio}");
        }
    })
    .cover("moved", 5.)
    .check();
}

#[tear_pbt::test]
fn a_drag_of_the_frame_repaints_only_the_frame() {
    let part = || gens::tuple((gens::constant_from([Slider::Padding, Slider::Radius]), gens::vec(gens::i32_range(-10..=110), 1..=5)));
    property((gens::vec(part(), 1..=3), gens::bool()), |cx, (drags, picture)| {
        let mut stage = Stage::new(60, 40);
        if picture {
            stage.layer(8, 8, &[200; 256], None);
        } else {
            stage.act(Action::Tool { tool: Tool::Arrow });
            let (a, b) = (stage.on(5., 5.), stage.on(40., 30.));
            stage.drag(a, b);
        }
        stage.act(Action::Tool { tool: Tool::Frame });
        let bounds = Rect { x: 0., y: 0., w: 100., h: 10. };
        for (slider, stops) in drags {
            let before = stage.document();
            let mut revision = stage.view.revision;
            for (i, x) in stops.iter().enumerate() {
                let at = pt(*x as f32, 5.);
                let view = if i == 0 { stage.send(Command::Slide { slider, at, bounds }) } else { stage.send(Command::Move { at, held: Held::Left, shift: false }) }.clone();
                let now = stage.document();
                cx.collect(if view.preview == PreviewMode::Frame { "frame preview" } else { "other preview" });
                prop_assert!(view.preview == PreviewMode::None || view.revision > 0);
                let content = |d: &enquadre_core::model::Document| (d.shapes.clone(), d.crop, d.turns, d.flip);
                prop_assert_eq!(content(&now), content(&before));
                prop_assert_eq!(view.frame, now.frame);
                prop_assert!(view.revision >= revision);
                revision = view.revision;
            }
            let view = stage.send(Command::Release { at: pt(*stops.last().unwrap() as f32, 5.) }).clone();
            prop_assert_eq!(view.preview, PreviewMode::None);
            let after = stage.document();
            prop_assert_eq!(view.can_undo && after != before, after != before);
            let Frame { padding, radius, .. } = after.frame;
            prop_assert!((0. ..=400.).contains(&padding) && (0. ..=120.).contains(&radius) && padding.fract() == 0. && radius.fract() == 0.);
            // One drag is one undo step.
            if after != before {
                stage.act(Action::Undo);
                prop_assert_eq!(stage.document(), before);
                stage.act(Action::Redo);
                prop_assert_eq!(stage.document(), after);
            }
        }
    })
    .cover("frame preview", 20.)
    .cover("other preview", 20.)
    .check();
}

#[tear_pbt::test]
fn waiting_ends() {
    // Whatever the notices and the star reminder wait for, ticking when asked gets there.
    let gap = || gens::frequency([(3, gens::u64_range(0..=20_000)), (1, gens::constant(0))]);
    let event = gens::one_of([
        command(),
        gens::constant(Command::Act { action: Action::Copy }),
        gens::u64_range(1..=6).map(|request| Command::ImageCopied { request, ok: true }),
    ]);
    property((gens::u32_range(0..=9), gens::vec(gens::tuple((event, gap())), 0..=12)), |cx, (exports, events)| {
        let mut stage = Stage::new(90, 60);
        let settings = enquadre_core::edit::Settings { exports, star_answered: false, ..settings() };
        stage.editor = Editor::new(90, 60, "", &settings, Duration::ZERO).unwrap().unwrap();
        for (command, gap) in events {
            stage.now += Duration::from_millis(gap);
            stage.editor.update(stage.now, &command, &mut stage.desk).unwrap();
        }
        let mut last = stage.editor.view().unwrap();
        // Nothing is typed or dragged any more.
        stage.send(Command::Release { at: pt(0., 0.) });
        for _ in 0..8 {
            last = stage.send(Command::Tick).clone();
            let Some(wake) = last.wake else { break };
            cx.collect("waited");
            prop_assert!(wake <= 10_000, "{wake}");
            stage.now += Duration::from_millis(wake);
        }
        if last.text.is_none() {
            prop_assert_eq!(last.wake, None);
        } else {
            prop_assert!(last.wake.is_none_or(|wake| wake > 0));
        }
    })
    .cover("waited", 20.)
    .check();
}

#[tear_pbt::test]
fn the_caret_lands_on_the_stage_whatever_the_font_says() {
    let boxes = || gens::vec(rect(wild), 0..=3);
    property((boxes(), boxes(), point(wild), gens::i32_range(-12..=16), gens::tuple((wild(), wild()))), |cx, (marked, clause, caret, zoom, (w, h))| {
        struct Odd(Size);
        impl enquadre_core::edit::Host for Odd {
            fn text_size(&mut self, _: &str, _: f32) -> Size {
                self.0
            }
            fn text_index_at(&mut self, _: &str, _: enquadre_core::model::Pt, _: f32) -> usize {
                usize::MAX
            }
            fn pixel(&mut self, _: u32, _: u32) -> Option<u32> {
                Some(u32::MAX)
            }
        }
        let mut odd = Odd(Size { w, h });
        let mut stage = Stage::new(300, 200);
        prop_assert_eq!(stage.editor.text_marks(&[], &[], pt(0., 0.)).unwrap(), None);
        for _ in 0..zoom.abs() {
            stage.act(Action::Zoom { direction: zoom.signum().into() });
        }
        stage.act(Action::Tool { tool: Tool::Text });
        let at = stage.on(30., 30.);
        stage.editor.update(stage.now, &Command::Press { at, clicks: 1 }, &mut odd).unwrap().unwrap();
        let command = Command::MarkText { text: "日本".into(), range: None, selected: Some(Span { start: 0, end: 1 }) };
        let view = stage.editor.update(stage.now, &command, &mut odd).unwrap().unwrap();
        prop_assert!(view.overlay.outline.is_some());
        let marks = stage.editor.text_marks(&marked, &clause, caret).unwrap();
        cx.collect(if marks.is_some() { "placed" } else { "refused" });
        let finite = marked.iter().chain(&clause).all(|r| [r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite())) && caret.x.is_finite() && caret.y.is_finite();
        prop_assert_eq!(marks.is_some(), finite);
        if let Some(marks) = marks {
            prop_assert_eq!((marks.marked.len(), marks.clause.len()), (marked.len(), clause.len()));
        }
    })
    .cover("placed", 40.)
    .check();
}

#[tear_pbt::test]
fn backgrounds_come_back_as_they_were_set() {
    property(background(), |_, background| {
        let mut stage = Stage::new(60, 40);
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::Background { background });
        let known = !matches!(background, Background::Preset { index } if index >= 10);
        if known {
            prop_assert_eq!(stage.document().frame.background, background);
        }
        stage.act(Action::Picker);
        let gradient = stage.view.picker.clone().expect("a picker").gradient.expect("frames have gradients");
        prop_assert_eq!(gradient.active, matches!(background, Background::Gradient { .. }));
        // Turning a gradient eight times comes back, from any angle that is one.
        if let Background::Gradient { angle, .. } = background {
            for _ in 0..8 {
                let turned = stage.view.picker.clone().unwrap().gradient.unwrap().rotated.expect("a gradient turns");
                stage.act(Action::Background { background: turned });
            }
            let Background::Gradient { angle: after, .. } = stage.document().frame.background else { panic!("no gradient") };
            prop_assert_eq!(after, angle % 360);
        }
        stage.output();
    })
    .check();
}

#[tear_pbt::test]
fn a_sampled_color_goes_back_to_where_it_was_asked_for() {
    let place = || gens::tuple((gens::i32_range(0..=59), gens::i32_range(0..=39)));
    let start = gens::constant_from([Tool::Select, Tool::Pen, Tool::Arrow, Tool::Shapes, Tool::Text, Tool::Highlight, Tool::Frame, Tool::Crop]);
    property((start, gens::usize_range(1..=3), place(), place(), gens::constant_from(["click", "escape", "undo"])), |cx, (start, asked, from, to, end)| {
        let mut stage = Stage::new(60, 40);
        stage.act(Action::Tool { tool: start });
        for _ in 0..asked {
            stage.act(Action::SampleColor);
        }
        stage.desk.screen = Some(stage.output());
        prop_assert_eq!(stage.view.tool, Tool::ColorPicker);
        let before = stage.document();
        if end == "escape" {
            stage.key("escape");
            prop_assert_eq!((stage.view.tool, stage.document()), (start, before));
            return;
        }
        let image = stage.desk.screen.clone().unwrap();
        let edge = (image.width - 60) / 2;
        let color = |(x, y): (i32, i32)| {
            let [r, g, b, _] = at(&image, x as u32 + edge, y as u32 + edge);
            u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
        };
        let spot = |(x, y): (i32, i32)| ((x as u32 + edge) as f32 + 0.5, (y as u32 + edge) as f32 + 0.5);
        let (a, b) = (stage.on(spot(from).0, spot(from).1), stage.on(spot(to).0, spot(to).1));
        stage.send(Command::Press { at: a, clicks: 1 });
        prop_assert_eq!(stage.view.loupe.as_ref().expect("a magnifier").sample.color, color(from));
        stage.send(Command::Move { at: b, held: Held::Left, shift: false });
        prop_assert_eq!(stage.view.loupe.as_ref().expect("a magnifier").sample.color, color(to));
        if end == "undo" {
            // Taking the pointer's gesture away picks nothing.
            stage.act(Action::Undo);
            stage.send(Command::Release { at: b });
            prop_assert_eq!(stage.view.tool, Tool::ColorPicker);
            return;
        }
        cx.collect("picked");
        stage.send(Command::Release { at: b });
        prop_assert_eq!(stage.view.tool, start);
        stage.act(Action::Tool { tool: if start == Tool::Highlight { start } else { Tool::Arrow } });
        let current = stage.view.tray.iter().find_map(|item| if let TrayItem::Swatches { current, .. } = item { *current } else { None });
        if start == Tool::Frame {
            let c = color(to);
            let rgb = enquadre_core::model::Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 };
            prop_assert_eq!(stage.document().frame.background, Background::Solid { color: rgb });
        } else {
            prop_assert_eq!(current, Some(color(to)));
        }
    })
    .cover("picked", 15.)
    .check();
}

#[tear_pbt::test]
fn the_cursor_says_what_a_press_will_do() {
    use enquadre_core::edit::Cursor;
    let place = || gens::tuple((gens::i32_range(-15..=75), gens::i32_range(-15..=55)));
    let tool_then = || gens::constant_from([Tool::Select, Tool::Select, Tool::Select, Tool::Crop, Tool::Arrow, Tool::Shapes, Tool::Highlight, Tool::Highlight]);
    property((gens::vec(gens::tuple((tool_then(), place(), place())), 1..=4), tool_then(), place(), gens::bool()), |cx, (drawn, tool, spot, inside)| {
        // Half of the time in the middle of the last drawing.
        let (_, a, b) = drawn[drawn.len() - 1];
        let spot = if inside { ((a.0 + b.0) / 2, (a.1 + b.1) / 2) } else { spot };
        let mut stage = Stage::new(60, 40);
        for (tool, from, to) in drawn {
            stage.act(Action::Tool { tool });
            let (a, b) = (stage.on(from.0 as f32, from.1 as f32), stage.on(to.0 as f32, to.1 as f32));
            stage.drag(a, b);
        }
        if stage.view.selected.is_none() || matches!(tool, Tool::Crop | Tool::Select) {
            stage.act(Action::Tool { tool });
        }
        let at = stage.on(spot.0 as f32, spot.1 as f32);
        let before = stage.document();
        let hover = stage.send(Command::Move { at, held: Held::None, shift: false }).cursor;
        let selected = stage.view.selected;
        let press = stage.send(Command::Press { at, clicks: 1 }).clone();
        match hover {
            Cursor::Arrow => {
                cx.collect("nothing");
                prop_assert_eq!((press.selected, stage.document()), (None, before));
            }
            Cursor::OpenHand => {
                cx.collect("move");
                prop_assert_eq!(press.cursor, Cursor::ClosedHand);
                prop_assert_eq!(stage.document(), before);
            }
            Cursor::Crosshair if stage.document().shapes.len() > before.shapes.len() => cx.collect("draw"),
            Cursor::Crosshair => prop_assert_eq!((press.cursor, press.selected), (Cursor::Crosshair, selected)),
            Cursor::IBeam | Cursor::None => panic!("{hover:?} belongs to other tools"),
            _ => {
                cx.collect("resize");
                prop_assert_eq!((press.cursor, press.selected, stage.document()), (hover, selected, before));
            }
        }
    })
    .cover("nothing", 5.)
    .cover("move", 5.)
    .cover("resize", 5.)
    .cover("draw", 5.)
    .check();
}

#[tear_pbt::test]
fn a_picture_is_refused_or_added_whole() {
    let side = || gens::frequency([(8, gens::u32_range(1..=12)), (1, gens::constant_from([0, 65_536, 16_777_216, 16_777_217, u32::MAX]))]);
    let spot = gens::option(point(wild));
    let size = gens::constant_from([(60, 40), (1, 1), (16_777_216, 1), (9000, 7000)]);
    property((side(), side(), gens::i32_range(-3..=3), spot, size), |cx, (w, h, off, spot, (width, height))| {
        let mut stage = Stage::new(1, 1);
        stage.editor = Editor::new(width, height, "", &settings(), Duration::ZERO).unwrap().unwrap();
        stage.send(Command::Tick);
        let before = stage.editor.output().unwrap();
        let exact = (u64::from(w) * u64::from(h)).saturating_mul(4);
        let len = exact.min(5000).saturating_add_signed(if off.abs() < 3 { 0 } else { off.into() }) as usize;
        let pixels = vec![9; len];
        let whole = w > 0 && h > 0 && len as u64 == exact;
        let view = stage.editor.add_layer(stage.now, w, h, &pixels, spot, &mut stage.desk).unwrap();
        prop_assert_eq!(view.is_some(), whole);
        let after = stage.editor.output().unwrap();
        if let Some(view) = view.filter(|view| view.selected.is_some()) {
            cx.collect("added");
            prop_assert_eq!(after.document.shapes.len(), 1);
            prop_assert!(f64::from(view.width) * f64::from(view.height) <= 64e6_f64.max(f64::from(width) * f64::from(height)) * 1.001);
            stage.act(Action::Undo);
            prop_assert_eq!(stage.editor.output().unwrap(), before);
        } else {
            // Too far away for a canvas, or broken.
            cx.collect("refused");
            prop_assert_eq!(after, before);
        }
    })
    .cover("added", 15.)
    .cover("refused", 15.)
    .check();
}

#[tear_pbt::test]
fn a_handle_moves_only_the_corner_it_is_on() {
    let place = || gens::tuple((gens::i32_range(20..=40), gens::i32_range(10..=30)));
    let tool = gens::constant_from([Tool::Arrow, Tool::Shapes, Tool::Highlight, Tool::Redact]);
    let off = || gens::i32_range(-9..=9);
    property((tool, place(), place(), gens::usize_range(0..=3), off(), off(), place()), |cx, (tool, from, to, handle, dx, dy, end)| {
        let mut stage = Stage::new(60, 40);
        stage.act(Action::Tool { tool });
        let (a, b) = (stage.on(from.0 as f32, from.1 as f32), stage.on(to.0 as f32, to.1 as f32));
        stage.drag(a, b);
        let handles = stage.view.overlay.handles.clone();
        assume!(!handles.is_empty() && from.0 != to.0 && from.1 != to.1);
        let n = handles.len();
        let h = handle % n;
        let at = pt(handles[h].x + dx as f32, handles[h].y + dy as f32);
        let away = |p: &enquadre_core::model::Pt| (p.x - at.x).abs().max((p.y - at.y).abs());
        // The handle has to be the nearest one.
        assume!(handles.iter().enumerate().all(|(i, other)| i == h || away(other) > away(&handles[h])));
        if handles.iter().filter(|p| away(p) <= 9.).count() > 1 {
            cx.collect("several in reach");
        }
        let anchor = handles[(h + n / 2) % n];
        let end = stage.on(end.0 as f32, end.1 as f32);
        stage.drag(at, end);
        let after = &stage.view.overlay.handles;
        prop_assert!(after.iter().any(|p| (p.x - anchor.x).abs() < 0.01 && (p.y - anchor.y).abs() < 0.01), "{handles:?} to {after:?}");
    })
    .cover("several in reach", 10.)
    .check();
}
