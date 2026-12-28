//! Typing, against a plain string with a caret, and the colors typed into the picker.

mod edit_support;

use edit_support::*;
use enquadre_core::{
    edit::{Action, Command, LOUPE_SPAN, Slider, Span, Tool, loupe, offset_from_utf16, offset_to_utf16, pixel},
    model::{Kind, Rect, pt},
};
use std::ops::Range;
use tear_pbt::prelude::*;

/// Text being typed the slow way: characters, and positions between them.
#[derive(Clone, Debug, Default, PartialEq)]
struct Typed {
    chars: Vec<char>,
    selected: Range<usize>,
    marked: Option<Range<usize>>,
}

/// The character position at a UTF-16 offset; inside a pair is its start.
fn position(chars: &[char], offset: u64) -> usize {
    let mut units = 0;
    for (i, c) in chars.iter().enumerate() {
        units += c.len_utf16() as u64;
        if units > offset {
            return i;
        }
    }
    chars.len()
}

fn range_of(chars: &[char], span: Span) -> Range<usize> {
    let (a, b) = (position(chars, span.start), position(chars, span.end));
    a.min(b)..a.max(b)
}

impl Typed {
    fn text(&self) -> String {
        self.chars.iter().collect()
    }

    fn bytes(&self, r: &Range<usize>) -> Span {
        let len = |n: usize| self.chars[..n].iter().map(|c| c.len_utf8()).sum::<usize>() as u64;
        Span { start: len(r.start), end: len(r.end) }
    }

    fn put(&mut self, text: &str, range: Option<Span>) -> usize {
        let at = match range {
            Some(span) => range_of(&self.chars, span),
            None => self.marked.clone().unwrap_or(self.selected.clone()),
        };
        self.chars.splice(at.clone(), text.chars()).for_each(drop);
        self.marked = None;
        self.caret(at.start + text.chars().count());
        at.start
    }

    fn caret(&mut self, at: usize) {
        self.selected = at..at;
    }

    fn erase(&mut self, at: Range<usize>) {
        self.chars.splice(at.clone(), []).for_each(drop);
        self.marked = None;
        self.caret(at.start);
    }

    fn follow(&mut self, step: &Typing) {
        let line = |c: &char| *c == '\n';
        let Range { start, end } = self.selected;
        let composing = self.marked.is_some();
        match step {
            Typing::Insert(text, range) => _ = self.put(text, *range),
            // An empty clipboard pastes nothing over the composition.
            Typing::Paste(text) if text.is_empty() => {}
            Typing::Paste(text) => _ = self.put(&text.replace("\r\n", "\n").replace('\r', "\n"), None),
            Typing::Mark(text, range, clause) => {
                let from = self.put(text, *range);
                let new: Vec<char> = text.chars().collect();
                if !new.is_empty() {
                    self.marked = Some(from..from + new.len());
                }
                if let Some(clause) = clause {
                    let r = range_of(&new, *clause);
                    self.selected = from + r.start..from + r.end;
                }
            }
            Typing::Unmark => {
                if let Some(marked) = self.marked.take() {
                    self.caret(marked.end);
                }
            }
            // The input method owns the keys while composing.
            Typing::Key(_) if composing => {}
            Typing::Key("enter") => _ = self.put("\n", None),
            Typing::Key("backspace") if start < end => self.erase(start..end),
            Typing::Key("backspace") if start > 0 => self.erase(start - 1..end),
            Typing::Key("delete") if start < end => self.erase(start..end),
            Typing::Key("delete") if end < self.chars.len() => self.erase(start..end + 1),
            Typing::Key("left") => self.caret(if start < end { start } else { start.saturating_sub(1) }),
            Typing::Key("right") => self.caret(if start < end { end } else { (end + 1).min(self.chars.len()) }),
            Typing::Key("home") => self.caret(self.chars[..start].iter().rposition(line).map_or(0, |i| i + 1)),
            Typing::Key("end") => self.caret(self.chars[end..].iter().position(line).map_or(self.chars.len(), |i| end + i)),
            Typing::Key(_) => {}
        }
    }
}

#[derive(Clone, Debug)]
enum Typing {
    Insert(String, Option<Span>),
    Paste(String),
    Mark(String, Option<Span>, Option<Span>),
    Unmark,
    Key(&'static str),
}

fn typing() -> Gen<Typing> {
    let offset = || gens::frequency([(8, gens::u64_range(0..=14)), (1, gens::constant(u64::MAX))]);
    let span = move || gens::option(gens::tuple((offset(), offset())).map(|(start, end)| Span { start, end }));
    gens::frequency([
        (4, gens::tuple((words(), span())).map(|(text, range)| Typing::Insert(text, range))),
        (1, words().map(Typing::Paste)),
        (4, gens::tuple((words(), span(), span())).map(|(text, range, clause)| Typing::Mark(text, range, clause))),
        (2, gens::constant(Typing::Unmark)),
        (8, gens::constant_from(["backspace", "delete", "left", "right", "home", "end", "enter"]).map(Typing::Key)),
    ])
}

#[tear_pbt::test]
fn typing_matches_a_plain_text_field() {
    property(gens::vec(typing(), 1..=24), |cx, steps| {
        let mut stage = Stage::new(300, 200);
        stage.act(Action::Tool { tool: Tool::Text });
        let at = stage.on(30., 50.);
        stage.send(Command::Press { at, clicks: 1 });
        stage.send(Command::Release { at });
        let mut typed = Typed::default();
        for step in steps {
            typed.follow(&step);
            let composing = stage.view.text.as_ref().unwrap().marked.is_some();
            match step.clone() {
                Typing::Insert(text, range) => stage.send(Command::InsertText { text, range }),
                Typing::Paste(text) => stage.send(Command::PastedText { text }),
                Typing::Mark(text, range, selected) => stage.send(Command::MarkText { text, range, selected }),
                Typing::Unmark => stage.send(Command::UnmarkText),
                Typing::Key(key) => stage.key(key),
            };
            let view = stage.view.text.as_ref().expect("still typing");
            if composing {
                cx.collect("composing");
                prop_assert!(!matches!(step, Typing::Key(_)) || !stage.view.handled, "the input method owns the keys");
            }
            prop_assert_eq!(view.text, typed.text(), "after {step:?}");
            prop_assert_eq!(view.selected, typed.bytes(&typed.selected), "after {step:?}");
            prop_assert_eq!(view.marked, typed.marked.as_ref().map(|m| typed.bytes(m)), "after {step:?}");
        }
        // Finishing keeps what was typed, as one undo step, unless it shows nothing.
        stage.act(Action::Tool { tool: Tool::Select });
        let shapes = stage.document().shapes;
        if typed.text().trim().is_empty() {
            cx.collect("blank");
            prop_assert!(shapes.is_empty() && !stage.view.can_undo);
        } else {
            let Kind::Text { text, .. } = &shapes[0].kind else { panic!("no text") };
            prop_assert_eq!(text, &typed.text());
            stage.output();
            stage.act(Action::Undo);
            prop_assert!(stage.document().shapes.is_empty() && !stage.view.can_undo);
        }
    })
    .cover("composing", 40.)
    .cover("blank", 1.)
    .check();
}

#[tear_pbt::test]
fn offsets_convert_like_the_standard_library() {
    property((words(), gens::usize_range(0..=60)), |_, (text, offset)| {
        let inside = (0..=offset.min(text.len())).rev().find(|i| text.is_char_boundary(*i)).unwrap();
        prop_assert_eq!(offset_to_utf16(&text, offset).unwrap(), text[..inside].encode_utf16().count());
        let chars: Vec<char> = text.chars().collect();
        let n = position(&chars, offset as u64);
        let back = offset_from_utf16(&text, offset).unwrap();
        prop_assert_eq!(back, chars[..n].iter().map(|c| c.len_utf8()).sum::<usize>());
        prop_assert!(text.is_char_boundary(back));
        prop_assert_eq!(offset_from_utf16(&text, usize::MAX).unwrap(), text.len());
        prop_assert_eq!(offset_to_utf16(&text, usize::MAX).unwrap(), text.encode_utf16().count());
    })
    .check();
}

#[tear_pbt::test]
fn a_typed_hex_color_is_the_color() {
    let form = gens::constant_from(["#RRGGBB", "rrggbb", " #RrGgBb\n", "keys"]);
    property((gens::u32_range(0..=0xff_ffff), form), |_, (color, form)| {
        let mut stage = Stage::new(60, 40);
        stage.act(Action::Picker);
        let upper = format!("{color:06X}");
        match form {
            "#RRGGBB" => stage.send(Command::PastedHex { text: format!("#{upper}") }),
            "rrggbb" => stage.send(Command::PastedHex { text: upper.to_lowercase() }),
            "keys" => {
                stage.send(Command::PressHex);
                for c in upper.chars() {
                    let key = c.to_lowercase().to_string();
                    stage.send(Command::Key { key, ctrl: false, shift: false, alt: false, text: Some(c.to_string()) });
                }
                &stage.view
            }
            _ => stage.send(Command::PastedHex { text: format!(" #{upper}\n") }),
        };
        let picker = stage.view.picker.clone().expect("the picker stays");
        prop_assert_eq!((picker.color, picker.invalid), (color, false));
        prop_assert_eq!(picker.hex.trim_start_matches('#'), upper);
        // The next shape has it, and the picker opens on it again.
        stage.act(Action::Picker);
        let (a, b) = (stage.on(5., 5.), stage.on(40., 30.));
        stage.drag(a, b);
        let ink = stage.document().shapes[0].color;
        prop_assert_eq!((u32::from(ink.r) << 16) | (u32::from(ink.g) << 8) | u32::from(ink.b), color);
        prop_assert_eq!(stage.act(Action::Picker).picker.clone().unwrap().color, color);
    })
    .check();
}

/// Red, green and blue of a hue, saturation and value, by the textbook.
fn textbook(h: f32, s: f32, v: f32) -> [f32; 3] {
    [5., 3., 1.].map(|n: f32| {
        let k = (n + h * 6.) % 6.;
        (v - v * s * k.min(4. - k).clamp(0., 1.)) * 255.
    })
}

#[tear_pbt::test]
fn the_picker_shows_the_color_under_the_pointer() {
    let side = || gens::i32_range(-20..=220);
    property((side(), side(), side()), |_, (hue, x, y)| {
        let mut stage = Stage::new(60, 40);
        stage.act(Action::Picker);
        let bounds = Rect { x: 0., y: 0., w: 200., h: 200. };
        stage.send(Command::Slide { slider: Slider::Hue, at: pt(hue as f32, 0.), bounds });
        stage.send(Command::Slide { slider: Slider::Shade, at: pt(x as f32, y as f32), bounds });
        let end = stage.send(Command::Release { at: pt(x as f32, y as f32) }).clone();
        let part = |v: i32| (v as f32 / 200.).clamp(0., 1.);
        let picker = end.picker.expect("a picker");
        let expected = textbook(part(hue), part(x), 1. - part(y));
        let bytes = [picker.color >> 16, picker.color >> 8 & 255, picker.color & 255];
        for (got, want) in bytes.iter().zip(expected) {
            prop_assert!((*got as f32 - want).abs() <= 1., "{:06x} for {expected:?}", picker.color);
        }
    })
    .check();
}

#[tear_pbt::test]
fn the_magnifier_reads_the_pixels_around_the_pointer() {
    let place = || gens::frequency([(6, gens::i64_range(-3..=12)), (1, gens::constant_from([i64::MIN, i64::MAX, 1 << 32]))]);
    let missing = gens::frequency([(5, gens::constant(0)), (1, gens::usize_range(1..=9))]);
    property((gens::u32_range(0..=9), gens::u32_range(0..=9), gens::u8_range(0..=255), missing, place(), place()), |cx, (w, h, alpha, missing, x, y)| {
        let mut pixels = picture(w, h, 7);
        pixels.chunks_mut(4).step_by(2).for_each(|p| p[3] = alpha);
        pixels.truncate(pixels.len().saturating_sub(missing));
        let whole = w > 0 && h > 0 && pixels.len() == (w * h * 4) as usize;
        cx.collect(if whole { "whole" } else { "broken" });
        let color = |x: i64, y: i64| {
            if !whole || x < 0 || y < 0 || x >= w.into() || y >= h.into() {
                return None;
            }
            let p = &pixels[((y * i64::from(w) + x) * 4) as usize..][..4];
            // Over the stage's gray.
            let over = |c: u8, back: u8| (f64::from(c) * f64::from(p[3]) / 255. + f64::from(back) * (1. - f64::from(p[3]) / 255.)).round() as u32;
            Some(over(p[0], 0x17) << 16 | over(p[1], 0x17) << 8 | over(p[2], 0x19))
        };
        prop_assert_eq!(pixel(&pixels, w, h, x, y).unwrap(), color(x, y));
        let (cx_, cy) = (x.clamp(0, 20) as u32, y.clamp(0, 20) as u32);
        let seen = loupe(&pixels, w, h, cx_, cy).unwrap();
        prop_assert_eq!(seen.is_some(), whole);
        for (i, cell) in seen.iter().flat_map(|cells| cells.iter().enumerate()) {
            let half = LOUPE_SPAN as i64 / 2;
            let (dx, dy) = ((i % LOUPE_SPAN) as i64 - half, (i / LOUPE_SPAN) as i64 - half);
            prop_assert_eq!(*cell, color(i64::from(cx_) + dx, i64::from(cy) + dy).unwrap_or(0x171719));
        }
    })
    .cover("whole", 50.)
    .check();
}
