//! The compositor against small models of its own and against itself.

mod render_common;

use enquadre_core::{
    model::{Background, Document, Kind, Rect, RedactStyle, Rgb, Shape, Size},
    render::{Image, Job, Renderer, preview_backdrop, unoriented},
};
use render_common::*;
use tear_pbt::prelude::*;

fn compose(r: &mut Renderer, p: Picture, job: &Job) -> Image {
    r.compose(&p.pixels(), p.w, p.h, job).unwrap().expect("a valid job composes")
}

fn shapes(side: i32) -> Gen<Vec<Shape>> {
    gens::vec(shape(side), 0..=4)
}

fn turn() -> Gen<(u8, bool)> {
    gens::tuple((gens::u8_range(0..=3), bool::arbitrary()))
}

fn plain(kind: Kind, color: Rgb, size: f32) -> Shape {
    Shape { kind, crop_with_source: false, color, size }
}

/// The part of `rect` on a `w` x `h` picture: sides round to the nearest pixel.
fn covered(rect: Rect, w: u32, h: u32) -> impl Fn(u32, u32) -> bool {
    let side = |v: f32, max: u32| f64::from(v).round().clamp(0., f64::from(max)) as u32;
    let (x, y) = (side(rect.x, w)..side(rect.x + rect.w, w), side(rect.y, h)..side(rect.y + rect.h, h));
    move |px, py| x.contains(&px) && y.contains(&py)
}

/// How far `v` may be from what the core drew. It computes in single precision.
fn near(got: [u8; 4], want: [f64; 4], by: f64) -> bool {
    got.into_iter().zip(want).all(|(got, want)| (f64::from(got) - want).abs() <= by)
}

/// Numbers from a broken or hostile history file.
#[tear_pbt::test]
fn no_job_can_crash_the_compositor() {
    let side = || gens::frequency([(5, gens::u32_range(1..=60).map(|v| v as f32)), (2, grid(-1, 40)), (2, wild())]);
    let place = || gens::frequency([(4, grid(-20, 40)), (2, wild())]);
    let area = move || gens::tuple((place(), place(), side(), side())).map(|(x, y, w, h)| Rect { x, y, w, h });
    let padding = || gens::frequency([(3, gens::constant(0.)), (4, grid(0, 40)), (2, wild())]);
    let input = gens::tuple((
        picture(16),
        gens::tuple((area(), gens::option(area()), padding())),
        gens::vec(gens::one_of([shape(20), wild_shape()]), 0..=4),
        frame(padding(), padding()),
        gens::tuple((u8::arbitrary(), bool::arbitrary(), bool::arbitrary(), layers())),
    ));
    property(input, |cx, (p, (visible, source_clip, padding), shapes, frame, (turns, flip, with_frame, layers))| {
        let mut job = job(p.w, p.h, turns, flip, shapes);
        job.document.frame = frame;
        (job.layout.visible, job.layout.source_clip, job.layout.padding, job.framed) = (visible, source_clip, padding, with_frame);
        // A quarter of a gigapixel is allowed, but not worth waiting for.
        let area = |edge: f64| (f64::from(visible.w) + edge) * (f64::from(visible.h) + edge);
        let area = area(2. * f64::from(padding)).max(area(0.));
        if (250_000. ..=268_435_456.).contains(&area) {
            return;
        }
        let mut r = renderer();
        add_layers(&mut r, layers);
        let out = r.compose(&p.pixels(), p.w, p.h, &job).unwrap();
        let small = r.preview(&p.pixels(), p.w, p.h, &job).unwrap();
        cx.collect(if out.is_some() { "composed" } else { "refused" });
        prop_assert_eq!(out.is_some(), small.is_some());
        if let (Some(out), Some(small)) = (out, small) {
            let pad = if with_frame { 2 * padding as u32 } else { 0 };
            prop_assert_eq!((out.width, out.height), (visible.w as u32 + pad, visible.h as u32 + pad));
            prop_assert!(is_whole(&out) && is_whole(&small));
            prop_assert!(small.width <= 896 && small.height <= 896, "{}x{}", small.width, small.height);
        }
    })
    .cover("composed", 20.)
    .runs(500)
    .check();
}

#[tear_pbt::test]
fn sizes_that_lie_are_refused(w: u32, h: u32, len: u8) {
    let job = job(4, 4, 0, false, vec![]);
    let pixels = vec![9; usize::from(len)];
    let size = u128::from(w) * u128::from(h) * 4;
    let fits = size > 0 && size == u128::from(len);
    let mut r = renderer();
    prop_assert_eq!(r.compose(&pixels, w, h, &job).unwrap().is_some(), fits);
    prop_assert_eq!(r.preview(&pixels, w, h, &job).unwrap().is_some(), fits);
    prop_assert_eq!(r.add_layer(5, w, h, &pixels).unwrap(), fits);
    prop_assert_eq!(r.has_layer(5).unwrap(), fits);
    prop_assert!(!r.add_layer(5, 1, 1, &[1; 3]).unwrap());
}

/// Without shapes the output is the turned capture, moved and cut.
#[tear_pbt::test]
fn a_bare_job_shows_the_capture() {
    let i = |low, high| gens::i32_range(low..=high);
    let area = move || gens::tuple((i(-20, 30), i(-20, 30), i(1, 40), i(1, 40)));
    property(gens::tuple((picture(30), turn(), area(), gens::option(area()))), |cx, (p, (turns, flip), (x, y, w, h), clip)| {
        cx.collect(format!("turns {turns} flip {flip} clip {}", clip.is_some()));
        let mut job = job(p.w, p.h, turns, flip, vec![]);
        job.layout.visible = Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 };
        job.layout.source_clip = clip.map(|(x, y, w, h)| Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 });
        let whole = turned(&p.image(), turns, flip);
        let want = painted(w as u32, h as u32, |px, py| {
            let (sx, sy) = (x + px as i32, y + py as i32);
            let shown = clip.is_none_or(|(x, y, w, h)| (x..x + w).contains(&sx) && (y..y + h).contains(&sy));
            let inside = sx >= 0 && sy >= 0 && sx < whole.width as i32 && sy < whole.height as i32;
            if shown && inside { pixel(&whole, sx as u32, sy as u32) } else { [0; 4] }
        });
        same(&compose(&mut renderer(), p, &job), &want, 0, "the output");
    })
    .runs(200)
    .check();
}

#[tear_pbt::test]
fn turning_a_picture_back_restores_it() {
    property(gens::tuple((picture(30), u8::arbitrary(), bool::arbitrary())), |_, (p, turns, flip)| {
        let shown = turned(&p.image(), turns, flip);
        prop_assert_eq!(unoriented(shown.width, shown.height, &shown.pixels, turns, flip).unwrap(), Some(p.image()));
    })
    .runs(150)
    .check();
}

/// The editor shows previews, so a small one must be exactly what Copy and Save give.
#[tear_pbt::test]
fn a_small_preview_is_the_output() {
    let input = gens::tuple((picture(30), turn(), shapes(30), frame(gens::u32_range(0..=80).map(|v| v as f32), grid(0, 30)), bool::arbitrary(), layers()));
    property(input, |cx, (p, (turns, flip), shapes, frame, with_frame, layers)| {
        cx.collect(if with_frame { "framed" } else { "bare" });
        let mut job = framed(job(p.w, p.h, turns, flip, shapes), frame);
        // Without its frame the job still has a padding, which must not matter.
        job.framed = with_frame;
        let mut r = renderer();
        add_layers(&mut r, layers);
        let small = r.preview(&p.pixels(), p.w, p.h, &job).unwrap().unwrap();
        same(&small, &compose(&mut r, p, &job), 0, "the preview");
    })
    .runs(200)
    .check();
}

/// A preview of a large picture samples it: a flat one keeps its color and a box its place.
#[tear_pbt::test(runs = 12)]
fn a_large_preview_keeps_the_layout() {
    let input = gens::tuple((gens::u32_range(897..=2600), gens::u32_range(1..=40), color(), color(), bool::arbitrary(), gens::f32_range(0. ..=1.), gens::f32_range(0. ..=1.)));
    property(input, |_, (long, short, paper, ink, tall, a, b)| {
        let (w, h) = if tall { (short, long) } else { (long, short) };
        let source = painted(w, h, |_, _| [paper.r, paper.g, paper.b, 255]);
        let (from, to) = (a.min(b) * long as f32, a.max(b) * long as f32);
        let side = short as f32 + 9.;
        let rect = if tall { Rect { x: 0., y: from, w: side, h: to - from } } else { Rect { x: from, y: 0., w: to - from, h: side } };
        let kind = Kind::Rectangle { rect, fill: Some(u32::from_be_bytes([0, ink.r, ink.g, ink.b])) };
        let job = job(w, h, 0, false, vec![plain(kind, ink, 0.)]);
        let out = renderer().preview(&source.pixels, w, h, &job).unwrap().unwrap();
        let scale = 896. / long as f32;
        let want_short = (short as f32 * scale).round().max(1.) as u32;
        prop_assert_eq!((out.width, out.height), if tall { (want_short, 896) } else { (896, want_short) });
        for i in 0..896 {
            let got = if tall { pixel(&out, 0, i) } else { pixel(&out, i, 0) };
            let at = (i as f32 + 0.5) / scale;
            if (at - from).abs() > 1. / scale && (at - to).abs() > 1. / scale {
                let want = if at > from && at < to { ink } else { paper };
                prop_assert_eq!(got, [want.r, want.g, want.b, 255], "at {i}");
            }
        }
    })
    .runs(12)
    .check();
}

/// Coordinates that no rounding treats differently after a flip: never half a pixel.
fn even(low: i32, high: i32) -> Gen<f32> {
    grid(low, high).map(|v| if v.fract().abs() == 0.5 { v + 0.125 } else { v })
}

fn even_rect(side: i32) -> Gen<Rect> {
    gens::tuple((even(-6, side + 6), even(-6, side + 6), even(-6, side + 6), even(-6, side + 6)))
        .map(|(a, b, c, d)| Rect { x: a.min(c), y: b.min(d), w: (a - c).abs(), h: (b - d).abs() })
}

fn whole_rect(side: i32) -> Gen<Rect> {
    even_rect(side).map(|r| Rect { x: r.x.floor(), y: r.y.floor(), w: r.w.floor().max(1.), h: r.h.floor().max(1.) })
}

/// Shapes that look the same in every orientation: no digits, letters or cells.
fn symmetric_shape(side: i32) -> Gen<Shape> {
    let end = || point(even(-6, side + 6));
    let fill = || gens::option(u32::arbitrary());
    let kind = gens::one_of([
        gens::vec(end(), 0..=5).map(|points| Kind::Pen { points }),
        gens::tuple((end(), end())).map(|(a, b)| Kind::Arrow { a, b }),
        gens::tuple((end(), end())).map(|(a, b)| Kind::Line { a, b }),
        gens::tuple((even_rect(side), fill())).map(|(rect, fill)| Kind::Rectangle { rect, fill }),
        gens::tuple((end(), even(0, side), fill())).map(|(c, d, fill)| Kind::Circle { rect: Rect { x: c.x - d, y: c.y - d, w: 2. * d, h: 2. * d }, fill }),
        even_rect(side).map(|rect| Kind::Highlight { rect }),
        even_rect(side).map(|rect| Kind::Spotlight { rect }),
        gens::tuple((even_rect(side), bool::arbitrary())).map(|(rect, outside)| Kind::Redact { rect, style: RedactStyle::Black, strength: 0., outside }),
        gens::tuple((whole_rect(side), gens::u64_range(0..=3))).map(|(rect, layer)| Kind::Image { rect, layer }),
    ]);
    gens::tuple((kind, bool::arbitrary(), color(), even(0, 9)))
        .map(|(kind, crop_with_source, color, size)| Shape { kind, crop_with_source, color, size })
}

fn name(shape: &Shape) -> String {
    let name = format!("{:?}", shape.kind);
    name.split([' ', '{']).next().unwrap().to_string()
}

/// Turning the edited picture turns everything on it.
#[tear_pbt::test]
fn turning_the_document_turns_the_output() {
    property(gens::tuple((picture(30), turn(), gens::vec(symmetric_shape(30), 0..=3), bool::arbitrary(), layers())), |cx, (p, (turns, flip), shapes, by_flip, layers)| {
        for shape in &shapes {
            cx.collect(name(shape));
        }
        let before = job(p.w, p.h, turns, flip, shapes);
        let document: Document = if by_flip { before.document.flipped(p.w, p.h) } else { before.document.rotated(p.w, p.h) }.unwrap().unwrap();
        let mut after = job(p.w, p.h, document.turns, document.flip, vec![]);
        after.document = document;
        let mut r = renderer();
        add_layers(&mut r, layers);
        let want = compose(&mut r, p, &before);
        let want = if by_flip { turned(&want, 0, true) } else { turned(&want, 1, false) };
        let arrows = arrows(&before);
        let scaled = before.document.shapes.iter().filter(|s| matches!(s.kind, Kind::Image { .. })).count() as u8;
        looks_like(&compose(&mut r, p, &after), &want, 1 + arrows * 17 + scaled * 3, "the turned output");
    })
    .runs(300)
    .check();
}

/// One of an arrow's sixteen samples in a pixel can fall on either side of its edge.
fn arrows(job: &Job) -> u8 {
    job.document.shapes.iter().filter(|s| matches!(s.kind, Kind::Arrow { .. })).count() as u8
}

/// Drawing a part of the picture is the same as cutting the part out of all of it.
#[tear_pbt::test]
fn a_part_is_a_part_of_the_whole() {
    let part = gens::tuple((gens::u32_range(0..=29), gens::u32_range(0..=29), gens::u32_range(1..=30), gens::u32_range(1..=30)));
    property(gens::tuple((picture(30), turn(), shapes(30), part, layers())), |cx, (p, (turns, flip), mut shapes, (x, y, w, h), layers)| {
        // Cells start at the output's corner, and a blur looks past the edge.
        shapes.retain(|s| !matches!(s.kind, Kind::Redact { style: RedactStyle::Pixelate | RedactStyle::Blur, .. }));
        shapes.iter().for_each(|s| cx.collect(name(s)));
        let whole = job(p.w, p.h, turns, flip, shapes);
        let size = whole.layout.visible;
        let (x, y) = (x % size.w as u32, y % size.h as u32);
        let (w, h) = (w.min(size.w as u32 - x), h.min(size.h as u32 - y));
        let mut part = whole.clone();
        part.layout.visible = Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 };
        let mut r = renderer();
        add_layers(&mut r, layers);
        let want = cropped(&compose(&mut r, p, &whole), i64::from(x), i64::from(y), w, h);
        looks_like(&compose(&mut r, p, &part), &want, 1 + arrows(&whole) * 17, "the part");
    })
    .runs(300)
    .check();
}

/// A shape leaves everything outside its bounds alone.
#[tear_pbt::test]
fn shapes_stay_in_their_bounds() {
    property(gens::tuple((picture(40), shape(40), layers())), |cx, (p, shape, layers)| {
        if matches!(shape.kind, Kind::Spotlight { .. } | Kind::Redact { outside: true, .. }) {
            return;
        }
        let mut r = renderer();
        add_layers(&mut r, layers);
        let (text, room) = match &shape.kind {
            Kind::Text { text, .. } => (r.text_size(text, shape.size * 5.).unwrap().unwrap(), 2. + (shape.size * 5. / 4.).ceil()),
            // The corner and the size of a picture round on their own.
            Kind::Image { .. } => (Size { w: 0., h: 0. }, 2.),
            // Four digits are wider than the disc.
            Kind::Step { .. } => (Size { w: 0., h: 0. }, 3.),
            _ => (Size { w: 0., h: 0. }, 1.),
        };
        let bounds = shape.facts(text).unwrap().unwrap().bounds;
        let out = compose(&mut r, p, &job(p.w, p.h, 0, false, vec![shape.clone()]));
        let mut changed = false;
        for y in 0..p.h {
            for x in 0..p.w {
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let inside = cx > bounds.x - room && cy > bounds.y - room && cx < bounds.x + bounds.w + room && cy < bounds.y + bounds.h + room;
                let same = pixel(&out, x, y) == p.at(x, y);
                changed |= !same;
                prop_assert!(inside || same, "({x}, {y}) is outside {bounds:?}");
            }
        }
        cx.collect(format!("{} {}", name(&shape), if changed { "seen" } else { "unseen" }));
    })
    .runs(400)
    .check();
}

/// `ink` over `under` at `alpha`, on straight colors.
fn blended(under: [u8; 4], ink: Rgb, alpha: f64) -> [f64; 4] {
    let below = f64::from(under[3]) / 255. * (1. - alpha);
    let out = alpha + below;
    let mix = |u: u8, i: u8| if out == 0. { 0. } else { (f64::from(i) * alpha + f64::from(u) * below) / out };
    [mix(under[0], ink.r), mix(under[1], ink.g), mix(under[2], ink.b), out * 255.]
}

#[tear_pbt::test]
fn flat_shapes_match_their_models() {
    let input = gens::tuple((picture(24), rect(grid(-6, 24), grid(0, 30)), color(), gens::u8_range(0..=4)));
    property(input, |cx, (p, area, ink, which)| {
        let hex = u32::from_be_bytes([0, ink.r, ink.g, ink.b]);
        let kind = match which {
            0 => Kind::Highlight { rect: area },
            1 => Kind::Spotlight { rect: area },
            2 => Kind::Rectangle { rect: area, fill: Some(hex) },
            _ => Kind::Redact { rect: area, style: RedactStyle::Black, strength: 0.5, outside: which == 4 },
        };
        let shape = plain(kind, ink, 0.);
        cx.collect(format!("{} {}", name(&shape), which == 4));
        let out = compose(&mut renderer(), p, &job(p.w, p.h, 0, false, vec![shape]));
        let inside = covered(area, p.w, p.h);
        let everything = (0..p.h).all(|y| (0..p.w).all(|x| inside(x, y)));
        for y in 0..p.h {
            for x in 0..p.w {
                let under = p.at(x, y);
                let paper = under.map(f64::from);
                let want = match which {
                    0 if inside(x, y) => blended(under, ink, 63. / 255.),
                    1 if !inside(x, y) && area.w > 0. && area.h > 0. => {
                        let lit = 1. - 77. / 255.;
                        [paper[0] * lit, paper[1] * lit, paper[2] * lit, paper[3]]
                    }
                    2 if inside(x, y) => [ink.r, ink.g, ink.b, 255].map(f64::from),
                    3 if inside(x, y) => [0., 0., 0., 255.],
                    4 if !inside(x, y) && !everything => [0., 0., 0., 255.],
                    _ => paper,
                };
                let got = pixel(&out, x, y);
                prop_assert!(near(got, want, 0.51), "({x}, {y}): {got:?} for {want:?}");
            }
        }
    })
    .runs(300)
    .check();
}

#[tear_pbt::test]
fn strokes_match_their_distance_model() {
    let end = || point(grid(-4, 26));
    property(gens::tuple((picture(22), end(), end(), end(), grid(0, 8), color(), gens::u8_range(0..=2))), |cx, (p, a, b, c, size, ink, which)| {
        let radius = f64::from(a.x - b.x).abs();
        let kind = match which {
            0 => Kind::Line { a, b },
            1 => Kind::Pen { points: vec![a, b, c] },
            _ => {
                let r = radius as f32;
                Kind::Circle { rect: Rect { x: c.x - r, y: c.y - r, w: 2. * r, h: 2. * r }, fill: None }
            }
        };
        let shape = plain(kind, ink, size);
        cx.collect(name(&shape));
        let out = compose(&mut renderer(), p, &job(p.w, p.h, 0, false, vec![shape]));
        let to_segment = |x: f64, y: f64, a: enquadre_core::model::Pt, b: enquadre_core::model::Pt| {
            let (ax, ay, dx, dy) = (f64::from(a.x), f64::from(a.y), f64::from(b.x - a.x), f64::from(b.y - a.y));
            let len = dx * dx + dy * dy;
            let t = if len == 0. { 0. } else { (((x - ax) * dx + (y - ay) * dy) / len).clamp(0., 1.) };
            (x - ax - t * dx).hypot(y - ay - t * dy)
        };
        for y in 0..p.h {
            for x in 0..p.w {
                let (cx, cy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let distance = match which {
                    0 => to_segment(cx, cy, a, b),
                    1 => to_segment(cx, cy, a, b).min(to_segment(cx, cy, b, c)),
                    _ => ((cx - f64::from(c.x)).hypot(cy - f64::from(c.y)) - radius).abs(),
                };
                let coverage = (f64::from(size) / 2. + 0.5 - distance).clamp(0., 1.);
                let want = blended(p.at(x, y), ink, coverage);
                let got = pixel(&out, x, y);
                // Little ink over nothing has a coarse color.
                let by = if want[3] < 8. { 256. } else { 1.1 };
                prop_assert!(near(got, want, by) && (f64::from(got[3]) - want[3]).abs() <= 1.1, "({x}, {y}): {got:?} for {want:?}, coverage {coverage}");
            }
        }
    })
    .runs(300)
    .check();
}

#[tear_pbt::test]
fn pixelating_averages_whole_cells() {
    // A tall or wide picture gets larger cells.
    let input = gens::tuple((picture(20), gens::u32_range(1..=260), bool::arbitrary(), rect(grid(-6, 60), grid(0, 200)), gens::f32_range(-0.5..=1.5), bool::arbitrary()));
    property(input, |cx, (p, long, wide, area, strength, outside)| {
        let p = if wide { p.sized(long, p.h.min(8)) } else { p.sized(p.w.min(8), long) };
        let cell = (f64::from(p.w.max(p.h)) * (0.008 + 0.03 * f64::from(strength).clamp(0., 1.))).round().max(2.) as u32;
        cx.collect(format!("cell {cell}"));
        let kind = Kind::Redact { rect: area, style: RedactStyle::Pixelate, strength, outside };
        let out = compose(&mut renderer(), p, &job(p.w, p.h, 0, false, vec![plain(kind, Rgb { r: 0, g: 0, b: 0 }, 1.)]));
        let inside = covered(area, p.w, p.h);
        let all: Vec<(u32, u32)> = (0..p.h).flat_map(|y| (0..p.w).map(move |x| (x, y))).collect();
        if outside && all.iter().all(|&(x, y)| inside(x, y)) {
            same(&out, &p.image(), 0, "a clear picture");
            return;
        }
        let hit = |x, y| outside || inside(x, y);
        let Some(&(left, top)) = all.iter().find(|&&(x, y)| hit(x, y)) else {
            same(&out, &p.image(), 0, "an empty redaction");
            return;
        };
        let mut cells = std::collections::BTreeMap::<(u32, u32), ([u64; 4], u64)>::new();
        for &(x, y) in all.iter().filter(|&&(x, y)| hit(x, y)) {
            let (sums, count) = cells.entry(((x - left) / cell, (y - top) / cell)).or_default();
            let [r, g, b, a] = p.at(x, y).map(u64::from);
            [r * a, g * a, b * a, a].into_iter().zip(sums).for_each(|(v, sum)| *sum += v);
            *count += 1;
        }
        for &(x, y) in &all {
            let want = if hit(x, y) && !(outside && inside(x, y)) {
                let (sums, count) = cells[&((x - left) / cell, (y - top) / cell)];
                let all = sums[3].max(1);
                [sums[0] / all, sums[1] / all, sums[2] / all, sums[3] / count].map(|v| v as u8)
            } else {
                p.at(x, y)
            };
            prop_assert_eq!(pixel(&out, x, y), want, "({x}, {y})");
        }
    })
    .runs(200)
    .check();
}

/// Redacting hides: what was in a cell can't be told from its average.
#[tear_pbt::test]
fn blurring_keeps_the_range_and_flat_colors() {
    let input = gens::tuple((picture(40), rect(grid(-6, 40), grid(0, 40)), gens::f32_range(0. ..=1.), bool::arbitrary()));
    property(input, |cx, (p, area, strength, outside)| {
        let kind = Kind::Redact { rect: area, style: RedactStyle::Blur, strength, outside };
        let out = compose(&mut renderer(), p, &job(p.w, p.h, 0, false, vec![plain(kind, Rgb { r: 0, g: 0, b: 0 }, 1.)]));
        let inside = covered(area, p.w, p.h);
        let all: Vec<[u8; 4]> = (0..p.h).flat_map(|y| (0..p.w).map(move |x| p.at(x, y))).collect();
        // A clear pixel has no color, and little ink has a coarse one.
        let all: Vec<[u8; 4]> = if p.alpha == Alpha::Opaque { all } else { all.into_iter().map(|p| [0, 0, 0, p[3]]).collect() };
        let range: [(u8, u8); 4] = std::array::from_fn(|i| (all.iter().map(|p| p[i]).min().unwrap(), all.iter().map(|p| p[i]).max().unwrap()));
        cx.collect(if range.iter().all(|(a, b)| a == b) { "flat" } else { "mixed" });
        for y in 0..p.h {
            for x in 0..p.w {
                let got = pixel(&out, x, y);
                if inside(x, y) == outside {
                    prop_assert_eq!(got, p.at(x, y), "({x}, {y}) is clear");
                }
                let got = if p.alpha == Alpha::Opaque { got } else { [0, 0, 0, got[3]] };
                prop_assert!(got.iter().zip(range).all(|(v, (low, high))| *v >= low.saturating_sub(1) && *v <= high.saturating_add(1)), "({x}, {y}): {got:?} in {range:?}");
            }
        }
    })
    .runs(250)
    .check();
}

/// Nothing drawn on an opaque capture lets the window behind it shine through.
#[tear_pbt::test]
fn an_opaque_picture_stays_opaque() {
    property(gens::tuple((picture(30), turn(), shapes(30), layers(), gens::option(frame(gens::u32_range(0..=40).map(|v| v as f32), grid(0, 20))))), |cx, (p, (turns, flip), mut shapes, layers, around)| {
        let p = p.opaque();
        let clear = around.is_some_and(|f| f.background == Background::None);
        if clear {
            // Cells and blurs at the edge of a clear margin mix with it.
            shapes.retain(|s| !matches!(s.kind, Kind::Redact { style: RedactStyle::Pixelate | RedactStyle::Blur, .. }));
        }
        let mut job = job(p.w, p.h, turns, flip, shapes);
        let mut r = renderer();
        add_layers(&mut r, layers);
        if let Some(frame) = around {
            job = framed(job, frame);
        }
        cx.collect(if clear { "clear background" } else { "opaque" });
        let out = compose(&mut r, p, &job);
        let pad = job.layout.padding as u32;
        let round = if clear { job.document.frame.radius.ceil() as u32 } else { 0 };
        let from = if clear { pad + round } else { 0 };
        for y in from..out.height.saturating_sub(from) {
            for x in from..out.width.saturating_sub(from) {
                prop_assert_eq!(pixel(&out, x, y)[3], 255, "({x}, {y}) is {:?}", pixel(&out, x, y));
            }
        }
    })
    .runs(300)
    .check();
}

/// The colors under fully clear pixels must not show, wherever pixels are mixed.
#[tear_pbt::test]
fn clear_pixels_have_no_color() {
    let redact = gens::tuple((rect(grid(-6, 30), grid(0, 36)), redact_style(), gens::f32_range(0. ..=1.), bool::arbitrary()))
        .map(|(rect, style, strength, outside)| plain(Kind::Redact { rect, style, strength, outside }, Rgb { r: 0, g: 0, b: 0 }, 1.));
    let shapes = gens::vec(gens::one_of([shape(30), redact]), 0..=3);
    let input = gens::tuple((picture(30), shapes, layers(), gens::option(frame(gens::u32_range(0..=40).map(|v| v as f32), grid(0, 20))), u32::arbitrary()));
    property(input, |cx, (p, shapes, layers, around, seed)| {
        shapes.iter().for_each(|s| cx.collect(name(s)));
        let hidden = |mut image: Image| {
            for (i, pixel) in image.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                if pixel[3] == 0 {
                    pixel[..3].copy_from_slice(&(seed.wrapping_mul(i as u32 | 1)).to_le_bytes()[1..]);
                }
            }
            image
        };
        let mut job = job(p.w, p.h, 0, false, shapes);
        if let Some(frame) = around {
            job = framed(job, frame);
        }
        let draw = |hide: bool| {
            let mut r = renderer();
            for (id, layer) in layers.iter().enumerate() {
                let layer = if hide { hidden(layer.image()) } else { layer.image() };
                r.add_layer(id as u64, layer.width, layer.height, &layer.pixels).unwrap();
            }
            let source = if hide { hidden(p.image()) } else { p.image() };
            r.compose(&source.pixels, p.w, p.h, &job).unwrap().unwrap()
        };
        let (a, b) = (draw(false), draw(true));
        for (i, (a, b)) in a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).enumerate() {
            prop_assert!(a == b || a[3] == 0 && b[3] == 0, "pixel {i}: {a:?} against {b:?}");
        }
    })
    .runs(300)
    .check();
}

/// The frame goes around the picture and leaves it alone.
#[tear_pbt::test]
fn a_frame_surrounds_the_picture() {
    let input = gens::tuple((picture(40), frame(gens::u32_range(0..=70).map(|v| v as f32), gens::one_of([gens::constant(0.), grid(0, 30)])), shapes(30), layers()));
    property(input, |cx, (p, frame, mut shapes, layers)| {
        let p = p.opaque();
        // Everything that isn't a pasted picture or text is drawn on the framed output and may cross into the padding.
        shapes.retain(|s| matches!(s.kind, Kind::Image { .. } | Kind::Text { .. }));
        let bare = job(p.w, p.h, 0, false, shapes);
        let mut r = renderer();
        add_layers(&mut r, layers);
        let inner = compose(&mut r, p, &bare);
        let out = compose(&mut r, p, &framed(bare, frame));
        let pad = frame.padding as u32;
        prop_assert_eq!((out.width, out.height), (p.w + 2 * pad, p.h + 2 * pad));
        cx.collect(format!("{:?}", frame.background).split(' ').next().unwrap());
        let radius = f64::from(frame.radius).min(f64::from(p.w.min(p.h)) / 2.);
        for y in 0..out.height {
            for x in 0..out.width {
                let got = pixel(&out, x, y);
                let (ix, iy) = (f64::from(x) + 0.5 - f64::from(pad), f64::from(y) + 0.5 - f64::from(pad));
                let (w, h) = (f64::from(p.w), f64::from(p.h));
                let inside = ix > 0. && iy > 0. && ix < w && iy < h;
                // How far a point is outside the rounded box.
                let corner = |v: f64, max: f64| (radius - v).max(v - (max - radius)).max(0.);
                let reach = corner(ix, w).hypot(corner(iy, h)) - radius;
                if inside && reach < -0.51 || inside && radius == 0. {
                    prop_assert_eq!(got, pixel(&inner, x - pad, y - pad), "({x}, {y}) inside");
                } else if (!inside || reach > 0.51) && !frame.shadow {
                    match frame.background {
                        Background::None => prop_assert_eq!(got[3], 0, "({x}, {y}) outside"),
                        Background::Solid { color: c } => prop_assert_eq!(got, [c.r, c.g, c.b, 255], "({x}, {y}) outside"),
                        _ => prop_assert_eq!(got[3], 255, "({x}, {y}) outside"),
                    }
                }
            }
        }
    })
    .runs(250)
    .check();
}

/// The backdrop isn't painted behind an opaque picture. Nothing shows that but the time saved.
#[tear_pbt::test]
fn one_clear_pixel_changes_only_itself() {
    let input = gens::tuple((picture(30), frame(gens::u32_range(0..=130).map(|v| v as f32), grid(0, 30)), gens::u32_range(0..=29), gens::u32_range(0..=29), shapes(30), layers()));
    property(input, |_, (p, frame, x, y, mut shapes, layers)| {
        shapes.retain(|s| !matches!(s.kind, Kind::Redact { .. }));
        let mut source = p.opaque().image();
        let (x, y) = (x % p.w, y % p.h);
        let job = framed(job(p.w, p.h, 0, false, shapes), frame);
        let mut r = renderer();
        add_layers(&mut r, layers);
        let whole = r.compose(&source.pixels, p.w, p.h, &job).unwrap().unwrap();
        source.pixels[((y * p.w + x) * 4 + 3) as usize] = 254;
        let mut out = r.compose(&source.pixels, p.w, p.h, &job).unwrap().unwrap();
        let pad = frame.padding as u32;
        let at = (((y + pad) * out.width + x + pad) * 4) as usize;
        out.pixels[at..at + 4].copy_from_slice(&whole.pixels[at..at + 4]);
        same(&out, &whole, 0, "another pixel");
    })
    .runs(250)
    .check();
}

/// Caches never show an old picture.
#[tear_pbt::test]
fn a_used_renderer_draws_like_a_new_one() {
    let one = || gens::tuple((picture(24), turn(), shapes(24), gens::option(frame(gens::u32_range(0..=20).map(|v| v as f32), grid(0, 12)))));
    property(gens::tuple((gens::vec(one(), 2..=4), layers())), |_, (jobs, layers)| {
        let mut used = renderer();
        add_layers(&mut used, layers);
        for (p, (turns, flip), shapes, frame) in jobs {
            let mut job = job(p.w, p.h, turns, flip, shapes);
            if let Some(frame) = frame {
                job = framed(job, frame);
            }
            let mut new = renderer();
            add_layers(&mut new, layers);
            same(&compose(&mut used, p, &job), &compose(&mut new, p, &job), 0, "the used renderer");
        }
    })
    .runs(120)
    .check();
}

/// Going over a stroke again changes nothing: one shape is one layer of ink.
#[tear_pbt::test]
fn a_pen_stroke_does_not_darken_itself() {
    let points = gens::vec(point(grid(-4, 26)), 1..=5);
    property(gens::tuple((picture(22), points, grid(0, 8), color())), |_, (p, points, size, ink)| {
        let mut r = renderer();
        let mut draw = |points: Vec<_>| compose(&mut r, p, &job(p.w, p.h, 0, false, vec![plain(Kind::Pen { points }, ink, size)]));
        let once = draw(points.clone());
        let back: Vec<_> = points.iter().rev().copied().collect();
        looks_like(&draw(back.clone()), &once, 1, "the stroke backwards");
        let there_and_back: Vec<_> = points.iter().copied().chain(back.into_iter().skip(1)).collect();
        looks_like(&draw(there_and_back), &once, 1, "the stroke there and back");
        let twice: Vec<_> = points.iter().flat_map(|p| [*p, *p]).collect();
        looks_like(&draw(twice), &once, 1, "the stroke with doubled points");
    })
    .runs(150)
    .check();
}

#[tear_pbt::test]
fn frame_previews_have_a_size_and_no_holes() {
    let side = || gens::frequency([(5, gens::u32_range(0..=400)), (1, gens::constant_from([65_536, 1 << 28, 1 << 31, u32::MAX]))]);
    let number = || gens::frequency([(5, grid(0, 200)), (2, wild())]);
    property(gens::tuple((side(), side(), frame(number(), number()))), |cx, (w, h, frame)| {
        let out = preview_backdrop(w, h, &frame).unwrap();
        let sane = |v: f32| (0. ..=65_536.).contains(&v);
        let valid = w > 0 && h > 0 && sane(frame.padding) && sane(frame.radius);
        cx.collect(if valid { "drawn" } else { "refused" });
        prop_assert_eq!(out.is_some(), valid);
        let Some(out) = out else { return };
        prop_assert!(is_whole(&out) && out.width <= 161 && out.height <= 161, "{}x{}", out.width, out.height);
        if frame.background != Background::None {
            prop_assert!(out.pixels.iter().skip(3).step_by(4).all(|a| *a == 255));
        }
        if let (Background::Solid { color: c }, false) = (frame.background, frame.shadow) {
            prop_assert!(out.pixels.as_chunks::<4>().0.iter().all(|p| *p == [c.r, c.g, c.b, 255]));
        }
    })
    .runs(150)
    .check();
}
