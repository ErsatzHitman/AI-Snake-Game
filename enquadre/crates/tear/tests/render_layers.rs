//! Round corners between two scenes, and pasted pictures against a resampling model.

mod render_common;

use enquadre_core::{
    model::{Kind, Rect, RedactStyle, Rgb, Shape, pt},
    render::{Image, Job, Renderer},
};
use render_common::*;
use tear_pbt::prelude::*;

fn compose(r: &mut Renderer, p: Picture, job: &Job) -> Image {
    r.compose(&p.pixels(), p.w, p.h, job).unwrap().expect("a valid job composes")
}

fn turn() -> Gen<(u8, bool)> {
    gens::tuple((gens::u8_range(0..=3), bool::arbitrary()))
}

/// Each corner pixel lies partly on the picture and partly beside it. The drawing is the same on
/// both, only pasted pictures and text end at the corner.
#[tear_pbt::test]
fn a_corner_shows_both_scenes() {
    let around = frame(gens::u32_range(0..=40).map(|v| v as f32), grid(1, 24));
    let input = gens::tuple((picture(50), turn(), gens::vec(shape(50), 0..=4), around, layers()));
    property(input, |cx, (p, (turns, flip), shapes, mut frame, layers)| {
        let filter = shapes.iter().any(|s| matches!(s.kind, Kind::Redact { style: RedactStyle::Blur | RedactStyle::Pixelate, .. }));
        // Behind a clear picture, or mixed into it, a square shadow would show.
        frame.shadow &= p.alpha == Alpha::Opaque && !filter;
        let mut r = renderer();
        add_layers(&mut r, layers);
        let round = framed(job(p.w, p.h, turns, flip, shapes.clone()), frame);
        let out = compose(&mut r, p, &round);
        let mut square = round.clone();
        square.document.frame.radius = 0.;
        let inside = compose(&mut r, p, &square);
        let mut empty = round;
        empty.document.shapes.retain(|s| !matches!(s.kind, Kind::Text { .. } | Kind::Image { .. }));
        let outside = compose(&mut r, Picture { style: Style::Flat, alpha: Alpha::Clear, ..p }, &empty);
        cx.collect(if filter { "with a filter" } else { "plain" });
        let pad = frame.padding;
        let (w, h) = (out.width as f32 - 2. * pad, out.height as f32 - 2. * pad);
        let radius = frame.radius.min(w.min(h) / 2.);
        let want = painted(out.width, out.height, |x, y| {
            let (px, py) = (x as f32 + 0.5 - pad, y as f32 + 0.5 - pad);
            let (a, b) = (pixel(&inside, x, y), pixel(&outside, x, y));
            if px < 0. || py < 0. || px > w || py > h {
                // A blur there mixes only what is beside the picture, unless it is all square.
                return if filter { pixel(&out, x, y) } else { b };
            }
            let off = |v: f32, len: f32| (v - v.clamp(radius, len - radius)).abs();
            let distance = off(px, w).hypot(off(py, h));
            let on = if distance == 0. || off(px, w) == 0. || off(py, h) == 0. { 1. } else { (radius - distance + 0.5).clamp(0., 1.) };
            let (wa, wb) = (f32::from(a[3]) * on, f32::from(b[3]) * (1. - on));
            if wa + wb == 0. {
                return [0; 4];
            }
            let mix = |i: usize| ((f32::from(a[i]) * wa + f32::from(b[i]) * wb) / (wa + wb)).round() as u8;
            [mix(0), mix(1), mix(2), (wa + wb).round() as u8]
        });
        let arrows = shapes.iter().filter(|s| matches!(s.kind, Kind::Arrow { .. })).count() as u8;
        looks_like(&out, &want, 2 + shapes.len() as u8 + 17 * arrows, "the framed picture");
    })
    .runs(300)
    .check();
}

/// `top` over `under`, both with straight alpha.
fn over(under: [u8; 4], top: [u8; 4]) -> [u8; 4] {
    let (ta, ua) = (f32::from(top[3]) / 255., f32::from(under[3]) / 255. * (1. - f32::from(top[3]) / 255.));
    if ta + ua == 0. {
        return [0; 4];
    }
    let mix = |i: usize| ((f32::from(top[i]) * ta + f32::from(under[i]) * ua) / (ta + ua)).round() as u8;
    [mix(0), mix(1), mix(2), ((ta + ua) * 255.).round() as u8]
}

/// As above with a filter, which mixes what is under it: the picture is square in one scene and
/// absent from the other, each has the shadow of the round one, and every shape is drawn by itself.
#[tear_pbt::test]
fn a_filter_works_on_both_scenes_of_a_corner() {
    let filter = gens::tuple((rect(grid(-6, 40), grid(1, 50)), gens::constant_from([RedactStyle::Blur, RedactStyle::Pixelate]), gens::f32_range(0. ..=1.), bool::arbitrary()))
        .map(|(rect, style, strength, outside)| Shape { kind: Kind::Redact { rect, style, strength, outside }, crop_with_source: false, color: Rgb { r: 0, g: 0, b: 0 }, size: 1. });
    let around = frame(gens::u32_range(0..=40).map(|v| v as f32), grid(1, 24));
    let shapes = gens::tuple((gens::vec(shape(50), 0..=3), filter, gens::usize_range(0..=3)));
    property(gens::tuple((picture(50), shapes, around, layers())), |cx, (p, (mut shapes, filter, at), frame, layers)| {
        shapes.insert(at.min(shapes.len()), filter);
        let mut r = renderer();
        add_layers(&mut r, layers);
        let out = compose(&mut r, p, &framed(job(p.w, p.h, 0, false, shapes.clone()), frame));
        let beside = compose(&mut r, Picture { alpha: Alpha::Clear, ..p }, &framed(job(p.w, p.h, 0, false, vec![]), frame));
        let pad = frame.padding as u32;
        let on_picture = |x: u32, y: u32| x >= pad && y >= pad && x < pad + p.w && y < pad + p.h;
        let (ow, oh) = (out.width, out.height);
        let content = |s: &Shape| matches!(s.kind, Kind::Text { .. } | Kind::Image { .. });
        // The size of the cells goes by the picture's longer side.
        let cell = |strength: f32| (p.w.max(p.h) as f32 * (0.008 + 0.03 * strength)).round().max(2.);
        let moved = |s: &Shape| {
            let by = pad as f32;
            let to = |r: Rect| Rect { x: r.x + by, y: r.y + by, ..r };
            let mut s = s.clone();
            match &mut s.kind {
                Kind::Pen { points } => points.iter_mut().for_each(|p| *p = pt(p.x + by, p.y + by)),
                Kind::Arrow { a, b } | Kind::Line { a, b } => (*a, *b) = (pt(a.x + by, a.y + by), pt(b.x + by, b.y + by)),
                Kind::Text { at, .. } | Kind::Step { at, .. } => *at = pt(at.x + by, at.y + by),
                Kind::Redact { rect, strength, .. } => {
                    *rect = to(*rect);
                    *strength = ((cell(*strength) / ow.max(oh) as f32 - 0.008) / 0.03).clamp(0., 1.);
                }
                Kind::Rectangle { rect, .. } | Kind::Circle { rect, .. } | Kind::Highlight { rect } | Kind::Spotlight { rect } | Kind::Image { rect, .. } => *rect = to(*rect),
            }
            s
        };
        let lit: Vec<Shape> = shapes.iter().filter(|s| matches!(s.kind, Kind::Spotlight { rect } if rect.w > 0. && rect.h > 0.)).map(moved).collect();
        let mut draw = |mut scene: Image, all: bool| {
            let mut dimmed = false;
            for s in &shapes {
                let spot = matches!(s.kind, Kind::Spotlight { .. });
                if content(s) && !all || spot && (dimmed || lit.is_empty()) {
                    continue;
                }
                if let Kind::Spotlight { rect } = s.kind {
                    if !(rect.w > 0. && rect.h > 0.) {
                        continue;
                    }
                    dimmed = true;
                }
                let step = job(ow, oh, 0, false, if spot { lit.clone() } else { vec![moved(s)] });
                let next = r.compose(&scene.pixels, ow, oh, &step).unwrap().unwrap();
                // Text and pasted pictures end with the picture.
                scene = if content(s) { painted(ow, oh, |x, y| pixel(if on_picture(x, y) { &next } else { &scene }, x, y)) } else { next };
            }
            scene
        };
        let own = p.image();
        let inside = draw(painted(ow, oh, |x, y| if on_picture(x, y) { over(pixel(&beside, x, y), pixel(&own, x - pad, y - pad)) } else { pixel(&beside, x, y) }), true);
        let outside = draw(beside, false);
        cx.collect(if frame.shadow && pad > 0 { "with a shadow" } else { "without a shadow" });
        let (w, h) = (p.w as f32, p.h as f32);
        let radius = frame.radius.min(w.min(h) / 2.);
        let want = painted(ow, oh, |x, y| {
            let (a, b) = (pixel(&inside, x, y), pixel(&outside, x, y));
            if !on_picture(x, y) {
                return b;
            }
            let off = |v: f32, len: f32| (v - v.clamp(radius, len - radius)).abs();
            let (dx, dy) = (off((x - pad) as f32 + 0.5, w), off((y - pad) as f32 + 0.5, h));
            let on = if dx == 0. || dy == 0. { 1. } else { (radius - dx.hypot(dy) + 0.5).clamp(0., 1.) };
            let (wa, wb) = (f32::from(a[3]) * on, f32::from(b[3]) * (1. - on));
            if wa + wb == 0. {
                return [0; 4];
            }
            let mix = |i: usize| ((f32::from(a[i]) * wa + f32::from(b[i]) * wb) / (wa + wb)).round() as u8;
            [mix(0), mix(1), mix(2), (wa + wb).round() as u8]
        });
        let arrows = shapes.iter().filter(|s| matches!(s.kind, Kind::Arrow { .. })).count() as u8;
        looks_like(&out, &want, 3 + shapes.len() as u8 + 17 * arrows, "the framed picture");
    })
    .cover("with a shadow", 30.)
    .runs(200)
    .check();
}

/// A triangle filter along one axis: which source pixels count how much for each of `to`.
fn taps(from: u32, to: u32) -> Vec<Vec<(u32, f64)>> {
    let ratio = f64::from(from) / f64::from(to);
    let reach = ratio.max(1.);
    (0..to)
        .map(|i| {
            let center = (f64::from(i) + 0.5) * ratio;
            let near: Vec<_> = (0..from).map(|j| (j, 1. - (f64::from(j) + 0.5 - center).abs() / reach)).filter(|(_, w)| *w > 0.).collect();
            let sum: f64 = near.iter().map(|(_, w)| w).sum();
            near.into_iter().map(|(j, w)| (j, w / sum)).collect()
        })
        .collect()
}

/// A picture at another size, each color counting by its alpha.
fn scaled(image: &Image, w: u32, h: u32) -> Vec<[f64; 4]> {
    let (across, down) = (taps(image.width, w), taps(image.height, h));
    let mut out = Vec::new();
    for rows in &down {
        for cols in &across {
            let mut sum = [0.; 4];
            for (y, wy) in rows {
                for (x, wx) in cols {
                    let p = pixel(image, *x, *y).map(f64::from);
                    (0..3).for_each(|i| sum[i] += p[i] * p[3] / 255. * wx * wy);
                    sum[3] += p[3] * wx * wy;
                }
            }
            out.push(sum);
        }
    }
    out
}

/// A pasted picture fills its box, whole pixels by whole pixels, scaled as smoothly as it should.
#[tear_pbt::test]
fn a_pasted_picture_fills_its_box() {
    let area = rect(grid(-20, 40), gens::frequency([(1, gens::constant(0.)), (4, grid(0, 60))]));
    property(gens::tuple((picture(40), picture(40), area)), |cx, (p, top, area)| {
        let mut r = renderer();
        assert!(r.add_layer(5, top.w, top.h, &top.pixels()).unwrap());
        let shape = Shape { kind: Kind::Image { rect: area, layer: 5 }, crop_with_source: false, color: Rgb { r: 0, g: 0, b: 0 }, size: 3. };
        let out = compose(&mut r, p, &job(p.w, p.h, 0, false, vec![shape]));
        let side = |v: f32| v.round().max(1.) as u32;
        let (w, h) = (side(area.w), side(area.h));
        let (left, up) = ((area.x + 0.5).floor() as i64, (area.y + 0.5).floor() as i64);
        cx.collect(if (w, h) == (top.w, top.h) { "same size" } else if w < top.w && h < top.h { "smaller" } else { "larger" });
        let model = scaled(&top.image(), w, h);
        for y in 0..p.h {
            for x in 0..p.w {
                let (tx, ty) = (i64::from(x) - left, i64::from(y) - up);
                let under = p.at(x, y).map(f64::from);
                let got = pixel(&out, x, y).map(f64::from);
                if tx < 0 || ty < 0 || tx >= i64::from(w) || ty >= i64::from(h) {
                    prop_assert_eq!(got, under, "({x}, {y})");
                    continue;
                }
                let top = model[(ty * i64::from(w) + tx) as usize];
                let rest = 1. - top[3] / 255.;
                let alpha = top[3] + under[3] * rest;
                // The renderer rounds down when it lays one color over another.
                prop_assert!((got[3] - alpha).abs() <= 1.6, "alpha at ({x}, {y}): {} for {alpha}", got[3]);
                for i in 0..3 {
                    let want = top[i] + under[i] * under[3] / 255. * rest;
                    prop_assert!((got[i] * got[3] / 255. - want).abs() <= 4., "({x}, {y}): {got:?} for {want} in channel {i} at alpha {alpha}");
                }
            }
        }
    })
    .cover("smaller", 5.)
    .runs(250)
    .check();
}
