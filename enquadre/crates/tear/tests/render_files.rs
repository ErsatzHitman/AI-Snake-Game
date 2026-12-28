//! Image files, clipboard bitmaps and resizing, checked with the `image` and `png` crates.

mod render_common;

use enquadre_core::render::{Format, Image, decode, decode_dib, encode, resized};
use image::{DynamicImage, ImageDecoder, ImageFormat, RgbaImage, codecs::bmp::BmpDecoder};
use render_common::*;
use std::io::Cursor;
use tear_pbt::prelude::*;

const FILES: [(&str, &[u8]); 11] = [
    ("lossy.webp", include_bytes!("pictures/lossy.webp")),
    ("lossy-alpha.webp", include_bytes!("pictures/lossy-alpha.webp")),
    ("lossless.webp", include_bytes!("pictures/lossless.webp")),
    ("progressive.jpg", include_bytes!("pictures/progressive.jpg")),
    ("half-chroma.jpg", include_bytes!("pictures/half-chroma.jpg")),
    ("gray.jpg", include_bytes!("pictures/gray.jpg")),
    ("cmyk.jpg", include_bytes!("pictures/cmyk.jpg")),
    ("interlaced.png", include_bytes!("pictures/interlaced.png")),
    ("rle8.bmp", include_bytes!("pictures/rle8.bmp")),
    ("palette.gif", include_bytes!("pictures/palette.gif")),
    ("animated.gif", include_bytes!("pictures/animated.gif")),
];

fn rgba(p: Picture) -> RgbaImage {
    RgbaImage::from_raw(p.w, p.h, p.pixels()).unwrap()
}

fn from_crate(image: DynamicImage) -> Image {
    let image = image.into_rgba8();
    Image { width: image.width(), height: image.height(), pixels: image.into_raw() }
}

fn crate_decode(file: &[u8]) -> Option<Image> {
    image::load_from_memory(file).ok().map(from_crate)
}

fn format() -> Gen<Format> {
    gens::constant_from(Format::ALL)
}

#[tear_pbt::test]
fn lossless_files_keep_every_pixel() {
    property(gens::tuple((picture(70), bool::arbitrary(), u8::arbitrary())), |cx, (p, webp, quality)| {
        cx.collect(format!("{:?}", p.alpha));
        let format = if webp { Format::Webp } else { Format::Png };
        let file = encode(p.w, p.h, &p.pixels(), format, quality).unwrap().unwrap();
        prop_assert_eq!(decode(&file).unwrap(), Some(p.image()), "the core's decoder");
        prop_assert_eq!(crate_decode(&file), Some(p.image()), "the image crate's decoder");
        let kind = if webp { ImageFormat::WebP } else { ImageFormat::Png };
        prop_assert_eq!(image::guess_format(&file).ok(), Some(kind));
    })
    .runs(150)
    .check();
}

/// What a pixel looks like on white paper.
fn on_white([r, g, b, a]: [u8; 4]) -> [f32; 4] {
    let a = f32::from(a) / 255.;
    [r, g, b, 255].map(|c| f32::from(c) * a + 255. * (1. - a))
}

#[tear_pbt::test]
fn jpegs_show_the_picture_on_white() {
    property(gens::tuple((picture(40), u8::arbitrary())), |cx, (p, quality)| {
        let p = Picture { style: if p.style == Style::Noise { Style::Flat } else { p.style }, ..p };
        cx.collect(format!("{:?} {:?}", p.style, p.alpha));
        let file = encode(p.w, p.h, &p.pixels(), Format::Jpeg, quality).unwrap().unwrap();
        let ours = decode(&file).unwrap().unwrap();
        let theirs = crate_decode(&file).unwrap();
        prop_assert_eq!((ours.width, ours.height), (p.w, p.h));
        same(&ours, &theirs, 3, "the image crate's decoding");
        if p.style == Style::Flat && matches!(p.alpha, Alpha::Opaque | Alpha::Clear) && quality >= 95 {
            let want = on_white(p.at(0, 0));
            for (got, want) in pixel(&ours, 0, 0).into_iter().zip(want) {
                prop_assert!((f32::from(got) - want).abs() <= 4., "{got} for {want}");
            }
        }
    })
    .runs(120)
    .check();
}

/// Flattening is exact: a flat translucent picture gives the file of its color on white.
#[tear_pbt::test]
fn jpegs_flatten_like_the_blend(r: u8, g: u8, b: u8, a: u8) {
    let flat = encode(8, 8, &[r, g, b, a].repeat(64), Format::Jpeg, 100).unwrap().unwrap();
    let got = crate_decode(&flat).unwrap();
    let want = on_white([r, g, b, a]);
    for (got, want) in pixel(&got, 3, 3).into_iter().zip(want) {
        prop_assert!((f32::from(got) - want).abs() <= 3., "{got} for {want}");
    }
}

#[tear_pbt::test]
fn encoding_refuses_what_is_not_an_image() {
    let side = || gens::frequency([(4, gens::u32_range(0..=9)), (1, gens::constant_from([65_535, 65_536, 1 << 30, 1 << 31, u32::MAX]))]);
    property(gens::tuple((side(), side(), gens::usize_range(0..=400), format(), u8::arbitrary())), |cx, (w, h, len, format, quality)| {
        let size = u128::from(w) * u128::from(h) * 4;
        let len = if len > 330 { size.min(5000) as usize } else { len };
        let fits = size > 0 && size == len as u128;
        cx.collect(if fits { "fits" } else { "does not" });
        prop_assert_eq!(encode(w, h, &vec![7; len], format, quality).unwrap().is_some(), fits);
    })
    .cover("fits", 3.)
    .runs(200)
    .check();
}

/// What other programs write.
#[tear_pbt::test]
fn files_by_the_image_crate_open() {
    property(gens::tuple((picture(40), gens::u8_range(0..=13))), |cx, (p, how)| {
        let source = DynamicImage::ImageRgba8(rgba(p));
        let source = match how {
            0 | 8 | 10 => source,
            1 | 9 | 11 | 12 => source.into_rgb8().into(),
            2 | 13 => source.into_luma8().into(),
            3 => source.into_luma_alpha8().into(),
            4 => source.into_rgba16().into(),
            5 => source.into_rgb16().into(),
            6 => source.into_luma16().into(),
            _ => source.into_luma_alpha16().into(),
        };
        let format = match how {
            0..=7 => ImageFormat::Png,
            8 | 9 => ImageFormat::WebP,
            10 | 11 => ImageFormat::Bmp,
            _ => ImageFormat::Jpeg,
        };
        cx.collect(format!("{format:?} {:?}", source.color()));
        let mut file = Cursor::new(Vec::new());
        source.write_to(&mut file, format).unwrap();
        let file = file.into_inner();
        let ours = decode(&file).unwrap().expect("a valid file opens");
        // Blood's PNG reader drops the low byte of a 16-bit sample, as libpng does. The crate rounds.
        let by = if format == ImageFormat::Jpeg { 3 } else { u8::from(matches!(how, 4..=7)) };
        same(&ours, &crate_decode(&file).unwrap(), by, "the picture");
    })
    .runs(250)
    .check();
}

/// Indexed and shallow PNG files, with and without transparency, against the `png` crate.
#[tear_pbt::test]
fn shallow_png_files_open() {
    let input = gens::tuple((
        gens::u32_range(1..=40),
        gens::u32_range(1..=12),
        gens::constant_from([png::BitDepth::One, png::BitDepth::Two, png::BitDepth::Four, png::BitDepth::Eight]),
        gens::usize_range(0..=16),
        gens::option(gens::vec(u8::arbitrary(), 0..=16)),
        u32::arbitrary(),
    ));
    property(input, |cx, (w, h, depth, colors, clear, seed)| {
        cx.collect(format!("{depth:?} {} {}", if colors == 0 { "gray" } else { "indexed" }, clear.is_some()));
        let row = (w as usize * depth as usize).div_ceil(8);
        let noise = Picture { w: 1, h: 1, style: Style::Noise, alpha: Alpha::Any, seed };
        let mut data: Vec<u8> = (0..row * h as usize).map(|i| noise.at(i as u32, 3)[0]).collect();
        let palette: Vec<u8> = (0..colors).flat_map(|i| noise.at(i as u32, 1)[..3].to_vec()).collect();
        if colors > 0 {
            let bits = depth as usize;
            let largest = colors.min(1 << bits).ilog2();
            let mask = (0..8 / bits).fold(0u32, |m, i| m | (((1 << largest) - 1) << (i * bits))) as u8;
            data.iter_mut().for_each(|v| *v &= mask);
        }
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, w, h);
        encoder.set_depth(depth);
        if colors > 0 {
            encoder.set_color(png::ColorType::Indexed);
            encoder.set_palette(&palette[..palette.len().min(3 << depth as usize)]);
            if let Some(clear) = clear {
                encoder.set_trns(clear[..clear.len().min(colors).min(1 << depth as usize)].to_vec());
            }
        } else {
            encoder.set_color(png::ColorType::Grayscale);
            if let Some(clear) = clear {
                encoder.set_trns(vec![0, clear.first().map_or(1, |v| v & ((1u32 << depth as u8) - 1) as u8)]);
            }
        }
        encoder.write_header().unwrap().write_image_data(&data).unwrap();
        same(&decode(&file).unwrap().expect("a valid file opens"), &crate_decode(&file).unwrap(), 0, "the picture");
    })
    .runs(250)
    .check();
}

/// An uncompressed GIF: a clear code before the code size would grow.
fn gif(w: u16, h: u16, palette: &[[u8; 3]; 16], clear: Option<u8>, index: impl Fn(u32, u32) -> u8) -> Vec<u8> {
    let mut out = b"GIF89a".to_vec();
    out.extend([w.to_le_bytes(), h.to_le_bytes()].concat());
    out.extend([0xf3, 0, 0]);
    out.extend(palette.as_flattened());
    if let Some(clear) = clear {
        out.extend([0x21, 0xf9, 4, 1, 0, 0, clear, 0]);
    }
    out.push(0x2c);
    out.extend([[0; 2], [0; 2], w.to_le_bytes(), h.to_le_bytes()].concat());
    out.extend([0, 4]);
    let (mut bits, mut held, mut data) = (0u32, 0, Vec::new());
    let mut put = |code: u32| {
        bits |= code << held;
        held += 5;
        while held >= 8 {
            data.push(bits as u8);
            bits >>= 8;
            held -= 8;
        }
    };
    let all = (0..u32::from(h)).flat_map(|y| (0..u32::from(w)).map(move |x| (x, y)));
    for (i, (x, y)) in all.enumerate() {
        if i % 14 == 0 {
            put(16);
        }
        put(u32::from(index(x, y)));
    }
    [17, 0].into_iter().for_each(put);
    for block in data.chunks(255) {
        out.push(block.len() as u8);
        out.extend(block);
    }
    out.extend([0, 0x3b]);
    out
}

#[tear_pbt::test]
fn gif_files_open() {
    property(gens::tuple((picture(30), gens::option(gens::u8_range(0..=15)))), |cx, (p, clear)| {
        cx.collect(if clear.is_some() { "with a clear color" } else { "opaque" });
        let palette = std::array::from_fn(|i| p.at(i as u32, 99)[..3].try_into().unwrap());
        let index = |x, y| p.at(x, y)[0] & 15;
        let file = gif(p.w as u16, p.h as u16, &palette, clear, index);
        let got = decode(&file).unwrap().expect("a valid file opens");
        let want = painted(p.w, p.h, |x, y| {
            let [r, g, b] = palette[usize::from(index(x, y))];
            if clear == Some(index(x, y)) { [0; 4] } else { [r, g, b, 255] }
        });
        prop_assert_eq!((got.width, got.height), (want.width, want.height));
        for y in 0..p.h {
            for x in 0..p.w {
                let (got, want) = (pixel(&got, x, y), pixel(&want, x, y));
                prop_assert!(got == want || got[3] == 0 && want[3] == 0, "({x}, {y}): {got:?} for {want:?}");
            }
        }
    })
    .runs(150)
    .check();
}

#[test]
fn real_files_open_like_elsewhere() {
    for (name, file) in FILES {
        let ours = decode(file).unwrap().unwrap_or_else(|| panic!("{name} opens"));
        assert_eq!((ours.width, ours.height), (23, 17), "{name}");
        if let Some(theirs) = crate_decode(file) {
            // The two libraries scale half-size color planes up differently.
            let by = if name.starts_with("lossy") || name == "progressive.jpg" || name == "half-chroma.jpg" { 24 } else { 3 };
            assert_eq!(first_difference(&ours, &theirs, by), None, "{name}");
        }
    }
}

#[derive(Clone, Copy, Debug, Arbitrary)]
enum Damage {
    Cut { at: u32 },
    Set { at: u32, to: u8 },
    Flip { at: u32, bit: u8 },
    /// A big-endian or little-endian number over four bytes.
    Number { at: u32, to: u32, big: bool },
    Repeat { at: u32, len: u8 },
    Remove { at: u32, len: u8 },
}

/// Aims at the first bytes half of the time: headers hold the interesting fields.
fn place(at: u32, len: usize) -> usize {
    let at = at as usize;
    if len == 0 { 0 } else if at.is_multiple_of(2) { at / 2 % len.min(64) } else { at / 2 % len }
}

fn damaged(file: &[u8], damage: &[Damage]) -> Vec<u8> {
    let mut file = file.to_vec();
    for d in damage {
        let len = file.len();
        if len == 0 {
            break;
        }
        match *d {
            Damage::Cut { at } => file.truncate(at as usize % (len + 1)),
            Damage::Set { at, to } => file[place(at, len)] = to,
            Damage::Flip { at, bit } => file[place(at, len)] ^= 1 << (bit % 8),
            Damage::Number { at, to, big } => {
                let at = place(at, len);
                let bytes = if big { to.to_be_bytes() } else { to.to_le_bytes() };
                for (to, from) in file[at..].iter_mut().zip(bytes) {
                    *to = from;
                }
            }
            Damage::Repeat { at, len: n } => {
                let at = place(at, len);
                let part = file[at..(at + usize::from(n)).min(len)].to_vec();
                file.splice(at..at, part);
            }
            Damage::Remove { at, len: n } => {
                let at = place(at, len);
                file.drain(at..(at + usize::from(n)).min(len));
            }
        }
    }
    file
}

/// Makes the checksums of a PNG right again, so that the damage gets past them.
fn with_checksums(mut file: Vec<u8>) -> Vec<u8> {
    let mut at = 8;
    while at + 12 <= file.len() {
        let len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let Some(end) = at.checked_add(8 + len).filter(|end| end + 4 <= file.len()) else { break };
        let mut crc = !0u32;
        for byte in &file[at + 4..end] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        file[end..end + 4].copy_from_slice(&(!crc).to_be_bytes());
        at = end + 4;
    }
    file
}

/// Cameras, editors and downloads add notes to a file and bytes after it.
#[tear_pbt::test]
fn notes_and_trailing_bytes_change_nothing() {
    let file = gens::one_of([
        gens::tuple((picture(20), format())).map(|(p, f)| encode(p.w, p.h, &p.pixels(), f, 80).unwrap().unwrap()),
        gens::constant_from(FILES.map(|(_, file)| file.to_vec())),
    ]);
    property(gens::tuple((file, gens::bytes_len(0..=40), gens::bytes_len(0..=40), bool::arbitrary())), |cx, (file, note, after, exif)| {
        let mut noted = file.clone();
        let len = note.len();
        if file.starts_with(b"\x89PNG") {
            let chunk = [&(len as u32).to_be_bytes()[..], if exif { b"eXIf" } else { b"tEXt" }, &note, &[0; 4]].concat();
            noted.splice(33..33, chunk);
            noted = with_checksums(noted);
        } else if file.starts_with(b"\xff\xd8") {
            let segment = [&[0xff, if exif { 0xe1 } else { 0xfe }, 0, len as u8 + 2][..], &note].concat();
            noted.splice(2..2, segment);
        }
        noted.extend(&after);
        cx.collect(format!("{:?}", image::guess_format(&file).unwrap()));
        prop_assert_eq!(decode(&noted).unwrap(), decode(&file).unwrap());
    })
    .runs(300)
    .check();
}

/// Some programs stop before the end marker.
#[tear_pbt::test]
fn a_missing_end_marker_changes_nothing() {
    property(gens::tuple((picture(20), bool::arbitrary(), gens::usize_range(1..=12))), |cx, (p, png, cut)| {
        let (format, cut) = if png { (Format::Png, cut) } else { (Format::Jpeg, cut.min(2)) };
        cx.collect(format!("{format:?} {cut}"));
        let file = encode(p.w, p.h, &p.pixels(), format, 80).unwrap().unwrap();
        prop_assert_eq!(decode(&file[..file.len() - cut]).unwrap(), decode(&file).unwrap());
    })
    .runs(100)
    .check();
}

/// Whether the file's own header asks for more pixels than a test should wait for.
fn is_slow(file: &[u8]) -> bool {
    image::ImageReader::new(Cursor::new(file))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_some_and(|(w, h)| (4_000_000..=67_108_864).contains(&(u64::from(w) * u64::from(h))))
}

#[tear_pbt::test]
fn damaged_files_are_errors_or_whole_images() {
    let own = gens::tuple((picture(20), format())).map(|(p, f)| encode(p.w, p.h, &p.pixels(), f, 80).unwrap().unwrap());
    let file = gens::one_of([own, gens::constant_from(FILES.map(|(_, file)| file.to_vec()))]);
    property(gens::tuple((file, gens::vec(Damage::arbitrary(), 0..=4))), |cx, (file, damage)| {
        let mut bad = damaged(&file, &damage);
        if bad.starts_with(b"\x89PNG") {
            bad = with_checksums(bad);
        }
        if is_slow(&bad) {
            return;
        }
        let out = decode(&bad).unwrap();
        cx.collect(format!("{} {}", image::guess_format(&bad).map_or("other".into(), |f| format!("{f:?}")), if out.is_some() { "opens" } else { "refused" }));
        prop_assert!(out.as_ref().is_none_or(is_whole));
        if damage.is_empty() {
            prop_assert!(out.is_some());
        }
        prop_assert!(decode_dib(&bad).unwrap().as_ref().is_none_or(is_whole));
    })
    .runs(600)
    .check();
}

#[tear_pbt::test(runs = 300)]
fn any_bytes_are_refused_or_open(magic: u8, bytes: Vec<u8>) {
    let start: &[u8] = match magic % 8 {
        0 => b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR",
        1 => b"\xff\xd8\xff",
        2 => b"RIFF\x40\0\0\0WEBPVP8 ",
        3 => b"RIFF\x40\0\0\0WEBPVP8L",
        4 => b"RIFF\x40\0\0\0WEBPVP8X",
        5 => b"BM",
        6 => b"GIF89a",
        _ => b"",
    };
    let file = [start, &bytes].concat();
    if !is_slow(&file) {
        prop_assert!(decode(&file).unwrap().as_ref().is_none_or(is_whole));
    }
    prop_assert!(decode_dib(&bytes).unwrap().as_ref().is_none_or(is_whole));
}

/// A clipboard bitmap as other programs put it there.
#[derive(Clone, Debug)]
struct Dib {
    picture: Picture,
    bits: u16,
    header: u32,
    masks: Option<[u32; 4]>,
    colors: u32,
    top_down: bool,
    /// Windows repeats the masks of a long header after it. Browsers don't.
    repeat: bool,
    slack: usize,
}

fn dib() -> Gen<Dib> {
    let masks16 = [[0xf800, 0x07e0, 0x001f, 0], [0x7c00, 0x03e0, 0x001f, 0x8000], [0x0f00, 0x00f0, 0x000f, 0xf000]];
    let masks32 = [[0xff_0000, 0xff00, 0xff, 0xff00_0000], [0xff, 0xff00, 0xff_0000, 0xff00_0000], [0xff_0000, 0xff00, 0xff, 0]];
    gens::tuple((
        picture(20),
        gens::constant_from([1u16, 4, 8, 16, 24, 32]),
        gens::constant_from([40u32, 108, 124]),
        gens::option(gens::usize_range(0..=2)),
        gens::u32_range(0..=256),
        gens::tuple((bool::arbitrary(), bool::arbitrary())),
        gens::usize_range(0..=20),
    ))
    .map(move |(picture, bits, header, masks, colors, (top_down, repeat), slack)| {
        let masks = match bits {
            16 => masks.map(|i| masks16[i]),
            32 => masks.map(|i| masks32[i]),
            _ => None,
        };
        // A header of 40 bytes has room for the colors only.
        let masks = masks.map(|m| if header == 40 { [m[0], m[1], m[2], 0] } else { m });
        let colors = if bits > 8 { colors.saturating_sub(250) } else { colors.min(1 << bits) };
        Dib { picture, bits, header, masks, colors, top_down, repeat: repeat && header > 40 && masks.is_some(), slack }
    })
}

impl Dib {
    fn bytes(&self) -> Vec<u8> {
        let p = self.picture;
        let height = if self.top_down { -(p.h as i32) } else { p.h as i32 };
        let fields = [
            self.header, p.w, height as u32, 1 | u32::from(self.bits) << 16, if self.masks.is_some() { 3 } else { 0 }, 0, 0, 0, self.colors, 0,
        ];
        let mut out: Vec<u8> = fields.iter().flat_map(|v| v.to_le_bytes()).collect();
        let masks = self.masks.unwrap_or_default();
        out.extend(masks.iter().take(if self.header == 40 { 3 * usize::from(self.masks.is_some()) } else { 4 }).flat_map(|v| v.to_le_bytes()));
        if self.header > 40 {
            out.resize(self.header as usize, 0);
        }
        if self.repeat {
            out.extend(masks[..3].iter().flat_map(|v| v.to_le_bytes()));
        }
        // A deep bitmap may carry colors for old screens.
        for i in 0..self.palette() {
            let [r, g, b, _] = p.at(i, 999);
            out.extend([b, g, r, 0]);
        }
        for row in 0..p.h {
            let y = if self.top_down { row } else { p.h - 1 - row };
            let mut line = vec![0u8; (p.w as usize * usize::from(self.bits)).div_ceil(32) * 4];
            for x in 0..p.w {
                let bits = usize::from(self.bits);
                let value = self.value(x, y);
                if bits < 8 {
                    let at = x as usize * bits;
                    line[at / 8] |= (value as u8) << (8 - bits - at % 8);
                } else {
                    let at = x as usize * bits / 8;
                    line[at..at + bits / 8].copy_from_slice(&value.to_le_bytes()[..bits / 8]);
                }
            }
            out.extend(line);
        }
        out.resize(out.len() + self.slack, 0xab);
        out
    }

    fn palette(&self) -> u32 {
        if self.colors == 0 && self.bits <= 8 { 1 << self.bits } else { self.colors }
    }

    /// The stored number of one pixel.
    fn value(&self, x: u32, y: u32) -> u32 {
        let raw = u32::from_le_bytes(self.picture.at(x, y));
        match self.bits {
            32 => raw,
            24 => raw & 0xff_ffff,
            16 => raw & 0xffff,
            _ => raw % self.palette(),
        }
    }

    fn color(&self, x: u32, y: u32) -> [u8; 4] {
        let v = self.value(x, y);
        let [b, g, r, _] = v.to_le_bytes();
        match (self.bits, self.masks) {
            (24 | 32, None) => [r, g, b, 255],
            (1..=8, _) => {
                let [r, g, b, _] = self.picture.at(v, 999);
                [r, g, b, 255]
            }
            (_, masks) => masks.unwrap_or([0x7c00, 0x03e0, 0x001f, 0]).map(|m| {
                let top = m.checked_shr(m.trailing_zeros()).unwrap_or(0);
                let Some(unit) = m.checked_div(top) else { return 255 };
                ((v & m) / unit).checked_mul(255).map_or(0, |v| v / top) as u8
            }),
        }
    }
}

#[tear_pbt::test]
fn clipboard_bitmaps_open() {
    property(dib(), |cx, dib| {
        cx.collect(format!("{} bits, masks {} {}", dib.bits, dib.masks.is_some(), dib.repeat));
        let p = dib.picture;
        let mut want = painted(p.w, p.h, |x, y| dib.color(x, y));
        if want.pixels.iter().skip(3).step_by(4).all(|a| *a == 0) {
            want.pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        let got = decode_dib(&dib.bytes()).unwrap().expect("a valid bitmap opens");
        same(&got, &want, 1, "the bitmap");
    })
    .runs(400)
    .check();
}

fn crate_dib(dib: &[u8]) -> Option<Image> {
    let decoder = BmpDecoder::new_without_file_header(Cursor::new(dib)).ok()?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > 1 << 20 {
        return None;
    }
    let mut image = from_crate(DynamicImage::from_decoder(decoder).ok()?);
    if image.pixels.iter().skip(3).step_by(4).all(|a| *a == 0) {
        image.pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    Some(image)
}

/// The original read these with the `image` crate.
#[tear_pbt::test]
fn clipboard_bitmaps_open_like_the_originals() {
    property(gens::tuple((dib(), gens::vec(Damage::arbitrary(), 0..=2))), |cx, (dib, damage)| {
        let bytes = damaged(&dib.bytes(), &damage);
        if bytes.len() >= 16 {
            let side = |at: usize| u64::from(i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()).unsigned_abs());
            if (4_000_000..=67_108_864).contains(&(side(4) * side(8))) {
                return;
            }
        }
        let ours = decode_dib(&bytes).unwrap();
        prop_assert!(ours.as_ref().is_none_or(is_whole));
        let theirs = crate_dib(&bytes);
        cx.collect(format!("ours {} theirs {}", ours.is_some(), theirs.is_some()));
        // The original always skipped 12 bytes after a long header, so a browser's bitmap came out shifted.
        let shifted = bytes.len() >= 124 && bytes[0] > 40 && bytes[16] == 3 && {
            let end = usize::from(bytes[0]);
            bytes.get(end..end + 12) != Some(&bytes[40..52])
        };
        // It also took the optional colors of a deep bitmap for pixels.
        let shifted = shifted || bytes.len() >= 36 && bytes[14] > 8 && bytes[32..36] != [0; 4];
        if let (Some(ours), Some(theirs), false) = (ours, theirs, shifted) {
            same(&ours, &theirs, 1, "the bitmap");
        }
    })
    .runs(400)
    .check();
}

#[tear_pbt::test]
fn resizing_gives_the_size_asked_for() {
    let side = || gens::frequency([(6, gens::u32_range(0..=90)), (1, gens::constant_from([1000, 8193, 65_536, 1 << 27, u32::MAX]))]);
    property(gens::tuple((picture(40), side(), side())), |cx, (p, w, h)| {
        let out = resized(&p.image(), w, h).unwrap();
        cx.collect(if out.is_some() { "resized" } else { "refused" });
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 67_108_864 {
            prop_assert_eq!(out, None);
            return;
        }
        let out = out.expect("a size within the limit");
        prop_assert_eq!((out.width, out.height), (w, h));
        prop_assert!(is_whole(&out));
        if (w, h) == (p.w, p.h) {
            prop_assert_eq!(&out, &p.image());
        }
        if p.alpha == Alpha::Opaque {
            prop_assert!(out.pixels.iter().skip(3).step_by(4).all(|a| *a == 255), "opaque stays opaque");
            if p.style == Style::Flat {
                same(&out, &p.sized(w, h).image(), 1, "a flat color");
            }
        }
        if p.alpha == Alpha::Clear {
            prop_assert!(out.pixels.iter().skip(3).step_by(4).all(|a| *a == 0), "clear stays clear");
        }
    })
    .runs(200)
    .check();
}

/// A sprite keeps its colors at the edges, whatever its clear pixels hold.
#[tear_pbt::test]
fn resizing_ignores_the_colors_of_clear_pixels() {
    property(gens::tuple((picture(20), gens::u32_range(1..=40), gens::u32_range(1..=40), u32::arbitrary())), |cx, (p, w, h, other)| {
        cx.collect(format!("{:?}", p.alpha));
        let first = p.image();
        let mut second = first.clone();
        for pixel in second.pixels.as_chunks_mut::<4>().0.iter_mut().filter(|p| p[3] == 0) {
            pixel[..3].copy_from_slice(&other.to_le_bytes()[..3]);
        }
        let (a, b) = (resized(&first, w, h).unwrap().unwrap(), resized(&second, w, h).unwrap().unwrap());
        for (a, b) in a.pixels.as_chunks::<4>().0.iter().zip(b.pixels.as_chunks::<4>().0) {
            prop_assert!(a == b || a[3] == 0 && b[3] == 0, "{a:?} against {b:?}");
        }
    })
    .runs(200)
    .check();
}

/// Mirroring before or after resizing is the same.
#[tear_pbt::test]
fn resizing_has_no_preferred_side() {
    property(gens::tuple((picture(40), gens::u32_range(1..=60), gens::u32_range(1..=60), gens::u8_range(0..=3), bool::arbitrary())), |_, (p, w, h, turns, flip)| {
        let first = turned(&resized(&p.image(), w, h).unwrap().unwrap(), turns, flip);
        let (tw, th) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        let last = resized(&turned(&p.image(), turns, flip), tw, th).unwrap().unwrap();
        looks_like(&first, &last, 2, "the size");
    })
    .runs(200)
    .check();
}

#[tear_pbt::test]
fn sizes_that_lie_are_refused(w: u32, h: u32, len: u8) {
    let image = Image { width: w, height: h, pixels: vec![1; usize::from(len)] };
    let size = u128::from(w) * u128::from(h) * 4;
    let fits = size > 0 && size == u128::from(len);
    prop_assert_eq!(resized(&image, 3, 3).unwrap().is_some(), fits);
    for turns in [0, 1, 7, 255] {
        prop_assert_eq!(enquadre_core::render::unoriented(w, h, &image.pixels, turns, true).unwrap().is_some(), fits);
    }
}
