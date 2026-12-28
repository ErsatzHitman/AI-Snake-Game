//! Text layout, lines shaped by the system's fonts, and damaged font files.

mod render_common;

use enquadre_core::{
    model::{Kind, Rect, Rgb, Shape, pt},
    render::{HostGlyph, HostLine, LineRequest, Renderer},
};
use render_common::*;
use tear_pbt::prelude::*;

fn size() -> Gen<f32> {
    gens::f32_range(1. ..=200.)
}

fn wild_size() -> Gen<f32> {
    gens::frequency([(1, size()), (2, wild()), (1, gens::constant_from([f32::NAN, f32::INFINITY, f32::NEG_INFINITY]))])
}

fn boundaries(text: &str) -> impl Iterator<Item = usize> {
    (0..=text.len()).filter(|i| text.is_char_boundary(*i))
}

#[tear_pbt::test]
fn no_text_can_crash_the_layout() {
    let offset = || gens::frequency([(3, gens::usize_range(0..=20)), (1, gens::constant_from([usize::MAX, usize::MAX - 1, 1 << 63]))]);
    let any = || gens::frequency([(3, wild()), (1, gens::constant_from([f32::NAN, f32::INFINITY, f32::NEG_INFINITY]))]);
    property(gens::tuple((text(), offset(), offset(), any(), any(), wild_size())), |_, (text, from, to, x, y, size)| {
        let r = renderer();
        r.text_size(&text, size).unwrap();
        r.text_offset(&text, from, size).unwrap();
        r.text_range_rects(&text, from..to, size).unwrap();
        r.missing_lines(&text, size).unwrap();
        let at = r.text_index_at(&text, pt(x, y), size).unwrap().expect("an offset");
        prop_assert!(text.is_char_boundary(at), "{at} splits a character");
    })
    .runs(500)
    .check();
}

/// A click where the caret stands leaves it there.
#[tear_pbt::test]
fn a_click_finds_its_caret() {
    property(gens::tuple((text(), size())), |_, (text, size)| {
        let r = renderer();
        for offset in boundaries(&text) {
            let caret = r.text_offset(&text, offset, size).unwrap().unwrap();
            let at = r.text_index_at(&text, pt(caret.x, caret.y + size * 0.6), size).unwrap().unwrap();
            let found = r.text_offset(&text, at, size).unwrap().unwrap();
            prop_assert_eq!(found.y, caret.y, "the line of offset {offset}");
            prop_assert!((found.x - caret.x).abs() <= size * 0.02, "offset {offset} at {} became {at} at {}", caret.x, found.x);
        }
    })
    .runs(300)
    .check();
}

#[tear_pbt::test]
fn a_block_is_as_wide_as_its_widest_line() {
    property(gens::tuple((gens::vec(text().map(|t| t.replace('\n', "")), 1..=4), size())), |_, (lines, size)| {
        let r = renderer();
        let text = lines.join("\n");
        let block = r.text_size(&text, size).unwrap().unwrap();
        let widths: Vec<f32> = lines.iter().map(|l| r.text_size(l, size).unwrap().unwrap().w).collect();
        prop_assert_eq!(block.w, widths.iter().copied().fold(0., f32::max));
        prop_assert!((block.h - lines.len() as f32 * size * 1.25).abs() < 0.01);
        let mut start = 0;
        for (row, line) in lines.iter().enumerate() {
            let end = r.text_offset(&text, start + line.len(), size).unwrap().unwrap();
            prop_assert_eq!(end.x, widths[row], "the end of line {row}");
            prop_assert_eq!(end.y, row as f32 * size * 1.25);
            let far = r.text_index_at(&text, pt(1e9, end.y + 1.), size).unwrap();
            prop_assert_eq!(far, Some(start + line.len()), "right of line {row}");
            prop_assert_eq!(r.text_index_at(&text, pt(-1e9, end.y + 1.), size).unwrap(), Some(start), "left of line {row}");
            start += line.len() + 1;
        }
    })
    .runs(300)
    .check();
}

#[tear_pbt::test]
fn text_scales_with_its_size() {
    property(gens::tuple((text(), size())), |_, (text, size)| {
        let r = renderer();
        let (one, two) = (r.text_size(&text, size).unwrap().unwrap(), r.text_size(&text, size * 2.).unwrap().unwrap());
        prop_assert!((one.w * 2. - two.w).abs() <= 1e-3 * two.w.max(1.) && (one.h * 2. - two.h).abs() <= 1e-3 * two.h, "{one:?} and {two:?}");
    })
    .runs(200)
    .check();
}

/// A selection covers what is between two carets.
#[tear_pbt::test]
fn a_selection_lies_between_its_carets() {
    property(gens::tuple((text(), gens::usize_range(0..=12), gens::usize_range(0..=12), size())), |cx, (text, a, b, size)| {
        let r = renderer();
        let all: Vec<usize> = boundaries(&text).collect();
        let (a, b) = (all[a.min(b) % all.len()], all[a.max(b) % all.len()]);
        let (from, to) = (a.min(b), a.max(b));
        let rects = r.text_range_rects(&text, from..to, size).unwrap().unwrap();
        let caret = |at| r.text_offset(&text, at, size).unwrap().unwrap();
        let height = size * 1.25;
        let part = &text[from..to];
        cx.collect(if part.is_empty() { "caret" } else if part.contains('\n') { "lines" } else { "one line" });
        // One box for each line with something selected on it.
        let want: Vec<(usize, usize)> = {
            let mut at = from;
            part.split('\n').map(|line| { let start = at; at += line.len() + 1; (start, start + line.len()) }).filter(|(a, b)| a < b).collect()
        };
        if want.is_empty() {
            prop_assert_eq!(rects, vec![Rect { x: caret(from).x, y: caret(from).y, w: 0., h: height }]);
            return;
        }
        prop_assert_eq!(rects.len(), want.len());
        for (rect, (start, end)) in rects.iter().zip(want) {
            prop_assert!(rect.x == caret(start).x && (rect.y - caret(start).y).abs() <= 1e-4 * height);
            prop_assert!(rect.w >= 0. && rect.h == height);
            prop_assert!((rect.x + rect.w - caret(end).x.max(rect.x)).abs() <= 1e-3 * size, "{rect:?} ends at {:?}", caret(end));
        }
    })
    .runs(300)
    .check();
}

#[derive(Clone, Copy, Debug, Arbitrary)]
struct GlyphShape {
    advance: u8,
    left: i8,
    top: i8,
    width: u8,
    height: u8,
    color: bool,
    ink: u8,
}

/// A line as a system font would shape it: one glyph for each character.
fn answer(request: &LineRequest, shapes: &[GlyphShape]) -> HostLine {
    let mut x = 0.;
    let glyphs = request.line.char_indices().enumerate().map(|(i, (index, _))| {
        let g = shapes[i % shapes.len()];
        let (width, height) = (u32::from(g.width % 12), u32::from(g.height % 12));
        let glyph = HostGlyph {
            index,
            x,
            y: 0.,
            left: i32::from(g.left % 8),
            top: i32::from(g.top % 12),
            width,
            height,
            color: g.color,
            rtl: false,
            pixels: vec![g.ink; (width * height) as usize * if g.color { 4 } else { 1 }],
        };
        x += f32::from(g.advance) / 8. + 0.5;
        glyph
    });
    HostLine { line: request.line.clone(), size: request.size, glyphs: glyphs.collect(), width: x }
}

fn text_shape(text: &str, size: f32) -> Shape {
    let kind = Kind::Text { at: pt(3., 4.), text: text.into(), background: None };
    Shape { kind, crop_with_source: false, color: Rgb { r: 200, g: 0, b: 0 }, size }
}

/// The host answers every request once, and then the line works like any other.
#[tear_pbt::test]
fn lines_from_the_system_measure_like_others() {
    let input = gens::tuple((text(), gens::vec(GlyphShape::arbitrary(), 1..=5), gens::f32_range(1. ..=12.), picture(40)));
    property(input, |cx, (text, shapes, size, p)| {
        let mut r = renderer();
        let font = size * 5.;
        let job = job(p.w, p.h, 0, false, vec![text_shape(&text, size)]);
        let requests = r.missing_lines(&text, font).unwrap().unwrap();
        prop_assert_eq!(&r.missing_text(&job, false).unwrap().unwrap(), &requests, "the job's requests");
        cx.collect(format!("{} requests", requests.len()));
        for request in &requests {
            prop_assert!(!request.line.contains('\n') && request.size == font && request.em > 0. && request.em < font);
            prop_assert!(r.provide_line(&answer(request, &shapes)).unwrap());
        }
        prop_assert_eq!(r.missing_lines(&text, font).unwrap().unwrap(), vec![]);
        prop_assert_eq!(r.missing_text(&job, false).unwrap().unwrap(), vec![]);
        for request in &requests {
            let line = answer(request, &shapes);
            prop_assert_eq!(r.text_size(&line.line, font).unwrap().unwrap().w, line.width);
            for g in &line.glyphs {
                prop_assert_eq!(r.text_offset(&line.line, g.index, font).unwrap().unwrap().x, g.x);
                prop_assert_eq!(r.text_index_at(&line.line, pt(g.x, 0.), font).unwrap(), Some(g.index));
            }
        }
        r.compose(&p.pixels(), p.w, p.h, &job).unwrap().unwrap();
    })
    .cover("1 requests", 10.)
    .runs(300)
    .check();
}

/// The bitmaps land where the glyphs say, as a small model draws them.
#[tear_pbt::test]
fn emoji_draw_over_the_picture() {
    let input = gens::tuple((picture(40), gens::vec(GlyphShape::arbitrary(), 1..=3), gens::usize_range(1..=4)));
    property(input, |cx, (p, mut shapes, count)| {
        let p = p.opaque().sized(p.w + 20, p.h + 40);
        shapes.iter_mut().for_each(|g| (g.color, g.ink) = (true, 255));
        let text = "\u{1f600}".repeat(count);
        let mut r = renderer();
        let request = r.missing_lines(&text, 40.).unwrap().unwrap().remove(0);
        let line = answer(&request, &shapes);
        r.provide_line(&line).unwrap();
        let out = r.compose(&p.pixels(), p.w, p.h, &job(p.w, p.h, 0, false, vec![text_shape(&text, 8.)])).unwrap().unwrap();
        // Inter's ascent and descent fill the size; the line is a quarter higher.
        let ascent = 40f64 * 1984. / (1984. + 494.);
        let baseline = (4. + 5. + ascent).floor() as i64;
        let mut want = p.image();
        let mut seen = false;
        for g in &line.glyphs {
            for y in 0..i64::from(g.height) {
                for x in 0..i64::from(g.width) {
                    let (x, y) = ((3. + g.x).floor() as i64 + i64::from(g.left) + x, baseline + i64::from(g.top) + y);
                    if x >= 0 && y >= 0 && x < i64::from(p.w) && y < i64::from(p.h) {
                        // Ink far from the text's box is cut off.
                        let inside = x >= 3 - 12 && x < (3. + line.width.max(12.)).ceil() as i64 + 12;
                        let at = ((y * i64::from(p.w) + x) * 4) as usize;
                        if inside {
                            want.pixels[at..at + 4].fill(255);
                            seen = true;
                        }
                    }
                }
            }
        }
        cx.collect(if seen { "seen" } else { "outside" });
        same(&out, &want, 0, "the emoji");
    })
    .cover("seen", 20.)
    .runs(200)
    .check();
}

/// A letter or a base with its mark, drawn as one or two glyphs.
#[derive(Clone, Copy, Debug, Arbitrary)]
struct Cluster {
    mark: bool,
    glyphs: bool,
    advance: u8,
}

/// Hebrew runs from right to left, alone and between other letters. The caret before a letter is on
/// the side where reading it starts.
#[tear_pbt::test]
fn carets_follow_the_writing_direction() {
    let runs = gens::vec(gens::vec(Cluster::arbitrary(), 1..=4), 1..=4);
    let input = gens::tuple((runs, bool::arbitrary(), bool::arbitrary(), gens::usize_range(0..=40), gens::usize_range(0..=40)));
    property(input, |cx, (runs, first, page, a, b)| {
        // `page` is whether the whole line runs from right to left.
        let (mut line, mut visual) = (String::new(), Vec::new());
        for (i, run) in runs.iter().enumerate() {
            let rtl = first == (i % 2 == 0);
            let mut cells = Vec::new();
            for cluster in run {
                let start = line.len();
                line.push(if rtl { '\u{5e9}' } else { '\u{5b57}' });
                if cluster.mark {
                    line.push(if rtl { '\u{5b8}' } else { '\u{3099}' });
                }
                cells.push((start, line.len(), rtl, *cluster));
            }
            if rtl {
                cells.reverse();
            }
            visual.splice(if page { 0..0 } else { visual.len()..visual.len() }, cells);
        }
        let (mut x, mut glyphs, mut cells) = (0., Vec::new(), Vec::new());
        for (start, end, rtl, cluster) in visual {
            let glyph = HostGlyph { index: start, x, y: 0., left: 0, top: 0, width: 1, height: 1, color: false, rtl, pixels: vec![9] };
            glyphs.extend(vec![glyph; 1 + usize::from(cluster.glyphs)]);
            let right = x + f32::from(cluster.advance) / 16. + 1.;
            cells.push((start, end, rtl, x, right));
            x = right;
        }
        let mut r = renderer();
        prop_assert!(r.provide_line(&HostLine { line: line.clone(), size: 20., width: x, glyphs }).unwrap());
        cx.collect(if runs.len() == 1 { if first { "right to left" } else { "left to right" } } else { "both" });

        let place = |offset: usize| {
            let (_, _, rtl, left, right) = cells.iter().filter(|c| c.0 >= offset).min_by_key(|c| c.0).copied().unwrap_or_else(|| {
                let last = cells.iter().max_by_key(|c| c.0).unwrap();
                (last.0, last.1, !last.2, last.3, last.4)
            });
            if rtl { right } else { left }
        };
        let stops: Vec<usize> = cells.iter().map(|c| c.0).chain([line.len()]).collect();
        for offset in boundaries(&line) {
            prop_assert_eq!(r.text_offset(&line, offset, 20.).unwrap().unwrap().x, place(offset), "the caret at {offset}");
        }
        for step in 0..=20 {
            let at = x * step as f32 / 20.;
            let found = r.text_index_at(&line, pt(at, 3.), 20.).unwrap().unwrap();
            let nearest = stops.iter().map(|s| (place(*s) - at).abs()).fold(f32::MAX, f32::min);
            prop_assert!(stops.contains(&found) && (place(found) - at).abs() == nearest, "a click at {at} gave {found}");
        }
        let all: Vec<usize> = boundaries(&line).collect();
        let (from, to) = (all[a.min(b) % all.len()], all[a.max(b) % all.len()]);
        let (from, to) = (from.min(to), from.max(to));
        let rects = r.text_range_rects(&line, from..to, 20.).unwrap().unwrap();
        prop_assert!(!rects.is_empty() && rects.iter().all(|r| r.w >= 0.));
        prop_assert!(rects.windows(2).all(|two| two[0].x + two[0].w < two[1].x), "{rects:?} touch");
        for (start, _, _, left, right) in &cells {
            let middle = (left + right) / 2.;
            let marked = rects.iter().any(|r| r.x < middle && middle < r.x + r.w);
            prop_assert_eq!(marked, (from..to).contains(start), "the letter at {start} in {from}..{to}");
        }
    })
    .cover("right to left", 5.)
    .cover("both", 30.)
    .runs(300)
    .check();
}

fn hostile_glyph() -> Gen<HostGlyph> {
    let index = gens::frequency([(3, gens::usize_range(0..=9)), (1, gens::constant(usize::MAX))]);
    let side = || gens::frequency([(6, gens::u32_range(0..=5)), (1, gens::constant_from([u32::MAX, 1 << 31]))]);
    let place = || gens::frequency([(3, gens::i32_range(-9..=9)), (1, gens::constant_from([i32::MIN, i32::MAX]))]);
    gens::tuple((index, wild(), wild(), place(), place(), side(), side(), gens::tuple((bool::arbitrary(), bool::arbitrary()))))
        .map(|(index, x, y, left, top, width, height, (color, lie))| {
            let len = (u64::from(width) * u64::from(height)).min(100) as usize * if color { 4 } else { 1 };
            HostGlyph { index, x, y, left, top, width, height, color, rtl: index % 2 == 1, pixels: vec![77; len + usize::from(lie)] }
        })
}

#[tear_pbt::test]
fn no_shaped_line_can_crash_the_renderer() {
    let line = gens::constant_from(["\u{5b57}\u{5e55}\u{5b57}", "a\u{5b57}\nb", "\u{1f600}", "", "plain"].map(String::from));
    let size = || gens::frequency([(4, gens::constant(20.)), (1, wild())]);
    let input = gens::tuple((picture(20), line, size(), wild(), gens::vec(hostile_glyph(), 0..=3), wild(), gens::usize_range(0..=20)));
    property(input, |cx, (p, line, size, width, glyphs, x, offset)| {
        let mut r = renderer();
        let host = HostLine { line: line.clone(), size, width, glyphs };
        let taken = r.provide_line(&host).unwrap();
        cx.collect(if taken { "taken" } else { "refused" });
        r.text_size(&line, size).unwrap();
        r.text_offset(&line, offset, size).unwrap();
        r.text_range_rects(&line, 0..offset, size).unwrap();
        let at = r.text_index_at(&line, pt(x, 0.), size).unwrap().unwrap();
        prop_assert!(line.is_char_boundary(at), "{at} splits a character of {line:?}");
        r.compose(&p.pixels(), p.w, p.h, &job(p.w, p.h, 0, false, vec![text_shape(&line, size / 5.)])).unwrap();
    })
    .cover("taken", 20.)
    .runs(400)
    .check();
}

/// The font comes with the app, but a bad disk shouldn't take it down.
#[tear_pbt::test]
fn a_damaged_font_is_refused_or_draws_something() {
    let damage = gens::vec(gens::tuple((u32::arbitrary(), u32::arbitrary(), gens::u8_range(0..=3))), 1..=12);
    property(gens::tuple((damage, gens::option(u32::arbitrary()), gens::f32_range(1. ..=30.))), |cx, (damage, cut, size)| {
        let mut file = FONT.to_vec();
        let tables = u16::from_be_bytes([file[4], file[5]]) as usize;
        for (at, to, how) in damage {
            let at = at as usize;
            // The directory, the start of a table, anywhere.
            let entry = 12 + at % tables * 16;
            let table = u32::from_be_bytes(FONT[entry + 8..entry + 12].try_into().unwrap()) as usize;
            let at = match how {
                0 => at % (12 + tables * 16),
                1 | 2 => table + at / tables % 80,
                _ => at % file.len(),
            }
            .min(file.len() - 4);
            file[at..at + if to % 3 == 0 { 4 } else { 1 }].iter_mut().zip(to.to_be_bytes()).for_each(|(a, b)| *a = b);
        }
        if let Some(cut) = cut {
            file.truncate(cut as usize % (file.len() + 1));
        }
        let Some(mut r) = Renderer::new(&file).unwrap() else {
            cx.collect("refused");
            return;
        };
        cx.collect("opened");
        let text = "AVe\u{301}\u{f1}\u{5b57} 1\nfi";
        r.text_size(text, size).unwrap();
        r.text_index_at(text, pt(20., 5.), size).unwrap();
        r.missing_lines(text, size).unwrap();
        r.compose(&[200; 40 * 40 * 4], 40, 40, &job(40, 40, 0, false, vec![text_shape(text, size)])).unwrap().unwrap();
    })
    .cover("opened", 10.)
    .runs(150)
    .check();
}

/// Moving text by whole pixels moves its ink and nothing else.
#[tear_pbt::test]
fn moved_text_keeps_its_ink() {
    let input = gens::tuple((text(), grid(1, 6), grid(0, 8), grid(0, 8), gens::i32_range(-5..=20), gens::i32_range(-5..=20)));
    property(input, |cx, (text, size, x, y, dx, dy)| {
        let mut r = renderer();
        let paper = vec![255; 60 * 60 * 4];
        let mut draw = |x: f32, y: f32| {
            let kind = Kind::Text { at: pt(x, y), text: text.clone(), background: Some(0x00ff00) };
            r.compose(&paper, 60, 60, &job(60, 60, 0, false, vec![Shape { kind, crop_with_source: false, color: Rgb { r: 0, g: 0, b: 0 }, size }])).unwrap().unwrap()
        };
        let (a, b) = (draw(x, y), draw(x + dx as f32, y + dy as f32));
        cx.collect(if a.pixels == paper { "blank" } else { "ink" });
        for y in 0..60 {
            for x in 0..60 {
                let (tx, ty) = (x as i32 + dx, y as i32 + dy);
                if (0..60).contains(&tx) && (0..60).contains(&ty) {
                    let (p, q) = (pixel(&a, x, y), pixel(&b, tx as u32, ty as u32));
                    prop_assert!((0..4).all(|i| p[i].abs_diff(q[i]) <= 1), "({x}, {y}): {p:?} against {q:?}");
                }
            }
        }
    })
    .cover("ink", 50.)
    .runs(200)
    .check();
}
