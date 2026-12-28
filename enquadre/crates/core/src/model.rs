//! The shared document types, as the core serializes them. See `core/pkg/model` for what they mean;
//! the comments here cover only what a reader of the Rust side needs.
//!
//! The functions at the end call the core's geometry for tests and Tear. The app edits documents
//! through [`crate::edit`].

use crate::raw::{Sink, Trap, call, collected};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::ffi::c_void;

/// A point in image pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Pt {
    Pt { x, y }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

/// Axis-aligned rectangle with non-negative size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Whole pixels: `x1` and `y1` are one past the last column and row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RedactStyle {
    Pixelate,
    Blur,
    Black,
}

/// Fills and text backgrounds are `0xRRGGBB`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Pen { points: Vec<Pt> },
    Arrow { a: Pt, b: Pt },
    Line { a: Pt, b: Pt },
    Rectangle { rect: Rect, fill: Option<u32> },
    Circle { rect: Rect, fill: Option<u32> },
    Highlight { rect: Rect },
    /// Text with its top-left corner at the point.
    Text { at: Pt, text: String, background: Option<u32> },
    /// Strength is 0 to 1. `outside` redacts everything but the box.
    Redact { rect: Rect, style: RedactStyle, strength: f32, outside: bool },
    Spotlight { rect: Rect },
    /// A numbered disc centered on the point.
    Step { at: Pt, number: u32 },
    /// The editor keeps the pixels of `layer` in the core.
    Image { rect: Rect, layer: u64 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shape {
    pub kind: Kind,
    /// A manual crop clips existing text and pictures until they are repositioned.
    pub crop_with_source: bool,
    pub color: Rgb,
    /// Stroke width in pixels; a fifth of the font size for text.
    pub size: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Background {
    /// Transparent.
    None,
    Preset { index: u64 },
    Solid { color: Rgb },
    /// Two `0xRRGGBB` stops and a clockwise angle in degrees from the top.
    Gradient { from: u32, to: u32, angle: u16 },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub enabled: bool,
    pub background: Background,
    /// Output pixels around the image.
    pub padding: f32,
    /// Corner radius of the image, in output pixels.
    pub radius: f32,
    pub shadow: bool,
}

/// How a source of `width` x `height` shows: flipped horizontally, then turned clockwise.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Orient {
    pub turns: u8,
    pub flip: bool,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Document {
    /// Paint order: later shapes draw on top.
    pub shapes: Vec<Shape>,
    /// Clockwise quarter turns, 0..4.
    pub turns: u8,
    pub flip: bool,
    /// Crop in oriented space, whole pixels. `None` keeps the whole image.
    pub crop: Option<Rect>,
    pub source_clip: Option<Rect>,
    pub frame: Frame,
}

/// Where the output image sits: the visible oriented rect and the frame padding around it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Layout {
    pub visible: Rect,
    pub source_clip: Option<Rect>,
    pub padding: f32,
}

/// What the core says about one shape: see [`facts`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShapeFacts {
    /// Bounds including the stroke.
    pub bounds: Rect,
    /// The box the shape resizes by, if it has one.
    pub rect: Option<Rect>,
    pub handles: Vec<Pt>,
    /// Big enough to keep once drawn.
    pub visible: bool,
}

/// One handle drag: handle `index` moves from its drag-start corner `from` to `to` while `fixed`
/// stays. The bitmap size is an image layer's; other shapes ignore it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HandleDrag {
    pub shape: Shape,
    pub index: u64,
    pub fixed: Pt,
    pub from: Pt,
    pub to: Pt,
    pub orient: Orient,
    pub bitmap_width: u32,
    pub bitmap_height: u32,
}

unsafe extern "C" {
    fn enq_model_document_new(width: u32, height: u32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_model_document_echo(json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
    fn enq_model_document_turn(json: *const u8, len: usize, flip: bool, width: u32, height: u32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_model_orient(json: *const u8, len: usize, x: f32, y: f32, inverse: bool, sink: Sink, context: *mut c_void) -> bool;
    fn enq_model_shape_facts(json: *const u8, len: usize, text_w: f32, text_h: f32, sink: Sink, context: *mut c_void) -> bool;
    fn enq_model_shape_hit(json: *const u8, len: usize, x: f32, y: f32, tolerance: f32, text_w: f32, text_h: f32) -> i32;
    fn enq_model_shape_drag(json: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;
}

/// A core call that takes JSON and emits JSON. `None` when the core refuses the input or its answer
/// is not finite: JSON has no NaN or infinity.
fn ask<T: DeserializeOwned>(input: &impl Serialize, f: impl FnOnce(*const u8, usize, Sink, *mut c_void) -> bool) -> Result<Option<T>, Trap> {
    let json = serde_json::to_vec(input).expect("the model is JSON");
    let (ok, out) = collected(|sink, context| f(json.as_ptr(), json.len(), sink, context))?;
    Ok(if ok { serde_json::from_slice(&out).ok() } else { None })
}

impl Document {
    /// The unedited document of a `width` x `height` capture.
    pub fn new(width: u32, height: u32) -> Result<Self, Trap> {
        let (_, out) = collected(|sink, context| unsafe { enq_model_document_new(width, height, sink, context) })?;
        Ok(serde_json::from_slice(&out).expect("the core emits valid JSON"))
    }

    /// The document after a trip through the core's types and back.
    pub fn echo(&self) -> Result<Option<Self>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_document_echo(json, len, sink, context) })
    }

    /// The document of a `width` x `height` capture after a quarter turn clockwise.
    pub fn rotated(&self, width: u32, height: u32) -> Result<Option<Self>, Trap> {
        self.turned(false, width, height)
    }

    /// The document of a `width` x `height` capture after a horizontal flip.
    pub fn flipped(&self, width: u32, height: u32) -> Result<Option<Self>, Trap> {
        self.turned(true, width, height)
    }

    fn turned(&self, flip: bool, width: u32, height: u32) -> Result<Option<Self>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_document_turn(json, len, flip, width, height, sink, context) })
    }
}

impl Orient {
    /// Source to oriented space.
    pub fn fwd(&self, p: Pt) -> Result<Option<Pt>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_orient(json, len, p.x, p.y, false, sink, context) })
    }

    /// Oriented to source space.
    pub fn inv(&self, p: Pt) -> Result<Option<Pt>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_orient(json, len, p.x, p.y, true, sink, context) })
    }
}

impl Shape {
    /// `text` is the measured size of a text shape's line box; other shapes ignore it.
    pub fn facts(&self, text: Size) -> Result<Option<ShapeFacts>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_shape_facts(json, len, text.w, text.h, sink, context) })
    }

    /// Whether `p` touches the shape, within `tolerance` pixels. `text` is as in [`Shape::facts`].
    pub fn hit(&self, p: Pt, tolerance: f32, text: Size) -> Result<Option<bool>, Trap> {
        let json = serde_json::to_vec(self).expect("the model is JSON");
        let hit = call(|| unsafe { enq_model_shape_hit(json.as_ptr(), json.len(), p.x, p.y, tolerance, text.w, text.h) })?;
        Ok(if hit < 0 { None } else { Some(hit == 1) })
    }
}

impl HandleDrag {
    /// The shape after the drag.
    pub fn apply(&self) -> Result<Option<Shape>, Trap> {
        ask(self, |json, len, sink, context| unsafe { enq_model_shape_drag(json, len, sink, context) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: Rect = Rect { x: 10., y: 20.5, w: 40., h: 30. };

    fn shape(kind: Kind) -> Shape {
        Shape { kind, crop_with_source: true, color: Rgb { r: 255, g: 1, b: 0 }, size: 4.5 }
    }

    /// Every variant of every type.
    fn full() -> Document {
        let (a, b) = (pt(1., -2.25), pt(1e-7, 3.4e38));
        let mut document = Document::new(1080, 1920).unwrap();
        document.shapes = vec![
            shape(Kind::Pen { points: vec![a, b, pt(0.1, 16777216.)] }),
            shape(Kind::Pen { points: vec![] }),
            shape(Kind::Arrow { a, b }),
            shape(Kind::Line { a, b }),
            shape(Kind::Rectangle { rect: BOX, fill: None }),
            shape(Kind::Circle { rect: BOX, fill: Some(0xffffff) }),
            shape(Kind::Highlight { rect: BOX }),
            shape(Kind::Text { at: a, text: "\"Hi\"\\\n\u{0}\u{7f}\u{3000}é\u{1f600}".into(), background: Some(0) }),
            shape(Kind::Redact { rect: BOX, style: RedactStyle::Pixelate, strength: 0.35, outside: true }),
            shape(Kind::Redact { rect: BOX, style: RedactStyle::Blur, strength: 1., outside: false }),
            shape(Kind::Redact { rect: BOX, style: RedactStyle::Black, strength: 0., outside: false }),
            shape(Kind::Spotlight { rect: BOX }),
            shape(Kind::Step { at: b, number: u32::MAX }),
            shape(Kind::Image { rect: BOX, layer: u64::MAX }),
        ];
        document.turns = 3;
        document.flip = true;
        document.crop = Some(BOX);
        document.source_clip = Some(Rect { x: -1.5, ..BOX });
        document
    }

    #[test]
    fn model_documents_round_trip_through_the_core() {
        let mut document = full();
        for background in [
            Background::None,
            Background::Preset { index: u64::MAX },
            Background::Solid { color: Rgb { r: 1, g: 2, b: 3 } },
            Background::Gradient { from: 0xff0000, to: 0xff, angle: 359 },
        ] {
            document.frame.background = background;
            assert_eq!(document.echo().unwrap(), Some(document.clone()));
        }
    }

    #[test]
    fn model_new_documents_have_the_default_frame() {
        let document = Document::new(1080, 1920).unwrap();
        assert!(document.shapes.is_empty() && document.crop.is_none());
        let frame = Frame { enabled: false, background: Background::Preset { index: 0 }, padding: 115., radius: 29., shadow: true };
        assert_eq!(document.frame, frame);
    }

    #[test]
    fn model_bad_input_is_refused_without_a_trap() {
        let mut document = full();
        document.frame.padding = f32::NAN;
        assert_eq!(document.echo().unwrap(), None);
        let bad: [&[u8]; 6] = [b"", b"{", b"null", b"\xff\xfe", b"{\"shapes\":[{\"kind\":\"Pen\"}]}", &[b'['; 100_000]];
        for json in bad {
            let echo = collected(|sink, context| unsafe { enq_model_document_echo(json.as_ptr(), json.len(), sink, context) });
            assert_eq!(echo.unwrap(), (false, vec![]));
            assert_eq!(call(|| unsafe { enq_model_shape_hit(json.as_ptr(), json.len(), 0., 0., 0., 0., 0.) }).unwrap(), -1);
        }
    }

    #[test]
    fn model_extreme_shapes_never_trap() {
        let extremes = [0., -1., f32::MIN_POSITIVE, f32::MAX, f32::MIN];
        let size = Size { w: f32::INFINITY, h: f32::NAN };
        for mut shape in full().shapes {
            for value in extremes {
                shape.size = value;
                shape.facts(size).unwrap();
                for p in [pt(value, value), pt(f32::NAN, f32::NEG_INFINITY)] {
                    assert!(shape.hit(p, value, size).unwrap().is_some());
                }
                let orient = Orient { turns: u8::MAX, flip: true, width: value, height: value };
                orient.fwd(pt(value, value)).unwrap();
                orient.inv(pt(value, value)).unwrap();
                let drag = HandleDrag {
                    shape: shape.clone(), index: u64::MAX, fixed: pt(0., 0.), from: pt(value, 1.), to: pt(1., value),
                    orient, bitmap_width: 0, bitmap_height: u32::MAX,
                };
                drag.apply().unwrap();
            }
        }
    }

    #[test]
    fn model_four_turns_and_two_flips_change_nothing() {
        let mut document = full();
        document.crop = Some(Rect { x: 2., y: 3., w: 10., h: 5. });
        document.source_clip = None;
        let mut turned = document.clone();
        for _ in 0..4 {
            turned = turned.rotated(40, 30).unwrap().unwrap();
        }
        assert_eq!(turned, document);
        turned = turned.flipped(40, 30).unwrap().unwrap();
        assert_ne!(turned, document);
        assert_eq!(turned.flipped(40, 30).unwrap().unwrap(), document);
    }

    #[test]
    fn model_geometry_answers_through_the_bindings() {
        let orient = Orient { turns: 1, flip: false, width: 40., height: 30. };
        assert_eq!(orient.fwd(pt(0., 0.)).unwrap(), Some(pt(30., 0.)));
        assert_eq!(orient.inv(pt(30., 0.)).unwrap(), Some(pt(0., 0.)));

        let rect = Rect { x: 0., y: 0., w: 40., h: 20. };
        let image = Shape { size: 0., ..shape(Kind::Image { rect, layer: 1 }) };
        let facts = image.facts(Size::default()).unwrap().unwrap();
        assert_eq!((facts.bounds, facts.rect, facts.visible), (rect, Some(rect), true));
        assert_eq!(facts.handles, [pt(0., 0.), pt(40., 0.), pt(40., 20.), pt(0., 20.)]);
        assert_eq!(image.hit(pt(41., 5.), 1., Size::default()).unwrap(), Some(true));
        assert_eq!(image.hit(pt(41.5, 5.), 1., Size::default()).unwrap(), Some(false));

        let orient = Orient { turns: 0, flip: false, width: 1000., height: 1000. };
        let drag = HandleDrag { shape: image, index: 2, fixed: pt(0., 0.), from: pt(40., 20.), to: pt(100., 30.), orient, bitmap_width: 4, bitmap_height: 2 };
        assert_eq!(drag.apply().unwrap().unwrap().kind, Kind::Image { rect: Rect { x: 0., y: 0., w: 100., h: 50. }, layer: 1 });
    }
}
