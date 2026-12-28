//! What happens between the parts of a picture: shapes after shapes, frames, crops and previews.

mod render_common;

use enquadre_core::{
    model::{Background, Frame, Kind, Pt, Rect, RedactStyle, Rgb, Shape, pt},
    render::{HostGlyph, HostLine, Image, Job, Renderer, preview_backdrop, resized, unoriented},
};
use render_common::*;
use tear_pbt::prelude::*;

fn compose(r: &mut Renderer, p: Picture, job: &Job) -> Image {
    r.compose(&p.pixels(), p.w, p.h, job).unwrap().expect("a valid job composes")
}

fn turn() -> Gen<(u8, bool)> {
    gens::tuple((gens::u8_range(0..=3), bool::arbitrary()))
}

fn plain(kind: Kind) -> Shape {
    Shape { kind, crop_with_source: false, color: Rgb { r: 200, g: 40, b: 90 }, size: 0. }
}

fn sampling(shape: &Shape) -> bool {
    matches!(shape.kind, Kind::Redact { style: RedactStyle::Pixelate | RedactStyle::Blur, .. })
}

fn whole_frame(padding: u32, radius: i32) -> Gen<Frame> {
    frame(gens::u32_range(0..=padding).map(|v| v as f32), grid(0, radius))
}

fn name(shape: &Shape) -> String {
    format!("{:?}", shape.kind).split([' ', '{']).next().unwrap().to_string()
}

/// One of an arrow's sixteen samples in a pixel can fall on either side of its edge.
fn arrows(shapes: &[Shape]) -> u8 {
    17 * shapes.iter().filter(|s| matches!(s.kind, Kind::Arrow { .. })).count() as u8
}

/// Larger than the tiles that a turn copies.
#[tear_pbt::test]
fn large_pictures_turn_like_small_ones() {
    property(gens::tuple((picture(150), turn())), |_, (p, (turns, flip))| {
        let want = turned(&p.image(), turns, flip);
        same(&compose(&mut renderer(), p, &job(p.w, p.h, turns, flip, vec![])), &want, 0, "the turned picture");
        prop_assert_eq!(unoriented(want.width, want.height, &want.pixels, turns, flip).unwrap(), Some(p.image()));
    })
    .runs(60)
    .check();
}

/// Drawing some shapes on what the first ones gave is drawing them all.
#[tear_pbt::test]
fn shapes_draw_one_after_another() {
    property(gens::tuple((picture(40), gens::vec(shape(40), 1..=5), gens::usize_range(0..=5), layers())), |cx, (p, mut shapes, at, layers)| {
        // Spotlights all belong to the first one.
        shapes.retain(|s| !matches!(s.kind, Kind::Spotlight { .. }));
        shapes.iter().for_each(|s| cx.collect(name(s)));
        let mut r = renderer();
        add_layers(&mut r, layers);
        let all = compose(&mut r, p, &job(p.w, p.h, 0, false, shapes.clone()));
        let rest = shapes.split_off(at.min(shapes.len()));
        let half = compose(&mut r, p, &job(p.w, p.h, 0, false, shapes));
        let two = r.compose(&half.pixels, p.w, p.h, &job(p.w, p.h, 0, false, rest)).unwrap().unwrap();
        same(&two, &all, 0, "the second half");
    })
    .runs(200)
    .check();
}

/// Everything outside all of the boxes is dimmed, once, with a frame too.
#[tear_pbt::test]
fn spotlights_light_their_union() {
    let boxes = gens::vec(rect(grid(-6, 36), grid(0, 24)), 1..=5);
    property(gens::tuple((picture(36), boxes, gens::option(whole_frame(40, 20)))), |cx, (p, boxes, around)| {
        let mut dark = job(p.w, p.h, 0, false, boxes.iter().map(|rect| plain(Kind::Spotlight { rect: *rect })).collect());
        if let Some(frame) = around {
            dark = framed(dark, frame);
        }
        let mut light = dark.clone();
        light.document.shapes.clear();
        let mut r = renderer();
        let (light, dark) = (compose(&mut r, p, &light), compose(&mut r, p, &dark));
        let pad = around.map_or(0., |f| f.padding);
        let boxes: Vec<Rect> = boxes.into_iter().filter(|b| b.w > 0. && b.h > 0.).collect();
        cx.collect(format!("{} boxes, frame {}", boxes.len(), around.is_some()));
        let want = painted(light.width, light.height, |x, y| {
            let hit = |from: f32, len: f32, at: u32| {
                let side = |v: f32| f64::from(v + pad).round();
                (side(from)..side(from + len)).contains(&f64::from(at))
            };
            let mut v = pixel(&light, x, y);
            if !boxes.is_empty() && !boxes.iter().any(|b| hit(b.x, b.w, x) && hit(b.y, b.h, y)) {
                v[..3].iter_mut().for_each(|c| *c = (f64::from(*c) * (1. - 77. / 255.)).round() as u8);
            }
            v
        });
        same(&dark, &want, 1, "the dimmed picture");
    })
    .runs(250)
    .check();
}

/// Away from its round corners a frame changes nothing on the picture, whatever is drawn there.
#[tear_pbt::test]
fn a_frame_leaves_the_shapes_alone() {
    let input = gens::tuple((picture(50), turn(), gens::vec(shape(50), 0..=4), whole_frame(60, 20), layers()));
    property(input, |cx, (p, (turns, flip), mut shapes, frame, layers)| {
        let p = p.opaque();
        // Cells and blurs mix with the padding. A black surrounding of everything is only seen there.
        shapes.retain(|s| !sampling(s));
        shapes.iter().for_each(|s| cx.collect(name(s)));
        let bare = job(p.w, p.h, turns, flip, shapes.clone());
        let mut r = renderer();
        add_layers(&mut r, layers);
        let want = compose(&mut r, p, &bare);
        let out = compose(&mut r, p, &framed(bare, frame));
        let pad = frame.padding as i64;
        let inner = cropped(&out, pad, pad, want.width, want.height);
        let radius = frame.radius.min(want.width.min(want.height) as f32 / 2.).ceil() as u32 + 1;
        let near = |v: u32, max: u32| v < radius || v + radius >= max;
        let cut = |image: &Image| painted(image.width, image.height, |x, y| {
            if frame.radius > 0. && near(x, image.width) && near(y, image.height) { [0; 4] } else { pixel(image, x, y) }
        });
        same(&cut(&inner), &cut(&want), 1 + arrows(&shapes), "the inside");
    })
    .runs(300)
    .check();
}

/// Text and pasted pictures that a crop clips end at its edge and are whole inside.
#[tear_pbt::test]
fn a_crop_clips_what_it_should() {
    let area = |from: i32| gens::tuple((gens::i32_range(-5..=from), gens::i32_range(-5..=from), gens::i32_range(1..=40), gens::i32_range(1..=40)))
        .map(|(x, y, w, h)| Rect { x: x as f32, y: y as f32, w: w as f32, h: h as f32 });
    property(gens::tuple((picture(40), gens::vec(shape(40), 1..=1), area(20), area(30), gens::option(whole_frame(30, 0)), layers())), |cx, (p, mut shapes, visible, clip, around, layers)| {
        let content = matches!(shapes[0].kind, Kind::Text { .. } | Kind::Image { .. });
        cx.collect(if content { "clipped" } else { "not clipped" });
        let mut r = renderer();
        add_layers(&mut r, layers);
        let mut draw = |shapes: Vec<Shape>| {
            let mut job = job(p.w, p.h, 0, false, shapes);
            (job.layout.visible, job.layout.source_clip) = (visible, Some(clip));
            if let Some(frame) = around {
                job = framed(job, frame);
            }
            compose(&mut r, p, &job)
        };
        let none = draw(vec![]);
        shapes[0].crop_with_source = false;
        let free = draw(shapes.clone());
        shapes[0].crop_with_source = true;
        let clipped = draw(shapes);
        let pad = around.map_or(0., |f| f.padding);
        let want = painted(free.width, free.height, |x, y| {
            let (sx, sy) = (x as f32 - pad + visible.x, y as f32 - pad + visible.y);
            let inside = sx >= clip.x && sy >= clip.y && sx < clip.x + clip.w && sy < clip.y + clip.h;
            pixel(if inside || !content { &free } else { &none }, x, y)
        });
        same(&clipped, &want, 0, "the clipped shape");
    })
    .cover("clipped", 10.)
    .runs(400)
    .check();
}

/// A picture with a frame turns like one without.
#[tear_pbt::test]
fn turning_a_framed_picture_turns_all_of_it() {
    let input = gens::tuple((picture(40), turn(), gens::vec(rect(grid(-6, 40), grid(1, 30)), 0..=2), whole_frame(50, 24), bool::arbitrary()));
    property(input, |cx, (p, (turns, flip), boxes, mut frame, by_flip)| {
        // Light falls from above, and a gradient has a direction.
        frame.shadow = false;
        if let Background::Gradient { .. } | Background::Preset { .. } = frame.background {
            frame.background = Background::Solid { color: Rgb { r: 9, g: 80, b: 170 } };
        }
        cx.collect(if frame.radius > 0. { "round" } else { "square" });
        let boxes = boxes.into_iter().map(|b| plain(Kind::Highlight { rect: Rect { x: b.x.floor(), y: b.y.floor(), w: b.w.floor(), h: b.h.floor() } }));
        let before = framed(job(p.w, p.h, turns, flip, boxes.collect()), frame);
        let document = if by_flip { before.document.flipped(p.w, p.h) } else { before.document.rotated(p.w, p.h) }.unwrap().unwrap();
        let mut after = framed(job(p.w, p.h, document.turns, document.flip, vec![]), frame);
        after.document = document;
        let mut r = renderer();
        let want = compose(&mut r, p, &before);
        let want = if by_flip { turned(&want, 0, true) } else { turned(&want, 1, false) };
        looks_like(&compose(&mut r, p, &after), &want, 1, "the turned output");
    })
    .runs(200)
    .check();
}

/// The shadow falls straight down, and the backdrop has no seams where it was scaled up.
#[tear_pbt::test]
fn a_shadow_has_two_equal_sides() {
    let input = gens::tuple((gens::u32_range(1..=200), gens::u32_range(1..=200), gens::u32_range(1..=200), grid(0, 60), color(), color()));
    property(input, |cx, (w, h, padding, radius, paper, ground)| {
        let source = painted(w, h, |_, _| [paper.r, paper.g, paper.b, 255]);
        let frame = Frame { enabled: true, background: Background::Solid { color: ground }, padding: padding as f32, radius, shadow: true };
        let out = renderer().compose(&source.pixels, w, h, &framed(job(w, h, 0, false, vec![]), frame)).unwrap().unwrap();
        cx.collect(format!("step {}", (padding / 32).clamp(1, 4)));
        same(&turned(&out, 0, true), &out, 4, "the mirrored frame");
        // It only darkens.
        prop_assert!(out.pixels.as_chunks::<4>().0.iter().all(|p| *p == [paper.r, paper.g, paper.b, 255] || p[0] <= paper.r.max(ground.r) && p[1] <= paper.g.max(ground.g) && p[2] <= paper.b.max(ground.b)));
    })
    .runs(30)
    .check();
}

/// Around the picture a gradient goes evenly from one corner to the other.
#[tear_pbt::test]
fn gradients_match_their_model() {
    let input = gens::tuple((gens::u32_range(1..=150), gens::u32_range(1..=150), gens::u32_range(1..=200), color(), color(), gens::frequency([(1, gens::constant_from([0u16, 45, 90, 135, 180, 270])), (2, u16::arbitrary())])));
    property(input, |cx, (w, h, padding, from, to, angle)| {
        let hex = |c: Rgb| u32::from_be_bytes([0, c.r, c.g, c.b]);
        let frame = Frame { enabled: true, background: Background::Gradient { from: hex(from), to: hex(to), angle }, padding: padding as f32, radius: 0., shadow: false };
        let source = painted(w, h, |_, _| [0, 0, 0, 255]);
        let out = renderer().compose(&source.pixels, w, h, &framed(job(w, h, 0, false, vec![]), frame)).unwrap().unwrap();
        cx.collect(format!("step {}", (padding / 32).clamp(1, 4)));
        let (sin, cos) = f64::from(angle).to_radians().sin_cos();
        let (ow, oh) = (f64::from(out.width - 1), f64::from(out.height - 1));
        let span = ow * sin.abs() + oh * cos.abs();
        for y in 0..out.height {
            for x in 0..out.width {
                if x >= padding && y >= padding && x < padding + w && y < padding + h {
                    continue;
                }
                let t = (0.5 + ((f64::from(x) - ow / 2.) * sin - (f64::from(y) - oh / 2.) * cos) / span).clamp(0., 1.);
                let got = pixel(&out, x, y);
                for (got, (a, b)) in got.into_iter().zip([(from.r, to.r), (from.g, to.g), (from.b, to.b)]) {
                    let want = f64::from(a) * (1. - t) + f64::from(b) * t;
                    prop_assert!((f64::from(got) - want).abs() <= 6., "({x}, {y}): {got} for {want:.1}");
                }
            }
        }
    })
    .runs(25)
    .check();
}

/// What shows while a slider moves is what comes when it stops.
#[tear_pbt::test]
fn the_frame_preview_looks_like_the_frame() {
    let input = gens::tuple((gens::u32_range(60..=400), gens::u32_range(60..=400), frame(gens::u32_range(8..=160).map(|v| v as f32), grid(0, 60))));
    property(input, |cx, (w, h, frame)| {
        let source = painted(w, h, |_, _| [0, 0, 0, 255]);
        let out = renderer().compose(&source.pixels, w, h, &framed(job(w, h, 0, false, vec![]), frame)).unwrap().unwrap();
        let small = preview_backdrop(out.width, out.height, &frame).unwrap().unwrap();
        cx.collect(if frame.shadow { "with a shadow" } else { "flat" });
        let pad = frame.padding as u32;
        let (kx, ky) = (f64::from(out.width) / f64::from(small.width), f64::from(out.height) / f64::from(small.height));
        let mut worst = (0, 0, 0);
        for y in 0..small.height {
            for x in 0..small.width {
                let (ox, oy) = (((f64::from(x) + 0.5) * kx) as u32, ((f64::from(y) + 0.5) * ky) as u32);
                // Around the edge of the picture the shadow is steep.
                let near = |v: u32, len: u32| v + 6 >= pad && v < pad + len + 6;
                if near(ox, w) && near(oy, h) {
                    continue;
                }
                let (a, b) = (pixel(&small, x, y), pixel(&out, ox, oy));
                let off = (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
                if off > worst.0 {
                    worst = (off, ox, oy);
                }
            }
        }
        prop_assert!(worst.0 <= 14, "off by {} at ({}, {})", worst.0, worst.1, worst.2);
    })
    .runs(40)
    .check();
}

/// A preview takes one pixel of the capture for each of its own, from the middle of what it covers.
#[tear_pbt::test]
fn a_large_preview_samples_the_picture() {
    let long = || gens::u32_range(897..=3000);
    let input = gens::tuple((picture(1), long(), gens::u32_range(1..=30), bool::arbitrary(), turn(), gens::u32_range(0..=400), gens::option(gens::tuple((gens::u32_range(0..=900), gens::u32_range(1..=900))))));
    property(input, |cx, (p, a, b, tall, (turns, flip), from, clip)| {
        let p = Picture { style: Style::Noise, ..if tall { p.sized(b, a) } else { p.sized(a, b) } };
        let mut job = job(p.w, p.h, turns, flip, vec![]);
        let source = turned(&p.image(), turns, flip);
        let wide = source.width > source.height;
        // The visible part starts at `from` along the long side.
        let (long, short) = (source.width.max(source.height), source.width.min(source.height));
        let seen = long - from.min(long - 1);
        let from = long - seen;
        job.layout.visible = if wide { Rect { x: from as f32, y: 0., w: seen as f32, h: short as f32 } } else { Rect { x: 0., y: from as f32, w: short as f32, h: seen as f32 } };
        job.layout.source_clip = clip.map(|(at, len)| if wide { Rect { x: at as f32, y: 0., w: len as f32, h: short as f32 } } else { Rect { x: 0., y: at as f32, w: short as f32, h: len as f32 } });
        let out = renderer().preview(&p.pixels(), p.w, p.h, &job).unwrap().unwrap();
        cx.collect(if seen > 896 { "smaller" } else { "whole" });
        let scale = (896. / f64::from(seen.max(short))).min(1.);
        let (along, across) = if wide { (out.width, out.height) } else { (out.height, out.width) };
        prop_assert_eq!(along, seen.min(896));
        prop_assert!((f64::from(across) - f64::from(short) * scale).abs() <= 1.);
        for y in 0..out.height {
            for x in 0..out.width {
                let (i, j) = if wide { (x, y) } else { (y, x) };
                let at = |i: u32, n: u32, len: u32, nudge: f64| ((f64::from(i) + 0.5) * f64::from(len) / f64::from(n) + nudge).floor() as u32;
                // Single precision may land on either side of a whole number.
                let fits = [-1e-3, 1e-3].into_iter().any(|a| [-1e-3, 1e-3].into_iter().any(|b| {
                    let (i, j) = (from + at(i, along, seen, a), at(j, across, short, b));
                    let shown = clip.is_none_or(|(at, len)| (at..at + len).contains(&i));
                    let want = if !shown || i >= long || j >= short { [0; 4] } else if wide { pixel(&source, i, j) } else { pixel(&source, j, i) };
                    want == pixel(&out, x, y)
                }));
                prop_assert!(fits, "({x}, {y}): {:?}", pixel(&out, x, y));
            }
        }
    })
    .cover("smaller", 50.)
    .runs(50)
    .check();
}

/// `shape` on a picture `k` times as large.
fn enlarged(shape: &Shape, k: f32) -> Shape {
    let to = |p: Pt| pt(p.x * k, p.y * k);
    let all = |r: Rect| Rect { x: r.x * k, y: r.y * k, w: r.w * k, h: r.h * k };
    let mut out = shape.clone();
    // The editor's thinnest line. Below a pixel the place decides how much of it shows.
    out.size = (out.size * k / 4.).max(1.);
    match &mut out.kind {
        Kind::Pen { points } => points.iter_mut().for_each(|p| *p = to(*p)),
        Kind::Arrow { a, b } | Kind::Line { a, b } => (*a, *b) = (to(*a), to(*b)),
        Kind::Text { at, .. } | Kind::Step { at, .. } => *at = to(*at),
        Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Spotlight { rect } | Kind::Image { rect, .. } | Kind::Redact { rect, .. } => *rect = all(*rect),
    }
    out
}

/// What shows during a drag is the output made smaller: each of its pixels has a color that the
/// output has about there.
#[tear_pbt::test]
fn a_large_preview_looks_like_the_output() {
    let visible = gens::option(gens::tuple((gens::u32_range(0..=200), gens::u32_range(0..=200), gens::u32_range(0..=200))));
    // A smaller padding can round to nothing.
    let around = gens::option(frame(gens::u32_range(8..=150).map(|v| v as f32), grid(0, 60)));
    let input = gens::tuple((gens::tuple((gens::u32_range(1000..=1600), gens::u32_range(250..=700), bool::arbitrary())), turn(), color(), gens::vec(shape(50), 1..=3), visible, around, layers()));
    property(input, |cx, ((long, short, tall), (turns, flip), paper, mut shapes, visible, around, layers)| {
        // Cells have whole pixels in both, so they lie elsewhere.
        shapes.retain(|s| !sampling(s));
        let (w, h) = if tall { (short, long) } else { (long, short) };
        let level = |c: u8, at: u32, len: u32| (u32::from(c) / 2 + at * 120 / len) as u8;
        let source = painted(w, h, |x, y| [level(paper.r, x, w), level(paper.g, y, h), level(paper.b, x + y, w + h), 255]);
        shapes.iter().for_each(|s| cx.collect(name(s)));
        let mut job = job(w, h, turns, flip, shapes.iter().map(|s| enlarged(s, long as f32 / 50.)).collect());
        if let Some((x, y, less)) = visible {
            let all = job.layout.visible;
            job.layout.visible = Rect { x: x as f32, y: y as f32, w: all.w - (less + 40) as f32, h: all.h - less as f32 };
            job.layout.source_clip = Some(Rect { x: 0., y: 0., w: all.w, h: all.h });
        }
        if let Some(frame) = around {
            job = framed(job, frame);
        }
        let mut r = renderer();
        add_layers(&mut r, layers);
        let full = r.compose(&source.pixels, w, h, &job).unwrap().unwrap();
        let small = r.preview(&source.pixels, w, h, &job).unwrap().unwrap();
        prop_assert!(small.width.max(small.height) <= 896);
        let (kx, ky) = (full.width as f32 / small.width as f32, full.height as f32 / small.height as f32);
        // Sizes are rounded: the last pixels may show a little of what lies past the edge. The pixels where the
        // picture meets a frame's padding may be covered in part.
        let padding = job.layout.padding;
        let meets = |at: u32, k: f32, len: u32| padding > 0. && ((at as f32 + 0.5) * k - (len as f32 - padding)).abs() <= 1.5 * k;
        for y in (0..small.height - 1).step_by(11) {
            for x in (0..small.width - 1).step_by(11) {
                let span = |at: u32, k: f32, len: u32| ((at as f32 - 2.) * k).max(0.) as u32..(((at as f32 + 3.) * k).ceil() as u32).min(len);
                let (mut low, mut high) = ([255; 4], [0; 4]);
                for fy in span(y, ky, full.height) {
                    for fx in span(x, kx, full.width) {
                        let p = pixel(&full, fx, fy);
                        for i in 0..4 {
                            (low[i], high[i]) = (p[i].min(low[i]), p[i].max(high[i]));
                        }
                    }
                }
                let got = pixel(&small, x, y);
                if meets(x, kx, full.width) || meets(y, ky, full.height) {
                    low[3] = 0;
                }
                // Thin lines and small digits fall on the pixels in another way.
                let fits = |i: usize| {
                    let by = 12 + (high[i] - low[i]) / 2;
                    got[i].saturating_add(by) >= low[i] && got[i] <= high[i].saturating_add(by)
                };
                prop_assert!((0..4).all(|i| fits(i) || got[3] == 0 && i < 3), "({x}, {y}): {got:?} is not in {low:?} to {high:?}");
            }
        }
    })
    .runs(15)
    .check();
}

/// A shape cropped with the picture ends on the same pixel of a preview as the picture.
#[tear_pbt::test]
fn a_covered_picture_shows_nowhere_in_the_preview() {
    let long = || gens::u32_range(0..=1800);
    let input = gens::tuple((gens::u32_range(900..=1800), gens::u32_range(4..=60), turn(), gens::tuple((long(), long())), gens::tuple((long(), gens::u32_range(400..=1800))), gens::u32_range(0..=9)));
    property(input, |cx, (w, h, (turns, flip), (a, b), (start, len), padding)| {
        let white = vec![255; (w * h * 4) as usize];
        let all = Rect { x: -9., y: -9., w: w as f32 + 18., h: h as f32 + 18. };
        let mut cover = plain(Kind::Image { rect: all, layer: 0 });
        cover.crop_with_source = true;
        let mut job = job(w, h, turns, flip, vec![]);
        let along = |from: u32, len: u32| {
            let (from, len) = (from as f32, len as f32);
            if turns % 2 == 1 { Rect { x: 0., y: from, w: h as f32, h: len } } else { Rect { x: from, y: 0., w: len, h: h as f32 } }
        };
        let (a, b) = (a.min(b).min(w - 1), a.max(b).min(w));
        job.layout.source_clip = Some(along(a, (b - a).max(1)));
        job.layout.visible = along(start, len);
        (job.framed, job.layout.padding) = (padding > 0, padding as f32);
        job.document.frame = Frame { enabled: true, background: Background::None, padding: padding as f32, radius: 0., shadow: false };
        let mut r = renderer();
        r.add_layer(0, 1, 1, &[0, 0, 0, 255]).unwrap();
        let bare = r.preview(&white, w, h, &job).unwrap().unwrap();
        job.document.shapes.push(cover);
        let covered = r.preview(&white, w, h, &job).unwrap().unwrap();
        let seen = bare.pixels.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count();
        cx.collect(if seen == 0 { "nothing" } else if len > 896 { "smaller" } else { "whole" });
        let width = bare.width;
        for (i, (bare, covered)) in bare.pixels.as_chunks::<4>().0.iter().zip(covered.pixels.as_chunks::<4>().0).enumerate() {
            let want = if bare[3] == 0 { [0; 4] } else { [0, 0, 0, 255] };
            prop_assert!(*covered == want, "{covered:?} for {want:?} at ({}, {})", i as u32 % width, i as u32 / width);
        }
    })
    .cover("smaller", 20.)
    .cover("whole", 5.)
    .check();
}

/// The lines asked for before a preview are the ones it draws: with blank answers nothing shows.
#[tear_pbt::test]
fn a_preview_has_all_the_lines_it_asked_for() {
    let line = gens::constant_from(["\u{5b57}\u{5e55}", "\u{1f600}", "a\u{5b57}\n\u{5e55}", "\u{5b57}\n\u{5b57}"].map(String::from));
    let input = gens::tuple((picture(1), gens::one_of([gens::u32_range(1..=99), gens::u32_range(900..=1800)]), gens::u32_range(8..=30), gens::vec(gens::tuple((line, gens::f32_range(1. ..=40.))), 1..=3), gens::option(whole_frame(100, 20)), bool::arbitrary()));
    property(input, |cx, (p, w, h, texts, around, small)| {
        let source = [p.at(0, 0); 30 * 1800].as_flattened()[..(w * h * 4) as usize].to_vec();
        let shapes = texts.into_iter().map(|(text, size)| Shape { size, ..plain(Kind::Text { at: pt(3.3, 2.7), text, background: None }) });
        let mut job = job(w, h, 0, false, shapes.collect());
        if let Some(frame) = around {
            job = framed(job, frame);
        }
        let mut r = renderer();
        for request in r.missing_text(&job, small).unwrap().unwrap() {
            let blank = HostGlyph { index: 0, x: 0., y: 0., left: 0, top: 0, width: 1, height: 1, color: false, rtl: false, pixels: vec![0] };
            prop_assert!(r.provide_line(&HostLine { line: request.line, size: request.size, width: 1., glyphs: vec![blank] }).unwrap());
        }
        let mut draw = |job: &Job| if small { r.preview(&source, w, h, job) } else { r.compose(&source, w, h, job) }.unwrap().unwrap();
        let out = draw(&job);
        cx.collect(if small && w >= 900 { "smaller" } else { "whole" });
        job.document.shapes.clear();
        same(&out, &draw(&job), 0, "the text");
    })
    .cover("smaller", 10.)
    .runs(150)
    .check();
}

/// Very long pictures shrink in another order. It must not show.
#[tear_pbt::test]
fn long_pictures_resize_like_wide_ones() {
    let sizes = gens::one_of([
        gens::tuple((gens::u32_range(1000..=30_000), gens::u32_range(1..=1500))),
        gens::tuple((gens::u32_range(30_000..=60_000), gens::u32_range(2300..=5000))),
    ]);
    let input = gens::tuple((picture(1), gens::u32_range(1..=4), sizes, gens::u32_range(1..=60)));
    property(input, |cx, (p, short, (long, w), h)| {
        cx.collect(if u64::from(w) * u64::from(long) > 67_108_864 { "too many rows" } else { "in order" });
        let tall = p.sized(short, long).image();
        let out = resized(&tall, w, h).unwrap().unwrap();
        let across = resized(&turned(&tall, 1, false), h, w).unwrap().unwrap();
        looks_like(&turned(&out, 1, false), &across, 2, "the size");
    })
    .cover("too many rows", 10.)
    .runs(15)
    .check();
}

/// Shrinking to a whole fraction keeps the light. Edges weigh a little more, so not of tiny pictures.
#[tear_pbt::test]
fn a_smaller_picture_is_as_bright() {
    property(gens::tuple((picture(1), gens::u32_range(16..=40), gens::u32_range(16..=40), gens::u32_range(1..=8), gens::u32_range(1..=8))), |cx, (p, w, h, kx, ky)| {
        cx.collect(format!("{:?}", p.style));
        let whole = p.opaque().sized(w * kx, h * ky).image();
        let out = resized(&whole, w, h).unwrap().unwrap();
        for c in 0..3 {
            let light = |image: &Image| image.pixels.iter().skip(c).step_by(4).map(|v| f64::from(*v)).sum::<f64>() / (image.pixels.len() / 4) as f64;
            prop_assert!((light(&whole) - light(&out)).abs() <= 6., "{:.2} became {:.2}", light(&whole), light(&out));
        }
    })
    .runs(60)
    .check();
}

/// The number is on the disc and can be told from it.
#[tear_pbt::test]
fn a_step_shows_its_number() {
    let number = gens::frequency([(4, gens::u32_range(0..=999)), (1, u32::arbitrary())]);
    property(gens::tuple((number, color(), gens::u32_range(0..=20), grid(60, 61), grid(60, 61))), |cx, (number, ink, size, x, y)| {
        let paper = painted(120, 120, |_, _| [128, 128, 128, 255]);
        let mut r = renderer();
        let mut draw = |kind: Kind| {
            let shape = Shape { kind, crop_with_source: false, color: ink, size: size as f32 };
            r.compose(&paper.pixels, 120, 120, &job(120, 120, 0, false, vec![shape])).unwrap().unwrap()
        };
        let step = draw(Kind::Step { at: pt(x, y), number });
        let radius = 7. + size as f32 * 2.;
        let light = |p: [u8; 4]| f32::from(p[0]) * 0.299 + f32::from(p[1]) * 0.587 + f32::from(p[2]) * 0.114;
        let disc = light([ink.r, ink.g, ink.b, 255]);
        let (mut seen, mut left, mut right) = (0., f32::MAX, 0f32);
        for py in 0..120 {
            for px in 0..120 {
                let far = (px as f32 + 0.5 - x).hypot(py as f32 + 0.5 - y);
                let got = pixel(&step, px, py);
                if far > radius + 1. {
                    prop_assert_eq!(got, [128, 128, 128, 255], "({px}, {py}) is outside");
                } else if far < radius - 1. {
                    // The disc has one color, so this is ink. The digits of a long number are fainter than others.
                    let by = (light(got) - disc).abs();
                    seen += by;
                    if by > 8. {
                        left = left.min(px as f32);
                        right = right.max(px as f32 + 1.);
                    }
                }
            }
        }
        cx.collect(format!("{} digits", number.to_string().len()));
        prop_assert!(seen >= 300., "{seen} levels of ink");
        prop_assert!(((left + right) / 2. - x).abs() <= 1.5 + radius * 0.15, "from {left} to {right} around {x}");
    })
    .runs(200)
    .check();
}

/// Blurring everything treats all sides alike.
#[tear_pbt::test]
fn a_blur_has_no_preferred_side() {
    property(gens::tuple((picture(50), turn(), gens::f32_range(0. ..=1.))), |_, (p, (turns, flip), strength)| {
        let blur = plain(Kind::Redact { rect: Rect { x: -1., y: -1., w: 99., h: 99. }, style: RedactStyle::Blur, strength, outside: false });
        let mut r = renderer();
        let want = turned(&compose(&mut r, p, &job(p.w, p.h, 0, false, vec![blur.clone()])), turns, flip);
        let source = turned(&p.image(), turns, flip);
        let got = r.compose(&source.pixels, source.width, source.height, &job(source.width, source.height, 0, false, vec![blur])).unwrap().unwrap();
        looks_like(&got, &want, 3, "the blur");
    })
    .runs(200)
    .check();
}
