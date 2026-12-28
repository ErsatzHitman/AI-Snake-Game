//! What whole gestures do: crops, resizes and pastes at any zoom, however the pointer gets there.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{Action, Command, Held, ShapeTool, Slider, Tool, TrayItem},
    model::{Document, Kind, Pt, Rect, Shape, pt},
};
use tear_pbt::prelude::*;

/// Device pixels per point at which the image shows at 100%, 200%, 400% and 50%, all exact.
fn scale() -> Gen<f32> {
    gens::constant_from([1., 0.5, 0.25, 2.])
}

fn zoomed(width: u32, height: u32, scale: f32) -> Stage {
    let mut stage = Stage::blank(width, height);
    stage.send(Command::Viewport { width: 4000., height: 4000., scale });
    stage
}

fn spot() -> Gen<(i32, i32)> {
    gens::tuple((gens::i32_range(-10..=70), gens::i32_range(-10..=50)))
}

/// The document's size after its turns.
fn size(document: &Document, width: f32, height: f32) -> (f32, f32) {
    if document.turns % 2 == 1 { (height, width) } else { (width, height) }
}

fn crop(stage: &Stage) -> Rect {
    let (w, h) = size(&stage.document(), stage.width as f32, stage.height as f32);
    stage.document().crop.unwrap_or(Rect { x: 0., y: 0., w, h })
}

fn right(r: Rect) -> f32 {
    r.x + r.w
}

fn bottom(r: Rect) -> f32 {
    r.y + r.h
}

fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect { x, y, w: right(a).max(right(b)) - x, h: bottom(a).max(bottom(b)) - y }
}

/// The canvas that the crop tool shows.
fn canvas(stage: &Stage) -> Rect {
    let (w, h) = size(&stage.document(), stage.width as f32, stage.height as f32);
    union(crop(stage), Rect { x: 0., y: 0., w, h })
}

/// Crops by dragging two corners of the crop to points of the image, which may be outside it.
fn cropped(stage: &mut Stage, corners: [(i32, i32); 2]) {
    stage.act(Action::Tool { tool: Tool::Crop });
    for (handle, to) in [(2, corners[0]), (0, corners[1])] {
        let from = stage.view.overlay.handles[handle];
        let origin = canvas(stage);
        let to = stage.on(to.0 as f32 - origin.x, to.1 as f32 - origin.y);
        stage.drag(from, to);
    }
}

#[tear_pbt::test]
fn moving_the_crop_keeps_its_size() {
    let by = gens::tuple((gens::i32_range(-150..=150), gens::i32_range(-150..=150)));
    property((scale(), gens::bool(), spot(), spot(), gens::vec(by, 1..=4)), |cx, (scale, turned, a, b, moves)| {
        let mut stage = zoomed(60, 40, scale);
        if turned {
            stage.act(Action::Rotate);
        }
        cropped(&mut stage, [a, b]);
        for (dx, dy) in moves {
            let (before, area) = (crop(&stage), canvas(&stage));
            let frame = stage.view.overlay.crop.clone().unwrap().rect;
            let middle = pt(frame.x + frame.w / 2., frame.y + frame.h / 2.);
            let zoom = stage.view.scale;
            stage.drag(middle, pt(middle.x + dx as f32, middle.y + dy as f32));
            let after = crop(&stage);
            prop_assert_eq!((after.w, after.h), (before.w, before.h), "{before:?} to {after:?}");
            // One pixel always stays on the canvas.
            let there = |start: f32, by: i32, size: f32, low: f32, high: f32| (start + by as f32 / zoom).max(low + 1. - size).min(high - 1.);
            let (x, y) = (there(before.x, dx, before.w, area.x, right(area)), there(before.y, dy, before.h, area.y, bottom(area)));
            prop_assert!((after.x - x).abs() <= 0.51 && (after.y - y).abs() <= 0.51, "{after:?} for {x} {y}");
            if after.x < 0. && right(after) > 0. && (dx as f32 / zoom).fract() != 0. {
                cx.collect("half a pixel over the edge");
            }
        }
    })
    .cover("half a pixel over the edge", 5.)
    .check();
}

#[tear_pbt::test]
fn an_edge_of_the_crop_moves_alone() {
    // Taken a little beside its middle, an edge doesn't jump to the pointer.
    let step = gens::tuple((gens::usize_range(4..=7), gens::i32_range(-120..=120), gens::i32_range(-30..=30), gens::i32_range(-5..=5)));
    let (a, b) = ((gens::i32_range(35..=70), gens::i32_range(25..=50)), (gens::i32_range(-10..=15), gens::i32_range(-10..=10)));
    property((scale(), gens::tuple(a), gens::tuple(b), gens::vec(step, 1..=4), gens::constant_from([0, 0, 1, 2, 3, 4])), |cx, (scale, a, b, steps, aspect)| {
        let mut stage = zoomed(60, 40, scale);
        cropped(&mut stage, [a, b]);
        stage.act(Action::Aspect { index: aspect });
        for (handle, along, across, beside) in steps {
            let (before, zoom) = (crop(&stage), stage.view.scale);
            // Corners and edges can't be told apart on a small crop.
            if before.w * zoom < 40. || before.h * zoom < 40. {
                continue;
            }
            let (middle, sideways, beside) = (stage.view.overlay.handles[handle], handle >= 6, beside as f32);
            let from = if sideways { pt(middle.x + beside, middle.y) } else { pt(middle.x, middle.y + beside) };
            let to = if sideways { pt(from.x + along as f32, from.y + across as f32) } else { pt(from.x + across as f32, from.y + along as f32) };
            stage.drag(from, to);
            let after = crop(&stage);
            if after == before {
                continue;
            }
            cx.collect(if aspect == 0 { "free" } else { "locked" });
            // Along the drag: the other side stays, and this one is under the pointer.
            let line = |r: Rect| if sideways { (r.x, right(r)) } else { (r.y, bottom(r)) };
            let cross = |r: Rect| if sideways { (r.y, bottom(r)) } else { (r.x, right(r)) };
            let first = handle % 2 == 0;
            let (old, new) = (line(before), line(after));
            let (fixed, moved) = if first { (old.1, old.0) } else { old };
            let there = moved + along as f32 / zoom;
            prop_assert!(new.0 == fixed || new.1 == fixed, "{fixed} moved: {before:?} to {after:?}");
            prop_assert!((new.0 - there).abs().min((new.1 - there).abs()) <= 1., "not at {there}: {after:?}");
            let (old, new) = (cross(before), cross(after));
            if aspect == 0 {
                prop_assert_eq!(old, new, "{before:?} to {after:?}");
            } else {
                prop_assert!((old.0 + old.1 - new.0 - new.1).abs() <= 2., "the middle moved: {before:?} to {after:?}");
            }
        }
    })
    .cover("free", 15.)
    .cover("locked", 30.)
    .check();
}

#[tear_pbt::test]
fn an_aspect_is_the_largest_crop_around_the_middle() {
    property((gens::u32_range(1..=90), gens::u32_range(1..=90), spot(), spot(), gens::u64_range(1..=4)), |cx, (w, h, a, b, aspect)| {
        let mut stage = Stage::blank(w, h);
        cropped(&mut stage, [a, b]);
        let (before, area) = (crop(&stage), canvas(&stage));
        stage.act(Action::Aspect { index: aspect });
        let after = crop(&stage);
        let ratio = [1., 4. / 3., 16. / 9., 9. / 16.][aspect as usize - 1];
        let wide = (area.h * ratio).min(area.w);
        let high = wide / ratio;
        cx.collect(if area == before { "whole" } else { "part" });
        prop_assert!((after.w - wide).abs() <= 1. && (after.h - high).abs() <= 1., "{after:?} isn't {wide} by {high}");
        prop_assert!(after.x >= area.x && after.y >= area.y && right(after) <= right(area) && bottom(after) <= bottom(area), "{after:?} in {area:?}");
        let middle = |start: f32, size: f32, new: f32, low: f32, high: f32| (start + size / 2.).min(high - new / 2.).max(low + new / 2.);
        let (x, y) = (middle(before.x, before.w, wide, area.x, right(area)), middle(before.y, before.h, high, area.y, bottom(area)));
        prop_assert!((after.x + after.w / 2. - x).abs() <= 1. && (after.y + after.h / 2. - y).abs() <= 1., "{after:?} around {x} {y}");
    })
    .cover("part", 40.)
    .check();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Pull {
    Draw(Tool, ShapeTool),
    Handle(usize),
    Middle,
    CropHandle(usize),
    CropMiddle,
}

#[tear_pbt::test]
fn only_the_end_of_a_drag_counts() {
    let tool = gens::constant_from([Tool::Arrow, Tool::Shapes, Tool::Shapes, Tool::Highlight, Tool::Redact, Tool::Spotlight, Tool::Step]);
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    let drawn = gens::option(gens::tuple((tool.clone(), shape.clone(), spot(), spot())));
    let pull = gens::one_of([
        gens::tuple((tool, shape)).map(|(tool, shape)| Pull::Draw(tool, shape)),
        gens::usize_range(0..=3).map(Pull::Handle),
        gens::constant(Pull::Middle),
        gens::usize_range(0..=7).map(Pull::CropHandle),
        gens::constant(Pull::CropMiddle),
    ]);
    // Inside the image, where every crop is possible.
    let place = || gens::tuple((gens::i32_range(1..=59), gens::i32_range(1..=39)));
    let input = (scale(), drawn, pull, place(), gens::vec(place(), 0..=4), place(), gens::tuple((gens::bool(), gens::u64_range(0..=4))));
    property(input, |cx, (scale, drawn, pull, from, way, to, (shift, aspect))| {
        let mut ends = vec![];
        for way in [&way[..], &[]] {
            let mut stage = zoomed(60, 40, scale);
            match drawn {
                Some((tool, shape, a, b)) => {
                    stage.act(Action::Tool { tool });
                    if tool == Tool::Shapes {
                        stage.act(Action::Shape { shape });
                    }
                    let (a, b) = (stage.on(a.0 as f32, a.1 as f32), stage.on(b.0 as f32, b.1 as f32));
                    stage.drag(a, b);
                }
                None => _ = stage.layer(12, 7, &picture(12, 7, 2), None),
            }
            let start = match pull {
                Pull::Draw(tool, shape) => {
                    stage.act(Action::Tool { tool: Tool::Frame });
                    stage.act(Action::FrameOn);
                    stage.act(Action::Tool { tool });
                    if tool == Tool::Shapes {
                        stage.act(Action::Shape { shape });
                    }
                    stage.on(from.0 as f32, from.1 as f32)
                }
                Pull::CropHandle(_) | Pull::CropMiddle => {
                    stage.act(Action::Tool { tool: Tool::Crop });
                    stage.act(Action::Aspect { index: aspect });
                    let r = stage.view.overlay.crop.clone().unwrap().rect;
                    if let Pull::CropHandle(i) = pull { stage.view.overlay.handles[i] } else { pt(r.x + r.w / 2., r.y + r.h / 2.) }
                }
                Pull::Handle(i) => {
                    let handles = &stage.view.overlay.handles;
                    if handles.is_empty() { continue }
                    handles[i % handles.len()]
                }
                Pull::Middle => {
                    stage.act(Action::Tool { tool: Tool::Select });
                    let Some(r) = stage.view.overlay.outline else { continue };
                    let handles = &stage.view.overlay.handles;
                    if handles.len() == 2 { pt((handles[0].x + handles[1].x) / 2., (handles[0].y + handles[1].y) / 2.) } else { pt(r.x + r.w / 2., r.y + r.h / 2.) }
                }
            };
            let to = stage.on(to.0 as f32, to.1 as f32);
            // The press itself isn't on the way.
            let way: Vec<Pt> = way.iter().map(|p| stage.on(p.0 as f32, p.1 as f32)).filter(|p| *p != start).collect();
            if to == start { continue }
            stage.send(Command::Press { at: start, clicks: 1 });
            for at in way.iter().copied().chain([to]) {
                stage.send(Command::Move { at, held: Held::Left, shift });
            }
            stage.send(Command::Release { at: to });
            cx.collect(match pull { Pull::Draw(..) => "draw", Pull::Handle(_) => "handle", Pull::Middle => "move", _ => "crop" });
            ends.push(stage.document());
        }
        if let [a, b] = &ends[..] {
            // A move adds up steps, which f32 rounds.
            let same = a.shapes.len() == b.shapes.len() && a.crop == b.crop && a.shapes.iter().zip(&b.shapes).all(|(a, b)| alike(a, b, 0.001));
            prop_assert!(same, "{a:?} or {b:?}");
        }
    })
    .cover("draw", 10.)
    .cover("handle", 5.)
    .cover("move", 5.)
    .cover("crop", 10.)
    .check();
}

fn points(shape: &Shape) -> Vec<Pt> {
    match &shape.kind {
        Kind::Pen { points } => points.clone(),
        Kind::Arrow { a, b } | Kind::Line { a, b } => vec![*a, *b],
        Kind::Text { at, .. } | Kind::Step { at, .. } => vec![*at],
        Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Redact { rect, .. }
        | Kind::Spotlight { rect } | Kind::Image { rect, .. } => vec![pt(rect.x, rect.y), pt(right(*rect), bottom(*rect))],
    }
}

/// Whether two shapes differ by at most `slack` pixels.
fn alike(a: &Shape, b: &Shape, slack: f32) -> bool {
    let (p, q) = (points(a), points(b));
    (a.color, a.size, a.crop_with_source) == (b.color, b.size, b.crop_with_source)
        && std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
        && p.len() == q.len()
        && p.iter().zip(&q).all(|(p, q)| (p.x - q.x).abs() <= slack && (p.y - q.y).abs() <= slack)
}

#[tear_pbt::test]
fn the_zoom_never_changes_what_a_drag_draws() {
    let tool = gens::constant_from([Tool::Pen, Tool::Arrow, Tool::Shapes, Tool::Highlight, Tool::Redact, Tool::Spotlight, Tool::Step, Tool::Text]);
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    let look = gens::tuple((gens::i32_range(-6..=9), gens::i32_range(-300..=300), gens::i32_range(-300..=300), gens::constant_from([0.75, 1., 1.25, 1.5, 3.])));
    property((tool, shape, spot(), spot(), look, gens::bool()), |cx, (tool, shape, from, to, (zoom, dx, dy, scale), framed)| {
        let mut ends = vec![];
        for plain in [true, false] {
            let mut stage = Stage::new(60, 40);
            if !plain {
                stage.send(Command::Viewport { width: 1900., height: 1700., scale });
                for _ in 0..zoom.abs() {
                    stage.act(Action::Zoom { direction: zoom.signum().into() });
                }
                stage.send(Command::Wheel { dx: dx as f32, dy: dy as f32, ctrl: false });
            }
            if framed {
                stage.act(Action::FrameOn);
            }
            stage.act(Action::Tool { tool });
            if tool == Tool::Shapes {
                stage.act(Action::Shape { shape });
            }
            let edge = stage.editor.scene().unwrap().layout.padding;
            let (a, b) = (stage.on(from.0 as f32 + edge, from.1 as f32 + edge), stage.on(to.0 as f32 + edge, to.1 as f32 + edge));
            if a.y <= enquadre_core::edit::HEADER { return }
            stage.drag(a, b);
            if stage.view.text.is_some() {
                stage.send(Command::InsertText { text: "a".into(), range: None });
            }
            ends.push((stage.document(), stage.view.scale));
        }
        let long = match (tool, shape) {
            (Tool::Arrow, _) | (Tool::Shapes, ShapeTool::Line) => f32::hypot,
            // A circle takes the longer side for both.
            (Tool::Shapes, ShapeTool::Circle) => f32::max,
            _ => f32::min,
        };
        // On the limit of what is kept, rounding decides.
        if (long((from.0 - to.0).abs() as f32, (from.1 - to.1).abs() as f32) - 2.).abs() < 0.1 { return }
        let ((a, _), (b, zoom)) = (&ends[0], &ends[1]);
        cx.collect(if a.shapes.is_empty() { "nothing" } else { "drawn" });
        prop_assert!(a.shapes.len() == b.shapes.len() && a.shapes.iter().zip(&b.shapes).all(|(a, b)| alike(a, b, 0.05)), "{:?} or at {zoom} {:?}", a.shapes, b.shapes);
    })
    .cover("drawn", 60.)
    .check();
}

#[tear_pbt::test]
fn a_pasted_picture_lands_where_the_window_looks() {
    let away = || gens::frequency([(9, gens::i32_range(-110..=110)), (1, gens::i32_range(-20_000..=20_000))]);
    let look = gens::tuple((gens::i32_range(0..=14), away(), away()));
    let side = || gens::u32_range(1..=30);
    let ways = gens::vec(gens::bool(), 0..=3);
    property((gens::u32_range(1..=300), gens::u32_range(1..=300), look, side(), side(), ways), |cx, (w, h, (zoom, dx, dy), pw, ph, ways)| {
        let (width, height) = (900., 700.);
        let mut stage = Stage::blank(w, h);
        stage.send(Command::Viewport { width, height, scale: 1. });
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        for _ in 0..zoom {
            stage.act(Action::Zoom { direction: 1 });
        }
        // Percent of the way until nothing is left to see, and sometimes much farther.
        let away = |by: i32, image: f32, window: f32| by as f32 * (image + window) / 200.;
        let (dx, dy) = (away(dx, stage.view.image.w, width), away(dy, stage.view.image.h, height));
        stage.send(Command::Wheel { dx, dy, ctrl: false });
        // Rounded to the screen's pixels, the image's pixels aren't quite square.
        let image = stage.view.image;
        let (across, down) = (image.w / stage.view.width as f32, image.h / stage.view.height as f32);
        // The nearest edge of the image when it's out of sight.
        let seen = |start: f32, size: f32, low: f32, high: f32| {
            let end = start + size;
            if end <= low { (end, end) } else if start >= high { (start, start) } else { (start.max(low), end.min(high)) }
        };
        let (x, y) = (seen(image.x, image.w, 0., width), seen(image.y, image.h, 52., height));
        cx.collect(if x.0 >= x.1 || y.0 >= y.1 { "out of sight" } else if image.w > width || image.h > height { "close" } else { "whole" });
        stage.layer(pw, ph, &picture(pw, ph, 5), None);
        let output = stage.editor.output().unwrap();
        let shape = output.document.shapes[0].clone();
        let Kind::Image { rect, .. } = shape.kind else { panic!("no picture") };
        let middle = output.orient.fwd(pt(rect.x + rect.w / 2., rect.y + rect.h / 2.)).unwrap().unwrap();
        let (cx_, cy) = (((x.0 + x.1) / 2. - image.x) / across, ((y.0 + y.1) / 2. - image.y) / down);
        prop_assert!((middle.x - cx_).abs() <= 1.01 && (middle.y - cy).abs() <= 1.01, "{middle:?} for {cx_} {cy}");
        prop_assert_eq!((stage.view.tool, stage.view.selected), (Tool::Select, Some(0)));
    })
    .cover("close", 20.)
    .cover("whole", 20.)
    .cover("out of sight", 5.)
    .check();
}

#[test]
fn a_picture_pasted_beside_an_image_out_of_sight_touches_its_edge() {
    // 116 x 148 points on the screen, so its pixels aren't square.
    let mut stage = Stage::blank(93, 118);
    stage.send(Command::Viewport { width: 900., height: 700., scale: 1. });
    stage.act(Action::Zoom { direction: 1 });
    stage.send(Command::Wheel { dx: -508., dy: 0., ctrl: false });
    assert_eq!(stage.view.image, Rect { x: -116., y: 344., w: 116., h: 148. });
    stage.layer(1, 1, &picture(1, 1, 5), None);
    let Kind::Image { rect, .. } = stage.document().shapes[0].kind else { panic!("no picture") };
    assert_eq!((rect.x, rect.y), (93., 59.));
}

#[tear_pbt::test]
fn a_resized_picture_reaches_the_pointer() {
    let side = || gens::u32_range(1..=40);
    let to = || gens::tuple((gens::i32_range(-80..=140), gens::i32_range(-80..=120)));
    property((side(), side(), gens::vec(gens::bool(), 0..=3), gens::usize_range(0..=3), gens::vec(to(), 1..=3), scale()), |cx, (w, h, ways, handle, stops, scale)| {
        let mut stage = zoomed(60, 40, scale);
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        let (iw, ih) = size(&stage.document(), 60., 40.);
        stage.layer(w, h, &picture(w, h, 5), None);
        for to in stops {
            let handles = stage.view.overlay.handles.clone();
            let (from, fixed) = (handles[handle], handles[(handle + 2) % 4]);
            let to = stage.on(to.0 as f32, to.1 as f32);
            let zoom = stage.view.scale;
            stage.drag(from, to);
            let r = stage.editor.output().unwrap();
            let Kind::Image { rect, .. } = r.document.shapes[0].kind else { panic!("no picture") };
            let (rw, rh) = size(&r.document, rect.w, rect.h);
            let (dx, dy) = ((to.x - fixed.x).abs() / zoom, (to.y - fixed.y).abs() / zoom);
            let ratio = w as f32 / h as f32;
            // Whole pixels, at least one, and at most twice the image.
            prop_assert!(rw.fract() == 0. && rh.fract() == 0. && rw >= 1. && rh >= 1.);
            prop_assert!((rw - (rh * ratio)).abs() <= 0.51 * (1. + ratio) || rw == 1. || rh == 1., "{rw} {rh} isn't {w}:{h}");
            let capped = rw + 1. >= 2. * iw || rh + 1. >= 2. * ih;
            let tiny = rw <= 4. || (from.x - fixed.x).abs() < 3. * zoom || (from.y - fixed.y).abs() < 3. * zoom;
            cx.collect(if capped { "capped" } else if tiny { "tiny" } else { "free" });
            if !capped && !tiny {
                // The box holds the pointer and has it on a side. Its ratio bends by half a pixel over each old side.
                let bend = 0.6 + 0.6 * dx.max(dy) * zoom * (1. / (from.x - fixed.x).abs() + 1. / (from.y - fixed.y).abs());
                prop_assert!(rw >= dx - bend && rh >= dy - bend && (rw - dx).min(rh - dy) <= bend, "{rw} by {rh} for {dx} {dy}");
            }
        }
    })
    .cover("capped", 10.)
    .cover("free", 30.)
    .check();
}

#[tear_pbt::test]
fn the_wheel_moves_a_zoomed_image_and_fit_brings_it_back() {
    let turn = gens::tuple((gens::i32_range(-400..=400), gens::i32_range(-400..=400)));
    property((gens::u32_range(1..=3000), gens::u32_range(1..=3000), gens::i32_range(0..=5), gens::vec(turn, 1..=5)), |cx, (w, h, zoom, turns)| {
        let mut stage = Stage::blank(w, h);
        stage.send(Command::Viewport { width: 1200., height: 900., scale: 1. });
        let fitted = stage.view.image;
        for _ in 0..zoom {
            stage.act(Action::Zoom { direction: 1 });
        }
        for (dx, dy) in turns {
            let before = stage.view.image;
            let after = stage.send(Command::Wheel { dx: dx as f32, dy: dy as f32, ctrl: false }).image;
            let (x, y) = if zoom == 0 { (0., 0.) } else { (dx as f32, dy as f32) };
            prop_assert!((after.x - before.x - x).abs() <= 1.01 && (after.y - before.y - y).abs() <= 1.01, "{before:?} to {after:?} by {x} {y}");
            prop_assert_eq!((after.w, after.h), (before.w, before.h));
        }
        cx.collect(if zoom == 0 { "fitted" } else { "moved" });
        stage.act(Action::Fit);
        prop_assert_eq!(stage.view.image, fitted);
    })
    .cover("moved", 50.)
    .check();
}

/// What the tray shows of the next drawing, or of the selection.
fn settings_of(tray: &[TrayItem]) -> Vec<TrayItem> {
    tray.iter().filter(|item| matches!(item, TrayItem::Swatches { .. } | TrayItem::Slider { .. } | TrayItem::Redact { .. })).cloned().collect()
}

#[tear_pbt::test]
fn a_drawing_has_the_settings_the_tray_shows() {
    let tool = || gens::constant_from([Tool::Pen, Tool::Arrow, Tool::Shapes, Tool::Shapes, Tool::Highlight, Tool::Redact, Tool::Redact, Tool::Text, Tool::Step]);
    let change = gens::frequency([
        (3, gens::u32_range(0..=0xff_ffff).map(|color| Action::Color { color })),
        (2, gens::constant_from([Action::EditFill { on: true }, Action::EditFill { on: false }, Action::ClearFill])),
        (2, style().map(|style| Action::Style { style })),
        (1, gens::bool().map(|on| Action::Outside { on })),
        (3, gens::tuple((gens::constant_from([Slider::Size, Slider::Strength]), gens::i64_range(-8..=8))).map(|(slider, delta)| Action::Adjust { slider, delta })),
    ]);
    let shape = gens::constant_from([ShapeTool::Rectangle, ShapeTool::Circle, ShapeTool::Line]);
    property((tool(), shape, gens::vec(change.clone(), 0..=5), gens::vec(change, 0..=4)), |cx, (tool, shape, before, after)| {
        let mut stage = Stage::new(300, 200);
        stage.act(Action::Tool { tool });
        if tool == Tool::Shapes {
            stage.act(Action::Shape { shape });
        }
        // Buttons for what the tray doesn't show aren't there to press.
        let press = |stage: &mut Stage, action: Action| {
            let tray = &stage.view.tray;
            let has = |test: fn(&TrayItem) -> bool| tray.iter().any(test);
            let there = match action {
                Action::Color { .. } => has(|item| matches!(item, TrayItem::Swatches { .. })),
                Action::EditFill { .. } => has(|item| matches!(item, TrayItem::Ink { .. })),
                Action::ClearFill => has(|item| matches!(item, TrayItem::Swatches { clear: Some(_), .. })),
                Action::Style { .. } | Action::Outside { .. } => has(|item| matches!(item, TrayItem::Redact { .. })),
                Action::Adjust { slider, .. } => tray.iter().any(|item| matches!(item, TrayItem::Slider { slider: s, .. } if *s == slider)),
                _ => true,
            };
            if there {
                stage.act(action);
            }
            there
        };
        for action in before {
            press(&mut stage, action);
        }
        let shown = settings_of(&stage.view.tray);
        let (a, b) = (stage.on(40., 40.), stage.on(200., 150.));
        stage.drag(a, b);
        prop_assert_eq!(stage.document().shapes.len(), 1);
        prop_assert_eq!(settings_of(&stage.view.tray), shown.clone());
        if tool == Tool::Text {
            stage.send(Command::InsertText { text: "a".into(), range: None });
            prop_assert_eq!(settings_of(&stage.view.tray), shown);
        }
        // What the tray changes on the drawing is what the next one gets.
        for action in after {
            let before = stage.document().shapes[0].clone();
            if !press(&mut stage, action) { continue }
            cx.collect("restyled");
            let now = stage.document().shapes[0].clone();
            prop_assert_eq!(points(&now), points(&before));
            match action {
                Action::Style { .. } | Action::Outside { .. } | Action::ClearFill | Action::EditFill { .. } | Action::Adjust { slider: Slider::Strength, .. } => {
                    prop_assert_eq!((now.color, now.size), (before.color, before.size));
                }
                Action::Adjust { .. } => prop_assert_eq!((now.color, now.kind), (before.color, before.kind)),
                _ => prop_assert_eq!(now.size, before.size),
            }
        }
        let shown = settings_of(&stage.view.tray);
        let filling = stage.view.tray.iter().any(|item| matches!(item, TrayItem::Ink { editing_fill: true, .. }));
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::Tool { tool });
        if filling {
            stage.act(Action::EditFill { on: true });
        }
        prop_assert_eq!(settings_of(&stage.view.tray), shown);
    })
    .cover("restyled", 40.)
    .check();
}

#[tear_pbt::test]
fn steps_count_on_from_the_highest() {
    let edit = gens::frequency([
        (6, gens::constant(Action::Tool { tool: Tool::Step })),
        (2, gens::constant(Action::Delete)),
        (1, gens::constant(Action::Duplicate)),
        (1, gens::constant(Action::Undo)),
        (1, gens::constant(Action::Backward)),
    ]);
    property(gens::vec(gens::tuple((edit, spot())), 1..=12), |cx, edits| {
        let mut stage = Stage::new(60, 40);
        for (action, at) in edits {
            stage.act(action);
            if action != (Action::Tool { tool: Tool::Step }) { continue }
            let numbers = |stage: &Stage| stage.document().shapes.iter().map(|s| if let Kind::Step { number, .. } = s.kind { number } else { 0 }).collect::<Vec<_>>();
            let before = numbers(&stage);
            let at = stage.on(at.0 as f32, at.1 as f32);
            stage.drag(at, at);
            let after = numbers(&stage);
            prop_assert_eq!(after.len(), before.len() + 1);
            prop_assert_eq!(after.last().copied(), Some(before.iter().max().map_or(1, |n| n + 1)));
            if before.len() > 1 { cx.collect("several"); }
        }
    })
    .cover("several", 30.)
    .check();
}

/// Duplicating a picture that the crop cuts shows all of the copy.
#[tear_pbt::test]
fn a_copy_of_a_cut_picture_is_whole() {
    let place = || gens::tuple((gens::i32_range(5..=54), gens::i32_range(5..=34)));
    property((place(), place(), place()), |cx, (at, a, b)| {
        assume!((a.0 - b.0).abs() > 4 && (a.1 - b.1).abs() > 4);
        let mut stage = Stage::new(60, 40);
        let on = stage.on(at.0 as f32 + 0.5, at.1 as f32 + 0.5);
        stage.layer(9, 9, &[255, 0, 0, 255].repeat(81), Some(on));
        cropped(&mut stage, [a, b]);
        let clip = crop(&stage);
        stage.act(Action::CropDone);
        stage.act(Action::Tool { tool: Tool::Select });
        let red = |stage: &mut Stage| stage.output().pixels.chunks(4).filter(|p| **p == [255, 0, 0, 255]).count();
        let seen = red(&mut stage);
        // The middle of the part that shows.
        let part = |at: i32, start: f32, size: f32| ((at as f32 - 4.).max(start) + (at as f32 + 5.).min(start + size)) / 2. - start;
        let (x, y) = (part(at.0, clip.x, clip.w), part(at.1, clip.y, clip.h));
        cx.collect(match seen { 0 => "hidden", 81 => "whole", _ => "cut" });
        assume!(seen > 0);
        let spot = stage.on(x, y);
        stage.drag(spot, spot);
        prop_assert_eq!(stage.view.selected, Some(0));
        stage.act(Action::Duplicate);
        // It lies 10 pixels further, so the two don't meet.
        prop_assert_eq!(red(&mut stage), seen + 81);
    })
    .cover("cut", 20.)
    .check();
}

#[tear_pbt::test]
fn a_crop_hides_texts_and_pictures_until_they_move() {
    let place = || gens::tuple((gens::i32_range(0..=50), gens::i32_range(0..=30)));
    let far = gens::constant_from([(120, 20), (-60, 20), (30, 100), (30, -50)]);
    property((gens::vec(place(), 1..=3), place(), place(), far, gens::vec(gens::bool(), 0..=2)), |cx, (pictures, a, b, far, ways)| {
        assume!((a.0 - b.0).abs() > 4 && (a.1 - b.1).abs() > 4);
        let mut stage = Stage::new(60, 40);
        for (x, y) in pictures {
            let at = stage.on(x as f32, y as f32);
            stage.layer(9, 9, &[255, 0, 0, 255].repeat(81), Some(at));
        }
        // Pictures grow the canvas, so say where in the image the corners are.
        cropped(&mut stage, [(a.0.max(b.0), a.1.max(b.1)), (a.0.min(b.0), a.1.min(b.1))]);
        let clip = crop(&stage);
        assume!(stage.document().crop.is_some() && clip.w < 60. && clip.h < 40.);
        stage.act(Action::CropDone);
        let small = stage.output();
        // Another picture far away shows more of the canvas, but not of the image.
        let away = stage.on(far.0 as f32, far.1 as f32);
        stage.layer(5, 5, &[0, 255, 0, 255].repeat(25), Some(away));
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        let output = stage.editor.output().unwrap();
        let (clip, seen) = (output.document.source_clip.expect("a crop"), output.layout.visible);
        prop_assert!(seen.w > clip.w || seen.h > clip.h);
        let image = stage.output();
        let count = |image: &enquadre_core::render::Image| image.pixels.chunks(4).filter(|p| p[3] > 0).count();
        prop_assert_eq!(count(&image), count(&small) + 25);
        // Nothing hidden answers to a click.
        stage.act(Action::Tool { tool: Tool::Frame });
        stage.act(Action::FrameOn);
        stage.act(Action::Tool { tool: Tool::Select });
        for (x, y) in (0..image.width).step_by(3).flat_map(|x| (0..image.height).step_by(3).map(move |y| (x, y))) {
            if at(&image, x, y)[3] == 0 {
                let spot = stage.on(x as f32 + 0.5, y as f32 + 0.5);
                let found = stage.send(Command::Press { at: spot, clicks: 1 }).selected;
                let near = found.is_some_and(|i| i as usize == output.document.shapes.len() - 1);
                prop_assert!(found.is_none() || near, "{found:?} at {x} {y}");
                stage.send(Command::Release { at: spot });
                cx.collect("hidden");
            }
        }
    })
    .cover("hidden", 50.)
    .check();
}

#[tear_pbt::test]
fn a_click_puts_the_caret_where_it_shows() {
    let text = gens::one_of([words(), gens::constant_from(["Hello world\nfi ffl", "e\u{301}a\u{301}o", "日本 a", "a\n\nb", "  a  "]).map(String::from)]);
    let look = gens::tuple((scale(), gens::vec(gens::bool(), 0..=3), gens::bool()));
    property((text, gens::usize_range(0..=40), look, gens::constant_from([Tool::Text, Tool::Select])), |cx, (text, at, (scale, ways, background), tool)| {
        assume!(!text.trim().is_empty() && text.len() < 60);
        let mut stage = zoomed(300, 200, scale);
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        stage.act(Action::Tool { tool: Tool::Text });
        if background {
            stage.act(Action::EditFill { on: true });
            stage.act(Action::Color { color: 0xff });
        }
        let first = stage.on(40., 60.);
        stage.send(Command::Press { at: first, clicks: 1 });
        stage.send(Command::Release { at: first });
        stage.send(Command::InsertText { text: text.clone(), range: None });
        if tool == Tool::Select {
            stage.act(Action::Tool { tool });
            let typed = &stage.document().shapes[0];
            let Kind::Text { at, .. } = typed.kind else { panic!("no text") };
            let at = stage.editor.output().unwrap().orient.fwd(at).unwrap().unwrap();
            let at = stage.on(at.x + 2., at.y + 5.);
            stage.send(Command::Press { at, clicks: 2 });
            stage.send(Command::Release { at });
        }
        let view = stage.view.text.clone().expect("still typing");
        prop_assert_eq!(&view.text, &text);
        // Where the renderer draws the caret for some character.
        let index = (0..=at.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap();
        let place = |stage: &Stage, i: usize| stage.desk.renderer.text_offset(&text, i, view.font_size).unwrap().unwrap();
        let there = place(&stage, index);
        let marks = stage.editor.text_marks(&[], &[], there).unwrap().unwrap().caret;
        let outline = stage.view.overlay.outline.unwrap();
        prop_assert!(marks.x + 1. >= outline.x && marks.x <= right(outline) && marks.y >= outline.y && bottom(marks) <= bottom(outline) + 0.01, "{marks:?} outside {outline:?}");
        let click = pt(view.origin.x + there.x * view.scale, view.origin.y + (there.y + view.font_size * 0.625) * view.scale);
        let found = stage.send(Command::Press { at: click, clicks: 1 }).text.clone().expect("still typing").selected;
        prop_assert_eq!(found.start, found.end);
        let found = place(&stage, found.start as usize);
        cx.collect(if index < text.len() { "inside" } else { "end" });
        prop_assert!((found.x - there.x).abs() < 0.6 && found.y == there.y, "{found:?} for {there:?} at {index} of {text:?}");
    })
    .cover("inside", 30.)
    .check();
}

#[tear_pbt::test]
fn the_outline_and_handles_are_around_the_drawing() {
    let look = gens::tuple((scale(), gens::vec(gens::bool(), 0..=3), gens::bool()));
    property((look, spot(), spot()), |cx, ((scale, ways, framed), from, to)| {
        let mut stage = zoomed(60, 40, scale);
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        if framed {
            stage.act(Action::FrameOn);
        }
        let edge = stage.editor.scene().unwrap().layout.padding;
        stage.act(Action::Tool { tool: Tool::Arrow });
        let (a, b) = (stage.on(from.0 as f32 + edge, from.1 as f32 + edge), stage.on(to.0 as f32 + edge, to.1 as f32 + edge));
        stage.drag(a, b);
        let Some(outline) = stage.view.overlay.outline else { return };
        cx.collect("drawn");
        for (p, end) in stage.view.overlay.handles.iter().zip([a, b]) {
            prop_assert!((p.x - end.x).abs() < 0.01 && (p.y - end.y).abs() < 0.01, "{p:?} for {end:?}");
            prop_assert!(p.x > outline.x && p.y > outline.y && p.x < right(outline) && p.y < bottom(outline));
        }
    })
    .cover("drawn", 60.)
    .check();
}

#[tear_pbt::test]
fn a_view_that_moves_under_a_drag_changes_nothing_else() {
    let change = gens::one_of([
        gens::constant_from([1, -1]).map(|direction| Command::Act { action: Action::Zoom { direction } }),
        gens::constant_from([20., -20.]).map(|dy| Command::Wheel { dx: 0., dy, ctrl: true }),
        gens::tuple((gens::i32_range(-300..=300), gens::i32_range(-300..=300))).map(|(dx, dy)| Command::Wheel { dx: dx as f32, dy: dy as f32, ctrl: false }),
        gens::constant_from([Action::Fit, Action::Actual, Action::Shortcuts]).map(|action| Command::Act { action }),
        gens::tuple((gens::i32_range(3000..=4000), gens::i32_range(3000..=4000), gens::constant_from([1., 1.25, 2.]))).map(|(w, h, scale)| Command::Viewport { width: w as f32, height: h as f32, scale }),
    ]);
    let what = gens::constant_from(["draw", "line", "move", "handle", "crop corner", "crop edge", "crop"]);
    let inside = || gens::tuple((gens::i32_range(1..=59), gens::i32_range(1..=39)));
    property((what, inside(), inside(), gens::vec(gens::tuple((change, inside())), 1..=5)), |cx, (what, from, to, changes)| {
        // On the limit of what is kept, 2 pixels, rounding decides.
        assume!(from != to && (from.0 - to.0).abs() != 2 && (from.1 - to.1).abs() != 2);
        let mut ends = vec![];
        for changes in [&changes[..], &[]] {
            let mut stage = Stage::blank(60, 40);
            stage.act(Action::Zoom { direction: 1 });
            stage.act(Action::Tool { tool: Tool::Highlight });
            let (a, b) = (stage.on(20., 10.), stage.on(45., 30.));
            stage.drag(a, b);
            let mut place = pt(from.0 as f32, from.1 as f32);
            match what {
                "draw" | "line" => {
                    stage.act(Action::Tool { tool: if what == "draw" { Tool::Redact } else { Tool::Arrow } });
                }
                "move" => {
                    stage.act(Action::Tool { tool: Tool::Select });
                    place = pt(32., 20.);
                }
                "handle" => place = pt(20., 10.),
                _ => {
                    cropped(&mut stage, [(50, 35), (10, 5)]);
                    place = match what { "crop corner" => pt(10., 5.), "crop edge" => pt(30., 5.), _ => pt(30., 20.) };
                }
            }
            let start = stage.on(place.x, place.y);
            stage.send(Command::Press { at: start, clicks: 1 });
            for (command, way) in changes {
                stage.send(command.clone());
                if stage.view.shortcuts { stage.act(Action::Shortcuts); }
                let at = stage.on(way.0 as f32, way.1 as f32);
                stage.send(Command::Move { at, held: Held::Left, shift: false });
            }
            let end = stage.on(to.0 as f32, to.1 as f32);
            stage.send(Command::Move { at: end, held: Held::Left, shift: false });
            stage.send(Command::Release { at: end });
            ends.push(stage.document());
        }
        cx.collect(what);
        let (a, b) = (&ends[0], &ends[1]);
        let same = a.shapes.len() == b.shapes.len() && a.crop == b.crop && a.shapes.iter().zip(&b.shapes).all(|(a, b)| alike(a, b, 0.05));
        prop_assert!(same, "{a:?} or {b:?}");
    })
    .cover("crop", 5.)
    .cover("handle", 5.)
    .check();
}

#[tear_pbt::test]
fn arrow_keys_and_copies_go_the_way_the_screen_shows() {
    let step = gens::constant_from([("left", -1., 0.), ("right", 1., 0.), ("up", 0., -1.), ("down", 0., 1.), ("d", 10., 10.)]);
    let look = gens::tuple((scale(), gens::vec(gens::bool(), 0..=3), gens::bool()));
    property((look, gens::constant_from(["picture", "arrow", "text", "box"]), gens::vec(gens::tuple((step, gens::bool())), 1..=8)), |cx, ((scale, ways, framed), what, steps)| {
        let mut stage = zoomed(60, 40, scale);
        for flip in ways {
            stage.act(if flip { Action::Flip } else { Action::Rotate });
        }
        if framed {
            stage.act(Action::FrameOn);
        }
        match what {
            "picture" => _ = stage.layer(12, 7, &picture(12, 7, 2), None),
            "text" => {
                stage.act(Action::Tool { tool: Tool::Text });
                let at = stage.on(60., 60.);
                stage.send(Command::Press { at, clicks: 1 });
                stage.send(Command::Release { at });
                stage.send(Command::InsertText { text: "ab".into(), range: None });
                stage.key("escape");
            }
            _ => {
                stage.act(Action::Tool { tool: if what == "box" { Tool::Highlight } else { Tool::Arrow } });
                let (a, b) = (stage.on(30., 30.), stage.on(55., 50.));
                stage.drag(a, b);
            }
        }
        prop_assert!(stage.view.selected.is_some(), "{what}");
        for ((key, dx, dy), shift) in steps {
            let (before, scene) = (stage.document(), stage.editor.output().unwrap());
            let selected = stage.view.selected.unwrap() as usize;
            let copies = key == "d";
            stage.send(Command::Key { key: key.into(), ctrl: copies, shift, alt: false, text: None });
            let after = stage.document();
            let far = if shift && !copies { 10. } else { 1. };
            prop_assert_eq!(after.shapes.len(), before.shapes.len() + usize::from(copies));
            let now = stage.view.selected.unwrap() as usize;
            prop_assert_eq!(now, if copies { before.shapes.len() } else { selected });
            let there = |p: &Pt| scene.orient.fwd(*p).unwrap().unwrap();
            let middle = |shape: &Shape| {
                let p = points(shape);
                let (a, b) = (there(&p[0]), there(p.last().unwrap()));
                pt((a.x + b.x) / 2., (a.y + b.y) / 2.)
            };
            let (a, b) = (middle(&before.shapes[selected]), middle(&after.shapes[now]));
            prop_assert!((b.x - a.x - dx * far).abs() < 0.01 && (b.y - a.y - dy * far).abs() < 0.01, "{a:?} to {b:?} by {key}");
            for (i, shape) in before.shapes.iter().enumerate() {
                if copies || i != selected { prop_assert_eq!(shape, &after.shapes[i]) }
            }
            stage.act(Action::Undo);
            prop_assert_eq!(stage.document(), before);
            stage.act(Action::Redo);
            prop_assert_eq!(stage.document(), after);
            // Undo drops the selection. Pick it again.
            let p = stage.editor.output().unwrap();
            stage.act(Action::Tool { tool: Tool::Select });
            let m = p.orient.fwd(points(&stage.document().shapes[now])[0]).unwrap().unwrap();
            let last = p.orient.fwd(*points(&stage.document().shapes[now]).last().unwrap()).unwrap().unwrap();
            let (dx, dy) = if what == "text" { (3., 6.) } else { ((last.x - m.x) / 2., (last.y - m.y) / 2.) };
            let at = stage.on(m.x + dx - p.layout.visible.x + p.layout.padding, m.y + dy - p.layout.visible.y + p.layout.padding);
            stage.send(Command::Press { at, clicks: 1 });
            stage.send(Command::Release { at });
            prop_assert_eq!(stage.view.selected, Some(now as u64), "clicked {at:?}");
            prop_assert_eq!(stage.document(), after);
        }
        cx.collect(what);
    })
    .cover("picture", 10.)
    .cover("text", 10.)
    .check();
}

#[tear_pbt::test]
fn a_press_lands_on_the_pixel_painted_there() {
    let side = || gens::frequency([(3, gens::u32_range(1..=60)), (3, gens::u32_range(60..=3000)), (1, gens::u32_range(3000..=30_000))]);
    let part = || gens::tuple((gens::i32_range(0..=100), gens::i32_range(0..=100)));
    let look = gens::tuple((gens::i32_range(-3..=5), gens::constant_from([1., 1.25, 1.5, 2.]), gens::bool()));
    property((side(), side(), look, part(), part()), |cx, (w, h, (zoom, scale, turned), a, b)| {
        let mut stage = Stage::blank(w, h);
        stage.send(Command::Viewport { width: 1300., height: 900., scale });
        if turned {
            stage.act(Action::Rotate);
        }
        for _ in 0..zoom.abs() {
            stage.act(Action::Zoom { direction: zoom.signum().into() });
        }
        let (w, h) = if turned { (h as f32, w as f32) } else { (w as f32, h as f32) };
        let r = stage.view.image;
        let painted = |p: (i32, i32)| pt(r.x + r.w * p.0 as f32 / 100., r.y + r.h * p.1 as f32 / 100.);
        let there = |p: (i32, i32)| pt(w * p.0 as f32 / 100., h * p.1 as f32 / 100.);
        stage.act(Action::Tool { tool: Tool::Arrow });
        // Only the stage takes presses.
        if painted(a).y <= enquadre_core::edit::HEADER { return }
        stage.drag(painted(a), painted(b));
        let output = stage.editor.output().unwrap();
        let Some(shape) = output.document.shapes.first() else { return };
        let p = points(shape);
        // One device pixel of the screen, in pixels of the image.
        let one = 1.05 / (stage.view.scale * scale) + 0.01;
        for (p, part) in p.iter().zip([a, b]) {
            let (p, to) = (output.orient.fwd(*p).unwrap().unwrap(), there(part));
            prop_assert!((p.x - to.x).abs() <= one && (p.y - to.y).abs() <= one, "{p:?} for {to:?} of {w} by {h}, painted {} by {}", r.w, r.h);
        }
        for (p, part) in stage.view.overlay.handles.iter().zip([a, b]) {
            let to = painted(part);
            prop_assert!((p.x - to.x).abs() <= 0.1 && (p.y - to.y).abs() <= 0.1, "handle at {p:?}, not {to:?}");
        }
        cx.collect(if w.max(h) > 20. * w.min(h) { "long" } else { "usual" });
    })
    .cover("long", 10.)
    .cover("usual", 20.)
    .check();
}
