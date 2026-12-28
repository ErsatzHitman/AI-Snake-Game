//! Bindings to the `render` package: composing documents, text measurement and image files.
//!
//! Pixels are straight RGBA8 with rows packed. Where the core can refuse its input (sizes that
//! don't match, a font that isn't one), the answer is `None` or `false` rather than a trap.

use crate::{
    model::{Document, Frame, Layout, Pt, Rect, Size},
    raw::{OneAtATime, Sink, Trap, call, collected},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{ffi::c_void, ops::Range};

unsafe extern "C" {
    fn enq_render_new(font: *const u8, len: usize) -> u64;
    fn enq_render_free(handle: u64) -> bool;
    fn enq_render_add_layer(handle: u64, id: u64, width: u32, height: u32, pixels: *const u8, len: usize) -> bool;
    fn enq_render_has_layer(handle: u64, id: u64) -> bool;
    fn enq_render_keep_layers(handle: u64, ids: *const u8, len: usize) -> bool;
    fn enq_render_compose(
        handle: u64, source: *const u8, source_len: usize, width: u32, height: u32,
        job: *const u8, job_len: usize, preview: bool, sink: Sink, context: *mut c_void,
    ) -> u64;
    fn enq_render_preview_backdrop(
        width: u32, height: u32, frame: *const u8, len: usize, sink: Sink, context: *mut c_void,
    ) -> u64;
    fn enq_render_presets(sink: Sink, context: *mut c_void) -> bool;
    fn enq_render_text_size(
        handle: u64, text: *const u8, len: usize, font_size: f32, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_text_offset(
        handle: u64, text: *const u8, len: usize, offset: u64, font_size: f32, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_text_range_rects(
        handle: u64, text: *const u8, len: usize, start: u64, end: u64, font_size: f32,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_text_index_at(handle: u64, text: *const u8, len: usize, x: f32, y: f32, font_size: f32) -> i64;
    fn enq_render_missing_lines(
        handle: u64, text: *const u8, len: usize, font_size: f32, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_missing_text(
        handle: u64, job: *const u8, len: usize, preview: bool, sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_provide_line(
        handle: u64, header: *const u8, header_len: usize, pixels: *const u8, pixels_len: usize,
    ) -> bool;
    fn enq_render_unoriented(
        width: u32, height: u32, pixels: *const u8, len: usize, turns: u8, flip: bool,
        sink: Sink, context: *mut c_void,
    ) -> u64;
    fn enq_render_encode(
        width: u32, height: u32, pixels: *const u8, len: usize, format: u32, quality: u32,
        sink: Sink, context: *mut c_void,
    ) -> bool;
    fn enq_render_decode(file: *const u8, len: usize, sink: Sink, context: *mut c_void) -> u64;
    fn enq_render_decode_dib(dib: *const u8, len: usize, sink: Sink, context: *mut c_void) -> u64;
    fn enq_render_resized(
        width: u32, height: u32, pixels: *const u8, len: usize, to_width: u32, to_height: u32,
        sink: Sink, context: *mut c_void,
    ) -> u64;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// What to compose. `framed` draws the document's frame (background, padding, corners, shadow).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub document: Document,
    pub layout: Layout,
    pub framed: bool,
}

/// Export formats, in the order the core numbers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Png, Format::Jpeg, Format::Webp];

    pub fn label(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::Jpeg => "JPEG",
            Format::Webp => "WebP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Webp => "webp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub label: String,
    pub base: u32,
    pub blobs: Vec<Blob>,
}

/// Center and radii are fractions of the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Blob {
    pub x: f32,
    pub y: f32,
    pub rx: f32,
    pub ry: f32,
    pub color: u32,
    pub opacity: f32,
}

/// A line of text with characters the bundled font lacks. Shape it with the system's fonts at an
/// em size of `em` pixels and answer with [`Renderer::provide_line`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LineRequest {
    pub line: String,
    pub size: f32,
    pub em: f32,
}

/// `line` and `size` repeat the request. Glyphs go left to right.
#[derive(Clone, Debug, PartialEq)]
pub struct HostLine {
    pub line: String,
    pub size: f32,
    pub width: f32,
    pub glyphs: Vec<HostGlyph>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HostGlyph {
    /// UTF-8 offset of its first character in the line.
    pub index: usize,
    /// The pen position, relative to the line's left end and baseline.
    pub x: f32,
    pub y: f32,
    /// The bitmap's corner, relative to the pen position rounded down.
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    /// Whether `pixels` holds straight RGBA (an emoji) instead of one coverage byte per pixel.
    pub color: bool,
    /// Whether it belongs to text read from right to left, as in Hebrew and Arabic.
    pub rtl: bool,
    pub pixels: Vec<u8>,
}

/// The font, the image layers and the caches that composing needs between calls.
pub struct Renderer(u64, OneAtATime);

impl Renderer {
    /// A renderer that draws text with `font`, a TrueType file.
    pub fn new(font: &[u8]) -> Result<Option<Self>, Trap> {
        let handle = call(|| unsafe { enq_render_new(font.as_ptr(), font.len()) })?;
        Ok((handle != 0).then(|| Self(handle, OneAtATime::default())))
    }

    /// Keeps the pixels that image shapes with layer `id` draw, in source orientation (see
    /// [`unoriented`]). An id's pixels never change: a second set is refused, like a wrong size.
    pub fn add_layer(&mut self, id: u64, width: u32, height: u32, pixels: &[u8]) -> Result<bool, Trap> {
        call(|| unsafe { enq_render_add_layer(self.0, id, width, height, pixels.as_ptr(), pixels.len()) })
    }

    pub fn has_layer(&self, id: u64) -> Result<bool, Trap> {
        call(|| unsafe { enq_render_has_layer(self.0, id) })
    }

    /// Forgets every layer that isn't in `ids`.
    pub fn keep_layers(&mut self, ids: &[u64]) -> Result<bool, Trap> {
        let ids = json(&ids);
        call(|| unsafe { enq_render_keep_layers(self.0, ids.as_ptr(), ids.len()) })
    }

    /// Composes the output that Copy and Save use over the `width` x `height` capture `source`.
    pub fn compose(&mut self, source: &[u8], width: u32, height: u32, job: &Job) -> Result<Option<Image>, Trap> {
        self.run(source, width, height, job, false)
    }

    /// Composes a small version, at most 896 pixels on its longer side, to show during a drag.
    pub fn preview(&mut self, source: &[u8], width: u32, height: u32, job: &Job) -> Result<Option<Image>, Trap> {
        self.run(source, width, height, job, true)
    }

    fn run(&mut self, source: &[u8], width: u32, height: u32, job: &Job, preview: bool) -> Result<Option<Image>, Trap> {
        let job = json(job);
        image(|sink, context| unsafe {
            enq_render_compose(
                self.0, source.as_ptr(), source.len(), width, height, job.as_ptr(), job.len(), preview, sink, context,
            )
        })
    }

    pub fn text_size(&self, text: &str, font_size: f32) -> Result<Option<Size>, Trap> {
        value(|sink, context| unsafe {
            enq_render_text_size(self.0, text.as_ptr(), text.len(), font_size, sink, context)
        })
    }

    /// The top of the line at UTF-8 `offset`, relative to the text shape's origin.
    pub fn text_offset(&self, text: &str, offset: usize, font_size: f32) -> Result<Option<Pt>, Trap> {
        value(|sink, context| unsafe {
            enq_render_text_offset(self.0, text.as_ptr(), text.len(), offset as u64, font_size, sink, context)
        })
    }

    /// Rectangles covering UTF-8 `range`, one per line. An empty range gives the caret.
    pub fn text_range_rects(&self, text: &str, range: Range<usize>, font_size: f32) -> Result<Option<Vec<Rect>>, Trap> {
        let (start, end) = (range.start as u64, range.end as u64);
        value(|sink, context| unsafe {
            enq_render_text_range_rects(self.0, text.as_ptr(), text.len(), start, end, font_size, sink, context)
        })
    }

    /// The UTF-8 offset closest to `p`, relative to the text shape's origin.
    pub fn text_index_at(&self, text: &str, p: Pt, font_size: f32) -> Result<Option<usize>, Trap> {
        let index = call(|| unsafe {
            enq_render_text_index_at(self.0, text.as_ptr(), text.len(), p.x, p.y, font_size)
        })?;
        Ok(usize::try_from(index).ok())
    }

    /// The lines of `text` to shape before measuring it at `font_size`.
    pub fn missing_lines(&self, text: &str, font_size: f32) -> Result<Option<Vec<LineRequest>>, Trap> {
        value(|sink, context| unsafe {
            enq_render_missing_lines(self.0, text.as_ptr(), text.len(), font_size, sink, context)
        })
    }

    /// The lines of all the job's text to shape before composing or previewing it.
    pub fn missing_text(&self, job: &Job, preview: bool) -> Result<Option<Vec<LineRequest>>, Trap> {
        let job = json(job);
        value(|sink, context| unsafe {
            enq_render_missing_text(self.0, job.as_ptr(), job.len(), preview, sink, context)
        })
    }

    /// Keeps a shaped line. Without glyphs it says the system can't draw the line either, and the
    /// bundled font's box for a missing glyph stands in.
    pub fn provide_line(&mut self, line: &HostLine) -> Result<bool, Trap> {
        #[derive(Serialize)]
        struct Header<'a> {
            line: &'a str,
            size: f32,
            width: f32,
            glyphs: Vec<Glyph>,
        }
        #[derive(Serialize)]
        struct Glyph {
            index: usize,
            x: f32,
            y: f32,
            left: i32,
            top: i32,
            width: u32,
            height: u32,
            color: bool,
            rtl: bool,
        }
        let glyphs = line.glyphs.iter().map(|g| Glyph {
            index: g.index, x: g.x, y: g.y, left: g.left, top: g.top, width: g.width, height: g.height, color: g.color, rtl: g.rtl,
        });
        let header = json(&Header { line: &line.line, size: line.size, width: line.width, glyphs: glyphs.collect() });
        let pixels: Vec<u8> = line.glyphs.iter().flat_map(|g| g.pixels.iter().copied()).collect();
        call(|| unsafe {
            enq_render_provide_line(self.0, header.as_ptr(), header.len(), pixels.as_ptr(), pixels.len())
        })
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_render_free(self.0) });
    }
}

/// The frame backgrounds, in the order [`crate::model::Background::Preset`] counts them.
pub fn presets() -> Result<Vec<Preset>, Trap> {
    Ok(value(|sink, context| unsafe { enq_render_presets(sink, context) })?.unwrap_or_default())
}

/// The small backdrop shown while a frame slider moves, for an output of `width` x `height`.
pub fn preview_backdrop(width: u32, height: u32, frame: &Frame) -> Result<Option<Image>, Trap> {
    let frame = json(frame);
    image(|sink, context| unsafe {
        enq_render_preview_backdrop(width, height, frame.as_ptr(), frame.len(), sink, context)
    })
}

/// The image that shows as `pixels` once a document flips it and then turns it.
pub fn unoriented(width: u32, height: u32, pixels: &[u8], turns: u8, flip: bool) -> Result<Option<Image>, Trap> {
    image(|sink, context| unsafe {
        enq_render_unoriented(width, height, pixels.as_ptr(), pixels.len(), turns, flip, sink, context)
    })
}

/// An image file. `quality` (1 to 100) is for JPEG, which flattens transparency onto white.
pub fn encode(width: u32, height: u32, pixels: &[u8], format: Format, quality: u8) -> Result<Option<Vec<u8>>, Trap> {
    let (ok, file) = collected(|sink, context| unsafe {
        enq_render_encode(
            width, height, pixels.as_ptr(), pixels.len(), format as u32, u32::from(quality), sink, context,
        )
    })?;
    Ok(ok.then_some(file))
}

/// Reads a PNG, JPEG, WebP, BMP or GIF file.
pub fn decode(file: &[u8]) -> Result<Option<Image>, Trap> {
    image(|sink, context| unsafe { enq_render_decode(file.as_ptr(), file.len(), sink, context) })
}

/// Reads a Windows clipboard bitmap (CF_DIB): a BMP file without its file header.
pub fn decode_dib(dib: &[u8]) -> Result<Option<Image>, Trap> {
    image(|sink, context| unsafe { enq_render_decode_dib(dib.as_ptr(), dib.len(), sink, context) })
}

/// The picture at another size. `None` when a side would be 0 or it would be too large.
pub fn resized(image: &Image, width: u32, height: u32) -> Result<Option<Image>, Trap> {
    let pixels = &image.pixels;
    self::image(|sink, context| unsafe {
        enq_render_resized(image.width, image.height, pixels.as_ptr(), pixels.len(), width, height, sink, context)
    })
}

fn json(value: &impl Serialize) -> Vec<u8> {
    serde_json::to_vec(value).expect("render values serialize")
}

/// `None` when the core refuses the input or its answer overflowed: JSON has no infinity.
fn value<T: DeserializeOwned>(f: impl FnOnce(Sink, *mut c_void) -> bool) -> Result<Option<T>, Trap> {
    let (ok, out) = collected(f)?;
    Ok(if ok { serde_json::from_slice(&out).ok() } else { None })
}

fn image(f: impl FnOnce(Sink, *mut c_void) -> u64) -> Result<Option<Image>, Trap> {
    let (size, pixels) = collected(f)?;
    Ok((size != 0).then_some(Image { width: (size >> 32) as u32, height: size as u32, pixels }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Background, Kind, Rgb, Shape, pt};

    const FONT: &[u8] = include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf");
    const RED: Rgb = Rgb { r: 230, g: 40, b: 50 };

    fn renderer() -> Renderer {
        Renderer::new(FONT).unwrap().expect("the bundled font loads")
    }

    fn white(width: u32, height: u32) -> Vec<u8> {
        vec![255; (width * height * 4) as usize]
    }

    fn job(width: u32, height: u32, kinds: Vec<Kind>) -> Job {
        let mut document = Document::new(width, height).unwrap();
        document.frame.enabled = false;
        document.shapes = kinds.into_iter()
            .map(|kind| Shape { kind, crop_with_source: false, color: RED, size: 6. })
            .collect();
        let visible = Rect { x: 0., y: 0., w: width as f32, h: height as f32 };
        Job { document, layout: Layout { visible, source_clip: None, padding: 0. }, framed: false }
    }

    #[test]
    fn composes_shapes_over_the_capture() {
        let mut r = renderer();
        let kinds = vec![
            Kind::Line { a: pt(4., 10.), b: pt(36., 10.) },
            Kind::Text { at: pt(4., 14.), text: "Hi".into(), background: Some(0x102030) },
        ];
        let out = r.compose(&white(80, 60), 80, 60, &job(80, 60, kinds)).unwrap().unwrap();
        assert_eq!((out.width, out.height, out.pixels.len()), (80, 60, 80 * 60 * 4));
        assert_eq!(out.pixels[(10 * 80 + 20) * 4..][..4], [230, 40, 50, 255]);
        assert_eq!(out.pixels[(20 * 80 + 1) * 4..][..4], [0x10, 0x20, 0x30, 255], "text background");
        assert!(r.preview(&white(80, 60), 80, 60, &job(80, 60, vec![])).unwrap().is_some());
    }

    /// The hashes are of images the original renderer drew with the whole bundled font.
    #[test]
    fn text_matches_the_original() {
        let pixels: Vec<u8> = (0..48u32)
            .flat_map(|y| (0..64u32).flat_map(move |x| [(x * 5) as u8, (y * 7) as u8, (x ^ y) as u8, 255]))
            .collect();
        for (background, size, expected) in [(Some(0x102030), 3.4, 0xc45e357c2393a32e_u64), (None, 2.7, 0x7b0d86b0313120a9)] {
            let text = Kind::Text { at: pt(6.3, 5.8), text: "Hi To\nW\u{e9} 12".into(), background };
            let mut job = job(64, 48, vec![text]);
            job.document.shapes[0].size = size;
            let out = renderer().compose(&pixels, 64, 48, &job).unwrap().unwrap();
            let hash = out.pixels.iter().fold(0xcbf29ce484222325_u64, |h, v| (h ^ u64::from(*v)).wrapping_mul(0x100000001b3));
            assert_eq!(hash, expected, "{hash:#x} at size {size}");
        }
    }

    #[test]
    fn frames_add_padding() {
        let mut job = job(40, 30, vec![]);
        job.framed = true;
        job.layout.padding = 10.;
        job.document.frame = Frame {
            enabled: true, background: Background::Preset { index: 2 }, padding: 10., radius: 8., shadow: true,
        };
        let out = renderer().compose(&white(40, 30), 40, 30, &job).unwrap().unwrap();
        assert_eq!((out.width, out.height), (60, 50));
        assert_eq!(out.pixels[(25 * 60 + 30) * 4..][..4], [255; 4]);
        assert_ne!(out.pixels[..4], [255; 4]);
        assert!(preview_backdrop(60, 50, &job.document.frame).unwrap().is_some());
        assert_eq!(presets().unwrap().len(), 10);
    }

    #[test]
    fn layers_draw_once_added() {
        let mut r = renderer();
        let job = job(8, 8, vec![Kind::Image { rect: Rect { x: 2., y: 2., w: 4., h: 4. }, layer: 7 }]);
        let source = white(8, 8);
        assert_eq!(r.compose(&source, 8, 8, &job).unwrap().unwrap().pixels, source, "an unknown layer draws nothing");
        assert!(!r.add_layer(7, 4, 4, &[0; 12]).unwrap(), "wrong size");
        assert!(r.add_layer(7, 2, 2, &[9, 8, 7, 255].repeat(4)).unwrap());
        assert!(!r.add_layer(7, 2, 2, &[0; 16]).unwrap(), "ids are for good");
        let out = r.compose(&source, 8, 8, &job).unwrap().unwrap();
        assert_eq!(out.pixels[(3 * 8 + 3) * 4..][..4], [9, 8, 7, 255]);
        assert!(r.has_layer(7).unwrap() && r.keep_layers(&[]).unwrap() && !r.has_layer(7).unwrap());
    }

    #[test]
    fn text_measures_and_finds_carets() {
        let r = renderer();
        let size = r.text_size("Hello\nyou", 20.).unwrap().unwrap();
        assert_eq!(size.h, 50.);
        let caret = r.text_offset("Hello\nyou", 8, 20.).unwrap().unwrap();
        assert!(caret.x > 0. && caret.y == 25.);
        assert_eq!(r.text_index_at("Hello\nyou", caret, 20.).unwrap(), Some(8));
        assert_eq!(r.text_range_rects("Hello\nyou", 1..9, 20.).unwrap().unwrap().len(), 2);
    }

    #[test]
    fn host_lines_stand_in_for_missing_glyphs() {
        let mut r = renderer();
        let text = "\u{5b57}";
        let missing = r.missing_lines(text, 20.).unwrap().unwrap();
        assert_eq!((missing.len(), missing[0].line.as_str(), missing[0].size), (1, text, 20.));
        let glyph = HostGlyph { index: 0, x: 0., y: 0., left: 1, top: -4, width: 3, height: 4, color: false, rtl: false, pixels: vec![255; 12] };
        let line = HostLine { line: text.into(), size: 20., width: 17., glyphs: vec![glyph] };
        assert!(r.provide_line(&line).unwrap());
        assert!(r.missing_lines(text, 20.).unwrap().unwrap().is_empty());
        assert_eq!(r.text_size(text, 20.).unwrap().unwrap().w, 17.);
        let mut job = job(40, 40, vec![Kind::Text { at: pt(5., 5.), text: text.into(), background: None }]);
        job.document.shapes[0].size = 4.;
        assert!(r.missing_text(&job, false).unwrap().unwrap().is_empty());
        let out = r.compose(&white(40, 40), 40, 40, &job).unwrap().unwrap();
        let red = out.pixels.as_chunks::<4>().0.iter().filter(|p| **p == [230, 40, 50, 255]).count();
        assert_eq!(red, 12);
    }

    #[test]
    fn files_round_trip() {
        let pixels: Vec<u8> = (0..6 * 4 * 4).map(|i| (i * 11) as u8).collect();
        for format in [Format::Png, Format::Webp] {
            let file = encode(6, 4, &pixels, format, 90).unwrap().unwrap();
            assert_eq!(decode(&file).unwrap(), Some(Image { width: 6, height: 4, pixels: pixels.clone() }), "{format:?}");
        }
        let jpeg = encode(6, 4, &[0; 96], Format::Jpeg, 90).unwrap().unwrap();
        assert!(decode(&jpeg).unwrap().unwrap().pixels.iter().all(|v| *v > 250), "clear pixels flatten onto white");
        assert_eq!(decode(b"not an image").unwrap(), None);
        assert_eq!(decode_dib(b"not a bitmap").unwrap(), None);
        let small = resized(&Image { width: 6, height: 4, pixels: pixels.clone() }, 3, 2).unwrap().unwrap();
        assert_eq!((small.width, small.height, small.pixels.len()), (3, 2, 24));
        assert_eq!(encode(6, 5, &pixels, Format::Png, 90).unwrap(), None);
    }

    #[test]
    fn bad_input_is_refused() {
        assert!(Renderer::new(b"no font").unwrap().is_none());
        let mut r = renderer();
        assert_eq!(r.compose(&white(4, 4), 5, 4, &job(5, 4, vec![])).unwrap(), None);
        let mut huge = job(4, 4, vec![]);
        huge.layout.visible.w = 1e9;
        assert_eq!(r.compose(&white(4, 4), 4, 4, &huge).unwrap(), None);
        let far = Kind::Rectangle { rect: Rect { x: -3e38, y: 1e30, w: 3e38, h: 3e38 }, fill: Some(0) };
        assert!(r.compose(&white(4, 4), 4, 4, &job(4, 4, vec![far])).unwrap().is_some());
    }

    #[test]
    fn unoriented_undoes_the_documents_turn() {
        let pixels: Vec<u8> = (0..2 * 3 * 4).map(|i| if i % 4 == 3 { 255 } else { i as u8 }).collect();
        for turns in 0..4 {
            for flip in [false, true] {
                let source = unoriented(2, 3, &pixels, turns, flip).unwrap().unwrap();
                let mut job = job(source.width, source.height, vec![]);
                (job.document.turns, job.document.flip) = (turns, flip);
                job.layout.visible = Rect { x: 0., y: 0., w: 2., h: 3. };
                let out = renderer().compose(&source.pixels, source.width, source.height, &job).unwrap().unwrap();
                assert_eq!(out.pixels, pixels, "{turns} {flip}");
            }
        }
    }
}
