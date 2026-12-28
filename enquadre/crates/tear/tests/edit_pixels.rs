//! What the editor's documents look like once composed.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{Action, Command, Scene, ShapeTool, Tool},
    model::{Kind, Pt, Rect, RedactStyle, Size, pt},
    render::{Image, presets, unoriented},
};
use tear_pbt::prelude::*;

fn turned(image: &Image) -> Image {
    let pixels = (0..image.width).flat_map(|y| (0..image.height).flat_map(move |x| at(image, y, image.height - 1 - x)));
    Image { width: image.height, height: image.width, pixels: pixels.collect() }
}

fn mirrored(image: &Image) -> Image {
    let pixels = (0..image.height).flat_map(|y| (0..image.width).flat_map(move |x| at(image, image.width - 1 - x, y)));
    Image { pixels: pixels.collect(), ..*image }
}

fn part(image: &Image, x0: u32, y0: u32, w: u32, h: u32) -> Image {
    let pixels = (y0..y0 + h).flat_map(|y| (x0..x0 + w).flat_map(move |x| at(image, x, y)));
    Image { width: w, height: h, pixels: pixels.collect() }
}

/// Some turns and flips.
fn ways() -> Gen<Vec<bool>> {
    gens::vec(gens::bool(), 0..=5)
}

fn turn(stage: &mut Stage, ways: &[bool]) {
    for flip in ways {
        stage.act(if *flip { Action::Flip } else { Action::Rotate });
    }
}

#[tear_pbt::test]
fn turning_the_document_turns_the_pixels() {
    let side = || gens::u32_range(1..=40);
    let frame = gens::option(gens::u64_range(0..=9));
    property((side(), side(), ways(), frame, gens::bool()), |cx, (w, h, ways, preset, picture)| {
        let mut stage = Stage::new(w, h);
        if picture {
            let pixels = edit_support::picture(9, 5, 3);
            stage.layer(9, 5, &pixels, None);
            cx.collect("picture");
        }
        // The picture grows the canvas past the image, where a background shows through.
        if let Some(index) = preset.filter(|_| !picture) {
            // Gradients keep their angle while the image turns, so only the inside turns.
            cx.collect("framed");
            stage.act(Action::Background { background: enquadre_core::model::Background::Preset { index } });
            stage.act(Action::Adjust { slider: enquadre_core::edit::Slider::Radius, delta: -100 });
        }
        let inside = |stage: &mut Stage| {
            let image = stage.output();
            let edge = stage.editor.output().unwrap().layout.padding as u32;
            part(&image, edge, edge, image.width - 2 * edge, image.height - 2 * edge)
        };
        let mut expected = inside(&mut stage);
        for flip in ways {
            turn(&mut stage, &[flip]);
            expected = if flip { mirrored(&expected) } else { turned(&expected) };
            prop_assert_eq!(inside(&mut stage), expected);
        }
    })
    .cover("picture", 25.)
    .cover("framed", 15.)
    .check();
}

#[tear_pbt::test]
fn a_picture_shows_upright_as_it_was_pasted() {
    let side = || gens::u32_range(1..=24);
    let spot = gens::option(gens::tuple((gens::i32_range(-10..=50), gens::i32_range(-10..=50))));
    property((ways(), side(), side(), spot, ways()), |cx, (ways, w, h, spot, later)| {
        let mut stage = Stage::new(30, 20);
        turn(&mut stage, &ways);
        let pixels = picture(w, h, 77);
        let dropped = spot.map(|(x, y)| stage.on(x as f32, y as f32));
        stage.layer(w, h, &pixels, dropped);
        let output = stage.editor.output().unwrap();
        let shape = &output.document.shapes[0];
        let Kind::Image { rect, layer } = shape.kind else { panic!("no picture") };
        let stored = stage.editor.layer(layer).unwrap().expect("its pixels");
        // The core keeps it in the orientation of the source.
        let back = unoriented(w, h, &pixels, output.document.turns, output.document.flip).unwrap().unwrap();
        prop_assert_eq!((stored.width, stored.height, &stored.pixels), (back.width, back.height, &back.pixels));
        let (a, b) = (output.orient.fwd(pt(rect.x, rect.y)).unwrap().unwrap(), output.orient.fwd(pt(rect.x + rect.w, rect.y + rect.h)).unwrap().unwrap());
        let (x, y) = (a.x.min(b.x) - output.layout.visible.x, a.y.min(b.y) - output.layout.visible.y);
        // At its own size, all of it, on whole pixels. The canvas grows if it must.
        prop_assert_eq!(((a.x - b.x).abs(), (a.y - b.y).abs()), (w as f32, h as f32));
        let image = stage.output();
        let shown = part(&image, x as u32, y as u32, w, h);
        prop_assert!(shown.pixels == pixels, "not the pasted pixels at {x} {y}");
        cx.collect(if (image.width, image.height) == (30, 20) || (image.width, image.height) == (20, 30) { "inside" } else { "grown" });
        // One undo step, and it follows later turns.
        let mut expected = image;
        for flip in later {
            turn(&mut stage, &[flip]);
            expected = if flip { mirrored(&expected) } else { turned(&expected) };
            prop_assert_eq!(stage.output(), expected);
        }
    })
    .cover("grown", 20.)
    .cover("inside", 5.)
    .check();
}

#[derive(Clone, Copy, Debug)]
struct Stroke {
    tool: Tool,
    shape: ShapeTool,
    style: RedactStyle,
    from: (i32, i32),
    to: (i32, i32),
}

fn stroke() -> Gen<Stroke> {
    let tool = gens::constant_from([Tool::Pen, Tool::Highlight, Tool::Arrow, Tool::Shapes, Tool::Text, Tool::Redact, Tool::Step, Tool::Spotlight]);
    let place = || gens::tuple((gens::i32_range(-4..=64), gens::i32_range(-4..=54)));
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    gens::tuple((tool, shape, style(), place(), place())).map(|(tool, shape, style, from, to)| Stroke { tool, shape, style, from, to })
}

fn draw(stage: &mut Stage, stroke: Stroke) {
    // From another tool, so nothing stays selected and no handle is in the way.
    stage.act(Action::Tool { tool: Tool::Crop });
    stage.act(Action::Tool { tool: stroke.tool });
    if stroke.tool == Tool::Shapes {
        stage.act(Action::Shape { shape: stroke.shape });
    }
    stage.act(Action::Style { style: stroke.style });
    let (from, to) = (stage.on(stroke.from.0 as f32, stroke.from.1 as f32), stage.on(stroke.to.0 as f32, stroke.to.1 as f32));
    stage.drag(from, to);
    if stage.view.text.is_some() {
        stage.send(Command::InsertText { text: "Hé\n日".into(), range: None });
        stage.act(Action::Tool { tool: Tool::Select });
    }
}

#[tear_pbt::test]
fn a_new_shape_changes_only_what_it_covers() {
    property((ways(), gens::vec(stroke(), 0..=2), stroke()), |cx, (ways, first, last)| {
        let mut stage = Stage::new(60, 50);
        turn(&mut stage, &ways);
        for stroke in first {
            draw(&mut stage, stroke);
        }
        let count = stage.document().shapes.len();
        let before = stage.output();
        draw(&mut stage, last);
        let after = stage.output();
        let output = stage.editor.output().unwrap();
        prop_assert_eq!((after.width, after.height), (before.width, before.height));
        if output.document.shapes.len() == count {
            // The text tool opens a text it clicks instead of adding one.
            prop_assert!(after == before || last.tool == Tool::Text, "changed without a shape");
            return;
        }
        let shape = output.document.shapes.last().unwrap();
        let text = match &shape.kind {
            Kind::Text { text, .. } => stage.desk.renderer.text_size(text, shape.size * 5.).unwrap().unwrap(),
            _ => Size::default(),
        };
        // Bounds in oriented space. Text stays upright there, so only its corner turns.
        let mut upright = shape.clone();
        if let Kind::Text { at, .. } = &mut upright.kind {
            *at = output.orient.fwd(*at).unwrap().unwrap();
        }
        let bounds = upright.facts(text).unwrap().unwrap().bounds;
        let bounds = if matches!(shape.kind, Kind::Text { .. }) { bounds } else {
            let corner = |x, y| output.orient.fwd(pt(x, y)).unwrap().unwrap();
            spanning(corner(bounds.x, bounds.y), corner(bounds.x + bounds.w, bounds.y + bounds.h))
        };
        // The first spotlight dims everything else, and another one lights its own box.
        let spotlight = |shape: &enquadre_core::model::Shape| matches!(shape.kind, Kind::Spotlight { .. });
        let outside = spotlight(shape) && !output.document.shapes[..count].iter().any(spotlight);
        // All spotlights are painted where the first one is, so a later blur mixes what a new one lights.
        let later = if spotlight(shape) { mixed(&output) } else { vec![] };
        let mut changed = 0;
        for y in 0..after.height {
            for x in 0..after.width {
                if at(&after, x, y) == at(&before, x, y) {
                    continue;
                }
                changed += 1;
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                // Smooth edges reach into the next pixel.
                let inside = px >= bounds.x - 1.5 && px <= bounds.x + bounds.w + 1.5 && py >= bounds.y - 1.5 && py <= bounds.y + bounds.h + 1.5;
                let deep = px > bounds.x + 1. && px < bounds.x + bounds.w - 1. && py > bounds.y + 1. && py < bounds.y + bounds.h - 1.;
                let mixes = later.iter().any(|r| near_pixel(r, x as f32, y as f32));
                prop_assert!(mixes || if outside { !deep } else { inside }, "pixel {x} {y} changed by {:?} within {bounds:?}", shape.kind);
            }
        }
        cx.collect(if changed > 0 { "changed" } else { "unseen" });
        stage.act(Action::Undo);
        prop_assert_eq!(stage.output(), before);
    })
    .cover("changed", 60.)
    .check();
}

#[tear_pbt::test]
fn a_crop_cuts_the_picture_it_shows() {
    let edge = || gens::tuple((gens::i32_range(0..=60), gens::i32_range(0..=50)));
    property((gens::vec(stroke(), 0..=3), ways(), edge(), edge()), |cx, (strokes, ways, a, b)| {
        let mut stage = Stage::new(60, 50);
        for stroke in strokes {
            draw(&mut stage, stroke);
        }
        turn(&mut stage, &ways);
        let whole = stage.output();
        stage.act(Action::Tool { tool: Tool::Crop });
        prop_assert_eq!(stage.shown(), whole);
        let near = |v: i32, max: u32| v.min(max as i32) as u32;
        let (x0, x1) = (near(a.0.min(b.0), whole.width), near(a.0.max(b.0), whole.width));
        let (y0, y1) = (near(a.1.min(b.1), whole.height), near(a.1.max(b.1), whole.height));
        assume!(x1 - x0 >= 1 && y1 - y0 >= 1);
        // From outside the image a drag draws a new crop, so shrink the whole one corner by corner.
        let corner = stage.view.overlay.handles[2];
        let to = stage.on(x1 as f32, y1 as f32);
        stage.drag(corner, to);
        let corner = stage.view.overlay.handles[0];
        let to = stage.on(x0 as f32, y0 as f32);
        stage.drag(corner, to);
        prop_assert_eq!(stage.shown(), whole, "cropping keeps the canvas");
        let Some(crop) = stage.document().crop else {
            prop_assert_eq!(stage.output(), whole);
            return;
        };
        cx.collect("cropped");
        prop_assert!(near_edge(crop.x + crop.w, x1) && near_edge(crop.y + crop.h, y1), "{crop:?} for {x0} {y0} {x1} {y1}");
        let cut = stage.output();
        prop_assert_eq!((cut.width, cut.height), (crop.w as u32, crop.h as u32));
        // Redactions mix only the pixels that the crop keeps, so their boxes may look different.
        let output = stage.editor.output().unwrap();
        let mixed = mixed(&output);
        for y in 0..cut.height {
            for x in 0..cut.width {
                let (px, py) = (x as f32 + crop.x, y as f32 + crop.y);
                if !mixed.iter().any(|r| near_pixel(r, px, py)) {
                    let (new, old) = (at(&cut, x, y), at(&whole, px as u32, py as u32));
                    prop_assert_eq!(new, old, "at {x} {y} of {crop:?}");
                }
            }
        }
        prop_assert_eq!(stage.view.width, whole.width);
        stage.act(Action::CropDone);
        prop_assert_eq!((stage.view.width, stage.view.height), (cut.width, cut.height));
    })
    .cover("cropped", 50.)
    .check();
}

/// The boxes whose pixels are blurred or pixelated together, in oriented space.
fn mixed(output: &Scene) -> Vec<Rect> {
    let corner = |x, y| output.orient.fwd(pt(x, y)).unwrap().unwrap();
    let boxes = output.document.shapes.iter().filter_map(|shape| match shape.kind {
        Kind::Redact { rect, style: RedactStyle::Blur | RedactStyle::Pixelate, .. } => Some(rect),
        _ => None,
    });
    boxes.map(|r| spanning(corner(r.x, r.y), corner(r.x + r.w, r.y + r.h))).collect()
}

fn spanning(a: Pt, b: Pt) -> Rect {
    Rect { x: a.x.min(b.x), y: a.y.min(b.y), w: (a.x - b.x).abs(), h: (a.y - b.y).abs() }
}

/// Whether the pixel at `x`, `y` touches `r`.
fn near_pixel(r: &Rect, x: f32, y: f32) -> bool {
    x + 1. >= r.x && x <= r.x + r.w && y + 1. >= r.y && y <= r.y + r.h
}

fn near_edge(a: f32, b: u32) -> bool {
    (a - b as f32).abs() <= 0.01
}

#[tear_pbt::test]
fn the_frame_goes_around_the_picture() {
    let setting = gens::tuple((gens::i32_range(-30..=30), gens::i32_range(-10..=10), gens::bool()));
    property((gens::vec(stroke(), 0..=2), background(), setting), |_, (strokes, background, (padding, radius, shadow))| {
        use enquadre_core::edit::Slider;
        let mut stage = Stage::new(60, 50);
        for stroke in strokes {
            // Next to the round corners the other styles mix other pixels.
            draw(&mut stage, Stroke { style: RedactStyle::Black, ..stroke });
        }
        let bare = stage.output();
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::Background { background });
        stage.act(Action::Adjust { slider: Slider::Padding, delta: padding.into() });
        stage.act(Action::Adjust { slider: Slider::Radius, delta: radius.into() });
        if shadow {
            stage.act(Action::Shadow);
        }
        let framed = stage.output();
        let frame = stage.document().frame;
        let edge = frame.padding as u32;
        prop_assert_eq!((framed.width, framed.height), (bare.width + 2 * edge, bare.height + 2 * edge));
        prop_assert_eq!((stage.view.width, stage.view.height), (framed.width, framed.height));
        // Corners are round and shapes may reach over them, but the middle is the picture itself.
        let round = frame.radius.ceil() as u32 + 1;
        let inner = |v: u32, size: u32| v >= round && v + round < size;
        for (x, y) in (0..60).flat_map(|x| (0..50).map(move |y| (x, y))).filter(|&(x, y)| (x, y) == (30, 25) || inner(x, 60) || inner(y, 50)) {
            let (a, b) = (at(&framed, edge + x, edge + y), at(&bare, x, y));
            // A soft edge moved by the padding is rounded anew, which can tip it to the next level.
            prop_assert!(a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 1), "{a:?} not {b:?} at {x} {y} with {frame:?}");
        }
        stage.act(Action::FrameOn);
        prop_assert_eq!(stage.output(), bare);
    })
    .check();
}

#[tear_pbt::test]
fn a_click_finds_the_shape_it_sees() {
    property((ways(), stroke()), |cx, (ways, stroke)| {
        assume!(!matches!(stroke.tool, Tool::Spotlight));
        let mut stage = Stage::new(60, 50);
        turn(&mut stage, &ways);
        let before = stage.output();
        draw(&mut stage, stroke);
        assume!(!stage.document().shapes.is_empty());
        let after = stage.output();
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::FrameOn);
        stage.act(Action::Tool { tool: Tool::Select });
        let mut seen = 0;
        for y in (0..after.height).step_by(3) {
            for x in (0..after.width).step_by(3) {
                if at(&after, x, y) == at(&before, x, y) {
                    continue;
                }
                seen += 1;
                let spot = stage.on(x as f32 + 0.5, y as f32 + 0.5);
                stage.drag(spot, spot);
                prop_assert_eq!(stage.view.selected, Some(0), "at {x} {y}");
                stage.act(Action::Tool { tool: Tool::Frame });
                stage.act(Action::FrameOn);
                stage.act(Action::Tool { tool: Tool::Select });
            }
        }
        cx.collect(if seen > 0 { "seen" } else { "hidden" });
    })
    .cover("seen", 60.)
    .check();
}

#[test]
fn every_preset_has_a_color_to_start_a_gradient_from() {
    use enquadre_core::model::Background;
    for index in 0..presets().unwrap().len() as u64 {
        let mut stage = Stage::new(20, 20);
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::Background { background: Background::Preset { index } });
        assert_eq!(stage.document().frame.background, Background::Preset { index });
        let picker = stage.act(Action::Picker).picker.clone().unwrap();
        assert!(matches!(picker.gradient.unwrap().gradient, Background::Gradient { angle: 135, .. }));
    }
}

/// Two arrows that Tear found: cropping them changed pixels of their heads.
#[test]
fn a_cropped_arrow_keeps_its_edges() {
    let arrows = [((16, 4), (4, 31), vec![false], (24, 0), (2, 10)), ((42, 0), (2, 12), vec![false, true, true], (35, 0), (11, 13))];
    for (from, to, ways, a, b) in arrows {
        let mut stage = Stage::new(60, 50);
        draw(&mut stage, Stroke { tool: Tool::Arrow, shape: ShapeTool::Rectangle, style: RedactStyle::Pixelate, from, to });
        turn(&mut stage, &ways);
        let whole = stage.output();
        stage.act(Action::Tool { tool: Tool::Crop });
        for (handle, x, y) in [(2, a.0, b.1), (0, b.0, a.1)] {
            let corner = stage.view.overlay.handles[handle];
            let to = stage.on(x as f32, y as f32);
            stage.drag(corner, to);
        }
        let crop = stage.document().crop.unwrap();
        let cut = stage.output();
        for (x, y) in (0..cut.height).flat_map(|y| (0..cut.width).map(move |x| (x, y))) {
            assert_eq!(at(&cut, x, y), at(&whole, x + crop.x as u32, y + crop.y as u32), "at {x} {y}");
        }
    }
}
