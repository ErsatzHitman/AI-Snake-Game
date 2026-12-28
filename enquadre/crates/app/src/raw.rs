//! Paths that aren't text. The core holds only text, so characters stand in for the odd bytes on the way
//! there and back.

use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

/// Private characters `page` + 0x80..=0xff for the bytes that aren't UTF-8.
pub struct Raw {
    page: u32,
}

fn page(c: char) -> u32 {
    c as u32 >> 8
}

impl Raw {
    /// Characters that `texts` have none of. `None` in the odd case that they have all.
    pub fn apart_from(texts: &[&[u8]]) -> Option<Raw> {
        let has = |free| texts.iter().flat_map(|text| text.utf8_chunks()).any(|chunk| chunk.valid().chars().any(|c| page(c) == free));
        (0xe0..0xf8).find(|&free| !has(free)).map(|page| Raw { page })
    }

    pub fn text(&self, bytes: &[u8]) -> String {
        let mut text = String::with_capacity(bytes.len());
        for chunk in bytes.utf8_chunks() {
            text.push_str(chunk.valid());
            text.extend(chunk.invalid().iter().filter_map(|&byte| char::from_u32(self.page << 8 | u32::from(byte))));
        }
        text
    }

    pub fn bytes(&self, text: &str) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(text.len());
        for c in text.chars() {
            if page(c) == self.page { bytes.push(c as u32 as u8) } else { bytes.extend(c.encode_utf8(&mut [0; 4]).bytes()) }
        }
        bytes
    }

    /// For what the system names. What it has none of may be empty.
    pub fn apart_from_os(texts: &[&OsStr]) -> Option<Raw> {
        let bytes: Vec<_> = texts.iter().map(|text| text.as_bytes()).collect();
        Raw::apart_from(&bytes)
    }

    pub fn os_text(&self, text: impl AsRef<OsStr>) -> String {
        self.text(text.as_ref().as_bytes())
    }

    pub fn os_string(&self, text: &str) -> OsString {
        OsString::from_vec(self.bytes(text))
    }

    pub fn path(&self, text: impl AsRef<OsStr>) -> PathBuf {
        self.os_string(&text.as_ref().to_string_lossy()).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    /// All bytes come back, beside any text, and what is text already stays so.
    #[tear_pbt::test]
    fn bytes_come_back() {
        let bits = gens::one_of(vec![gens::bytes(), gens::constant_from([&b"\xff"[..], b"\xc3", b"\xed\xa0\x80", "é漢👩‍👩‍👧".as_bytes(), "\u{e000}\u{e1ff}\u{f8ff}".as_bytes()]).map(<[u8]>::to_vec)]);
        property(gens::vec(bits, 0..=5).map(|bits| bits.concat()), |cx, bytes| {
            let raw = Raw::apart_from(&[&bytes, "\u{e234}".as_bytes()]).unwrap();
            let text = raw.text(&bytes);
            prop_assert_eq!(raw.bytes(&format!("\u{e234}{text}")), ["\u{e234}".as_bytes(), &bytes].concat());
            cx.collect(if let Ok(plain) = std::str::from_utf8(&bytes) {
                prop_assert_eq!(plain, text);
                "text"
            } else {
                "not text"
            });
        })
        .cover("text", 5.)
        .cover("not text", 20.)
        .check();
    }

    #[test]
    fn no_character_is_left_over() {
        let all: String = (0xe0..0xf8).filter_map(|page| char::from_u32(page << 8)).collect();
        assert!(Raw::apart_from(&[all.as_bytes()]).is_none());
    }
}
