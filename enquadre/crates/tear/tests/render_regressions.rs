//! Failures the property tests of the renderer have found, as they were after shrinking.

mod render_common;

use enquadre_core::{
    model::{Background, Frame, Kind, Rect, RedactStyle, Rgb, Shape, pt},
    render::{Format, HostGlyph, HostLine, Image, Job, decode, decode_dib, encode},
};
use render_common::*;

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
