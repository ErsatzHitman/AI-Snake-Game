//! Pictures and jobs for the render tests.
#![allow(dead_code)]

pub mod damage;
pub mod forms;
pub mod jpeg;

use enquadre_core::{
    model::{Background, Document, Frame, Kind, Layout, Pt, Rect, RedactStyle, Rgb, Shape, pt},
    render::{Image, Job, Renderer},
};
use tear_pbt::prelude::*;

pub const FONT: &[u8] = include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf");

pub fn renderer() -> Renderer {
    Renderer::new(FONT).unwrap().unwrap()
}

/// How a picture's colors are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Arbitrary)]
pub enum Style {
    Flat,
    Ramp,
    Checks,
    Noise,
}

#[derive(Clone, Copy, Debug, PartialEq, Arbitrary)]
pub enum Alpha {
    Opaque,
    Clear,
    Cutout,
    Any,
}

/// A picture by its recipe, so that a counterexample is short to read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub style: Style,
    pub alpha: Alpha,
    pub seed: u32,
}

impl Picture {
    pub fn sized(self, w: u32, h: u32) -> Self {
        Self { w, h, ..self }
    }

    pub fn opaque(self) -> Self {
        Self { alpha: Alpha::Opaque, ..self }
    }

    pub fn at(self, x: u32, y: u32) -> [u8; 4] {
        let flat = mix(self.seed);
        let own = mix(self.seed ^ mix(x.wrapping_mul(0x9e37) ^ y.wrapping_mul(0x85eb_ca6b)));
        let color = match self.style {
            Style::Flat => flat,
            Style::Ramp => u32::from_le_bytes([(x * 7) as u8, (y * 5) as u8, (x + y) as u8, 0]) ^ (flat & 0x0007_0707),
            Style::Checks => if (x / 3 + y / 3).is_multiple_of(2) { flat } else { !flat },
            Style::Noise => own,
        };
        let [r, g, b, _] = color.to_le_bytes();
        let a = match self.alpha {
            Alpha::Opaque => 255,
            Alpha::Clear => 0,
            Alpha::Cutout => if own & 0x100 == 0 { 0 } else { 255 },
            Alpha::Any => (own >> 24) as u8,
        };
        [r, g, b, a]
    }

    pub fn pixels(self) -> Vec<u8> {
        (0..self.h).flat_map(|y| (0..self.w).flat_map(move |x| self.at(x, y))).collect()
    }

    pub fn image(self) -> Image {
        Image { width: self.w, height: self.h, pixels: self.pixels() }
    }
}

fn mix(v: u32) -> u32 {
    let v = (v ^ (v >> 16)).wrapping_mul(0x45d9_f3b5);
    let v = (v ^ (v >> 15)).wrapping_mul(0x2c1b_3c6d);
    v ^ (v >> 14)
}

/// Pictures of at most `side` pixels a side.
pub fn picture(side: u32) -> Gen<Picture> {
    gens::tuple((gens::u32_range(1..=side), gens::u32_range(1..=side), Style::arbitrary(), Alpha::arbitrary(), u32::arbitrary()))
        .map(|(w, h, style, alpha, seed)| Picture { w, h, style, alpha, seed })
}

pub fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
    let at = (y as usize * image.width as usize + x as usize) * 4;
    image.pixels[at..at + 4].try_into().unwrap()
}

/// A picture made pixel by pixel.
pub fn painted(width: u32, height: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Image {
    let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect();
    Image { width, height, pixels }
}

/// The picture flipped sideways and then turned clockwise.
pub fn turned(image: &Image, turns: u8, flip: bool) -> Image {
    let mut out = image.clone();
    if flip {
        out = painted(image.width, image.height, |x, y| pixel(image, image.width - 1 - x, y));
    }
    for _ in 0..turns % 4 {
        out = painted(out.height, out.width, |x, y| pixel(&out, y, out.height - 1 - x));
    }
    out
}

/// The part of `image` from `(x, y)`, clear where that lies outside.
pub fn cropped(image: &Image, x: i64, y: i64, width: u32, height: u32) -> Image {
    painted(width, height, |px, py| {
        let (sx, sy) = (x + i64::from(px), y + i64::from(py));
        let inside = sx >= 0 && sy >= 0 && sx < i64::from(image.width) && sy < i64::from(image.height);
        if inside { pixel(image, sx as u32, sy as u32) } else { [0; 4] }
    })
}

/// The first pixel where a channel differs by more than `by`.
pub fn first_difference(a: &Image, b: &Image, by: u8) -> Option<String> {
    if (a.width, a.height) != (b.width, b.height) {
        return Some(format!("{}x{} against {}x{}", a.width, a.height, b.width, b.height));
    }
    let at = a.pixels.iter().zip(&b.pixels).position(|(a, b)| a.abs_diff(*b) > by)?;
    let (x, y) = ((at / 4) as u32 % a.width, (at / 4) as u32 / a.width);
    Some(format!("({x}, {y}): {:?} against {:?}", pixel(a, x, y), pixel(b, x, y)))
}

/// Every channel within `by`.
#[track_caller]
pub fn same(a: &Image, b: &Image, by: u8, what: &str) {
    if let Some(where_) = first_difference(a, b, by) {
        prop_assert!(false, "{what} differs at {where_}");
    }
}

/// Every channel within `by` of what shows: the fainter a pixel, the less its color matters.
#[track_caller]
pub fn looks_like(a: &Image, b: &Image, by: u8, what: &str) {
    prop_assert_eq!((a.width, a.height), (b.width, b.height));
    let shown = |p: &[u8; 4], i: usize| u32::from(p[i]) * u32::from(p[3]);
    for (at, (p, q)) in a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0).enumerate() {
        let near = p[3].abs_diff(q[3]) <= by && (0..3).all(|i| shown(p, i).abs_diff(shown(q, i)) <= (u32::from(by) + 1) * 255);
        let near = near && (p[3] < 255 || q[3] < 255 || (0..3).all(|i| p[i].abs_diff(q[i]) <= by));
        prop_assert!(near, "{what} differs at ({}, {}): {p:?} against {q:?}", at as u32 % a.width, at as u32 / a.width);
    }
}

pub fn is_whole(image: &Image) -> bool {
    image.width > 0 && image.height > 0 && image.pixels.len() == image.width as usize * image.height as usize * 4
}

/// An eighth-of-a-pixel grid, where moving by whole pixels rounds nothing.
pub fn grid(low: i32, high: i32) -> Gen<f32> {
    gens::i32_range(low * 8..=high * 8).map(|v| v as f32 / 8.)
}

/// Any finite number, often an extreme one. JSON has nothing else.
pub fn wild() -> Gen<f32> {
    let edges = [
        0., -0., 0.5, -0.5, 1., -1., 2.5, 255.5, 1e-45, 1e-7, 16_777_216., -16_777_217., 65_536., 65_537., 1e6, 2_147_483_648.,
        -2_147_483_648., 4_294_967_296., 9.3e18, -9.3e18, 1e19, 1e30, 1e38, f32::MAX, f32::MIN,
    ];
    gens::frequency([
        (3, gens::constant_from(edges)),
        (4, grid(-40, 80)),
        (2, gens::f32().allow_nan(false).allow_infinity(false)),
    ])
}

pub fn point(v: Gen<f32>) -> Gen<Pt> {
    gens::tuple((v.clone(), v)).map(|(x, y)| pt(x, y))
}

pub fn rect(origin: Gen<f32>, side: Gen<f32>) -> Gen<Rect> {
    gens::tuple((origin.clone(), origin, side.clone(), side)).map(|(x, y, w, h)| Rect { x, y, w, h })
}

pub fn color() -> Gen<Rgb> {
    gens::tuple((u8::arbitrary(), u8::arbitrary(), u8::arbitrary())).map(|(r, g, b)| Rgb { r, g, b })
}

pub fn redact_style() -> Gen<RedactStyle> {
    gens::constant_from([RedactStyle::Pixelate, RedactStyle::Blur, RedactStyle::Black])
}

/// Text that Inter has glyphs for, that it lacks, and that has no width of its own.
pub fn text() -> Gen<String> {
    gens::frequency([
        (4, gens::string_of(gens::constant_from("AVTo.y1 fi\n".chars().collect::<Vec<_>>()), 0..=10)),
        (2, gens::string().max_len(8)),
        (2, gens::constant_from(["", "\n", "\n\n", "a\r\nb", "\u{5b57}\u{5e55}", "e\u{301}\u{301}", "\u{1f600}", "\u{1f468}\u{200d}\u{1f469}", "\u{5e9}\u{5dc}\u{5d5}\u{5dd}", "\u{0}\u{7f}\u{202e}x", "\t|", "\u{fb01}\u{ffff}"].map(String::from))),
    ])
}

fn fill() -> Gen<Option<u32>> {
    gens::option(u32::arbitrary())
}

fn kind(p: Gen<Pt>, r: Gen<Rect>, strength: Gen<f32>) -> Gen<Kind> {
    let ends = || gens::tuple((p.clone(), p.clone()));
    gens::one_of([
        gens::vec(p.clone(), 0..=5).map(|points| Kind::Pen { points }).label("pen"),
        ends().map(|(a, b)| Kind::Arrow { a, b }).label("arrow"),
        ends().map(|(a, b)| Kind::Line { a, b }).label("line"),
        gens::tuple((r.clone(), fill())).map(|(rect, fill)| Kind::Rectangle { rect, fill }).label("rectangle"),
        gens::tuple((r.clone(), fill())).map(|(rect, fill)| Kind::Circle { rect, fill }).label("circle"),
        r.clone().map(|rect| Kind::Highlight { rect }).label("highlight"),
        gens::tuple((p.clone(), text(), fill())).map(|(at, text, background)| Kind::Text { at, text, background }).label("text"),
        gens::tuple((r.clone(), redact_style(), strength, bool::arbitrary()))
            .map(|(rect, style, strength, outside)| Kind::Redact { rect, style, strength, outside }).label("redact"),
        r.clone().map(|rect| Kind::Spotlight { rect }).label("spotlight"),
        gens::tuple((p, u32::arbitrary())).map(|(at, number)| Kind::Step { at, number }).label("step"),
        gens::tuple((r, gens::u64_range(0..=3))).map(|(rect, layer)| Kind::Image { rect, layer }).label("image"),
    ])
}

fn shape_of(kind: Gen<Kind>, size: Gen<f32>) -> Gen<Shape> {
    gens::tuple((kind, bool::arbitrary(), color(), size))
        .map(|(kind, crop_with_source, color, size)| Shape { kind, crop_with_source, color, size })
}

/// A shape on or near a picture of `side` pixels, on the eighths grid.
pub fn shape(side: i32) -> Gen<Shape> {
    let size = gens::frequency([(1, gens::constant(0.)), (6, grid(0, 9))]);
    let rect = rect(grid(-6, side), grid(0, side + 6));
    shape_of(kind(point(grid(-6, side + 6)), rect, gens::f32_range(0. ..=1.)), size).map(|mut shape| {
        // The editor only makes square ones. The hostile shapes below don't care.
        if let Kind::Circle { rect, .. } = &mut shape.kind {
            rect.h = rect.w;
        }
        shape
    })
}

pub fn wild_shape() -> Gen<Shape> {
    shape_of(kind(point(wild()), rect(wild(), wild()), wild()), wild())
}

pub fn background() -> Gen<Background> {
    gens::one_of([
        gens::constant(Background::None),
        gens::frequency([(4, gens::u64_range(0..=10)), (1, u64::arbitrary())]).map(|index| Background::Preset { index }),
        color().map(|color| Background::Solid { color }),
        gens::tuple((u32::arbitrary(), u32::arbitrary(), u16::arbitrary()))
            .map(|(from, to, angle)| Background::Gradient { from, to, angle }),
    ])
}

pub fn frame(padding: Gen<f32>, radius: Gen<f32>) -> Gen<Frame> {
    gens::tuple((bool::arbitrary(), background(), padding, radius, bool::arbitrary()))
        .map(|(enabled, background, padding, radius, shadow)| Frame { enabled, background, padding, radius, shadow })
}

/// A job that shows the whole `w` x `h` capture, turned as given.
pub fn job(w: u32, h: u32, turns: u8, flip: bool, shapes: Vec<Shape>) -> Job {
    let mut document = Document::new(w, h).unwrap();
    (document.turns, document.flip, document.shapes) = (turns, flip, shapes);
    let (w, h) = if turns % 2 == 1 { (h, w) } else { (w, h) };
    let visible = Rect { x: 0., y: 0., w: w as f32, h: h as f32 };
    Job { document, layout: Layout { visible, source_clip: None, padding: 0. }, framed: false }
}

/// `job` with a frame of whole-pixel padding.
pub fn framed(mut job: Job, frame: Frame) -> Job {
    job.layout.padding = frame.padding;
    job.document.frame = frame;
    job.framed = true;
    job
}

/// Pictures for the image shapes' layers 0 to 2. Layer 3 is never there.
pub fn add_layers(r: &mut Renderer, layers: [Picture; 3]) {
    for (id, layer) in layers.into_iter().enumerate() {
        assert!(r.add_layer(id as u64, layer.w, layer.h, &layer.pixels()).unwrap());
    }
}

pub fn layers() -> Gen<[Picture; 3]> {
    gens::tuple((picture(12), picture(12), picture(12))).map(|(a, b, c)| [a, b, c])
}

/// What follows the name and data of a PNG chunk.
pub fn checksum(bytes: &[u8]) -> [u8; 4] {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    (!crc).to_be_bytes()
}
