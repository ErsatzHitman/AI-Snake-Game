//! HDR tone mapping and the sound files.

use enquadre_core::media::{Channels, Cue, Rotation, SAMPLE_RATE, TargetRegion, Texture, WAV_HEADER, tonemap_scrgb, wav_duration};
use std::{sync::OnceLock, time::Duration};
use tear_pbt::prelude::*;

const ROTATIONS: [Rotation; 4] = [Rotation::Identity, Rotation::Rotate90, Rotation::Rotate180, Rotation::Rotate270];

/// The nearest half-precision number to a small positive one.
fn half(v: f64) -> u16 {
    let exponent = v.log2().floor().clamp(-14., 15.);
    let steps = (v / 2f64.powf(exponent - 10.)).round_ties_even();
    // Ten bits of fraction below the exponent; a carry moves into it.
    let biased = if steps < 1024. { 0. } else { (exponent + 14.) * 1024. };
    (biased + steps) as u16
}

fn linear(level: u8) -> f64 {
    let c = f64::from(level) / 255.;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

type Pixel = [u16; 4];

fn bytes(pixels: &[Pixel], width: usize, slack: usize) -> (Vec<u8>, usize) {
    let mut out = Vec::new();
    for row in pixels.chunks(width) {
        out.extend(row.as_flattened().iter().flat_map(|v| v.to_le_bytes()));
        out.extend(vec![0xee; slack]);
    }
    (out, width * 8 + slack)
}

fn alone(width: u32, height: u32) -> TargetRegion {
    TargetRegion {
        desktop_left: 0, desktop_top: 0, desktop_width: width, desktop_height: height,
        monitor_left: 0, monitor_top: 0, monitor_width: width, monitor_height: height,
    }
}

/// Maps an upright picture that fills its desktop.
fn mapped(pixels: &[Pixel], width: u32, scale: f32) -> Vec<u8> {
    let height = pixels.len() as u32 / width;
    let (bytes, row_pitch) = bytes(pixels, width as usize, 0);
    let mut out = vec![7; pixels.len() * 4];
    let texture = Texture { bytes: &bytes, row_pitch, width, height, rotation: Rotation::Identity };
    prop_assert!(tonemap_scrgb(texture, scale, alone(width, height), Channels::Rgba, &mut out).unwrap());
    out
}

/// Evenly spread light: a float range prefers small numbers.
fn light(max: u32) -> Gen<f64> {
    gens::u32_range(0..=max * 100).map(|v| f64::from(v) / 100.)
}

/// Colors from black to far above the paper white, and halves that aren't colors.
fn channel() -> Gen<u16> {
    gens::frequency([(4, light(1).map(half)), (2, light(130).map(half)), (1, u16::arbitrary()), (1, gens::constant_from([0x7c00, 0xfc00, 0x7e00, 0x8000, 0x7bff, 0xfbff, 1]))])
}

fn pixels(max: usize) -> Gen<Vec<Pixel>> {
    gens::vec(gens::tuple((channel(), channel(), channel(), u16::arbitrary())).map(|(r, g, b, a)| [r, g, b, a]), 1..=max)
}

/// An ordinary desktop comes out as it went in, whatever the brightness slider says.
#[tear_pbt::test]
fn plain_colors_survive_hdr() {
    let input = gens::tuple((gens::vec(gens::tuple((u8::arbitrary(), u8::arbitrary(), u8::arbitrary())), 1..=80), gens::f32_range(1. ..=6.)));
    property(input, |_, (colors, scale)| {
        let encode = |c: u8| half(linear(c) * f64::from(scale));
        let pixels: Vec<Pixel> = colors.iter().map(|&(r, g, b)| [encode(r), encode(g), encode(b), 0x3c00]).collect();
        let want: Vec<u8> = colors.iter().flat_map(|&(r, g, b)| [r, g, b, 255]).collect();
        prop_assert_eq!(mapped(&pixels, pixels.len() as u32, scale), want);
    })
    .runs(300)
    .check();
}

/// Brighter light never comes out darker, grays stay gray and alpha is full.
#[tear_pbt::test]
fn a_gray_ramp_stays_a_ramp() {
    let ramp = gens::vec(gens::frequency([(1, light(130)), (6, light(8))]), 1..=63);
    property(gens::tuple((ramp, gens::f32_range(0.5..=8.))), |cx, (mut ramp, scale)| {
        ramp.sort_by(f64::total_cmp);
        cx.collect(if ramp[ramp.len() - 1] > f64::from(scale) * 1.02 { "highlights" } else { "plain" });
        let pixels: Vec<Pixel> = ramp.iter().map(|&v| [half(v), half(v), half(v), 0]).collect();
        let out = mapped(&pixels, pixels.len() as u32, scale);
        let mut last = 0;
        for (p, v) in out.as_chunks::<4>().0.iter().zip(&ramp) {
            prop_assert!(p[0] == p[1] && p[1] == p[2] && p[3] == 255, "{v}: {p:?}");
            prop_assert!(p[0] >= last, "{v}: {} after {last}", p[0]);
            last = p[0];
        }
    })
    .cover("highlights", 20.)
    .runs(400)
    .check();
}

fn pq(nits: f64) -> f64 {
    let y = (nits / 10_000.).clamp(0., 1.).powf(2610. / 16384.);
    ((3424. / 4096. + 2413. / 128. * y) / (1. + 2392. / 128. * y)).powf(2523. / 32.)
}

fn nits(signal: f64) -> f64 {
    let v = signal.powf(32. / 2523.);
    10_000. * ((v - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * v)).powf(16384. / 2610.)
}

/// The brightest light that counts, leaving out the top one in 2000 pixels, in 128 steps.
fn peak(pixels: &[[f64; 3]], width: usize, scale: f64) -> f64 {
    let height = pixels.len() / width;
    let step = |side: usize| if side >= 64 { 4 } else { 1 };
    let seen: Vec<f64> = (0..height).step_by(step(height)).flat_map(|y| (0..width).step_by(step(width)).map(move |x| y * width + x)).map(|i| pixels[i].iter().copied().fold(0., f64::max)).collect();
    let paper = scale * 80.;
    let mut bins: Vec<i32> = seen.iter().filter(|v| **v > scale * 1.01).map(|v| ((pq(v * 80.) - pq(paper)) / (1. - pq(paper)) * 127.) as i32).collect();
    if bins.len() < (seen.len() / 2000).clamp(1, 16) {
        return paper;
    }
    bins.sort_unstable_by(|a, b| b.cmp(a));
    let bin = bins[(seen.len() / 2000).min(bins.len() - 1)] + 1;
    nits(pq(paper) + f64::from(bin) / 128. * (1. - pq(paper)))
}

/// Highlights roll off as ITU-R BT.2390 says, and keep their color.
#[tear_pbt::test]
fn highlights_follow_the_standard() {
    let bright = || gens::frequency([(6, light(4)), (1, light(20)), (1, light(125))]);
    let pixel = gens::frequency([
        (6, gens::tuple((bright(), bright(), bright())).map(|(r, g, b)| [r, g, b])),
        // Colors that sRGB doesn't have.
        (1, gens::tuple((bright(), light(1))).map(|(a, b)| [-b / 4., a, b])),
    ]);
    let input = gens::tuple((gens::vec(pixel, 1..=40), gens::usize_range(1..=100), gens::usize_range(1..=100), gens::u32_range(5..=60).map(|v| v as f32 / 10.), gens::usize_range(0..=9)));
    property(input, |cx, (colors, width, height, scale, sparks)| {
        let at = |i: usize| (i * 7 + i / width * 3) % colors.len();
        let mut light: Vec<[f64; 3]> = (0..width * height).map(|i| colors[at(i)]).collect();
        // A few pixels brighter than all others don't count in a large picture. Every fourth is looked at.
        for i in 0..sparks {
            let (x, y) = (i * 28 % width / 4 * 4, i * 20 % height / 4 * 4);
            light[y * width + x] = [110.; 3];
        }
        let halves = |v: f64| if v < 0. { half(-v) | 0x8000 } else { half(v) };
        let pixels: Vec<Pixel> = light.iter().map(|c| [halves(c[0]), halves(c[1]), halves(c[2]), 0x3c00]).collect();
        let out = mapped(&pixels, width as u32, scale);
        let paper = f64::from(scale) * 80.;
        let peak = peak(&light, width, f64::from(scale));
        cx.collect(if peak > paper * 1.005 { "highlights" } else { "plain" });
        cx.collect(if width.max(height) >= 64 { "sampled" } else { "small" });
        let (top, most) = (pq(peak), pq(paper) / pq(peak));
        let knee = 1.5 * most - 0.5;
        let rolled = |v: f64| {
            let e = pq(v) / top;
            if peak <= paper * 1.005 {
                return v;
            }
            if e >= 1. {
                return paper;
            }
            if e <= knee {
                return v;
            }
            let t = (e - knee) / (1. - knee);
            let (t2, t3) = (t * t, t * t * t);
            nits(((2. * t3 - 3. * t2 + 1.) * knee + (t3 - 2. * t2 + t) * (1. - knee) + (3. * t2 - 2. * t3) * most) * top)
        };
        for (c, got) in light.iter().zip(out.as_chunks::<4>().0) {
            let max = c.iter().copied().fold(0., f64::max);
            let factor = if max > 0. { rolled(max * 80.) / paper / max } else { 0. };
            let mut c = c.map(|v| v * factor);
            let low = c.iter().copied().fold(0., f64::min);
            if low < 0. {
                let gray = (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]).max(0.);
                c = c.map(|v| gray + (v - gray) * gray / (gray - low));
            }
            for (v, got) in c.into_iter().zip(got) {
                let v = v.clamp(0., 1.);
                let want = 255. * if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1. / 2.4) - 0.055 };
                prop_assert!((want - f64::from(*got)).abs() <= 1.6, "{got} for {want}");
            }
        }
    })
    .cover("highlights", 40.)
    .cover("sampled", 20.)
    .runs(200)
    .check();
}

/// A turned monitor's texture gives the picture an upright one gives.
#[tear_pbt::test]
fn turned_monitors_come_out_upright() {
    let input = gens::tuple((pixels(60), gens::usize_range(1..=12), gens::usize_range(0..=3), gens::usize_range(0..=9), gens::f32_range(1. ..=6.)));
    property(input, |_, (mut pixels, width, turn, slack, scale)| {
        let width = width.min(pixels.len());
        let height = pixels.len() / width;
        pixels.truncate(width * height);
        let (tw, th) = if turn % 2 == 1 { (height, width) } else { (width, height) };
        // Where the panel keeps the pixel that shows at (x, y).
        let place = |x: usize, y: usize| match turn {
            0 => (x, y),
            1 => (y, th - 1 - x),
            2 => (tw - 1 - x, th - 1 - y),
            _ => (tw - 1 - y, x),
        };
        let mut panel = vec![[0; 4]; pixels.len()];
        for y in 0..height {
            for x in 0..width {
                let (tx, ty) = place(x, y);
                panel[ty * tw + tx] = pixels[y * width + x];
            }
        }
        let (bytes, row_pitch) = bytes(&panel, tw, slack);
        let texture = Texture { bytes: &bytes, row_pitch, width: tw as u32, height: th as u32, rotation: ROTATIONS[turn] };
        let mut out = vec![0; pixels.len() * 4];
        prop_assert!(tonemap_scrgb(texture, scale, alone(width as u32, height as u32), Channels::Rgba, &mut out).unwrap());
        prop_assert_eq!(out, mapped(&pixels, width as u32, scale));
    })
    .runs(300)
    .check();
}

/// Only the monitor's own rectangle of the desktop changes, in either byte order.
#[tear_pbt::test]
fn a_monitor_fills_its_place_on_the_desktop() {
    let i = || gens::i32_range(-5..=5);
    let input = gens::tuple((pixels(60), gens::usize_range(1..=12), i(), i(), i(), i(), gens::usize_range(1..=20), gens::usize_range(1..=20)));
    property(input, |cx, (mut pixels, width, dl, dt, ml, mt, dw, dh)| {
        let width = width.min(pixels.len());
        let height = pixels.len() / width;
        pixels.truncate(width * height);
        let alone = mapped(&pixels, width as u32, 2.);
        let region = TargetRegion {
            desktop_left: dl, desktop_top: dt, desktop_width: dw as u32, desktop_height: dh as u32,
            monitor_left: ml, monitor_top: mt, monitor_width: width as u32, monitor_height: height as u32,
        };
        let (bytes, row_pitch) = bytes(&pixels, width, 0);
        let texture = Texture { bytes: &bytes, row_pitch, width: width as u32, height: height as u32, rotation: Rotation::Identity };
        for channels in [Channels::Rgba, Channels::Bgra] {
            let mut out = vec![7; dw * dh * 4];
            prop_assert!(tonemap_scrgb(texture, 2., region, channels, &mut out).unwrap());
            let mut seen = 0;
            for (i, got) in out.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = ((i % dw) as i32 + dl - ml, (i / dw) as i32 + dt - mt);
                let want = if x >= 0 && y >= 0 && x < width as i32 && y < height as i32 {
                    seen += 1;
                    let at = (y as usize * width + x as usize) * 4;
                    let [r, g, b, a]: [u8; 4] = alone[at..at + 4].try_into().unwrap();
                    if channels == Channels::Bgra { [b, g, r, a] } else { [r, g, b, a] }
                } else {
                    [7; 4]
                };
                prop_assert_eq!(*got, want, "at {i}");
            }
            cx.collect(if seen == 0 { "elsewhere" } else if seen == width * height { "all" } else { "a part" });
        }
    })
    .cover("a part", 10.)
    .runs(300)
    .check();
}

/// A driver can say anything.
#[tear_pbt::test]
fn no_texture_can_crash_the_tone_mapping() {
    let side = || gens::frequency([(6, gens::u32_range(0..=9)), (1, gens::constant_from([u32::MAX, 1 << 31, 1 << 16]))]);
    let place = || gens::frequency([(4, gens::i32_range(-9..=9)), (1, gens::constant_from([i32::MIN, i32::MAX]))]);
    let scale = || gens::frequency([(3, gens::f32_range(0. ..=9.)), (1, gens::f32().allow_nan(true).allow_infinity(true))]);
    let region = gens::tuple((gens::tuple((place(), place(), side(), side())), gens::tuple((place(), place(), side(), side())), bool::arbitrary()));
    let input = gens::tuple((
        gens::bytes_len(0..=300),
        gens::frequency([(6, gens::constant(0)), (3, gens::usize_range(0..=90)), (1, gens::constant_from([usize::MAX, 1 << 63]))]),
        gens::tuple((side(), side(), gens::usize_range(0..=3))),
        scale(),
        region,
        gens::option(gens::usize_range(0..=400)),
    ));
    property(input, |cx, (mut bytes, row_pitch, (width, height, turn), sdr_scale, (d, m, fits), len)| {
        let rotation = ROTATIONS[turn];
        let (mw, mh) = if !fits { (m.2, m.3) } else if turn % 2 == 1 { (height, width) } else { (width, height) };
        let region = TargetRegion {
            desktop_left: d.0, desktop_top: d.1, desktop_width: d.2, desktop_height: d.3,
            monitor_left: m.0, monitor_top: m.1, monitor_width: mw, monitor_height: mh,
        };
        // Often what fits, so that the lies get past the first checks one at a time.
        let area = |w: u32, h: u32, size: usize| (w as usize).saturating_mul(h as usize).saturating_mul(size).min(5000);
        let row_pitch = if row_pitch == 0 { width as usize * 8 } else { row_pitch };
        if bytes.len() % 4 != 0 {
            let some: Vec<u8> = bytes.clone();
            bytes = some.into_iter().cycle().take(area(width, height, 8)).collect();
        }
        let mut out = vec![7; len.unwrap_or(area(d.2, d.3, 4))];
        let texture = Texture { bytes: &bytes, row_pitch, width, height, rotation };
        let done = tonemap_scrgb(texture, sdr_scale, region, Channels::Rgba, &mut out).unwrap();
        cx.collect(if done { "mapped" } else { "refused" });
        if !done {
            prop_assert!(out.iter().all(|v| *v == 7), "a refusal writes nothing");
        }
    })
    .cover("mapped", 3.)
    .runs(1500)
    .check();
}

fn cues() -> &'static [Vec<u8>; 2] {
    static CUES: OnceLock<[Vec<u8>; 2]> = OnceLock::new();
    CUES.get_or_init(|| [Cue::Shutter, Cue::Done].map(|cue| cue.wav().unwrap()))
}

/// Reads the header the way a player does.
#[test]
fn cues_are_clean_wav_files() {
    for wav in cues() {
        let word = |at: usize| u32::from_le_bytes(wav[at..at + 4].try_into().unwrap());
        let short = |at: usize| u16::from_le_bytes(wav[at..at + 2].try_into().unwrap());
        assert_eq!((&wav[..4], &wav[8..16], &wav[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        assert_eq!((word(4) as usize, word(16), short(20), short(22)), (wav.len() - 8, 16, 1, 2));
        assert_eq!((word(24), word(28), short(32), short(34)), (SAMPLE_RATE, SAMPLE_RATE * 4, 4, 16));
        assert_eq!(word(40) as usize, wav.len() - WAV_HEADER);
        let samples: Vec<i32> = wav[WAV_HEADER..].as_chunks::<2>().0.iter().map(|s| i32::from(i16::from_le_bytes(*s))).collect();
        let peak = samples.iter().map(|s| s.abs()).max().unwrap();
        assert!((1000..32_767).contains(&peak), "peak {peak}");
        // Neither end clicks.
        assert!(samples[..2].iter().chain(&samples[samples.len() - 2..]).all(|s| s.abs() < 400), "{:?}", &samples[samples.len() - 2..]);
        assert_eq!(Cue::Shutter.wav().unwrap(), cues()[0], "the same every time");
    }
}

#[tear_pbt::test]
fn any_file_has_a_duration(bytes: Vec<u8>, cut: u32) {
    let whole = &cues()[1];
    for wav in [&bytes[..], &whole[..cut as usize % (whole.len() + 1)]] {
        let frames = wav.len().saturating_sub(WAV_HEADER) as u64 / 4;
        prop_assert_eq!(wav_duration(wav).unwrap(), Duration::from_micros(frames * 1_000_000 / u64::from(SAMPLE_RATE)));
    }
}
