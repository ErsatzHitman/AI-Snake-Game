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
    let glyph = |index, x| HostGlyph { index, x, y: 0., left: 0, top: 0, width: 0, height: 0, color: false, pixels: vec![] };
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
