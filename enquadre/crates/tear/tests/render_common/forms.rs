//! PNG and BMP files of the forms that the encoders in `image` never write, and animated WebP files.

use super::*;

/// Bytes that look random, from a seed.
pub fn noise(seed: u32) -> impl FnMut() -> u8 {
    let mut state = u64::from(seed) | 1 << 40;
    move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 24) as u8
    }
}

#[derive(Clone, Debug)]
pub struct Png {
    pub w: u32,
    pub h: u32,
    /// Color type and bit depth.
    pub form: (u8, u8),
    pub interlaced: bool,
    /// How many colors the palette has, and whether one color or some entries are clear.
    pub colors: u32,
    pub clear: bool,
    /// The length of an `IDAT` chunk and a stored block.
    pub cut: usize,
    pub seed: u32,
}

pub fn png() -> Gen<Png> {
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
    pub fn write(&self) -> (Vec<u8>, Image) {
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

pub fn chunk(file: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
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
pub fn zlib(data: &[u8], size: usize) -> Vec<u8> {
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

/// Bitmaps with run lengths, short headers, headers with only masks and a gap before the pixels.
#[derive(Clone, Debug)]
pub struct Bmp {
    pub picture: Picture,
    pub bits: u16,
    /// 12 for OS/2, 40, or 52 and 56 with masks.
    pub header: u32,
    pub packed: bool,
    pub gap: usize,
    /// What a run is cut to.
    pub run: usize,
}

pub fn bmp() -> Gen<Bmp> {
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

    pub fn image(&self) -> Image {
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
    pub fn write(&self) -> (Vec<u8>, Vec<u8>) {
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

    /// The file, with `gap` bytes before the pixels.
    pub fn file(&self) -> Vec<u8> {
        let (head, data) = self.write();
        let start = 14 + head.len() + self.gap;
        let mut file = b"BM".to_vec();
        file.extend([(start + data.len()) as u32, 0, start as u32].map(u32::to_le_bytes).as_flattened());
        [&file[..], &head, &vec![0x55; self.gap], &data].concat()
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

/// A part of a WebP file.
pub fn webp_chunk(name: &[u8; 4], body: &[u8]) -> Vec<u8> {
    [&name[..], &(body.len() as u32).to_le_bytes(), body, if body.len() % 2 == 1 { &[0] } else { &[] }].concat()
}

/// A WebP file that shows `file` and then `next`, each as large as the first.
pub fn animated(w: u32, h: u32, file: &[u8], next: &[u8]) -> Vec<u8> {
    let part = |v: u32| v.to_le_bytes()[..3].to_vec();
    let size = [part(w - 1), part(h - 1)].concat();
    let frame = |file: &[u8]| {
        // The picture's own chunks, without the canvas that only some files have.
        let from = if file[12..16] == *b"VP8X" { 30 } else { 12 };
        webp_chunk(b"ANMF", &[&[0; 6], &size[..], &[9, 0, 0, 2], &file[from..]].concat())
    };
    let body = [webp_chunk(b"VP8X", &[&[0x12, 0, 0, 0], &size[..]].concat()), webp_chunk(b"ANIM", &[0; 6]), frame(file), frame(next)].concat();
    [b"RIFF", &(body.len() as u32 + 4).to_le_bytes()[..], b"WEBP", &body].concat()
}
