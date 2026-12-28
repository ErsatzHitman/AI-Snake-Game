//! Round corners between two scenes, and pasted pictures against a resampling model.

mod render_common;

use enquadre_core::{
    model::{Kind, RedactStyle, Rgb, Shape},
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
