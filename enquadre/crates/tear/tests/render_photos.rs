//! Pictures from cameras and the web: JPEG files of every form, broken ones, WebP containers and the
//! notes that say how a photo was held.

mod render_common;

use enquadre_core::render::{Format, Image, decode, encode};
use render_common::{jpeg::*, *};
use tear_pbt::prelude::*;

fn opens(file: &[u8]) -> Image {
    decode(file).unwrap().expect("the file opens")
}

#[tear_pbt::test]
fn jpeg_files_of_every_form_open() {
    property(jpeg(), |cx, j| {
        cx.collect(j.name());
        let file = j.write().file;
        let shown = opens(&file);
        // A color sampled every four pixels is up to four levels off, of which blue shows 1.8 times as many.
        same(&shown, &j.image(), if j.is_sampled() { 11 } else { 4 }, "the picture");
        if let Ok(theirs) = image::load_from_memory(&file) {
            let theirs = theirs.into_rgba8();
            let theirs = Image { width: theirs.width(), height: theirs.height(), pixels: theirs.into_raw() };
            same(&shown, &theirs, 3, "the original's picture");
        }
    })
    .cover("Ycc progressive", 3.)
    .cover("Ycc plain apart", 3.)
    .runs(150)
    .check();
}

/// How large a unit is on the picture.
fn unit(j: &Jpeg) -> (usize, usize) {
    if j.apart || j.planes() == 1 { (8, 8) } else { (j.most().0 * 8, j.most().1 * 8) }
}

/// A download that stopped shows all that had arrived. A progressive file is only less sharp.
#[tear_pbt::test]
fn a_cut_jpeg_shows_what_is_there() {
    property(gens::tuple((jpeg(), gens::u32_range(0..=1000))), |cx, (mut j, at)| {
        if j.steps.is_some() {
            // Clipped ringing would change a block's mean.
            j.noise = false;
            j.sampling = [(1, 1); 4];
        } else {
            j.apart = false;
        }
        let Written { file, data, units } = j.write();
        let whole = opens(&file);
        let cut = data + (file.len() - data) * at as usize / 1000;
        // The zero after a unit's last byte belongs to it.
        let ready = units.iter().filter(|end| **end + usize::from(file[**end - 1] == 0xff) <= cut).count();
        // The first scan of each plane has its rough colors.
        if ready == 0 || j.steps.is_some() && j.apart && j.planes() > 1 {
            decode(&file[..cut]).unwrap();
            return;
        }
        let shown = opens(&file[..cut]);
        prop_assert_eq!((shown.width, shown.height), (whole.width, whole.height));
        cx.collect(if j.steps.is_some() { "progressive" } else if ready < units.len() { "partly" } else { "whole" });
        let (across, down) = unit(&j);
        let cols = j.w.div_ceil(across);
        for (i, _) in units[..ready].iter().enumerate() {
            let (left, top) = (i % cols * across, i / cols * down);
            let area = |image: &Image| {
                let mut sums = ([0f64; 3], 0.);
                // Colors near the edge of a unit are mixed with the next one's.
                let inset = if j.is_sampled() { 2 } else { 0 };
                for y in top + inset..(top + down - inset).min(j.h) {
                    for x in left + inset..(left + across - inset).min(j.w) {
                        let p = pixel(image, x as u32, y as u32);
                        (0..3).for_each(|c| sums.0[c] += f64::from(p[c]));
                        sums.1 += 1.;
                        if j.steps.is_none() {
                            prop_assert_eq!(p, pixel(&whole, x as u32, y as u32), "({x}, {y})");
                        }
                    }
                }
                sums.0.map(|s| s / f64::max(sums.1, 1.))
            };
            // Blocks that reach over the picture's edge have a mean of their own.
            if left + across <= j.w && top + down <= j.h {
                let (a, b) = (area(&shown), area(&whole));
                // Smoothing varies a block in another way. Where that meets black or white, its mean moves too.
                let meets = |c: usize| {
                    (top..top + down).any(|y| (left..left + across).any(|x| [&shown, &whole].iter().any(|image| matches!(pixel(image, x as u32, y as u32)[c], 0 | 255))))
                };
                let most = |c: usize| if meets(c) { 16. } else { 8. };
                prop_assert!((0..3).all(|c| (a[c] - b[c]).abs() <= most(c)), "unit {i}: {a:?} for {b:?}");
            }
        }
    })
    .cover("partly", 20.)
    .cover("progressive", 15.)
    .runs(200)
    .check();
}

/// A damaged byte leaves what comes before it, and with restart markers also what comes later.
#[tear_pbt::test]
fn a_damaged_jpeg_keeps_the_rest() {
    // 0xff starts a marker.
    let to = gens::frequency([(3, u8::arbitrary()), (1, gens::constant(0xff))]);
    property(gens::tuple((jpeg(), gens::u32_range(0..=u32::MAX), to)), |cx, (mut j, at, to)| {
        (j.steps, j.apart, j.sampling) = (None, false, [(1, 1); 4]);
        let Written { mut file, data, units } = j.write();
        let whole = opens(&file);
        let end = units[units.len() - 1];
        let at = data + at as usize % (end - data);
        // The zero after a unit's last byte belongs to it.
        let ready = units.iter().filter(|end| **end + usize::from(file[**end - 1] == 0xff) <= at).count();
        let old = std::mem::replace(&mut file[at], to);
        if ready == 0 {
            decode(&file).unwrap();
            return;
        }
        let shown = opens(&file);
        // It takes the numbers of the next markers to tell that one is lost or wasn't one.
        let marker = old == 0xff || to == 0xff || file[at - 1] == 0xff;
        let parts = if marker { 4 } else { 1 };
        let later = ready.checked_div(j.interval).map_or(units.len(), |n| (n + parts) * j.interval);
        cx.collect(if later >= units.len() { "before" } else if marker { "a marker" } else { "both sides" });
        cx.collect(format!("tables {:?}", j.tables));
        for i in (0..ready).chain(later..units.len()) {
            let (left, top) = (i % j.w.div_ceil(8) * 8, i / j.w.div_ceil(8) * 8);
            for y in top..(top + 8).min(j.h) {
                for x in left..(left + 8).min(j.w) {
                    prop_assert_eq!(pixel(&shown, x as u32, y as u32), pixel(&whole, x as u32, y as u32), "({x}, {y})");
                }
            }
        }
    })
    .cover("both sides", 8.)
    .cover("tables Used", 15.)
    .cover("a marker", 1.)
    .runs(300)
    .check();
}

fn chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&name[..], &(body.len() as u32).to_le_bytes(), body, if body.len() % 2 == 1 { &[0] } else { &[] }].concat()
}

fn riff(size: Option<u32>, chunks: &[Vec<u8>]) -> Vec<u8> {
    let body = chunks.concat();
    [b"RIFF", &size.unwrap_or(body.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &body].concat()
}

/// The picture chunks of a simple WebP file.
fn picture_chunk(p: Picture) -> Vec<u8> {
    encode(p.w, p.h, &p.pixels(), Format::Webp, 90).unwrap().unwrap()[12..].to_vec()
}

fn canvas(flags: u8, reserved: [u8; 3], w: u32, h: u32) -> Vec<u8> {
    let side = |v: u32| (v - 1).to_le_bytes()[..3].to_vec();
    chunk(b"VP8X", &[&[flags][..], &reserved, &side(w), &side(h)].concat())
}

const LOSSY: &[u8] = include_bytes!("pictures/lossy-alpha.webp");

/// Programs differ in the notes, flags and sizes they put around the picture.
#[tear_pbt::test]
fn webp_headers_do_not_matter() {
    let notes = || gens::vec(gens::tuple((gens::constant_from([*b"ICCP", *b"XMP ", *b"abcd"]), gens::bytes_len(0..=9))), 0..=2);
    let input = gens::tuple((gens::option(picture(20)), u8::arbitrary(), any_bytes(), notes(), notes(), gens::option(u32::arbitrary()), gens::bytes_len(0..=9)));
    property(input, |cx, (p, flags, reserved, before, after, size, tail)| {
        let notes = |n: Vec<([u8; 4], Vec<u8>)>| n.into_iter().map(|(name, body)| chunk(&name, &body));
        let (w, h, body, want) = match p {
            Some(p) => (p.w, p.h, picture_chunk(p), p.image()),
            // The canvas chunk takes 18 bytes.
            None => (23, 17, LOSSY[30..].to_vec(), opens(LOSSY)),
        };
        cx.collect(if p.is_some() { "lossless" } else { "lossy" });
        let mut chunks = vec![canvas(flags & !2, reserved, w, h)];
        chunks.extend(notes(before));
        chunks.push(body);
        chunks.extend(notes(after));
        let mut file = riff(size, &chunks);
        file.extend(tail);
        same(&opens(&file), &want, 0, "the picture");
    })
    .runs(200)
    .check();
}

fn any_bytes() -> Gen<[u8; 3]> {
    gens::tuple((u8::arbitrary(), u8::arbitrary(), u8::arbitrary())).map(|(a, b, c)| [a, b, c])
}

/// An animation opens with its first picture where it belongs, and nothing around it.
#[tear_pbt::test]
fn webp_animations_open_with_their_first_picture() {
    let place = gens::tuple((gens::u32_range(0..=6), gens::u32_range(0..=6), gens::u32_range(0..=9), gens::u32_range(0..=9)));
    let input = gens::tuple((picture(20), picture(20), place, any_bytes(), u8::arbitrary(), u32::arbitrary()));
    property(input, |cx, (p, next, (x, y, right, below), reserved, flags, background)| {
        let (w, h) = (p.w + 2 * x + right, p.h + 2 * y + below);
        let frame = |p: Picture, x: u32, y: u32, flags: u8| {
            let part = |v: u32| v.to_le_bytes()[..3].to_vec();
            chunk(b"ANMF", &[part(x), part(y), part(p.w - 1), part(p.h - 1), vec![9, 0, 0, flags], chunk(b"note", &reserved), picture_chunk(p)].concat())
        };
        cx.collect(if p.alpha == Alpha::Any { "translucent" } else { "cut out" });
        let file = riff(None, &[
            canvas(2 | flags & 0x10, reserved, w, h),
            chunk(b"ANIM", &[&background.to_le_bytes()[..], &[0, 0]].concat()),
            frame(p, x, y, flags),
            frame(next, 0, 0, 0),
        ]);
        looks_like(&opens(&file), &cropped(&p.image(), -2 * i64::from(x), -2 * i64::from(y), w, h), 1, "the first picture");
    })
    .runs(200)
    .check();
}

/// The picture of a file whose notes say that the camera was held another way.
fn held(image: &Image, orientation: u16) -> Image {
    let (w, h) = (image.width - 1, image.height - 1);
    let (width, height) = if (5..=8).contains(&orientation) { (image.height, image.width) } else { (image.width, image.height) };
    painted(width, height, |x, y| {
        let (x, y) = match orientation {
            2 => (w - x, y),
            3 => (w - x, h - y),
            4 => (x, h - y),
            5 => (y, x),
            6 => (y, h - x),
            7 => (w - y, h - x),
            8 => (w - y, x),
            _ => (x, y),
        };
        pixel(image, x, y)
    })
}

/// Exif notes with some other entries before the orientation.
fn exif(orientation: u16, little: bool, others: &[(u16, u32)], gap: usize) -> Vec<u8> {
    let short = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let long = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
    let mut out = [if little { b"II" } else { b"MM" }, &short(42)[..], &long(8 + gap as u32)].concat();
    out.extend(vec![7; gap]);
    out.extend(short(others.len() as u16 + 1));
    for (tag, value) in others {
        out.extend([&short(tag & 0x10ff)[..], &short(4), &long(1), &long(*value)].concat());
    }
    out.extend([&short(0x112)[..], &short(3), &long(1), &short(orientation), &[0, 0], &[0; 4]].concat());
    out
}

/// Phones store a photo as the sensor saw it and say how to turn it.
#[tear_pbt::test]
fn photos_open_upright() {
    let others = gens::vec(gens::tuple((u16::arbitrary(), u32::arbitrary())), 0..=3);
    let input = gens::tuple((picture(24), gens::constant_from([Format::Png, Format::Jpeg, Format::Webp]), gens::u32_range(0..=9), bool::arbitrary(), others, gens::usize_range(0..=5), bool::arbitrary()));
    property(input, |cx, (p, format, orientation, little, others, gap, named)| {
        let file = encode(p.w, p.h, &p.pixels(), format, 95).unwrap().unwrap();
        let want = held(&opens(&file), orientation as u16);
        let note = exif(orientation as u16, little, &others, gap);
        let named_note = [b"Exif\0\0", &note[..]].concat();
        cx.collect(format!("{format:?}"));
        let noted = match format {
            Format::Jpeg => [&[0xff, 0xd8, 0xff, 0xe1][..], &(named_note.len() as u16 + 2).to_be_bytes(), &named_note, &file[2..]].concat(),
            // The checksum of a note isn't checked.
            Format::Png => [&file[..33], &(note.len() as u32).to_be_bytes(), b"eXIf", &note, &[0; 4], &file[33..]].concat(),
            Format::Webp => riff(None, &[canvas(8, [0; 3], p.w, p.h), file[12..].to_vec(), chunk(b"EXIF", if named { &named_note } else { &note })]),
        };
        same(&opens(&noted), &want, 0, "the upright photo");
        // Cut or odd notes are ignored.
        for at in 0..note.len() {
            let cut = [&[0xff, 0xd8, 0xff, 0xe1][..], &(at as u16 + 8).to_be_bytes(), &named_note[..at + 6], &[0xff, 0xd9]].concat();
            decode(&cut).unwrap();
        }
    })
    .runs(200)
    .check();
}

/// An animated PNG opens as its still picture, for programs that know nothing of the animation.
#[tear_pbt::test]
fn png_animations_open_as_their_still_picture() {
    property(gens::tuple((picture(20), picture(20), bool::arbitrary(), gens::u8_range(0..=2))), |_, (p, next, first, dispose)| {
        let part = |name: &[u8; 4], body: &[u8]| {
            let sum = checksum(&[&name[..], body].concat());
            [&(body.len() as u32).to_be_bytes()[..], name, body, &sum].concat()
        };
        let control = |number: u32, p: Picture| {
            part(b"fcTL", &[number, p.w, p.h, 0, 0].iter().flat_map(|v| v.to_be_bytes()).chain([0, 1, 0, 9, dispose, 0]).collect::<Vec<_>>())
        };
        let still = encode(p.w, p.h, &p.pixels(), Format::Png, 90).unwrap().unwrap();
        let mut file = still[..33].to_vec();
        file.extend(part(b"acTL", &[0, 0, 0, 1 + u8::from(first), 0, 0, 0, 0]));
        if first {
            file.extend(control(0, p));
        }
        file.extend(&still[33..still.len() - 12]);
        file.extend(control(1, next));
        file.extend(part(b"fdAT", &[0, 0, 0, 2, 9, 9]));
        file.extend(&still[still.len() - 12..]);
        same(&opens(&file), &p.image(), 0, "the still picture");
    })
    .runs(100)
    .check();
}

/// Phones append a second picture, a video or both to a photo.
#[tear_pbt::test]
fn what_follows_a_photo_changes_nothing() {
    let part = gens::one_of([
        jpeg().map(|j| j.write().file).label("picture"),
        jpeg().map(|j| { let mut f = j.write().file; f.truncate(f.len() - 2); f }).label("cut picture"),
        gens::bytes_len(1..=60).label("bytes"),
        // What a long video holds by chance.
        gens::constant_from([&[0xff, 0xda][..], &[0xff, 0xd9], &[0xff, 0xda, 0, 8, 1, 1, 0, 0, 63, 0, 1, 2, 3], &[0xff, 0xc4, 0, 3, 0], &[0xff, 0xd0]]).map(<[u8]>::to_vec).label("marker"),
    ]);
    property(gens::tuple((jpeg(), gens::vec(part, 1..=4))), |cx, (j, parts)| {
        let file = j.write().file;
        let more = [&file[..], &parts.concat()].concat();
        let place = |code: u8| more.windows(2).rposition(|two| two == [0xff, code]);
        cx.collect(if place(0xda) > place(0xd9) { "looks cut" } else { "looks whole" });
        same(&opens(&more), &opens(&file), 0, "the photo");
    })
    .cover("looks cut", 20.)
    .runs(200)
    .check();
}

/// The second picture of a file doesn't fill the gaps of a damaged first one.
#[tear_pbt::test]
fn a_damaged_photo_takes_nothing_from_the_next_picture() {
    let damage = gens::vec(gens::tuple((u32::arbitrary(), gens::u8_range(0..=0xfe))), 1..=4);
    property(gens::tuple((jpeg(), jpeg(), damage, gens::usize_range(0..=3))), |cx, (j, next, damage, gap)| {
        if (j.w, j.h) == (next.w, next.h) {
            return;
        }
        let Written { mut file, data, .. } = j.write();
        for (at, to) in damage {
            let at = data + at as usize % (file.len() - 2 - data);
            // Neither a new marker nor a lost one.
            if file[at] != 0xff && file[at - 1] != 0xff {
                file[at] = to;
            }
        }
        let shown = opens(&file);
        cx.collect(if first_difference(&shown, &opens(&j.write().file), 0).is_some() { "damaged" } else { "as before" });
        let both = [&file[..], &vec![0; gap], &next.write().file].concat();
        same(&opens(&both), &shown, 0, "the photo");
    })
    .cover("damaged", 30.)
    .runs(150)
    .check();
}

/// The restart marker is the last thing that arrived: what is missing has the last color, not gray.
#[test]
fn a_cut_after_a_restart_marker_keeps_the_color() {
    let image = Image { width: 16, height: 33, pixels: [240, 240, 240, 255].repeat(16 * 33) };
    let plain = encode(16, 33, &image.pixels, Format::Jpeg, 90).unwrap().unwrap();
    let frame = plain.windows(2).position(|two| two == [0xff, 0xda]).unwrap();
    // A restart after every unit, so the first one ends where its data does.
    let mut file = [&plain[..frame], &[0xff, 0xdd, 0, 4, 0, 1]].concat();
    let data = frame + 2 + usize::from(plain[frame + 3]);
    file.extend(&plain[frame..data]);
    let whole = |more: &[u8]| opens(&[&file[..], &plain[data..plain.len() - 2], more].concat());
    let (without, with) = (whole(&[]), whole(&[0xff, 0xd0]));
    same(&with, &without, 0, "the picture");
}
