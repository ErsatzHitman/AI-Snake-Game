//! Files with something wrong in them.

use super::checksum;
use std::io::Cursor;
use tear_pbt::prelude::*;

/// Files that other programs wrote.
pub const FILES: [(&str, &[u8]); 11] = [
    ("lossy.webp", include_bytes!("../pictures/lossy.webp")),
    ("lossy-alpha.webp", include_bytes!("../pictures/lossy-alpha.webp")),
    ("lossless.webp", include_bytes!("../pictures/lossless.webp")),
    ("progressive.jpg", include_bytes!("../pictures/progressive.jpg")),
    ("half-chroma.jpg", include_bytes!("../pictures/half-chroma.jpg")),
    ("gray.jpg", include_bytes!("../pictures/gray.jpg")),
    ("cmyk.jpg", include_bytes!("../pictures/cmyk.jpg")),
    ("interlaced.png", include_bytes!("../pictures/interlaced.png")),
    ("rle8.bmp", include_bytes!("../pictures/rle8.bmp")),
    ("palette.gif", include_bytes!("../pictures/palette.gif")),
    ("animated.gif", include_bytes!("../pictures/animated.gif")),
];

#[derive(Clone, Copy, Debug, Arbitrary)]
pub enum Damage {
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

pub fn damaged(file: &[u8], damage: &[Damage]) -> Vec<u8> {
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
pub fn with_checksums(mut file: Vec<u8>) -> Vec<u8> {
    let mut at = 8;
    while at + 12 <= file.len() {
        let len = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        let Some(end) = at.checked_add(8 + len).filter(|end| end + 4 <= file.len()) else { break };
        let sum = checksum(&file[at + 4..end]);
        file[end..end + 4].copy_from_slice(&sum);
        at = end + 4;
    }
    file
}

/// Whether the file's own header asks for more pixels than a test should wait for.
pub fn is_slow(file: &[u8]) -> bool {
    image::ImageReader::new(Cursor::new(file))
        .with_guessed_format()
        .ok()
        .and_then(|r| r.into_dimensions().ok())
        .is_some_and(|(w, h)| (4_000_000..=67_108_864).contains(&(u64::from(w) * u64::from(h))))
}
