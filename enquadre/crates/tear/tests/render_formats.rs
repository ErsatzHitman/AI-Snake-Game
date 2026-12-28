//! Files written by hand, for the forms that the libraries of `render_files.rs` never write.

mod render_common;

use enquadre_core::render::{Format, Image, decode, decode_dib, encode};
use image::{DynamicImage, codecs::jpeg::JpegEncoder};
use render_common::{damage::with_checksums, forms::*, *};
use tear_pbt::prelude::*;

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

#[tear_pbt::test]
fn png_files_of_every_form_open() {
    property(png(), |cx, png| {
        cx.collect(format!("type {} {}", png.form.0, if png.interlaced { "interlaced" } else { "plain" }));
        let (file, want) = png.write();
        if png.form.1 < 16 {
            shows(&crate_decode(&file), &want);
        }
        shows(&decode(&file).unwrap().expect("a valid file opens"), &want);
        // The checksum after the pixels is wrong, but the pixels are all there.
        let mut bad = file;
        let at = bad.len() - 17;
        bad[at] ^= 1;
        shows(&decode(&with_checksums(bad)).unwrap().expect("a file with all its pixels opens"), &want);
    })
    .runs(400)
    .check();
}

/// A transparency chunk that makes no sense is skipped, as in the original.
#[tear_pbt::test]
fn stray_transparency_chunks_do_as_in_the_original() {
    let stray = gens::vec(gens::tuple((gens::vec(gens::u8_range(0..=3), 0..=9), bool::arbitrary())), 1..=2);
    property(gens::tuple((png(), stray)), |cx, (png, stray)| {
        // The core keeps 16 bits, `image` rounds them.
        assume!(png.form.1 < 16);
        let (mut file, _) = png.write();
        cx.collect(format!("type {}{}", png.form.0, if png.clear { " clear" } else { "" }));
        for (data, early) in stray {
            // After the header or before the pixels.
            let at = if early { 33 } else { file.windows(4).position(|name| name == b"IDAT").unwrap() - 4 };
            let mut part = vec![];
            chunk(&mut part, b"tRNS", &data);
            file.splice(at..at, part);
        }
        let ours = decode(&file).unwrap().expect("the original opens it");
        shows(&ours, &crate_decode(&file));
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

#[tear_pbt::test]
fn bitmaps_of_every_form_open() {
    property(bmp(), |cx, bmp| {
        cx.collect(format!("header {} bits {} packed {}", bmp.header, bmp.bits, bmp.packed));
        let (head, data) = bmp.write();
        let want = bmp.image();
        let got = decode(&bmp.file()).unwrap().expect("a valid file opens");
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
