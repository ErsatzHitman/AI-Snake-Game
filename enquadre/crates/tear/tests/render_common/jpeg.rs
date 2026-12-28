//! A JPEG writer of every form that cameras and the web use.

use super::painted;
use enquadre_core::render::Image;
use std::{cell::RefCell, collections::BTreeSet, ops::Range};
use tear_pbt::prelude::*;

/// What the four color planes of a JPEG hold.
#[derive(Clone, Copy, Debug, PartialEq, Arbitrary)]
pub enum Colors {
    Gray,
    Ycc,
    Rgb,
    /// Inverted, as Photoshop writes it.
    Cmyk,
}

/// How a progressive file spreads its bits over scans.
#[derive(Clone, Copy, Debug)]
pub struct Steps {
    pub dc_shift: u32,
    pub ac_shift: u32,
    pub split: usize,
}

/// The Huffman tables of a file: with a code for everything, or only for what it uses, as most
/// pictures on the web have them.
#[derive(Clone, Copy, Debug, PartialEq, Arbitrary)]
pub enum Tables {
    Short,
    Long,
    Used,
}

#[derive(Clone, Debug)]
pub struct Jpeg {
    pub w: usize,
    pub h: usize,
    pub colors: Colors,
    pub sampling: [(usize, usize); 4],
    /// Hard edges and noise in the brightness, which is never sampled down.
    pub noise: bool,
    pub base: [i32; 4],
    pub slope: [(i32, i32); 4],
    pub steps: Option<Steps>,
    /// Every plane in a scan of its own.
    pub apart: bool,
    pub interval: usize,
    pub tables: Tables,
    pub wide_tables: bool,
    pub fill: usize,
}

pub fn jpeg() -> Gen<Jpeg> {
    let sampling = gens::constant_from([
        [(1, 1); 4], [(1, 1); 4], [(2, 1), (1, 1), (1, 1), (2, 1)], [(2, 2), (1, 1), (1, 1), (2, 2)], [(1, 2), (1, 1), (1, 1), (1, 2)],
        [(4, 1), (1, 1), (1, 1), (4, 1)], [(2, 2), (2, 1), (1, 2), (2, 2)], [(2, 2), (2, 1), (2, 1), (2, 2)], [(3, 1), (1, 1), (1, 1), (3, 1)], [(4, 2), (1, 1), (1, 1), (4, 2)],
    ]);
    let slope = || gens::tuple((gens::i32_range(-2..=2), gens::i32_range(-2..=2)));
    let steps = gens::tuple((bool::arbitrary(), gens::u32_range(0..=1), gens::u32_range(0..=2), gens::usize_range(1..=63)))
        .map(|(on, dc_shift, ac_shift, split)| on.then_some(Steps { dc_shift, ac_shift, split }));
    let look = gens::tuple((bool::arbitrary(), gens::vec(gens::i32_range(20..=235), 4..=4), gens::vec(slope(), 4..=4)));
    let form = gens::tuple((bool::arbitrary(), gens::frequency([(1, gens::constant(0)), (1, gens::usize_range(1..=9))]), Tables::arbitrary(), bool::arbitrary(), gens::usize_range(0..=2)));
    gens::tuple((gens::usize_range(1..=50), gens::usize_range(1..=50), Colors::arbitrary(), sampling, look, steps, form)).map(
        |(w, h, colors, sampling, (noise, base, slope), steps, (apart, interval, tables, wide_tables, fill))| Jpeg {
            w, h, colors, noise, steps, apart, interval, tables, wide_tables, fill,
            sampling: if colors == Colors::Ycc { sampling } else { [(1, 1); 4] },
            base: base.try_into().unwrap(),
            slope: slope.try_into().unwrap(),
        },
    )
}

/// The order in which a block's 64 frequencies are written.
fn zigzag() -> [usize; 64] {
    let mut all: Vec<usize> = (0..64).collect();
    all.sort_by_key(|i| {
        let (x, y) = (i % 8, i / 8);
        (x + y, if (x + y) % 2 == 0 { x } else { y })
    });
    all.try_into().unwrap()
}

/// The frequencies of a block of samples.
fn transformed(block: &[f64; 64]) -> [i32; 64] {
    let wave = |x: usize, u: usize| {
        let scale = if u == 0 { 0.125f64.sqrt() } else { 0.5 };
        scale * ((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI / 16.).cos()
    };
    let mut rows = [0f64; 64];
    for y in 0..8 {
        for u in 0..8 {
            rows[y * 8 + u] = (0..8).map(|x| block[y * 8 + x] * wave(x, u)).sum();
        }
    }
    zigzag().map(|at| {
        let (u, v) = (at % 8, at / 8);
        (0..8).map(|y| rows[y * 8 + u] * wave(y, v)).sum::<f64>().round() as i32
    })
}

struct Codes {
    counts: [u8; 16],
    symbols: Vec<u8>,
    used: RefCell<BTreeSet<u8>>,
}

impl Codes {
    fn new(symbols: Range<u16>, long: bool) -> Self {
        let mut counts = [0; 16];
        let symbols: Vec<u8> = symbols.map(|v| v as u8).rev().collect();
        match (symbols.len(), long) {
            (12, false) => counts[3] = 12,
            (12, true) => counts[..12].fill(1),
            (_, false) => (counts[7], counts[8]) = (254, 2),
            (_, true) => {
                counts[..8].fill(1);
                counts[15] = 248;
            }
        }
        Self { counts, symbols, used: RefCell::default() }
    }

    /// Only the symbols that this table was asked for.
    fn small(&self) -> Self {
        let symbols: Vec<u8> = self.used.borrow().iter().copied().collect();
        let mut counts = [0; 16];
        // The code of all ones stays free.
        let at = (usize::BITS - symbols.len().leading_zeros()) as usize;
        counts[at.max(1) - 1] = symbols.len() as u8;
        Self { counts, symbols, used: RefCell::default() }
    }

    fn code(&self, symbol: u8) -> (u32, u32) {
        self.used.borrow_mut().insert(symbol);
        let at = self.symbols.iter().position(|s| *s == symbol).unwrap();
        let (mut code, mut seen) = (0u32, 0);
        for (i, count) in self.counts.iter().enumerate() {
            if at < seen + usize::from(*count) {
                return (code + (at - seen) as u32, i as u32 + 1);
            }
            code = (code + u32::from(*count)) << 1;
            seen += usize::from(*count);
        }
        unreachable!()
    }
}

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    held: u32,
    len: u32,
}

impl Bits {
    fn put(&mut self, (value, len): (u32, u32)) {
        for i in (0..len).rev() {
            self.held = self.held << 1 | (value >> i & 1);
            self.len += 1;
            if self.len == 8 {
                self.out.push(self.held as u8);
                if self.held as u8 == 0xff {
                    self.out.push(0);
                }
                (self.held, self.len) = (0, 0);
            }
        }
    }

    fn align(&mut self) {
        while self.len > 0 {
            self.put((1, 1));
        }
    }

    /// A number as its size and then its bits, negative ones less one.
    fn sized(&mut self, codes: &Codes, run: u32, v: i32) {
        let size = 32 - v.unsigned_abs().leading_zeros();
        self.put(codes.code((run << 4 | size) as u8));
        self.put(((if v < 0 { v - 1 } else { v }) as u32 & ((1 << size) - 1), size));
    }
}

/// Blocks without anything more to say, and their correction bits.
#[derive(Default)]
struct Ends {
    run: u32,
    bits: Vec<u32>,
}

impl Ends {
    fn flush(&mut self, bits: &mut Bits, ac: &Codes) {
        if self.run > 0 {
            let size = 31 - self.run.leading_zeros();
            bits.put(ac.code((size << 4) as u8));
            bits.put((self.run & ((1 << size) - 1), size));
            self.bits.drain(..).for_each(|b| bits.put((b, 1)));
            self.run = 0;
        }
    }
}

pub struct Written {
    pub file: Vec<u8>,
    /// Where the first scan's data starts, and where each of its units ends.
    pub data: usize,
    pub units: Vec<usize>,
}

impl Jpeg {
    pub fn planes(&self) -> usize {
        match self.colors {
            Colors::Gray => 1,
            Colors::Cmyk => 4,
            _ => 3,
        }
    }

    pub fn most(&self) -> (usize, usize) {
        let used = &self.sampling[..self.planes()];
        (used.iter().map(|s| s.0).max().unwrap(), used.iter().map(|s| s.1).max().unwrap())
    }

    /// The sample of a plane at a place in the picture.
    fn sample(&self, plane: usize, x: f64, y: f64) -> f64 {
        let (dx, dy) = self.slope[plane];
        let even = f64::from(self.base[plane]) + f64::from(dx) * x + f64::from(dy) * y;
        let whole = self.sampling[plane] == self.most();
        let rough = if whole && self.noise { f64::from(((x as i32 * 37) ^ (y as i32 * 91)) % 61 - 30) } else { 0. };
        (even + rough).round().clamp(0., 255.)
    }

    pub fn image(&self) -> Image {
        painted(self.w as u32, self.h as u32, |x, y| {
            let v = [0, 1, 2, 3].map(|i| self.sample(i, f64::from(x), f64::from(y)));
            let byte = |v: f64| v.round().clamp(0., 255.) as u8;
            let [r, g, b] = match self.colors {
                Colors::Gray => [v[0]; 3],
                Colors::Rgb => [v[0], v[1], v[2]],
                Colors::Cmyk => [v[0] * v[3] / 255., v[1] * v[3] / 255., v[2] * v[3] / 255.],
                Colors::Ycc => {
                    let (y, cb, cr) = (v[0], v[1] - 128., v[2] - 128.);
                    [y + 1.402 * cr, y - 0.344_136 * cb - 0.714_136 * cr, y + 1.772 * cb]
                }
            };
            [byte(r), byte(g), byte(b), 255]
        })
    }

    /// Units across and down that hold every plane.
    fn grid(&self) -> (usize, usize) {
        let (across, down) = self.most();
        (self.w.div_ceil(across * 8), self.h.div_ceil(down * 8))
    }

    /// The blocks of a plane, row by row, and how many are in a row.
    fn blocks(&self, plane: usize) -> (Vec<[i32; 64]>, usize) {
        let (across, down) = self.sampling[plane];
        let (most_across, most_down) = self.most();
        let (cols, rows) = self.grid();
        let (kx, ky) = (most_across as f64 / across as f64, most_down as f64 / down as f64);
        let mut out = Vec::new();
        for by in 0..rows * down {
            for bx in 0..cols * across {
                let mut block = [0.; 64];
                for (i, v) in block.iter_mut().enumerate() {
                    // The middle of the pixels that the sample stands for.
                    let at = |i: usize, k: f64| (i as f64 + 0.5) * k - 0.5;
                    *v = self.sample(plane, at(bx * 8 + i % 8, kx), at(by * 8 + i / 8, ky)) - 128.;
                }
                out.push(transformed(&block));
            }
        }
        (out, cols * across)
    }

    pub fn write(&self) -> Written {
        let long = self.tables == Tables::Long;
        let (dc, ac) = (Codes::new(0..12, long), Codes::new(0..256, long));
        let out = self.write_with(&dc, &ac);
        if self.tables == Tables::Used { self.write_with(&dc.small(), &ac.small()) } else { out }
    }

    fn write_with(&self, dc: &Codes, ac: &Codes) -> Written {
        let planes = self.planes();
        let blocks: Vec<_> = (0..planes).map(|i| self.blocks(i)).collect();
        let mut out = vec![0xff, 0xd8];
        let segment = |out: &mut Vec<u8>, code: u8, body: &[u8]| {
            out.extend(vec![0xff; self.fill + 1]);
            out.push(code);
            out.extend((body.len() as u16 + 2).to_be_bytes());
            out.extend(body);
        };
        match self.colors {
            Colors::Rgb | Colors::Cmyk => segment(&mut out, 0xee, b"Adobe\0\x64\0\0\0\0\0"),
            _ => segment(&mut out, 0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"),
        }
        let ones = if self.wide_tables { [&[0x10][..], &[0, 1].repeat(64)].concat() } else { [&[0][..], &[1; 64]].concat() };
        segment(&mut out, 0xdb, &ones);
        let mut frame = vec![8];
        frame.extend((self.h as u16).to_be_bytes());
        frame.extend((self.w as u16).to_be_bytes());
        frame.push(planes as u8);
        for i in 0..planes {
            frame.extend([i as u8 + 1, (self.sampling[i].0 << 4 | self.sampling[i].1) as u8, 0]);
        }
        segment(&mut out, if self.steps.is_some() { 0xc2 } else { 0xc0 }, &frame);
        for (id, codes) in [(0, dc), (0x10, ac)] {
            segment(&mut out, 0xc4, &[&[id][..], &codes.counts, &codes.symbols].concat());
        }
        if self.interval > 0 {
            segment(&mut out, 0xdd, &(self.interval as u16).to_be_bytes());
        }
        // Which planes, the first and last frequency, and the shift before and now.
        let mut scans = Vec::new();
        let groups: Vec<Vec<usize>> = if self.apart { (0..planes).map(|i| vec![i]).collect() } else { vec![(0..planes).collect()] };
        if let Some(steps) = self.steps {
            scans.extend(groups.iter().map(|g| (g.clone(), 0, 0, 0, steps.dc_shift)));
            for i in 0..planes {
                for (from, to) in [(1, steps.split), (steps.split + 1, 63)] {
                    if from <= to {
                        scans.push((vec![i], from, to, 0, steps.ac_shift));
                    }
                }
            }
            if steps.dc_shift == 1 {
                scans.extend(groups.iter().map(|g| (g.clone(), 0, 0, 1, 0)));
            }
            for shift in (0..steps.ac_shift).rev() {
                scans.extend((0..planes).map(|i| (vec![i], 1, 63, shift + 1, shift)));
            }
        } else {
            scans.extend(groups.iter().map(|g| (g.clone(), 0, 63, 0, 0)));
        }
        let (mut data, mut units) = (0, vec![]);
        for (group, from, to, before, shift) in scans {
            let mut head = vec![group.len() as u8];
            group.iter().for_each(|i| head.extend([*i as u8 + 1, 0]));
            head.extend([from as u8, to as u8, (before << 4 | shift) as u8]);
            segment(&mut out, 0xda, &head);
            let start = out.len();
            let mut bits = Bits::default();
            let (mut last, mut ends) = ([0; 4], Ends::default());
            let mut marks = vec![];
            let alone = group.len() == 1;
            let (across, down) = self.sampling[group[0]];
            let (most_across, most_down) = self.most();
            let (cols, rows) = if alone {
                ((self.w * across).div_ceil(most_across * 8), (self.h * down).div_ceil(most_down * 8))
            } else {
                self.grid()
            };
            for unit in 0..cols * rows {
                if self.interval > 0 && unit > 0 && unit % self.interval == 0 {
                    ends.flush(&mut bits, ac);
                    bits.align();
                    bits.out.extend([0xff, 0xd0 + (unit / self.interval - 1) as u8 % 8]);
                    last = [0; 4];
                }
                for &plane in &group {
                    let (blocks, row) = &blocks[plane];
                    let (across, down) = if alone { (1, 1) } else { self.sampling[plane] };
                    for i in 0..across * down {
                        let at = (unit / cols * down + i / across) * row + unit % cols * across + i % across;
                        let block = &blocks[at];
                        if from == 0 {
                            let v = block[0] >> shift;
                            if before > 0 {
                                bits.put((v as u32 & 1, 1));
                            } else {
                                bits.sized(dc, 0, v - last[plane]);
                                last[plane] = v;
                            }
                        }
                        if to == 0 {
                            continue;
                        }
                        let low = from.max(1);
                        if before > 0 {
                            refine(block, low..to + 1, shift, &mut bits, &mut ends, ac);
                            continue;
                        }
                        let mut run = 0;
                        for &v in &block[low..=to] {
                            let v = v.signum() * (v.abs() >> shift);
                            if v == 0 {
                                run += 1;
                                continue;
                            }
                            ends.flush(&mut bits, ac);
                            while run > 15 {
                                bits.put(ac.code(0xf0));
                                run -= 16;
                            }
                            bits.sized(ac, run, v);
                            run = 0;
                        }
                        if run > 0 {
                            ends.run += 1;
                            if self.steps.is_none() || ends.run == 0x7fff {
                                ends.flush(&mut bits, ac);
                            }
                        }
                    }
                }
                // The unit's last bit may be in a byte that isn't out yet.
                marks.push(start + bits.out.len() + usize::from(bits.len > 0));
            }
            ends.flush(&mut bits, ac);
            bits.align();
            if data == 0 {
                (data, units) = (start, marks);
            }
            out.extend(&bits.out);
        }
        out.extend([0xff, 0xd9]);
        Written { file: out, data, units }
    }

    pub fn name(&self) -> String {
        format!("{:?} {}{}", self.colors, if self.steps.is_some() { "progressive" } else { "plain" }, if self.apart { " apart" } else { "" })
    }

    pub fn is_sampled(&self) -> bool {
        self.sampling[..self.planes()].iter().any(|s| *s != self.most())
    }
}

/// One more bit for numbers that have some, and new ones that had none so far.
fn refine(block: &[i32; 64], at: Range<usize>, shift: u32, bits: &mut Bits, ends: &mut Ends, ac: &Codes) {
    let v = |k: usize| block[k].unsigned_abs() >> shift;
    let last = at.clone().rev().find(|k| v(*k) == 1).unwrap_or(0);
    let (mut run, mut more) = (0, vec![]);
    for k in at {
        if v(k) == 0 {
            run += 1;
            continue;
        }
        while run > 15 && k <= last {
            ends.flush(bits, ac);
            bits.put(ac.code(0xf0));
            run -= 16;
            more.drain(..).for_each(|b| bits.put((b, 1)));
        }
        if v(k) > 1 {
            more.push(v(k) & 1);
            continue;
        }
        ends.flush(bits, ac);
        bits.put(ac.code((run << 4 | 1) as u8));
        bits.put((u32::from(block[k] > 0), 1));
        more.drain(..).for_each(|b| bits.put((b, 1)));
        run = 0;
    }
    if run > 0 || !more.is_empty() {
        ends.run += 1;
        ends.bits.extend(more);
    }
}
