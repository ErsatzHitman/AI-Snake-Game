//! Failures the property tests of the renderer have found, as they were after shrinking.

mod render_common;

use enquadre_core::{
    model::{Background, Frame, Kind, Layout, Rect, RedactStyle, Rgb, Shape, pt},
    render::{Format, HostGlyph, HostLine, Image, Job, decode, decode_dib, encode},
};
use render_common::{
    damage::FILES,
    forms::{Png, animated, chunk},
    jpeg::{Colors, Jpeg, Steps, Tables},
    *,
};

const RED: [u8; 4] = [200, 0, 0, 255];

fn plain(kind: Kind) -> Shape {
    Shape { kind, crop_with_source: false, color: Rgb { r: 0, g: 0, b: 0 }, size: 0. }
}

fn sized(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

fn compose(source: &Image, job: &Job) -> Image {
    renderer().compose(&source.pixels, source.width, source.height, job).unwrap().unwrap()
}

/// A PNG file with `extra` after its header, for chunks the encoder doesn't write.
fn png(extra: &[u8]) -> Vec<u8> {
    let mut file = encode(1, 1, &RED, Format::Png, 100).unwrap().unwrap();
    file.splice(33..33, extra.iter().copied());
    file
}

#[test]
fn a_png_with_an_empty_transparency_chunk_opens() {
    let file = png(b"\0\0\0\0tRNS\xcd\xff\x86\xbd");
    assert_eq!(decode(&file).unwrap().unwrap().pixels, RED);
}

/// Only the first of two transparency chunks counts, and a color that no pixel can have clears nothing.
#[test]
fn a_png_with_two_transparency_chunks_opens() {
    let (plain, _) = Png { w: 1, h: 1, form: (0, 1), interlaced: false, colors: 0, clear: false, cut: 9, seed: 0 }.write();
    let alpha = |keys: &[[u8; 2]]| {
        let mut file = plain[..33].to_vec();
        keys.iter().for_each(|key| chunk(&mut file, b"tRNS", key));
        file.extend(&plain[33..]);
        decode(&file).unwrap().unwrap().pixels[3]
    };
    let own = if decode(&plain).unwrap().unwrap().pixels[0] == 0 { [0, 0] } else { [0, 1] };
    assert_eq!([alpha(&[own]), alpha(&[own, own]), alpha(&[[0, 2]]), alpha(&[[0, 2], own])], [0, 0, 255, 255]);
}

#[test]
fn a_png_with_bytes_after_its_end_opens() {
    let mut file = png(&[]);
    file.push(0);
    assert_eq!(decode(&file).unwrap().unwrap().pixels, RED);
}

/// One black pixel on a picture of two. The file's background color, white, isn't meant to show.
#[test]
fn a_gif_frame_leaves_the_rest_clear() {
    let file = b"GIF89a\x01\0\x02\0\x80\x01\0\0\0\0\xff\xff\xff\x2c\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\x3b";
    assert_eq!(decode(file).unwrap().unwrap().pixels, [0, 0, 0, 255, 0, 0, 0, 0]);
}

/// "a" and then two Hebrew letters: the caret starts at their right end, and a selection of the
/// first letter and "a" is in two pieces.
#[test]
fn hebrew_carets_start_at_the_right() {
    let mut r = renderer();
    let glyph = |index, x, rtl| HostGlyph { index, x, y: 0., left: 0, top: 0, width: 1, height: 1, color: false, rtl, pixels: vec![9] };
    let line = "a\u{5e9}\u{5dd}";
    let glyphs = vec![glyph(0, 0., false), glyph(3, 10., true), glyph(1, 20., true)];
    assert!(r.provide_line(&HostLine { line: line.into(), size: 20., width: 30., glyphs }).unwrap());
    let carets = [0, 1, 3, 5].map(|at| r.text_offset(line, at, 20.).unwrap().unwrap().x);
    assert_eq!(carets, [0., 30., 20., 10.]);
    assert_eq!([1., 29., 19., 11.].map(|x| r.text_index_at(line, pt(x, 5.), 20.).unwrap().unwrap()), [0, 1, 3, 5]);
    let marked = r.text_range_rects(line, 0..3, 20.).unwrap().unwrap();
    assert_eq!(marked.iter().map(|r| (r.x, r.w)).collect::<Vec<_>>(), [(0., 10.), (20., 10.)]);
}

/// The backdrop is drawn small and scaled up. A size that doesn't divide gave more shadow on the right.
#[test]
fn a_shadow_falls_to_both_sides() {
    let source = painted(73, 200, |_, _| [255; 4]);
    let white = Background::Solid { color: Rgb { r: 255, g: 255, b: 255 } };
    let frame = Frame { enabled: true, background: white, padding: 170., radius: 60., shadow: true };
    let out = compose(&source, &framed(job(73, 200, 0, false, vec![]), frame));
    same(&turned(&out, 0, true), &out, 4, "the mirrored frame");
}

#[test]
fn files_without_an_end_marker_open() {
    let file = png(&[]);
    assert_eq!(decode(&file[..file.len() - 12]).unwrap().unwrap().pixels, RED);
    let file = encode(1, 1, &RED, Format::Jpeg, 100).unwrap().unwrap();
    assert_eq!(decode(&file[..file.len() - 2]).unwrap(), decode(&file).unwrap());
    assert!(decode(&file).unwrap().is_some());
}

/// One 16-bit pixel with a 108-byte header, and the masks after it as Windows writes them.
#[test]
fn a_bitmap_that_repeats_its_masks_opens() {
    let masks: Vec<u8> = [0xf800u32, 0x07e0, 0x001f].iter().flat_map(|m| m.to_le_bytes()).collect();
    let mut dib: Vec<u8> = [108u32, 1, 1, 1 | 16 << 16, 3, 0, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    dib.extend(&masks);
    dib.resize(108, 0);
    let pixel = [0xe0, 0x07, 0, 0];
    for repeated in [&masks[..], &[]] {
        let file = [&dib[..], repeated, &pixel].concat();
        assert_eq!(decode_dib(&file).unwrap().unwrap().pixels, [0, 255, 0, 255]);
    }
}

#[test]
fn a_clear_layer_leaves_an_opaque_picture_opaque() {
    let mut r = renderer();
    let clear: Vec<u8> = (0..=255).flat_map(|a| [90, 160, 20, a]).collect();
    r.add_layer(0, 256, 1, &clear).unwrap();
    let job = job(256, 1, 0, false, vec![plain(Kind::Image { rect: sized(0., 0., 256., 1.), layer: 0 })]);
    let out = r.compose(&[10, 20, 30, 255].repeat(256), 256, 1, &job).unwrap().unwrap();
    assert!(out.pixels.iter().skip(3).step_by(4).all(|a| *a == 255));
}

#[test]
fn a_crop_does_not_move_a_layer() {
    let mut r = renderer();
    r.add_layer(0, 2, 1, &RED.repeat(2)).unwrap();
    let mut job = job(4, 1, 0, false, vec![plain(Kind::Image { rect: sized(0.5, 0., 2., 1.), layer: 0 })]);
    let source = vec![255; 16];
    let whole = r.compose(&source, 4, 1, &job).unwrap().unwrap();
    job.layout.visible = sized(1., 0., 3., 1.);
    assert_eq!(r.compose(&source, 4, 1, &job).unwrap().unwrap().pixels, whole.pixels[4..]);
}

#[test]
fn a_rectangle_without_a_stroke_draws_none() {
    let source = painted(1, 1, |_, _| RED);
    let job = job(1, 1, 0, false, vec![plain(Kind::Rectangle { rect: sized(0.125, 0., 0., 0.125), fill: None })]);
    assert_eq!(compose(&source, &job), source);
}

#[test]
fn padding_without_a_frame_moves_nothing() {
    let source = painted(8, 8, |_, _| RED);
    let mut job = job(8, 8, 0, false, vec![plain(Kind::Redact { rect: sized(0., 0., 4., 4.), style: RedactStyle::Black, strength: 0., outside: false })]);
    let want = compose(&source, &job);
    job.layout.padding = 3.;
    assert_eq!(compose(&source, &job), want);
    assert_eq!(renderer().preview(&source.pixels, 8, 8, &job).unwrap().unwrap(), want);
}

/// Half red and half clear black: red at half strength, not a dark red.
#[test]
fn clear_pixels_do_not_darken_a_redaction() {
    let source = painted(2, 2, |x, _| if x == 0 { RED } else { [0; 4] });
    for style in [RedactStyle::Pixelate, RedactStyle::Blur] {
        let job = job(2, 2, 0, false, vec![plain(Kind::Redact { rect: sized(0., 0., 2., 2.), style, strength: 0., outside: false })]);
        let out = compose(&source, &job);
        assert!(out.pixels.as_chunks::<4>().0.iter().all(|p| p[0].abs_diff(200) <= 2 && p[1] == 0 && p[3].abs_diff(127) <= 1), "{style:?}: {:?}", out.pixels);
    }
}

#[test]
fn a_shaped_line_keeps_carets_between_characters() {
    let mut r = renderer();
    let glyph = |index, x| HostGlyph { index, x, y: 0., left: 0, top: 0, width: 0, height: 0, color: false, rtl: false, pixels: vec![] };
    let line = HostLine { line: "\u{5b57}\u{5e55}".into(), size: 20., width: 30., glyphs: vec![glyph(1, 0.), glyph(4, 10.), glyph(usize::MAX, 20.)] };
    assert!(r.provide_line(&line).unwrap());
    let at = |x| r.text_index_at(&line.line, pt(x, 0.), 20.).unwrap().unwrap();
    assert_eq!([at(0.), at(10.), at(20.)], [0, 3, 6]);
}

/// Numbers that JSON can't carry reach the core as nothing.
#[test]
fn a_job_without_finite_numbers_is_refused() {
    let source = painted(2, 2, |_, _| RED);
    for bad in [f32::NAN, f32::INFINITY] {
        let mut lost = job(2, 2, 0, false, vec![]);
        lost.layout.visible.x = bad;
        let shapes = vec![plain(Kind::Pen { points: vec![pt(bad, 1.)] })];
        let frame = Frame { enabled: true, background: Background::None, padding: bad, radius: 1., shadow: true };
        for job in [lost, job(2, 2, 0, false, shapes), framed(job(2, 2, 0, false, vec![]), frame)] {
            assert_eq!(renderer().compose(&source.pixels, 2, 2, &job).unwrap(), None);
        }
    }
}

/// More than 67,108,864 pixels, which a frame around a large picture has.
#[test]
fn a_very_large_picture_saves_as_png() {
    let (width, height) = (16_385, 4_096);
    let mut pixels = vec![255; (width * height * 4) as usize];
    pixels.iter_mut().step_by(997).for_each(|v| *v = 40);
    let file = encode(width, height, &pixels, Format::Png, 90).unwrap().expect("a file");
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(file), image::ImageFormat::Png);
    reader.no_limits();
    let back = reader.decode().unwrap().into_rgba8();
    assert_eq!(back.dimensions(), (width, height));
    assert!(back.into_raw() == pixels);
}

/// As above. `image` stops at the same number of pixels for a JPEG.
#[test]
fn a_very_large_picture_saves_as_jpeg() {
    let (width, height) = (16_385, 4_096);
    let color = |x: usize, y: usize| [(x / 65) as u8, (y / 64 * 4) as u8, 90, 255];
    let row = |y| (0..16_385).flat_map(|x| color(x, y)).collect::<Vec<u8>>();
    let pixels = (0..64).map(|band| row(band * 64).repeat(64)).collect::<Vec<_>>().concat();
    let mut file = encode(width, height, &pixels, Format::Jpeg, 95).unwrap().expect("a file");
    let at = file.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
    assert_eq!(file[at + 5..at + 9], [0x10, 0, 0x40, 1]);
    // The core opens it with a row less. The last row of blocks has the same data then.
    file[at + 5..at + 7].copy_from_slice(&[0x0f, 0xff]);
    let back = decode(&file).unwrap().expect("the picture opens");
    assert_eq!((back.width, back.height), (width, 4_095));
    for at in (0..back.pixels.len() / 4).step_by(101) {
        let want = color(at % 16_385, at / 16_385);
        assert!(back.pixels[at * 4..][..4].iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 6), "pixel {at}");
    }
}

/// As above, up to 16384 pixels on a side.
#[test]
fn a_very_large_picture_saves_as_webp() {
    let (width, height) = (16_384, 4_097);
    let mut pixels = vec![255; (width * height * 4) as usize];
    pixels.iter_mut().step_by(997).enumerate().for_each(|(i, v)| *v = i as u8);
    let file = encode(width, height, &pixels, Format::Webp, 90).unwrap().expect("a file");
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(file), image::ImageFormat::WebP);
    reader.no_limits();
    let back = reader.decode().unwrap().into_rgba8();
    assert_eq!(back.dimensions(), (width, height));
    assert!(back.into_raw() == pixels);
    assert!(encode(16_385, 1, &[0; 16_385 * 4], Format::Webp, 90).unwrap().is_none());
}

/// Some noise, so that every block takes a few bytes.
fn photo() -> (Image, Vec<u8>) {
    let source = painted(64, 64, |x, y| [((x * 37) ^ (y * 91)) as u8, (x * 3) as u8, (y * 3) as u8, 255]);
    let file = encode(64, 64, &source.pixels, Format::Jpeg, 80).unwrap().unwrap();
    (decode(&file).unwrap().unwrap(), file)
}

/// The original's decoder also shows the part of a photo that had arrived.
#[test]
fn a_photo_that_is_cut_short_shows_its_start() {
    let (whole, file) = photo();
    let shown = decode(&file[..file.len() * 3 / 4]).unwrap().expect("the start opens");
    assert_eq!((shown.width, shown.height), (64, 64));
    assert_eq!(shown.pixels[..64 * 4 * 24], whole.pixels[..64 * 4 * 24]);
    assert_eq!(decode(&file[..40]).unwrap(), None);
}

#[test]
fn a_damaged_photo_opens() {
    let (whole, mut file) = photo();
    let at = file.len() * 3 / 4;
    file[at..at + 2].copy_from_slice(&[0xff, 0xc5]);
    let shown = decode(&file).unwrap().expect("the start opens");
    assert_eq!(shown.pixels[..64 * 4 * 24], whole.pixels[..64 * 4 * 24]);
}

/// Some writers set the header's reserved bytes or a wrong file size.
#[test]
fn a_webp_with_a_careless_header_opens() {
    let file = include_bytes!("pictures/lossy-alpha.webp");
    let want = decode(file).unwrap().expect("the picture opens");
    for (at, to) in [(4, 1), (7, 0xff), (20, 0xff), (21, 1), (23, 9)] {
        let mut file = file.to_vec();
        // The animation flag is not among them.
        file[at] = if at == 20 { to & !2 } else { to };
        assert_eq!(decode(&file).unwrap().as_ref(), Some(&want), "byte {at}");
    }
}

#[test]
fn an_animated_webp_opens_with_its_first_picture() {
    let picture = encode(1, 1, &RED, Format::Webp, 100).unwrap().unwrap()[12..].to_vec();
    let chunk = |name: &[u8], body: &[u8]| [name, &(body.len() as u32).to_le_bytes(), body].concat();
    // Three pixels wide, the picture is on the last one.
    let canvas = chunk(b"VP8X", &[2, 0, 0, 0, 2, 0, 0, 0, 0, 0]);
    let frame = chunk(b"ANMF", &[&[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0][..], &picture].concat());
    let body = [canvas, chunk(b"ANIM", &[255, 255, 255, 255, 0, 0]), frame.clone(), frame].concat();
    let file = [b"RIFF", &(body.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &body].concat();
    assert_eq!(decode(&file).unwrap().unwrap().pixels, [[0; 8].as_slice(), &RED].concat());
}

/// Phones store a photo as the sensor saw it. The original opened it lying on its side.
#[test]
fn a_photo_from_a_phone_opens_upright() {
    let source = painted(16, 8, |x, _| if x < 8 { [0, 0, 0, 255] } else { [255; 4] });
    let file = encode(16, 8, &source.pixels, Format::Jpeg, 95).unwrap().unwrap();
    // Orientation 6: turn it clockwise.
    let note = b"\xff\xe1\0\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0";
    let out = decode(&[&file[..2], note, &file[2..]].concat()).unwrap().unwrap();
    same(&out, &painted(8, 16, |_, y| if y < 8 { [0, 0, 0, 255] } else { [255; 4] }), 2, "the photo");
}

fn file(name: &str) -> Vec<u8> {
    FILES.iter().find(|f| f.0 == name).unwrap().1.to_vec()
}

fn opens(file: &[u8]) -> Image {
    decode(file).unwrap().expect("opens")
}

/// Where a marker is in a JPEG, the `n`th of its kind.
fn marker(file: &[u8], code: u8, n: usize) -> usize {
    file.windows(2).enumerate().filter(|(_, w)| *w == [0xff, code]).nth(n).unwrap().0
}

/// How much of `whole` is still about right in `shown`.
fn share(shown: &Image, whole: &Image) -> f32 {
    assert_eq!((shown.width, shown.height), (whole.width, whole.height));
    let pixels = shown.pixels.chunks(4).zip(whole.pixels.chunks(4));
    pixels.filter(|(a, b)| (0..4).all(|i| a[i].abs_diff(b[i]) <= 24)).count() as f32 * 4. / whole.pixels.len() as f32
}

#[test]
fn a_png_with_a_damaged_end_opens() {
    let mut file = png(&[]);
    let at = file.len() - 6;
    file[at] = 192;
    assert_eq!(opens(&file).pixels, RED);
}

#[test]
fn a_webp_with_a_wrong_picture_size_opens() {
    for name in ["lossy.webp", "lossless.webp"] {
        let whole = file(name);
        let mut file = whole.clone();
        assert_eq!(&file[12..15], b"VP8");
        file[16] += 2;
        assert_eq!(opens(&file), opens(&whole), "{name}");
        file.pop();
        assert!(share(&opens(&file), &opens(&whole)) > 0.9, "{name}");
    }
}

/// The version, a flag for hidden frames, and data that needs more bytes than its part has.
#[test]
fn a_lossy_webp_with_damage_opens() {
    let whole = file("lossy.webp");
    for (at, to, least) in [(20, 0xf8, 1.), (20, 0xe0, 1.), (42, 0xff, 0.9), (63, 0x18, 0.5)] {
        let mut file = whole.clone();
        file[at] = to;
        assert!(share(&opens(&file), &opens(&whole)) >= least, "{at}");
    }
    let whole = file("lossy-alpha.webp");
    let mut file = whole.clone();
    assert_eq!(&file[30..34], b"ALPH");
    file[38] |= 0x80;
    assert_eq!(opens(&file), opens(&whole));
}

/// The damage gives numbers that `image` finds too large. What comes before it still shows.
#[test]
fn a_lossy_webp_with_large_numbers_opens() {
    let whole = file("lossy.webp");
    let mut file = whole.clone();
    file[70..74].copy_from_slice(&4_294_966_251u32.to_be_bytes());
    opens(&file);
    let whole = self::file("lossy-alpha.webp");
    let mut file = whole.clone();
    file[191..195].copy_from_slice(&4_294_967_019u32.to_be_bytes());
    assert!(share(&opens(&file), &opens(&whole)) > 0.2);
}

/// A pair of codes gets the same symbol twice. The original shows as much.
#[test]
fn a_lossless_webp_with_a_double_code_opens() {
    let whole = file("lossless.webp");
    let mut file = whole.clone();
    file[92] ^= 8;
    assert!(share(&opens(&file), &opens(&whole)) > 0.15);
}

/// The header says that there is no alpha channel, whatever the pixels hold.
#[test]
fn a_webp_without_alpha_is_opaque() {
    let mut file = encode(1, 1, &[200, 0, 0, 90], Format::Webp, 100).unwrap().unwrap();
    assert_eq!(opens(&file).pixels, [200, 0, 0, 90]);
    file[24] &= !0x10;
    assert_eq!(opens(&file).pixels, RED);
}

#[test]
fn a_bitmap_with_a_damaged_run_opens() {
    let whole = file("rle8.bmp");
    let start = u32::from_le_bytes(whole[10..14].try_into().unwrap()) as usize;
    for at in start..start + 40 {
        let mut file = whole.clone();
        file[at] ^= 8;
        assert!(share(&opens(&file), &opens(&whole)) > 0.4, "{at}");
    }
}

/// One mask over another, pixels that seem to start in the header, and a header that seems longer.
#[test]
fn a_bitmap_with_a_damaged_header_opens() {
    let whole = painted(3, 5, |x, y| [x as u8 * 80, y as u8 * 50, 90, 255]);
    let mut out = std::io::Cursor::new(vec![]);
    image::RgbaImage::from_raw(3, 5, whole.pixels.clone()).unwrap().write_to(&mut out, image::ImageFormat::Bmp).unwrap();
    let mut file = out.into_inner();
    assert_eq!((file[10], file[14]), (122, 108));
    for (at, to) in [(10, 90), (14, 124)] {
        let old = std::mem::replace(&mut file[at], to);
        assert_eq!(opens(&file), whole, "{at}");
        file[at] = old;
    }
    file[60] = 0xff;
    let shown = opens(&file);
    assert_eq!(shown.pixels[0], whole.pixels[0]);
    assert_eq!(shown.pixels[2], whole.pixels[2]);
}

#[test]
fn a_jpeg_with_stray_bytes_opens() {
    for name in ["progressive.jpg", "half-chroma.jpg", "gray.jpg"] {
        let whole = file(name);
        let mut file = whole.clone();
        let at = marker(&file, 0xc4, 0);
        file.splice(at..at, [0, 7, 0]);
        assert_eq!(opens(&file), opens(&whole), "{name}");
    }
}

/// Webcams leave the usual tables out of each picture.
#[test]
fn a_jpeg_without_its_tables_opens() {
    let whole = encode(9, 9, &RED.repeat(81), Format::Jpeg, 90).unwrap().unwrap();
    let mut file = whole.clone();
    while let Some(at) = file.windows(2).position(|w| w == [0xff, 0xc4]) {
        let len = usize::from(file[at + 2]) * 256 + usize::from(file[at + 3]);
        file.drain(at..at + 2 + len);
    }
    assert_eq!(opens(&file), opens(&whole));
}

/// Its rough colors, and not in squares.
#[test]
fn a_cut_progressive_jpeg_is_smooth() {
    let whole = file("progressive.jpg");
    let shown = opens(&whole[..marker(&whole, 0xda, 1)]);
    let steps = |every: u32| {
        let at = |x, y| pixel(&shown, x, y).map(f32::from);
        let step = |x, y| (0..3).map(|c| (at(x, y)[c] - at(x - 1, y)[c]).abs()).sum::<f32>();
        let columns = (1..shown.width).filter(|x| x % 8 == every);
        let all: Vec<f32> = columns.flat_map(|x| (0..shown.height).map(move |y| (x, y))).map(|(x, y)| step(x, y)).collect();
        all.iter().sum::<f32>() / all.len() as f32
    };
    // Squares have all their steps at their edges.
    assert!(steps(0) < steps(4) * 10.);
}

/// Black, gray and white, of which only the rough colors are there. The white next to the gray stays white.
#[test]
fn a_cut_progressive_jpeg_keeps_its_white() {
    let form = Jpeg {
        w: 32, h: 8, colors: Colors::Gray, sampling: [(1, 1); 4], noise: false, base: [0; 4], slope: [(40, 0); 4],
        steps: Some(Steps { dc_shift: 0, ac_shift: 0, split: 1 }), apart: false, interval: 0, tables: Tables::Long, wide_tables: false, fill: 0,
    };
    let file = form.write().file;
    let shown = opens(&file[..marker(&file, 0xda, 1)]);
    let row = [0, 8, 12, 15, 16, 31].map(|x| pixel(&shown, x, 4)[0]);
    assert!(row[0] < 200 && row[1..].iter().all(|v| *v >= 252), "{row:?}");
}

/// The clip of a shape was rounded in another way than the picture: its last column showed beside the shape.
#[test]
fn a_shape_covers_the_picture_in_a_preview_too() {
    let mut cover = plain(Kind::Image { rect: sized(-9., -9., 444., 1542.), layer: 0 });
    cover.crop_with_source = true;
    let mut job = job(426, 1524, 0, false, vec![cover]);
    // Cropped again, past the picture's right and bottom.
    job.layout = Layout { visible: sized(65., 16., 375., 1513.), source_clip: Some(sized(0., 0., 426., 1524.)), padding: 23. };
    job.framed = true;
    job.document.frame = Frame { enabled: true, background: Background::None, padding: 23., radius: 0., shadow: false };
    let mut r = renderer();
    r.add_layer(0, 1, 1, &[0, 0, 0, 255]).unwrap();
    let small = r.preview(&[255; 426 * 1524 * 4], 426, 1524, &job).unwrap().unwrap();
    assert!(small.pixels.as_chunks::<4>().0.iter().all(|p| p[..3] == [0; 3]));
}

/// The numbers of the colors' scan, and the marker of the tables after it.
#[test]
fn a_progressive_jpeg_with_a_damaged_header_opens() {
    let whole = file("progressive.jpg");
    let first = marker(&whole, 0xda, 0);
    let end = first + 2 + usize::from(whole[first + 3]);
    for (at, to) in [(end - 2, 4), (end - 3, 4), (marker(&whole, 0xc4, 2), 0x7f)] {
        let mut file = whole.clone();
        file[at] = to;
        assert!(share(&opens(&file), &opens(&whole)) > 0.9, "{at}");
    }
}

/// White, with a scale that takes it far over what a color can be.
#[test]
fn a_jpeg_with_a_damaged_scale_stays_white() {
    let mut file = encode(8, 8, &[255; 256], Format::Jpeg, 90).unwrap().unwrap();
    let at = marker(&file, 0xdb, 0) + 5;
    file[at..at + 4].copy_from_slice(&[189, 150, 175, 208]);
    assert_eq!(opens(&file).pixels, [255; 256]);
}

/// A block with a restart marker after it, eight times. One marker is lost and one is false.
#[test]
fn a_jpeg_with_damaged_restart_markers_keeps_the_rest() {
    let form = Jpeg {
        w: 8, h: 64, colors: Colors::Gray, sampling: [(1, 1); 4], noise: true, base: [90; 4], slope: [(1, 2); 4],
        steps: None, apart: false, interval: 1, tables: Tables::Short, wide_tables: false, fill: 0,
    };
    let file = form.write().file;
    let whole = opens(&file);
    let markers: Vec<usize> = (0..file.len() - 1).filter(|i| file[*i] == 0xff && (0xd0..0xd8).contains(&file[i + 1])).collect();
    assert_eq!(markers.len(), 7);
    let lost = [(markers[1], 0), (markers[1] + 1, 0xf3)];
    let wrong = [(markers[1] + 1, 0xd6), (markers[1] - 2, 0xff)];
    for (at, to) in lost.into_iter().chain(wrong) {
        let mut file = file.clone();
        file[at] = to;
        let shown = opens(&file);
        assert_eq!(shown.pixels[..8 * 8 * 4], whole.pixels[..8 * 8 * 4], "{at}");
        assert_eq!(shown.pixels[8 * 48 * 4..], whole.pixels[8 * 48 * 4..], "{at}");
    }
}

/// The only block ends early in every scan of one, and holds nothing in the other.
#[test]
fn a_progressive_jpeg_without_a_whole_block_opens() {
    for file in [&include_bytes!("pictures/lost-colors.jpg")[..], include_bytes!("pictures/lost-numbers.jpg")] {
        let shown = opens(file);
        assert_eq!((shown.width, shown.height), (1, 1));
    }
}

/// The frame gives the third plane the name of the first or the second.
#[test]
fn a_jpeg_with_a_plane_named_twice_keeps_its_colors() {
    let whole = file("progressive.jpg");
    let name = marker(&whole, 0xc2, 0) + 16;
    assert_eq!(whole[name], 3);
    for other in [1, 2] {
        let mut file = whole.clone();
        file[name] = other;
        assert_eq!(share(&opens(&file), &opens(&whole)), 1., "{other}");
    }
}

/// The third plane is said to have 3 blocks where the first has 2, none or too many.
#[test]
fn a_jpeg_with_a_damaged_plane_size_opens() {
    for (name, code, sizes) in [("half-chroma.jpg", 0xc0, [0x31, 0x01, 0x51]), ("progressive.jpg", 0xc2, [0x13, 0x01, 0x51])] {
        let whole = file(name);
        let frame = marker(&whole, code, 0);
        assert_eq!(whole[frame + 17], 0x11);
        for size in sizes {
            let mut file = whole.clone();
            file[frame + 17] = size;
            assert_eq!(share(&opens(&file), &opens(&whole)), 1., "{name} {size:x}");
        }
    }
}

/// Each scan would fill 67 million pixels.
#[test]
fn a_jpeg_with_many_scans_opens_soon() {
    let whole = file("progressive.jpg");
    let (frame, first) = (marker(&whole, 0xc2, 0), marker(&whole, 0xda, 0));
    let mut file = whole[..first].to_vec();
    file[frame + 5..frame + 9].copy_from_slice(&[0x0f, 0xff, 0x0f, 0xff]);
    let scan = [&whole[first..first + 4 + usize::from(whole[first + 3])], &[0x55; 3]].concat();
    file.extend(scan.repeat(5000));
    let start = std::time::Instant::now();
    decode(&file).unwrap();
    assert!(start.elapsed().as_secs() < 10);
}

/// Phones append a smaller picture and a video. The bytes of a start of a scan come up in any video.
#[test]
fn a_photo_with_pictures_and_a_video_after_it_opens() {
    let (whole, file) = photo();
    let black = encode(24, 16, &[0, 0, 0, 255].repeat(24 * 16), Format::Jpeg, 90).unwrap().unwrap();
    assert_eq!(opens(&[&file[..], &black, &[0xff, 0xda]].concat()), whole);
    // Even one that looks like a scan of this photo.
    assert_eq!(opens(&[&file[..], &[0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 1, 2, 3], &[0xff, 0xd9]].concat()), whole);
}

#[test]
fn a_damaged_photo_takes_nothing_from_the_next_one() {
    let (_, mut file) = photo();
    let at = file.len() * 3 / 4;
    file[at..at + 2].copy_from_slice(&[0xff, 0xc5]);
    let shown = opens(&file);
    let black = encode(24, 16, &[0, 0, 0, 255].repeat(24 * 16), Format::Jpeg, 90).unwrap().unwrap();
    assert_eq!(opens(&[&file[..], &black].concat()), shown);
}

/// A longer number becomes smaller. It was cut off beside the disc.
#[test]
fn a_long_step_number_stays_on_its_disc() {
    let paper = painted(60, 60, |_, _| [128, 128, 128, 255]);
    let step = Shape { size: 4., ..plain(Kind::Step { at: pt(30., 30.), number: 1000 }) };
    let out = compose(&paper, &job(60, 60, 0, false, vec![step]));
    for (x, y) in (0..60).flat_map(|y| (0..60).map(move |x| (x, y))) {
        if (x as f32 - 29.5).hypot(y as f32 - 29.5) > 16. {
            assert_eq!(pixel(&out, x, y), [128, 128, 128, 255], "({x}, {y})");
        }
    }
}

/// The pixels are all there, and what follows them in their data is not.
#[test]
fn a_png_with_a_damaged_end_of_its_data_opens() {
    // One white pixel in a stored block, cut into chunks. The checksum of the data is in the last.
    let whole = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x01\0\0\0\0\x37\x6e\xf9\x24\
        \0\0\0\x02IDAT\x78\x01\xec\x1a\x7e\xd2\0\0\0\x02IDAT\x01\x02\x8b\xee\xed\xd7\0\0\0\x02IDAT\0\xfd\xbf\xf7\x33\x1b\
        \0\0\0\x02IDAT\xff\x03\x76\xd6\x11\x72\0\0\0\x02IDAT\0\0\x7c\xfb\xbd\xba\0\0\0\x02IDAT\x08\0\xb4\x22\x37\xb2\
        \0\0\0\x01IDAT\x04\x2f\x55\xb9\xf1\0\0\0\0IEND\xae\x42\x60\x82";
    let want = opens(whole);
    for at in [107, 111, 112, 121] {
        let mut file = whole.to_vec();
        file[at] ^= 1;
        assert_eq!(opens(&file), want, "{at}");
    }
}

#[test]
fn a_png_with_a_damaged_transparency_chunk_opens() {
    let good = png(b"\0\0\0\x06tRNS\0\0\0\0\0\0\0\0\0\0");
    assert_eq!(opens(&good).pixels, RED);
}

/// The name of the picture's chunk in the first frame.
#[test]
fn an_animated_webp_with_a_damaged_chunk_name_opens() {
    let file = FILES[1].1;
    let whole = animated(23, 17, file, file);
    let at = whole.windows(4).position(|w| w == b"VP8 ").unwrap();
    for i in 0..4 {
        let mut damaged = whole.clone();
        damaged[at + i] = 0;
        assert_eq!(opens(&damaged), opens(&whole), "{i}");
    }
}

/// A header that places the pixels inside itself, in a small file and with the oldest header.
#[test]
fn a_small_bitmap_with_a_wrong_place_opens() {
    let old = [&b"BM\x25\0\0\0\0\0\0\0\x21\0\0\0\x0c\0\0\0\x01\0\x01\0\x01\0\x01\0"[..], &[0, 0, 0, 9, 8, 7], &[0x55], &[0x80, 0, 0, 0]].concat();
    let new = [&b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x01\0\0\0\x01\0\0\0\x01\0\x18\0"[..], &[0; 24], &[9, 8, 7, 0]].concat();
    for whole in [old, new] {
        assert_eq!(opens(&whole).pixels, [7, 8, 9, 255]);
        for place in [0, 3] {
            let mut file = whole.clone();
            file[10] = place;
            assert_eq!(opens(&file).pixels, [7, 8, 9, 255], "{place}");
        }
    }
}

/// The rounded corners of a thick arrow's head were cut off, in the original too.
#[test]
fn a_thick_arrow_has_its_whole_head() {
    for size in [6., 12., 24., 40.] {
        let arrow = Shape { size, ..plain(Kind::Arrow { a: pt(20., 150.), b: pt(380., 150.) }) };
        let out = compose(&painted(400, 300, |_, _| [255; 4]), &job(400, 300, 0, false, vec![arrow]));
        let first = (0..300).find(|&y| (0..400).any(|x| pixel(&out, x, y)[0] < 128)).unwrap();
        // The corner is 2.4 widths from the middle, and the border a sixth of one around it.
        let top = 150. - size * (2.4 + 1. / 6.);
        assert!((first as f32 - top).abs() <= 1., "{size}: {first} for {top}");
    }
}
