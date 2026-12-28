//! Files written by hand, for the forms that the libraries of `render_files.rs` never write.

mod render_common;

use enquadre_core::render::{Format, Image, decode, decode_dib, encode};
use image::{DynamicImage, codecs::jpeg::JpegEncoder};
use render_common::*;
use tear_pbt::prelude::*;

/// Bytes that look random, from a seed.
fn noise(seed: u32) -> impl FnMut() -> u8 {
    let mut state = u64::from(seed) | 1 << 40;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    }
}

fn crate_decode(file: &[u8]) -> Image {
    let image = image::load_from_memory(file).unwrap().into_rgba8();
    Image { width: image.width(), height: image.height(), pixels: image.into_raw() }
}

/// The same picture, whatever color clear pixels have.
#[track_caller]
fn shows(got: &Image, want: &Image) {
    let plain = |image: &Image| painted(image.width, image.height, |x, y| {
        let p = pixel(image, x, y);
        if p[3] == 0 { [0; 4] } else { p }
    });
    same(&plain(got), &plain(want), 0, "the picture");
}

#[derive(Clone, Debug)]
struct Png {
    w: u32,
    h: u32,
    /// Color type and bit depth.
    form: (u8, u8),
    interlaced: bool,
    /// How many colors the palette has, and whether one color or some entries are clear.
    colors: u32,
    clear: bool,
    /// The length of an `IDAT` chunk and a stored block.
    cut: usize,
    seed: u32,
}

fn png() -> Gen<Png> {
    let forms = [
        (0, 1), (0, 2), (0, 4), (0, 8), (0, 16), (2, 8), (2, 16), (3, 1), (3, 2), (3, 4), (3, 8), (4, 8), (4, 16), (6, 8), (6, 16),
    ];
    let side = || gens::frequency([(3, gens::u32_range(1..=9)), (1, gens::u32_range(1..=40))]);
    gens::tuple((side(), side(), gens::constant_from(forms), gens::tuple((bool::arbitrary(), bool::arbitrary())), gens::u32_range(1..=256), gens::usize_range(1..=300), u32::arbitrary()))
        .map(|(w, h, form, (interlaced, clear), colors, cut, seed)| {
            let colors = if form.0 == 3 { colors.min(1 << form.1) } else { 0 };
            Png { w, h, form, interlaced, colors, clear, cut, seed }
        })
}

const ADAM7: [[u32; 4]; 7] = [[0, 0, 8, 8], [4, 0, 8, 8], [0, 4, 4, 8], [2, 0, 4, 4], [0, 2, 2, 4], [1, 0, 2, 2], [0, 1, 1, 2]];

impl Png {
    fn channels(&self) -> usize {
        match self.form.0 { 2 => 3, 4 => 2, 6 => 4, _ => 1 }
    }

    /// The file, and the picture in it.
    fn write(&self) -> (Vec<u8>, Image) {
        let (kind, depth) = self.form;
        let mut next = noise(self.seed);
        let top = ((1u32 << depth) - 1) as u16;
        // Few different values, so that the clear color comes up.
        let mut sample = || {
            let v = u16::from_be_bytes([next(), next()]);
            if self.colors > 0 { v % self.colors as u16 } else if self.clear { v % 3 * (top / 3) } else { v & top }
        };
        let samples: Vec<Vec<u16>> = (0..self.w * self.h).map(|_| (0..self.channels()).map(|_| sample()).collect()).collect();
        let key: Vec<u16> = (0..self.channels()).map(|_| sample()).collect();
        let palette: Vec<[u8; 3]> = (0..self.colors).map(|_| [next(), next(), next()]).collect();
        let alphas: Vec<u8> = (0..u32::from(next()) % (self.colors + 1)).map(|_| next()).collect();

        let passes = if self.interlaced { ADAM7.to_vec() } else { vec![[0, 0, 1, 1]] };
        let bits = self.channels() * usize::from(depth);
        let mut data = Vec::new();
        for [left, top, right, down] in passes {
            let mut above = vec![0; (self.w as usize * bits).div_ceil(8)];
            for y in (top..self.h).step_by(down as usize) {
                let (mut line, mut held, mut count) = (Vec::new(), 0u32, 0);
                for x in (left..self.w).step_by(right as usize) {
                    for v in &samples[(y * self.w + x) as usize] {
                        held = held << depth | u32::from(*v);
                        count += depth;
                        while count >= 8 {
                            count -= 8;
                            line.push((held >> count) as u8);
                        }
                    }
                }
                if count > 0 {
                    line.push((held << (8 - count)) as u8);
                }
                if line.is_empty() {
                    continue;
                }
                let filter = next() % 5;
                data.push(filter);
                let far = bits.div_ceil(8);
                for i in 0..line.len() {
                    let (a, b, c) = (if i < far { 0 } else { line[i - far] }, above[i], if i < far { 0 } else { above[i - far] });
                    data.push(line[i].wrapping_sub(match filter {
                        0 => 0,
                        1 => a,
                        2 => b,
                        3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                        _ => {
                            let guess = i32::from(a) + i32::from(b) - i32::from(c);
                            [a, b, c].into_iter().min_by_key(|v| (guess - i32::from(*v)).abs()).unwrap()
                        }
                    }));
                }
                above[..line.len()].copy_from_slice(&line);
            }
        }

        let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
        let header = [&self.w.to_be_bytes()[..], &self.h.to_be_bytes(), &[depth, kind, 0, 0, u8::from(self.interlaced)]].concat();
        chunk(&mut file, b"IHDR", &header);
        if self.colors > 0 {
            chunk(&mut file, b"PLTE", palette.as_flattened());
        }
        if self.clear && kind < 4 {
            let key: Vec<u8> = key.iter().flat_map(|v| v.to_be_bytes()).collect();
            chunk(&mut file, b"tRNS", if kind == 3 { &alphas } else { &key });
        }
        for part in zlib(&data, self.cut).chunks(self.cut) {
            chunk(&mut file, b"IDAT", part);
        }
        chunk(&mut file, b"IEND", &[]);

        let eight = |v: u16| if depth == 16 { (v >> 8) as u8 } else { (u32::from(v) * 255 / u32::from(top)) as u8 };
        let image = painted(self.w, self.h, |x, y| {
            let s = &samples[(y * self.w + x) as usize];
            let shown = if self.clear && *s == key { 0 } else { 255 };
            match kind {
                0 => [eight(s[0]), eight(s[0]), eight(s[0]), shown],
                2 => [eight(s[0]), eight(s[1]), eight(s[2]), shown],
                3 => {
                    let [r, g, b] = palette[usize::from(s[0])];
                    [r, g, b, if self.clear { alphas.get(usize::from(s[0])).copied().unwrap_or(255) } else { 255 }]
                }
                4 => [eight(s[0]), eight(s[0]), eight(s[0]), eight(s[1])],
                _ => [eight(s[0]), eight(s[1]), eight(s[2]), eight(s[3])],
            }
        });
        (file, image)
    }
}

fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    file.extend((data.len() as u32).to_be_bytes());
    let from = file.len();
    file.extend(name);
    file.extend(data);
    let mut crc = !0u32;
    for byte in &file[from..] {
        crc ^= u32::from(*byte);
        (0..8).for_each(|_| crc = if crc & 1 == 1 { crc >> 1 ^ 0xedb8_8320 } else { crc >> 1 });
    }
    file.extend((!crc).to_be_bytes());
}

/// `data` uncompressed, in stored blocks of `size` bytes.
fn zlib(data: &[u8], size: usize) -> Vec<u8> {
    let mut out = vec![0x78, 1];
    let blocks = data.chunks(size).count();
    for (i, block) in data.chunks(size).enumerate() {
        out.push(u8::from(i + 1 == blocks));
        out.extend((block.len() as u16).to_le_bytes());
        out.extend((!(block.len() as u16)).to_le_bytes());
        out.extend(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for v in data {
        a = (a + u32::from(*v)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend((b << 16 | a).to_be_bytes());
    out
}

#[tear_pbt::test]
fn png_files_of_every_form_open() {
    property(png(), |cx, png| {
        cx.collect(format!("type {} {}", png.form.0, if png.interlaced { "interlaced" } else { "plain" }));
        let (file, want) = png.write();
        if png.form.1 < 16 {
            shows(&crate_decode(&file), &want);
        }
        shows(&decode(&file).unwrap().expect("a valid file opens"), &want);
    })
    .runs(400)
    .check();
}

#[derive(Clone, Debug)]
struct Gif {
    w: u16,
    h: u16,
    /// Corner and size of the first frame.
    area: [u16; 4],
    /// The palette has two to this power colors.
    depth: u8,
    local: bool,
    interlaced: bool,
    clear: Option<u8>,
    more: bool,
    /// Whether the picture repeats, which makes long codes.
    plain: bool,
    seed: u32,
}

fn gif() -> Gen<Gif> {
    let side = || gens::frequency([(3, gens::u32_range(1..=12)), (1, gens::u32_range(1..=90))]);
    let part = || gens::u32_range(0..=90);
    let flags = gens::tuple((bool::arbitrary(), bool::arbitrary(), bool::arbitrary(), bool::arbitrary(), bool::arbitrary()));
    gens::tuple((gens::tuple((side(), side())), gens::tuple((part(), part(), part(), part())), gens::u8_range(1..=8), gens::option(u8::arbitrary()), flags, u32::arbitrary()))
        .map(|((w, h), (x, y, fw, fh), depth, clear, (whole, local, interlaced, more, plain), seed)| {
            let (x, y) = if whole { (0, 0) } else { (x % w, y % h) };
            let (fw, fh) = if whole { (w, h) } else { (fw % (w - x) + 1, fh % (h - y) + 1) };
            let area = [x, y, fw, fh].map(|v| v as u16);
            Gif { w: w as u16, h: h as u16, area, depth, local, interlaced, clear, more, plain, seed }
        })
}

impl Gif {
    fn write(&self) -> (Vec<u8>, Image) {
        let mut next = noise(self.seed);
        let mut palette = || (0..1 << self.depth).map(|_| [next(), next(), next()]).collect::<Vec<[u8; 3]>>();
        let (shared, own) = (palette(), palette());
        let clear = self.clear.map(|v| (u32::from(v) % (1 << self.depth)) as u8);
        let [x, y, w, h] = self.area;
        let index: Vec<u8> = (0..usize::from(w) * usize::from(h))
            .map(|i| if self.plain { (i / 7 % 3) as u8 } else { next() } & ((1u32 << self.depth) - 1) as u8)
            .collect();
        let mut file = b"GIF89a".to_vec();
        file.extend([self.w.to_le_bytes(), self.h.to_le_bytes()].concat());
        file.extend([0x80 | (self.depth - 1), 1, 0]);
        file.extend(shared.as_flattened());
        for frame in 0..=u8::from(self.more) {
            if clear.is_some() || frame > 0 {
                file.extend([0x21, 0xf9, 4, 4 | u8::from(clear.is_some()), 9, 0, clear.unwrap_or(0), 0]);
            }
            file.push(0x2c);
            file.extend([x, y, w, h].map(u16::to_le_bytes).as_flattened());
            file.push(u8::from(self.local) << 7 | u8::from(self.interlaced) << 6 | (self.depth - 1));
            if self.local {
                file.extend(own.as_flattened());
            }
            let mut rows: Vec<&[u8]> = index.chunks(usize::from(w)).collect();
            if frame > 0 {
                rows.reverse();
            }
            if self.interlaced {
                rows = [(0, 8), (4, 8), (2, 4), (1, 2)].iter().flat_map(|(from, by)| rows.iter().skip(*from).step_by(*by).copied()).collect();
            }
            let size = self.depth.max(2);
            file.push(size);
            for block in lzw(&rows.concat(), size).chunks(255) {
                file.push(block.len() as u8);
                file.extend(block);
            }
            file.push(0);
        }
        file.push(0x3b);
        let colors = if self.local { &own } else { &shared };
        let image = painted(u32::from(self.w), u32::from(self.h), |px, py| {
            let (Some(px), Some(py)) = (px.checked_sub(u32::from(x)), py.checked_sub(u32::from(y))) else { return [0; 4] };
            if px >= u32::from(w) || py >= u32::from(h) {
                return [0; 4];
            }
            let i = index[(py * u32::from(w) + px) as usize];
            let [r, g, b] = colors[usize::from(i)];
            if clear == Some(i) { [0; 4] } else { [r, g, b, 255] }
        });
        (file, image)
    }
}

fn lzw(data: &[u8], size: u8) -> Vec<u8> {
    let (clear, end) = (1u32 << size, (1u32 << size) + 1);
    let (mut out, mut bits, mut held) = (Vec::new(), 0u32, 0);
    let mut put = |code: u32, width: u32| {
        bits |= code << held;
        held += width;
        while held >= 8 {
            out.push(bits as u8);
            bits >>= 8;
            held -= 8;
        }
    };
    let mut table = std::collections::HashMap::new();
    let (mut width, mut free) = (u32::from(size) + 1, end + 1);
    put(clear, width);
    let mut code = u32::from(data[0]);
    for &v in &data[1..] {
        if let Some(longer) = table.get(&(code, v)) {
            code = *longer;
            continue;
        }
        put(code, width);
        if free < 4096 {
            table.insert((code, v), free);
            free += 1;
            if free > 1 << width && width < 12 {
                width += 1;
            }
        } else {
            put(clear, width);
            table.clear();
            (width, free) = (u32::from(size) + 1, end + 1);
        }
        code = u32::from(v);
    }
    put(code, width);
    // The decoder adds an entry for the last code too.
    if free < 4096 && free + 1 > 1 << width && width < 12 {
        width += 1;
    }
    put(end, width);
    put(0, 7);
    out
}

/// An animation gives its first frame, clear where that doesn't reach.
#[tear_pbt::test]
fn gif_files_of_every_form_open() {
    property(gif(), |cx, gif| {
        let [_, _, w, h] = gif.area;
        cx.collect(if (w, h) == (gif.w, gif.h) { "a whole frame" } else { "a part" });
        cx.collect(if gif.interlaced { "interlaced" } else { "in order" });
        let (file, want) = gif.write();
        shows(&decode(&file).unwrap().expect("a valid file opens"), &want);
    })
    .cover("a part", 20.)
    .runs(300)
    .check();
}

/// Bitmaps with run lengths, short headers, headers with only masks and a gap before the pixels.
#[derive(Clone, Debug)]
struct Bmp {
    picture: Picture,
    bits: u16,
    /// 12 for OS/2, 40, or 52 and 56 with masks.
    header: u32,
    packed: bool,
    gap: usize,
    /// What a run is cut to.
    run: usize,
}

fn bmp() -> Gen<Bmp> {
    let forms = [(12, 1, false), (12, 4, false), (12, 8, false), (12, 24, false), (40, 4, true), (40, 8, true), (52, 16, false), (52, 32, false), (56, 16, false), (56, 32, false)];
    gens::tuple((picture(20), gens::constant_from(forms), gens::usize_range(0..=9), gens::usize_range(1..=9)))
        .map(|(picture, (header, bits, packed), gap, run)| Bmp { picture, bits, header, packed, gap, run })
}

impl Bmp {
    fn masks(&self) -> [u32; 4] {
        if self.bits == 16 { [0x0f00, 0x00f0, 0x000f, if self.header == 56 { 0xf000 } else { 0 }] } else { [0xff, 0xff00, 0xff_0000, if self.header == 56 { 0xff00_0000 } else { 0 }] }
    }

    fn value(&self, x: u32, y: u32) -> u32 {
        let v = u32::from_le_bytes(self.picture.at(x, y));
        if self.bits == 32 { v } else { v & ((1 << self.bits) - 1) }
    }

    fn image(&self) -> Image {
        let mut out = painted(self.picture.w, self.picture.h, |x, y| {
            let v = self.value(x, y);
            match self.bits {
                24 => { let [b, g, r, _] = v.to_le_bytes(); [r, g, b, 255] }
                16 | 32 => self.masks().map(|m| if m == 0 { 255 } else { ((v & m) as u64 * 255 / u64::from(m)) as u8 }),
                _ => { let [r, g, b, _] = self.picture.at(v, 999); [r, g, b, 255] }
            }
        });
        if out.pixels.iter().skip(3).step_by(4).all(|a| *a == 0) {
            out.pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        out
    }

    /// The header with its colors, and the pixels.
    fn write(&self) -> (Vec<u8>, Vec<u8>) {
        let (w, h) = (self.picture.w, self.picture.h);
        let mut head: Vec<u8> = self.header.to_le_bytes().to_vec();
        if self.header == 12 {
            head.extend([w as u16, h as u16, 1, self.bits].map(u16::to_le_bytes).as_flattened());
        } else {
            let form = if self.packed { if self.bits == 8 { 1 } else { 2 } } else { 3 };
            head.extend([w, h, 1 | u32::from(self.bits) << 16, form, 0, 0, 0, 0, 0].map(u32::to_le_bytes).as_flattened());
            head.extend(&self.masks().map(u32::to_le_bytes).as_flattened()[..self.header as usize - 40]);
        }
        if self.bits <= 8 {
            for i in 0..1 << self.bits {
                let [r, g, b, _] = self.picture.at(i, 999);
                head.extend(&[b, g, r, 0][..if self.header == 12 { 3 } else { 4 }]);
            }
        }
        let mut data = Vec::new();
        for y in (0..h).rev() {
            let row: Vec<u32> = (0..w).map(|x| self.value(x, y)).collect();
            if self.packed {
                self.pack(&row, &mut data);
                data.extend([0, u8::from(y == 0)]);
                continue;
            }
            let from = data.len();
            let (mut held, mut count) = (0u64, 0);
            for v in row {
                if self.bits > 8 {
                    data.extend(&v.to_le_bytes()[..usize::from(self.bits) / 8]);
                    continue;
                }
                held = held << self.bits | u64::from(v);
                count += self.bits;
                if count == 8 {
                    data.push(held as u8);
                    count = 0;
                }
            }
            if count > 0 {
                data.push((held << (8 - count)) as u8);
            }
            data.resize(from + (data.len() - from).next_multiple_of(4), 0);
        }
        (head, data)
    }

    fn pack(&self, row: &[u32], out: &mut Vec<u8>) {
        let mut at = 0;
        while at < row.len() {
            let left = &row[at..];
            let same = left.iter().take(self.run).take_while(|v| **v == left[0]).count();
            let literal = left.len().min(self.run);
            if same < 2 && literal >= 3 {
                out.extend([0, literal as u8]);
                let from = out.len();
                if self.bits == 8 {
                    out.extend(left[..literal].iter().map(|v| *v as u8));
                } else {
                    out.extend(left[..literal].chunks(2).map(|v| (v[0] << 4 | v.get(1).copied().unwrap_or(0)) as u8));
                }
                out.resize(from + (out.len() - from).next_multiple_of(2), 0);
                at += literal;
            } else {
                out.extend([same as u8, if self.bits == 8 { left[0] } else { left[0] << 4 | left[0] } as u8]);
                at += same;
            }
        }
    }
}

#[tear_pbt::test]
fn bitmaps_of_every_form_open() {
    property(bmp(), |cx, bmp| {
        cx.collect(format!("header {} bits {} packed {}", bmp.header, bmp.bits, bmp.packed));
        let (head, data) = bmp.write();
        let start = 14 + head.len() + bmp.gap;
        let mut file = b"BM".to_vec();
        file.extend([(start + data.len()) as u32, 0, start as u32].map(u32::to_le_bytes).as_flattened());
        let file = [&file[..], &head, &vec![0x55; bmp.gap], &data].concat();
        let want = bmp.image();
        let got = decode(&file).unwrap().expect("a valid file opens");
        // Only the clipboard's reader takes a picture without any alpha for an opaque one.
        if got.pixels.iter().skip(3).step_by(4).any(|a| *a > 0) {
            same(&got, &want, 1, "the file");
        }
        if bmp.header >= 40 {
            same(&decode_dib(&[head, data].concat()).unwrap().expect("a valid bitmap opens"), &want, 1, "the clipboard's bitmap");
        }
    })
    .runs(400)
    .check();
}

/// Big enough for every block, window and table of the encoders.
#[tear_pbt::test]
fn large_lossless_files_keep_every_pixel() {
    let side = || gens::frequency([(3, gens::u32_range(100..=700)), (1, gens::constant_from([1, 2, 255, 256, 257, 512, 1024, 2049]))]);
    property(gens::tuple((picture(1), side(), side(), bool::arbitrary(), gens::u32_range(1..=80))), |cx, (p, w, h, webp, tile)| {
        let p = p.sized(w, h);
        cx.collect(format!("{:?} {:?}", p.style, p.alpha));
        // Like a page: rows of the same few tiles.
        let image = painted(w, h, |x, y| p.at(x % tile, y % (tile * 3)));
        let file = encode(w, h, &image.pixels, if webp { Format::Webp } else { Format::Png }, 90).unwrap().unwrap();
        prop_assert!(file.len() <= image.pixels.len() + image.pixels.len() / 50 + 1000, "{} bytes for {w}x{h}", file.len());
        same(&decode(&file).unwrap().unwrap(), &image, 0, "the core's decoder");
        same(&crate_decode(&file), &image, 0, "the image crate's decoder");
    })
    .runs(25)
    .check();
}

/// A JPEG is as close to the picture as the original's would be. A single color can land on either
/// side of a step in one of them, so pictures of few colors are judged by several at a time.
#[tear_pbt::test]
fn jpegs_are_as_good_as_the_originals() {
    property(gens::tuple((picture(90), gens::u8_range(1..=100))), |cx, (p, quality)| {
        let p = p.opaque();
        cx.collect(format!("{:?}", p.style));
        let few = matches!(p.style, Style::Flat | Style::Checks) || p.w.div_ceil(8) * p.h.div_ceil(8) < 16;
        let count = if few { 16 } else { 1 };
        let mut errors = [0.; 2];
        for i in 0..count {
            let p = Picture { seed: p.seed.wrapping_add(i * 7919), ..p };
            let image = p.image();
            let mut theirs = Vec::new();
            let rgb = DynamicImage::ImageRgba8(image::RgbaImage::from_raw(p.w, p.h, p.pixels()).unwrap()).to_rgb8();
            JpegEncoder::new_with_quality(&mut theirs, quality).encode_image(&rgb).unwrap();
            let ours = encode(p.w, p.h, &image.pixels, Format::Jpeg, quality).unwrap().unwrap();
            prop_assert!(ours.len() <= theirs.len() * 11 / 10 + 200, "{} bytes against {}", ours.len(), theirs.len());
            for (sum, file) in errors.iter_mut().zip([&ours, &theirs]) {
                let got = crate_decode(file);
                *sum += got.pixels.iter().zip(&image.pixels).map(|(a, b)| f64::from(a.abs_diff(*b)).powi(2)).sum::<f64>() / got.pixels.len() as f64;
            }
        }
        let [a, b] = errors.map(|v| v / f64::from(count));
        prop_assert!(a <= b * 1.1 + 1., "a squared error of {a:.2} against {b:.2}");
    })
    .runs(150)
    .check();
}

/// The counterexample of the property above when it judged one color: this one is three steps off here
/// and one in the original, others are the other way round.
#[test]
fn flat_jpegs_are_as_good_as_the_originals() {
    let mut errors = [0u32; 2];
    for i in 0..400u32 {
        let color = if i == 0 { [183, 138, 77, 255] } else { [(i * 73) as u8, (i * 151) as u8, (i * 199) as u8, 255] };
        let mut theirs = Vec::new();
        JpegEncoder::new_with_quality(&mut theirs, 68).encode(&color[..3], 1, 1, image::ExtendedColorType::Rgb8).unwrap();
        let ours = encode(1, 1, &color, Format::Jpeg, 68).unwrap().unwrap();
        for (sum, file) in errors.iter_mut().zip([&ours, &theirs]) {
            *sum += crate_decode(file).pixels.iter().zip(color).map(|(a, b)| u32::from(a.abs_diff(b)).pow(2)).sum::<u32>();
        }
    }
    assert!(errors[0] * 100 <= errors[1] * 103, "{errors:?}");
}

/// A strip opens again, up to the longest side that the format has room for.
#[tear_pbt::test]
fn long_strips_save_up_to_the_formats_limit() {
    let side = gens::frequency([(3, gens::u32_range(1..=70_000)), (2, gens::constant_from([16_382, 16_383, 16_384, 16_385, 65_499, 65_500, 65_501, 65_535, 65_536, 65_537]))]);
    property(gens::tuple((picture(1), side, gens::u32_range(1..=9), bool::arbitrary(), gens::constant_from([Format::Png, Format::Jpeg, Format::Webp]))), |cx, (p, long, short, tall, format)| {
        let p = Picture { style: Style::Ramp, ..p.opaque() };
        let source = (if tall { p.sized(short, long) } else { p.sized(long, short) }).image();
        let limit = match format {
            Format::Png => u32::MAX,
            Format::Jpeg => 65_535,
            // The lossless form keeps the side less one in 14 bits.
            Format::Webp => 16_384,
        };
        let file = encode(source.width, source.height, &source.pixels, format, 90).unwrap();
        cx.collect(format!("{format:?} {}", if long > limit { "refused" } else { "saved" }));
        prop_assert_eq!(file.is_some(), long <= limit, "{format:?} at {long}");
        let Some(file) = file else { return };
        let back = decode(&file).unwrap().expect("its own file opens");
        prop_assert_eq!((back.width, back.height), (source.width, source.height));
        if format != Format::Jpeg {
            same(&back, &source, 0, "the strip");
            same(&crate_decode(&file), &source, 0, "the image crate's strip");
        }
    })
    .runs(40)
    .check();
}
