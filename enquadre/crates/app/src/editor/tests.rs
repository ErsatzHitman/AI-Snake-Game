//! The window without a screen: real events in, the elements and the core's view out.

use super::*;
use crate::{assets, files};
use enquadre_core::edit::{Cursor as Pointer, DiscardChoice, Tool, TrayItem};
use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, WheelEvent, tooling::HeadlessStepperConfig};
use std::time::Duration;
use tear_pbt::prelude::*;

const SIZE: (f32, f32) = (1280., 800.);

fn open(image: Image) -> App<Ui> {
    // Work for the preview file is never the user's.
    let output = std::env::temp_dir().join(format!("enquadre-editor-{}.png", std::process::id()));
    let ui = Ui::new(image, "capture.png".into(), Target::File(output), SIZE, 1., Arc::default()).unwrap();
    app(SIZE).with_state(ui)
}

fn ctrl() -> Mods {
    Mods { ctrl: true, cmd: !cfg!(target_os = "macos"), ..Mods::NONE }
}

fn key(key: Key, mods: Mods) -> KeyEvent {
    KeyEvent { key, mods }
}

fn letters(rt: &mut Runtime<Ui>, text: &str) {
    for letter in text.chars() {
        rt.key(key(Key::Text(letter.to_string()), Mods::NONE));
    }
}

fn drag(rt: &mut Runtime<Ui>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_move(from.0, from.1);
    rt.pointer_down(from.0, from.1);
    for step in 1..=4 {
        let at = |from: f32, to: f32| from + (to - from) * step as f32 / 4.;
        rt.pointer_move(at(from.0, to.0), at(from.1, to.1));
        rt.frame(0.02);
    }
    rt.pointer_up(to.0, to.1);
    rt.frame(0.02);
}

fn click(rt: &mut Runtime<Ui>, name: &str) {
    let (x, y) = rt.find(name).unwrap_or_else(|| panic!("no {name}"));
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.02);
}

fn page() -> Image {
    Image { width: 640, height: 400, pixels: [250, 250, 250, 255].repeat(640 * 400) }
}

/// A window on a plain image, with its first frames done.
fn window() -> Runtime<Ui> {
    let mut rt = open(page()).headless_runtime(SIZE, Env::new(true, 1.));
    rt.frame(0.);
    rt.frame(0.02);
    rt
}

fn shapes(rt: &Runtime<Ui>) -> usize {
    rt.state.scene().document.shapes.len()
}

fn typed(rt: &Runtime<Ui>) -> &str {
    &rt.state.view.text.as_ref().unwrap().text
}

#[test]
fn a_tool_draws_on_the_stage_and_controls_keep_their_presses() {
    let mut rt = window();
    click(&mut rt, "tool-Pen");
    assert_eq!((rt.state.view.tool, rt.state.view.cursor), (Tool::Pen, Pointer::Arrow));
    drag(&mut rt, (500., 400.), (600., 450.));
    assert_eq!(shapes(&rt), 1);
    // Between two buttons of the dock, on the tray's edge, and in the header.
    for name in ["dock", "tray", "zoom", "header"] {
        let [x, y, w, h] = rt.elements().iter().find(|element| element.key.as_deref() == Some(name)).unwrap().rect;
        drag(&mut rt, (x + w / 2., y + h - 1.5), (x + w / 2. + 4., y + h - 1.5));
    }
    assert_eq!(shapes(&rt), 1);
    // The empty space beside the dock belongs to the stage.
    drag(&mut rt, (100., 80.), (140., 120.));
    assert_eq!(shapes(&rt), 2);
    rt.key(key(Key::Command('z'), ctrl()));
    rt.frame(0.02);
    assert_eq!(shapes(&rt), 1);
}

#[test]
fn the_wheel_zooms_with_ctrl_and_pans_without() {
    let mut rt = window();
    let wheel = |rt: &mut Runtime<Ui>, dy: f32, mods| {
        rt.pointer_move(640., 430.);
        let mut event = WheelEvent::default();
        (event.dy, event.x, event.y, event.mods) = (dy, 640., 430., mods);
        rt.wheel_event(event);
        rt.frame(0.02);
    };
    let zoom = rt.state.view.scale;
    wheel(&mut rt, 60., ctrl());
    assert!(rt.state.view.scale > zoom, "{} {zoom}", rt.state.view.scale);
    for _ in 0..12 {
        wheel(&mut rt, 60., ctrl());
    }
    let (at, zoom) = (rt.state.view.image, rt.state.view.scale);
    wheel(&mut rt, 60., Mods::NONE);
    assert_eq!(rt.state.view.scale, zoom);
    assert_ne!(rt.state.view.image.y, at.y);
}

#[test]
fn a_slider_follows_the_pointer_and_the_arrow_keys() {
    let mut rt = window();
    let size = |rt: &Runtime<Ui>| {
        let slider = rt.state.view.tray.iter().find_map(|item| match item {
            TrayItem::Slider { value, .. } => Some(value.clone()),
            _ => None,
        });
        slider.unwrap()
    };
    let before = size(&rt);
    let (x, y) = rt.find("slider-Size").unwrap();
    drag(&mut rt, (x, y), (x + 20., y + 300.));
    let after = size(&rt);
    assert_ne!(before, after);
    rt.update(|_, tx| assert_eq!(tx.focused(), Some("slider-Size")));
    rt.key(key(Key::Right, Mods::NONE));
    rt.frame(0.02);
    assert_ne!(size(&rt), after);
    rt.key(key(Key::Left, Mods::NONE));
    rt.frame(0.02);
    assert_eq!(size(&rt), after);
}

#[test]
fn text_takes_letters_and_the_input_method() {
    let mut rt = window();
    click(&mut rt, "tool-Text");
    drag(&mut rt, (500., 400.), (500., 400.));
    letters(&mut rt, "pen 1");
    rt.frame(0.02);
    assert_eq!((typed(&rt), rt.state.view.tool), ("pen 1", Tool::Text));
    let caret = |rt: &Runtime<Ui>| rt.elements().into_iter().find(|element| element.key.as_deref() == Some("caret")).unwrap().rect;
    let before = caret(&rt);
    rt.ime(Ime::Preedit("漢".into(), Some((0, 3)), Vec::new()));
    rt.frame(0.02);
    assert_eq!(typed(&rt), "pen 1漢");
    assert!(rt.state.text_marks().unwrap().marked.len() == 1);
    rt.ime(Ime::Commit("漢字".into()));
    rt.frame(0.02);
    assert_eq!(typed(&rt), "pen 1漢字");
    assert!(caret(&rt)[0] > before[0]);
    // Elsewhere, the same letters are shortcuts.
    rt.key(key(Key::Escape, Mods::NONE));
    letters(&mut rt, "p");
    rt.frame(0.02);
    assert_eq!(rt.state.view.tool, Tool::Pen);
}

#[test]
fn the_hex_field_types_a_color() {
    let mut rt = window();
    click(&mut rt, "custom");
    click(&mut rt, "picker-hex");
    let picker = |rt: &Runtime<Ui>| rt.state.view.picker.clone().unwrap();
    assert!(picker(&rt).focused && picker(&rt).select_all);
    letters(&mut rt, "0a84ff");
    rt.key(key(Key::Enter, Mods::NONE));
    rt.frame(0.02);
    assert_eq!(picker(&rt).color, 0x0a84ff);
    // The shade follows the pointer past its edge.
    let (x, y) = rt.find("shade").unwrap();
    drag(&mut rt, (x, y), (x + 300., y - 200.));
    assert_eq!((picker(&rt).hsv.s, picker(&rt).hsv.v), (1., 1.));
}

#[test]
fn escape_during_a_drag_reaches_the_core() {
    let mut rt = window();
    click(&mut rt, "tool-Shapes");
    rt.pointer_move(500., 400.);
    rt.pointer_down(500., 400.);
    rt.pointer_move(600., 500.);
    rt.frame(0.02);
    assert_eq!(shapes(&rt), 1);
    rt.key(key(Key::Escape, Mods::NONE));
    rt.frame(0.02);
    rt.pointer_up(600., 500.);
    rt.frame(0.02);
    assert_eq!(shapes(&rt), 0);
}

#[test]
fn a_dropped_image_becomes_a_layer() {
    let file = std::env::temp_dir().join(format!("enquadre-drop-{}.png", std::process::id()));
    files::save(&Image { width: 32, height: 32, pixels: [255, 0, 0, 255].repeat(32 * 32) }, &file, Format::Png, 100).unwrap();
    let mut rt = window();
    rt.drop_files(vec!["/nothing/here.png".into(), file.clone()], Some((640., 430.)));
    for _ in 0..500 {
        poll(&mut rt);
        if shapes(&rt) == 1 {
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_file(file).unwrap();
    assert_eq!(shapes(&rt), 1);
    settle(&mut rt);
    let (image, rect, scale) = (&rt.state.shown.picture.image, rt.state.view.image, rt.state.view.scale);
    let at = |x: f32, y: f32| (((y - rect.y) / scale) as u32 * image.width + ((x - rect.x) / scale) as u32) as usize * 4;
    assert_eq!(image.pixels[at(640., 430.)..][..4], [255, 0, 0, 255], "its middle is where it was dropped");
    assert_eq!(image.pixels[at(640., 450.)..][..4], [250, 250, 250, 255]);
}

#[test]
fn unsaved_edits_ask_before_the_window_closes() {
    let mut rt = window();
    ask_to_discard(&mut rt);
    assert_eq!(rt.state.view.discard, Some(DiscardChoice::Cancel));
    // Nothing gets past the dialog.
    drag(&mut rt, (500., 600.), (560., 640.));
    assert_eq!(shapes(&rt), 1);
    rt.key(key(Key::Tab, Mods::NONE));
    rt.frame(0.02);
    assert_eq!(rt.state.view.discard, Some(DiscardChoice::Discard));
    click(&mut rt, "discard-cancel");
    assert_eq!(rt.state.view.discard, None);
    assert!(rt.find("discard").is_none(), "gone at once");
}

#[test]
fn a_press_beside_a_panel_closes_it() {
    let mut rt = window();
    click(&mut rt, "copy-text");
    let (left, button) = (rt.state.view.ocr.as_ref().unwrap().left, rt.find("copy-text").unwrap().0 - 16.);
    // The panel starts below its button, and stays in the window.
    assert_eq!(left, button.min(SIZE.0 - 330. - 12.));
    drag(&mut rt, (300., 600.), (300., 600.));
    assert!(rt.state.view.ocr.is_none());
    click(&mut rt, "keys");
    assert!(rt.state.view.shortcuts);
    drag(&mut rt, (640., 300.), (640., 300.));
    assert!(rt.state.view.shortcuts, "inside");
    drag(&mut rt, (20., 700.), (20., 700.));
    assert!(!rt.state.view.shortcuts);
    click(&mut rt, "format");
    assert!(rt.state.view.format_menu);
    click(&mut rt, "format-Jpeg");
    assert_eq!((rt.state.view.format_menu, rt.state.view.format), (false, edit::Format::Jpeg));
}

#[test]
fn windows_open_on_the_monitor_of_the_capture() {
    let display = |position, size, scale, primary| Display { id: None, name: None, position, size, scale, primary };
    let two = [display((0, 0), (1920, 1080), 1., true), display((1920, 0), (3840, 2160), 2., false)];
    let place = Place::near(&two, (2500, 100), (100, 100));
    assert_eq!(place, Place { size: (1080., 700.), position: (1920 + 840, 380) });
    let place = Place::near(&two, (-5, -5), (8000, 8000));
    assert_eq!(place, Place { size: (1600., 972.), position: (160, 54) });
    assert_eq!(Place::near(&[], (0, 0), (100, 100)), Place { size: (1080., 700.), position: (80, 80) });
}

#[test]
fn every_icon_of_the_catalog_is_here() {
    let catalog = edit::Catalog::new().unwrap();
    let names = catalog.tools.iter().map(|tool| &tool.icon).chain(catalog.shapes.iter().map(|shape| &shape.icon));
    for name in names.chain(catalog.redact_styles.iter().map(|style| &style.icon)) {
        assert_eq!(chrome::icon(name).name, name.strip_suffix(".svg").unwrap());
    }
}

/// Something done in the window, at places in percent of the stage.
#[derive(Clone, Debug)]
enum Do {
    Click(&'static str),
    Drag((i32, i32), (i32, i32)),
    /// A drag that Escape ends.
    Drop((i32, i32), (i32, i32)),
    /// Along the slider of that number.
    Slide(usize, i32, bool),
    Type(&'static str),
    Chord(char),
    Press(&'static str),
    Wheel(i32, bool),
    /// Lets the painter finish.
    Settle,
}

fn anything() -> Gen<Do> {
    let spot = || gens::tuple((gens::i32_range(0..=100), gens::i32_range(0..=100)));
    let tool = gens::constant_from([
        "tool-Select", "tool-Crop", "tool-Frame", "tool-Arrow", "tool-Shapes", "tool-Pen", "tool-Highlight", "tool-Text", "tool-Redact",
        "tool-Spotlight", "tool-Step", "tool-ColorPicker",
    ]);
    let control = gens::constant_from([
        "undo", "undo", "redo", "rotate", "flip", "reset", "custom", "fit", "actual", "zoom-in", "zoom-out", "keys", "format",
        "format-Jpeg", "ink", "fill", "outside", "forward", "backward", "duplicate", "delete", "aspect-1", "aspect-2", "crop-done",
        "frame-on", "shadow", "clear", "color-ffffff", "solid", "gradient", "stop-0", "stop-1", "turn", "picker-hex", "picker-sample",
        "shape-Circle", "shape-Line", "style-Blur", "style-Pixelate", "style-Solid", "hue", "shade",
    ]);
    gens::frequency([
        (4, tool.map(Do::Click)),
        (6, control.map(Do::Click)),
        (6, gens::tuple((spot(), spot())).map(|(from, to)| Do::Drag(from, to))),
        (1, gens::tuple((spot(), spot())).map(|(from, to)| Do::Drop(from, to))),
        (4, gens::tuple((gens::usize_range(0..=3), gens::i32_range(-20..=120), gens::bool())).map(|(which, to, escape)| Do::Slide(which, to, escape))),
        (1, gens::constant_from(["a", "Look 漢字", "12fe", "[", "x"]).map(Do::Type)),
        (2, gens::constant_from(['z', 'z', 'y', 'd', 'a']).map(Do::Chord)),
        (2, gens::constant_from(["escape", "enter", "delete", "left", "up"]).map(Do::Press)),
        (1, gens::tuple((gens::constant_from([-60, 60]), gens::bool())).map(|(by, zoom)| Do::Wheel(by, zoom))),
        (2, gens::constant(Do::Settle)),
    ])
}

fn perform(rt: &mut Runtime<Ui>, step: &Do) {
    let on = |(x, y): (i32, i32)| (300. + 6.8 * x as f32, 200. + 4.5 * y as f32);
    match step {
        Do::Click(name) if rt.find(name).is_some() => click(rt, name),
        Do::Click(_) => {}
        Do::Drag(from, to) => drag(rt, on(*from), on(*to)),
        Do::Drop(from, to) => held(rt, on(*from), on(*to), true),
        Do::Slide(which, to, escape) => {
            let elements = rt.elements();
            let slides = |key: &str| key.starts_with("slider-") || key == "hue" || key == "shade";
            let sliders = elements.iter().filter(|element| element.key.as_deref().is_some_and(slides));
            let places: Vec<[f32; 4]> = sliders.map(|slider| slider.rect).collect();
            if places.is_empty() {
                return;
            }
            let [x, y, w, h] = places[which % places.len()];
            held(rt, (x + w / 2., y + h / 2.), (x + w * *to as f32 / 100., y + h / 2.), *escape);
        }
        Do::Type(text) => letters(rt, text),
        Do::Chord(letter) => rt.key(key(Key::Command(*letter), ctrl())),
        Do::Press(name) => {
            let pressed = match *name {
                "escape" => Key::Escape,
                "enter" => Key::Enter,
                "delete" => Key::Delete,
                "left" => Key::Left,
                _ => Key::Up,
            };
            rt.key(key(pressed, Mods::NONE));
        }
        Do::Wheel(by, zoom) => {
            rt.pointer_move(640., 430.);
            let mut event = WheelEvent::default();
            (event.dy, event.x, event.y, event.mods) = (*by as f32, 640., 430., if *zoom { ctrl() } else { Mods::NONE });
            rt.wheel_event(event);
        }
        Do::Settle => settle(rt),
    }
    rt.frame(0.02);
}

/// A drag that ends with the button or with Escape.
fn held(rt: &mut Runtime<Ui>, from: (f32, f32), to: (f32, f32), escape: bool) {
    if !escape {
        return drag(rt, from, to);
    }
    rt.pointer_move(from.0, from.1);
    rt.pointer_down(from.0, from.1);
    rt.pointer_move(to.0, to.1);
    rt.frame(0.02);
    rt.key(key(Key::Escape, Mods::NONE));
    rt.frame(0.02);
    rt.pointer_up(to.0, to.1);
}

#[tear_pbt::test(runs = 12)]
fn the_window_ends_up_showing_the_document() {
    let mut pixels = Vec::new();
    for i in 0..160u32 * 100 {
        pixels.extend([(i % 160) as u8, (i / 160) as u8 * 2, (i % 7) as u8 * 30, 255]);
    }
    let image = Image { width: 160, height: 100, pixels };
    let start = gens::constant_from([
        vec![],
        vec![Do::Click("tool-Pen"), Do::Drag((10, 10), (90, 60))],
        vec![Do::Click("tool-Frame"), Do::Slide(0, 40, false)],
        vec![Do::Click("tool-Frame"), Do::Click("custom"), Do::Slide(3, 60, false)],
    ]);
    property((start, gens::vec(anything(), 1..=10)), move |cx, (start, steps)| {
        let copy = || Image { width: image.width, height: image.height, pixels: image.pixels.clone() };
        let mut rt = open(copy()).headless_runtime(SIZE, Env::new(true, 1.));
        rt.frame(0.);
        rt.frame(0.02);
        for step in start.iter().chain(&steps) {
            perform(&mut rt, step);
        }
        settle(&mut rt);
        let ui = &rt.state;
        let scene = ui.scene();
        cx.collect(if scene.source_only { "untouched" } else { "edited" });
        if scene.document.frame.enabled {
            cx.collect("framed");
        }
        prop_assert_eq!(ui.view.preview, enquadre_core::edit::PreviewMode::None);
        prop_assert!(ui.content.is_none());
        prop_assert_eq!(ui.stage(), (ui.view.image, true));
        let mut renderer = assets::renderer().unwrap();
        let whole = painter::compose(&mut renderer, &copy(), &scene.into(), &Default::default(), false).unwrap();
        let shown = &ui.shown.picture.image;
        prop_assert_eq!((shown.width, shown.height), (whole.width, whole.height));
        prop_assert_eq!((ui.view.width, ui.view.height), (whole.width, whole.height));
        prop_assert!(shown.pixels == whole.pixels, "the image on screen is an older one");
    })
    // So low that a few runs prove it: a case draws the window and the image dozens of times, without the
    // compiler's optimizations.
    .cover("edited", 0.5)
    .cover("framed", 0.1)
    .slow_case_ms(Some(15_000))
    .total_generation_timeout_ms(Some(180_000))
    .check();
}

fn ask_to_discard(rt: &mut Runtime<Ui>) {
    rt.update(|ui, tx| ui.confirm_discard(tx));
    click(rt, "tool-Pen");
    drag(rt, (500., 400.), (600., 450.));
    // The first one lets go of the line.
    for _ in 0..2 {
        rt.key(key(Key::Escape, Mods::NONE));
        rt.frame(0.02);
    }
}

fn poll(rt: &mut Runtime<Ui>) {
    rt.update(|ui, tx| {
        ui.poll(tx);
    });
    rt.frame(0.001);
}

/// Draws the main states into the folder `SHOTS`, on the image `IMAGE`. Does nothing without them.
#[test]
#[ignore = "draws pictures to look at"]
fn pictures() {
    let (Some(folder), Some(image)) = (std::env::var_os("SHOTS"), std::env::var_os("IMAGE")) else { return };
    let (folder, image) = (PathBuf::from(folder), PathBuf::from(image));
    let only = std::env::var("ONLY").unwrap_or_default();
    let scale: f32 = std::env::var("SCALE").map_or(1., |scale| scale.parse().unwrap());
    type Steps = fn(&mut Runtime<Ui>);
    let states: &[(&str, Steps)] = &[
        ("start", |_| {}),
        ("pen", |rt| {
            click(rt, "tool-Pen");
            drag(rt, (400., 300.), (600., 420.));
        }),
        ("highlight", |rt| {
            click(rt, "tool-Highlight");
            drag(rt, (300., 280.), (600., 330.));
        }),
        ("arrow-selected", |rt| {
            click(rt, "tool-Arrow");
            drag(rt, (400., 300.), (600., 420.));
            click(rt, "tool-Select");
            let at = (500., 360.);
            rt.pointer_move(at.0, at.1);
            rt.pointer_down(at.0, at.1);
            rt.pointer_up(at.0, at.1);
            rt.frame(0.02);
        }),
        ("shapes", |rt| {
            click(rt, "tool-Shapes");
            drag(rt, (400., 300.), (600., 420.));
        }),
        ("text", |rt| {
            click(rt, "tool-Text");
            drag(rt, (400., 300.), (400., 300.));
            letters(rt, "Look here 漢字 😀");
        }),
        ("redact", |rt| {
            click(rt, "tool-Redact");
            drag(rt, (300., 250.), (560., 320.));
        }),
        ("step", |rt| {
            click(rt, "tool-Step");
            drag(rt, (400., 300.), (400., 300.));
            drag(rt, (500., 300.), (500., 300.));
        }),
        ("spotlight", |rt| {
            click(rt, "tool-Spotlight");
            drag(rt, (400., 300.), (600., 420.));
        }),
        ("eyedropper", |rt| {
            click(rt, "tool-ColorPicker");
            rt.pointer_move(520., 420.);
        }),
        ("crop", |rt| {
            click(rt, "tool-Crop");
            drag(rt, (400., 300.), (800., 600.));
        }),
        ("frame", |rt| click(rt, "tool-Frame")),
        ("frame-drag", |rt| {
            click(rt, "tool-Frame");
            let (x, y) = rt.find("slider-Padding").unwrap();
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_move(x + 20., y);
        }),
        ("picker", |rt| {
            click(rt, "tool-Pen");
            click(rt, "custom");
        }),
        ("picker-gradient", |rt| {
            click(rt, "tool-Frame");
            click(rt, "custom");
            click(rt, "gradient");
            click(rt, "picker-hex");
        }),
        ("formats", |rt| click(rt, "format")),
        ("ocr", |rt| click(rt, "copy-text")),
        ("shortcuts", |rt| click(rt, "keys")),
        ("discard", ask_to_discard),
        ("star", |rt| rt.update(|ui, _| ui.view.star = true)),
    ];
    for (name, prepare) in states.iter().filter(|(name, _)| only.is_empty() || only.split(',').any(|only| only == *name)) {
        let config = HeadlessStepperConfig::default().size(SIZE.0, SIZE.1).scale(scale);
        let mut stepper = open(files::open(&image).unwrap()).headless_stepper(config).unwrap();
        stepper.step_frames(3).unwrap();
        prepare(stepper.runtime_mut());
        settle(stepper.runtime_mut());
        stepper.step_frames(30).unwrap();
        let (frame, _) = stepper.step_and_read_rgba().unwrap();
        let picture = Image { width: frame.width, height: frame.height, pixels: frame.bytes };
        files::save(&picture, &folder.join(format!("{name}.png")), Format::Png, 100).unwrap();
    }
}

/// Until the painter has nothing left to do.
fn settle(rt: &mut Runtime<Ui>) {
    for _ in 0..2000 {
        poll(rt);
        if !rt.state.is_painting() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("the painter never finished");
}
