//! Damaged files: what the original's decoder still opens, the core opens too.

mod render_common;

use enquadre_core::render::{Format, Image, decode, encode};
use image::ImageFormat;
use render_common::{damage::*, forms::*, jpeg::*, *};
use std::sync::Mutex;
use tear_pbt::prelude::*;

fn file() -> Gen<Vec<u8>> {
    let own = gens::tuple((picture(40), gens::constant_from(Format::ALL))).map(|(p, f)| encode(p.w, p.h, &p.pixels(), f, 80).unwrap().unwrap());
    let theirs = gens::tuple((picture(40), gens::constant_from([ImageFormat::Png, ImageFormat::Bmp]))).map(|(p, f)| {
        let mut out = std::io::Cursor::new(vec![]);
        image::RgbaImage::from_raw(p.w, p.h, p.pixels()).unwrap().write_to(&mut out, f).unwrap();
        out.into_inner()
    });
    let lossy = || FILES[..2].iter().map(|(_, f)| (23, 17, f.to_vec()));
    let moving = gens::one_of([
        gens::constant_from(lossy().collect::<Vec<_>>()),
        picture(40).map(|p| (p.w, p.h, encode(p.w, p.h, &p.pixels(), Format::Webp, 90).unwrap().unwrap())),
    ]).map(|(w, h, file)| animated(w, h, &file, &file));
    gens::frequency([
        (1, png().map(|p| p.write().0)),
        (1, bmp().map(|b| b.file())),
        (1, moving),
        (2, own),
        (1, theirs),
        (2, gens::constant_from(FILES).map(|(_, f)| f.to_vec())),
        (3, jpeg().map(|j| j.write().file)),
    ])
}

/// The share of the picture that still looks right.
fn intact(got: Option<&Image>, whole: &Image) -> f64 {
    let Some(got) = got.filter(|got| (got.width, got.height) == (whole.width, whole.height)) else { return 0. };
    let right = |a: &[u8], b: &[u8]| {
        // The original fills what is lost with this gray.
        let lost = a[..3] == [128; 3] && a != b;
        !lost && a[3].abs_diff(b[3]) <= 24 && (b[3] == 0 || (0..3).all(|i| a[i].abs_diff(b[i]) <= 24))
    };
    let count = got.pixels.chunks(4).zip(whole.pixels.chunks(4)).filter(|(a, b)| right(a, b)).count();
    count as f64 / (whole.pixels.len() / 4) as f64
}

/// The core opens a damaged picture that the original opened and shows at least as much of it.
#[tear_pbt::test]
fn a_damaged_file_shows_as_much_as_in_the_original() {
    let shown = Mutex::new([(0., 0.); 2]);
    property(gens::tuple((file(), Damage::arbitrary())), |cx, (file, damage)| {
        let bad = damaged(&file, &[damage]);
        let Ok(kind) = image::guess_format(&bad) else { return };
        if is_slow(&bad) || kind == ImageFormat::Gif {
            return;
        }
        let whole = decode(&file).unwrap().unwrap();
        // Its WebP decoder panics on some.
        let theirs = std::panic::catch_unwind(|| image::load_from_memory(&bad).ok()).ok().flatten().map(|i| {
            let i = i.into_rgba8();
            Image { width: i.width(), height: i.height(), pixels: i.into_raw() }
        });
        let ours = decode(&bad).unwrap();
        let (a, b) = (intact(ours.as_ref(), &whole), intact(theirs.as_ref(), &whole));
        cx.collect(format!("{kind:?} {}", if b == 0. { "lost" } else if b > 0.98 { "whole" } else { "partly" }));
        // The core reads no picture with more pixels.
        let refused = ours.is_none() && theirs.is_some_and(|i| i.width as u64 * i.height as u64 <= 67_108_864);
        let by_total = matches!(kind, ImageFormat::Jpeg | ImageFormat::WebP);
        let worse = !by_total && a < b - 0.1;
        prop_assert!(!refused, "the original opens it");
        prop_assert!(!worse, "{a:.2} of the picture is right, {b:.2} in the original");
        // In a JPEG or a WebP both go on with wrong numbers after the damage, and luck decides. A WebP
        // may ask for a prediction that doesn't exist: the core takes black, the original nothing.
        if by_total {
            let total = &mut shown.lock().unwrap()[usize::from(kind == ImageFormat::WebP)];
            total.0 += a;
            total.1 += b;
        }
    })
    .runs(400)
    .check();
    for (ours, theirs) in shown.into_inner().unwrap() {
        println!("{ours} pictures shown, {theirs} in the original");
        assert!(ours >= theirs * 0.99, "{ours} pictures shown, {theirs} in the original");
    }
}

/// Where the segments of a JPEG start, up to the first pixel data.
fn segments(file: &[u8]) -> Vec<usize> {
    let (mut out, mut at) = (vec![2], 2);
    loop {
        while file[at + 1] == 0xff {
            at += 1;
        }
        if file[at + 1] == 0xda {
            return out;
        }
        at += 2 + usize::from(u16::from_be_bytes([file[at + 2], file[at + 3]]));
        out.push(at);
    }
}

/// Some programs leave bytes between the parts of a JPEG that belong to none.
#[tear_pbt::test]
fn stray_bytes_between_the_parts_of_a_jpeg_change_nothing() {
    let stray = gens::vec(gens::u8_range(0..=0xfe), 1..=5);
    property(gens::tuple((jpeg(), gens::usize_range(0..=9), stray)), |cx, (j, at, stray)| {
        let file = j.write().file;
        let places = segments(&file);
        let mut odd = file.clone();
        let at = places[at % places.len()];
        odd.splice(at..at, stray);
        cx.collect(j.name());
        same(&decode(&odd).unwrap().expect("opens"), &decode(&file).unwrap().unwrap(), 0, "the picture");
    })
    .cover("Ycc progressive", 3.)
    .cover("Ycc plain apart", 3.)
    .runs(150)
    .check();
}

/// Rows of a lossless picture come in order, and noise takes as many bytes in each.
#[tear_pbt::test]
fn a_cut_webp_shows_its_start() {
    let noise = picture(24).map(|p| Picture { style: Style::Noise, ..p.opaque().sized(p.w + 40, p.h + 40) });
    property(gens::tuple((noise, gens::usize_range(30..=100))), |cx, (p, percent)| {
        let file = encode(p.w, p.h, &p.pixels(), Format::Webp, 100).unwrap().unwrap();
        let shown = decode(&file[..file.len() * percent / 100]).unwrap().expect("opens");
        let rows = p.h as usize * (percent - 20) / 100;
        cx.collect(if percent < 60 { "early" } else { "late" });
        let len = rows * p.w as usize * 4;
        prop_assert!(shown.pixels[..len] == p.pixels()[..len], "{rows} rows are there");
    })
    .cover("early", 20.)
    .runs(100)
    .check();
}

/// Whatever happened to a file, it opens or it is refused, and soon.
#[tear_pbt::test]
fn badly_damaged_files_open_or_not() {
    property(gens::tuple((file(), gens::vec(Damage::arbitrary(), 2..=5))), |cx, (file, damage)| {
        let bad = damaged(&file, &damage);
        if is_slow(&bad) {
            return;
        }
        let start = std::time::Instant::now();
        let shown = decode(&bad).unwrap();
        prop_assert!(start.elapsed().as_secs() < 5);
        cx.collect(if shown.is_some() { "opens" } else { "refused" });
        prop_assert!(shown.is_none_or(|i| is_whole(&i)));
    })
    .cover("opens", 10.)
    .cover("refused", 10.)
    .runs(300)
    .check();
}
