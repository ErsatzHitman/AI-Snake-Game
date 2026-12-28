//! An editor with the real renderer behind it, and generators the edit tests share.
#![allow(dead_code)]

pub mod window;

use enquadre_core::{
    edit::{Action, Command, Editor, Held, Host, Scene, Settings, Tool, TrayItem, View, pixel},
    model::{Background, Document, Frame, Kind, Pt, Rect, RedactStyle, Rgb, Shape, Size, pt},
    render::{Image, Renderer},
};
use std::time::Duration;
use tear_pbt::prelude::*;

const FONT: &[u8] = include_bytes!("../../../../assets/fonts/Inter-SemiBold.ttf");

pub struct Desk {
    pub renderer: Renderer,
    pub screen: Option<Image>,
}

impl Host for Desk {
    fn text_size(&mut self, text: &str, font_size: f32) -> Size {
        self.renderer.text_size(text, font_size).unwrap().unwrap_or_default()
    }

    fn text_index_at(&mut self, text: &str, at: Pt, font_size: f32) -> usize {
        self.renderer.text_index_at(text, at, font_size).unwrap().unwrap_or(0)
    }

    fn pixel(&mut self, x: u32, y: u32) -> Option<u32> {
        let image = self.screen.as_ref()?;
        pixel(&image.pixels, image.width, image.height, x.into(), y.into()).unwrap()
    }
}

pub fn settings() -> Settings {
    Settings { ask_save: false, confirm_discard: true, quality: 90, ocr_engine: None, paddle: Some(false), exports: 0, star_answered: true }
}

/// A `width` x `height` picture where neighbours differ.
pub fn picture(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let dot = |x: u32, y: u32| [(x * 7 + seed) as u8, (y * 11) as u8, (x * y + seed * 3) as u8, 255];
    (0..height).flat_map(|y| (0..width).flat_map(move |x| dot(x, y))).collect()
}

pub struct Stage {
    pub editor: Editor,
    pub desk: Desk,
    pub source: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub now: Duration,
    pub view: View,
}

impl Stage {
    /// An editor whose window is big enough to show the image and its surroundings at 100%.
    pub fn new(width: u32, height: u32) -> Self {
        let mut editor = Editor::new(width, height, "", &settings(), Duration::ZERO).unwrap().unwrap();
        let mut desk = Desk { renderer: Renderer::new(FONT).unwrap().unwrap(), screen: None };
        let command = Command::Viewport { width: 4000., height: 4000., scale: 1. };
        let view = editor.update(Duration::ZERO, &command, &mut desk).unwrap().unwrap();
        Self { editor, desk, source: picture(width, height, 1), width, height, now: Duration::ZERO, view }
    }

    /// Like [`Stage::new`], for an image that is never composed.
    pub fn blank(width: u32, height: u32) -> Self {
        let mut stage = Self::new(1, 1);
        stage.editor = Editor::new(width, height, "", &settings(), Duration::ZERO).unwrap().unwrap();
        (stage.width, stage.height) = (width, height);
        stage.send(Command::Viewport { width: 4000., height: 4000., scale: 1. });
        stage
    }

    pub fn send(&mut self, command: Command) -> &View {
        self.view = self.editor.update(self.now, &command, &mut self.desk).unwrap().expect("a finite command");
        &self.view
    }

    pub fn act(&mut self, action: Action) -> &View {
        self.send(Command::Act { action })
    }

    pub fn key(&mut self, key: &str) -> &View {
        self.send(Command::Key { key: key.into(), ctrl: false, shift: false, alt: false, text: None })
    }

    /// The window position of a point of the shown image.
    pub fn on(&self, x: f32, y: f32) -> Pt {
        let r = self.view.image;
        pt(r.x + x * r.w / self.view.width as f32, r.y + y * r.h / self.view.height as f32)
    }

    pub fn drag(&mut self, from: Pt, to: Pt) -> &View {
        self.send(Command::Press { at: from, clicks: 1 });
        self.send(Command::Move { at: to, held: Held::Left, shift: false });
        self.send(Command::Release { at: to })
    }

    pub fn layer(&mut self, width: u32, height: u32, pixels: &[u8], dropped: Option<Pt>) -> &View {
        self.view = self.editor.add_layer(self.now, width, height, pixels, dropped, &mut self.desk).unwrap().expect("an image");
        &self.view
    }

    pub fn document(&self) -> Document {
        self.editor.output().unwrap().document
    }

    pub fn compose(&mut self, scene: Scene) -> Image {
        for shape in &scene.document.shapes {
            if let Kind::Image { layer, .. } = shape.kind {
                let stored = self.editor.layer(layer).unwrap().expect("a shown layer is kept");
                if !self.desk.renderer.has_layer(layer).unwrap() {
                    assert!(self.desk.renderer.add_layer(layer, stored.width, stored.height, &stored.pixels).unwrap());
                }
            }
        }
        self.desk.renderer.compose(&self.source, self.width, self.height, &scene.into()).unwrap().expect("a scene to compose")
    }

    /// What Copy and Save produce.
    pub fn output(&mut self) -> Image {
        self.compose(self.editor.output().unwrap())
    }

    pub fn shown(&mut self) -> Image {
        self.compose(self.editor.scene().unwrap())
    }
}

/// What the tools would draw with.
pub fn tools(stage: &mut Stage) -> Vec<Vec<TrayItem>> {
    let mut seen = vec![];
    for tool in [Tool::Pen, Tool::Highlight, Tool::Shapes, Tool::Text, Tool::Redact] {
        for on in [false, true] {
            stage.act(Action::Tool { tool });
            seen.push(stage.act(Action::EditFill { on }).tray.clone());
        }
    }
    seen
}

pub fn at(image: &Image, x: u32, y: u32) -> [u8; 4] {
    image.pixels[((y * image.width + x) * 4) as usize..][..4].try_into().unwrap()
}

/// Every finite value a window or a file could hold, mostly sane ones.
pub fn number() -> Gen<f32> {
    let odd = gens::constant_from([0., -0., 1., -1., 0.5, 1e-30, 1e7, -1e7, 1e20, f32::MAX, f32::MIN, f32::MIN_POSITIVE, 16_777_216.]);
    gens::frequency([(6, gens::i32_range(-200..=1500).map(|v| v as f32)), (3, gens::f32_range(-200.0..=1500.)), (2, odd)])
}

/// Numbers that JSON can't even hold, too.
pub fn wild() -> Gen<f32> {
    gens::frequency([(30, number()), (1, gens::constant_from([f32::NAN, f32::INFINITY, f32::NEG_INFINITY]))])
}

pub fn point(n: fn() -> Gen<f32>) -> Gen<Pt> {
    gens::tuple((n(), n())).map(|(x, y)| pt(x, y))
}

pub fn rect(n: fn() -> Gen<f32>) -> Gen<Rect> {
    gens::tuple((n(), n(), n(), n())).map(|(x, y, w, h)| Rect { x, y, w: w.abs(), h: h.abs() })
}

pub fn words() -> Gen<String> {
    let piece = gens::constant_from([
        "a", "B", " ", "\n", "é", "e\u{301}", "日本", "漢", "😀", "👨‍👩‍👧", "🇧🇷", "\u{200d}", "\u{202e}", "\t", "\0", "\r\n", "\"", "\\", "ل", "ก็",
    ]);
    let mixed = gens::vec(piece, 0..=8).map(|pieces| pieces.concat());
    let long = gens::usize_range(100..=3000).map(|n| "wide 広い ".repeat(n / 8));
    gens::frequency([(8, mixed), (3, gens::string().max_len(20)), (1, long)])
}

pub fn style() -> Gen<RedactStyle> {
    gens::constant_from([RedactStyle::Pixelate, RedactStyle::Blur, RedactStyle::Black])
}

fn fill() -> Gen<Option<u32>> {
    gens::option(gens::u32_range(0..=0xff_ffff))
}

pub fn kind(n: fn() -> Gen<f32>) -> Gen<Kind> {
    let ends = || gens::tuple((point(n), point(n)));
    gens::one_of([
        gens::vec(point(n), 0..=6).map(|points| Kind::Pen { points }),
        ends().map(|(a, b)| Kind::Arrow { a, b }),
        ends().map(|(a, b)| Kind::Line { a, b }),
        gens::tuple((rect(n), fill())).map(|(rect, fill)| Kind::Rectangle { rect, fill }),
        gens::tuple((rect(n), fill())).map(|(rect, fill)| Kind::Circle { rect, fill }),
        rect(n).map(|rect| Kind::Highlight { rect }),
        gens::tuple((point(n), words(), fill())).map(|(at, text, background)| Kind::Text { at, text, background }),
        gens::tuple((rect(n), style(), n(), gens::bool()))
            .map(|(rect, style, strength, outside)| Kind::Redact { rect, style, strength, outside }),
        rect(n).map(|rect| Kind::Spotlight { rect }),
        gens::tuple((point(n), gens::u32_range(0..=u32::MAX))).map(|(at, number)| Kind::Step { at, number }),
        gens::tuple((rect(n), gens::u64_range(0..=u64::MAX))).map(|(rect, layer)| Kind::Image { rect, layer }),
    ])
}

pub fn shape(n: fn() -> Gen<f32>) -> Gen<Shape> {
    gens::tuple((kind(n), gens::bool(), gens::u32_range(0..=0xff_ffff), n())).map(|(kind, crop_with_source, color, size)| Shape {
        kind,
        crop_with_source,
        color: Rgb { r: (color >> 16) as u8, g: (color >> 8) as u8, b: color as u8 },
        size,
    })
}

pub fn background() -> Gen<Background> {
    let stops = gens::tuple((gens::u32_range(0..=u32::MAX), gens::u32_range(0..=u32::MAX), gens::u16_range(0..=u16::MAX)));
    gens::one_of([
        gens::constant(Background::None),
        gens::frequency([(4, gens::u64_range(0..=12)), (1, gens::constant(u64::MAX))]).map(|index| Background::Preset { index }),
        gens::u32_range(0..=0xff_ffff).map(|c| Background::Solid { color: Rgb { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 } }),
        stops.map(|(from, to, angle)| Background::Gradient { from, to, angle }),
    ])
}

pub fn document(n: fn() -> Gen<f32>) -> Gen<Document> {
    let frame = gens::tuple((gens::bool(), background(), n(), n(), gens::bool()))
        .map(|(enabled, background, padding, radius, shadow)| Frame { enabled, background, padding, radius, shadow });
    gens::tuple((gens::vec(shape(n), 0..=5), gens::u8_range(0..=3), gens::bool(), gens::option(rect(n)), gens::option(rect(n)), frame))
        .map(|(shapes, turns, flip, crop, source_clip, frame)| Document { shapes, turns, flip, crop, source_clip, frame })
}

/// Calls to the C ABI with bytes that the bindings would never send.
pub mod abi {
    use std::ffi::{CStr, c_char, c_void};

    pub type Sink = unsafe extern "C" fn(*mut c_void, *const u8, usize);

    unsafe extern "C" {
        fn blood_last_trap_code() -> i32;
        fn blood_last_trap_msg() -> *const c_char;
    }

    unsafe extern "C" fn collect(context: *mut c_void, bytes: *const u8, len: usize) {
        if len > 0 {
            unsafe { (*context.cast::<Vec<u8>>()).extend_from_slice(std::slice::from_raw_parts(bytes, len)) };
        }
    }

    /// The answer and what the call emitted. Panics on a trap.
    pub fn call<T>(f: impl FnOnce(Sink, *mut c_void) -> T) -> (T, Vec<u8>) {
        let mut out = Vec::<u8>::new();
        let answer = f(collect, (&raw mut out).cast());
        if unsafe { blood_last_trap_code() } != 0 {
            let message = unsafe { blood_last_trap_msg() };
            let message = if message.is_null() { "".into() } else { unsafe { CStr::from_ptr(message) }.to_string_lossy() };
            panic!("trap: {message}");
        }
        (answer, out)
    }
}

/// `json` with a few bytes cut, copied or replaced, or none of it.
pub fn mangled(json: Gen<Vec<u8>>) -> Gen<Vec<u8>> {
    let token = gens::constant_from(["null", "-1", "1e999", "\"", "{", "[", "}", "]", ",", ":", "18446744073709551616", "\\ud800", "true", "{}", "[]"]);
    let change = gens::tuple((gens::usize_range(0..=4000), gens::usize_range(0..=12), token, gens::u8_range(0..=5)));
    let edited = gens::tuple((json, gens::vec(change, 0..=4))).map(|(mut json, changes)| {
        for (at, len, token, how) in changes {
            let start = at.min(json.len());
            let end = (start + len).min(json.len());
            match how {
                0 => json.truncate(start),
                1 => json.splice(start..end, []).for_each(drop),
                2 => json.splice(start..end, token.bytes()).for_each(drop),
                3 => json.splice(start..start, token.bytes()).for_each(drop),
                4 => json.splice(start..end, [0xff, 0xc3]).for_each(drop),
                _ => json.extend_from_within(start..end),
            }
        }
        json
    });
    gens::frequency([(9, edited), (1, gens::vec(gens::u8_range(0..=255), 0..=60))])
}
