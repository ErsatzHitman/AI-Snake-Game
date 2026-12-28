//! The rows and controls of the Settings window.

use super::{State, copy_command};
use crate::{
    assets::icons,
    theme::{self, MEDIUM, QUIET, RAISED, REGULAR, SEMIBOLD, SUBTLE, TEXT, TRACK, glyph, label, quiet_fill, rgb},
};
use rune::{Cursor, El, Tx, col, row};

pub fn small_text(words: impl Into<String>, color: u32) -> El {
    label(words).font(theme::sans(12., REGULAR)).color(rgb(color))
}

pub fn section(title: &'static str) -> El {
    let title = label(title).font(theme::sans(12., SEMIBOLD)).color(rgb(QUIET)).role("heading");
    col().gap(2.).child(row().px(10.).pb(4.).child(title))
}

/// A setting's row, for its control to go in.
pub fn setting(name: &'static str) -> El {
    row().items_center().justify_between().h(36.).px(10.).child(label(name))
}

fn button(key: &'static str) -> El {
    quiet_fill(row().key(key).role("button").focusable(true).center().h(28.).min_w(28.).px(8.).radius(8.).cursor(Cursor::Pointer))
}

pub fn small_button(key: &'static str, words: &'static str) -> El {
    button(key).label(words).child(label(words).font(theme::sans(14., MEDIUM)))
}

/// A quieter one, beside 12 px text.
pub fn text_button(key: &'static str, words: &'static str, color: u32) -> El {
    button(key).label(words).child(small_text(words, color))
}

/// A switch whose whole row is the hit area, not just the 32 px track.
pub fn toggle(key: &'static str, name: &'static str, on: bool) -> El {
    quiet_fill(setting(name).key(key).role("switch").label(name).checked(on).focusable(true).radius(8.).cursor(Cursor::Pointer))
        .child(theme::switch("switch", name, on).focusable(false).a11y_hidden())
}

/// Choices in one pill, the chosen one raised.
pub fn segments<T: Copy + PartialEq + 'static>(
    name: &'static str,
    chosen: T,
    choices: &[(&'static str, &'static str, T)],
    set: impl Fn(&mut State, T, &mut Tx) + Copy + 'static,
) -> El {
    let mut pill = row().role("radiogroup").label(name).padding(2.).gap(2.).radius(8.).fill(rgb(RAISED));
    for &(key, words, value) in choices {
        let on = value == chosen;
        let choice = row()
            .key(key)
            .role("radio")
            .label(words)
            .checked(on)
            .focusable(true)
            .items_center()
            .h(26.)
            .px(10.)
            .radius(6.)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| set(s, value, tx))
            .child(label(words).font(theme::sans(13., MEDIUM)).color(rgb(if on { TEXT } else { SUBTLE })));
        pill = pill.child(if on { choice.fill(rgb(TRACK)) } else { choice.hover(theme::rgba(theme::HOVER)) });
    }
    pill
}

/// A value with buttons for one step down and up.
pub fn stepper(name: &'static str, keys: [&'static str; 2], value: String, can_step: [bool; 2], step: fn(&mut State, bool)) -> El {
    let part = |up: bool, icon, can: bool| {
        let words = if up { "increase" } else { "decrease" };
        button(keys[usize::from(up)])
            .label(format!("{name}, {words}"))
            .disabled(!can)
            .child(glyph(icon, 14., if can { TEXT } else { QUIET }))
            .on_press(move |s: &mut State| if can { step(s, up) })
    };
    setting(name).child(
        row()
            .items_center()
            .child(part(false, &icons::MINUS, can_step[0]))
            .child(row().w(36.).center().child(label(value).font(theme::mono(14.))))
            .child(part(true, &icons::PLUS, can_step[1])),
    )
}

/// On Wayland, binding this copy's command in the desktop's settings stands in for a global shortcut.
pub fn command_hint(flags: &'static str, key: &'static str, command: &Option<String>) -> El {
    let hint = row().items_center().justify_between().px(10.).child(small_text(format!("Bind {flags} in your desktop settings."), QUIET));
    match command.clone() {
        Some(command) => hint.child(text_button(key, "Copy command", TEXT).on_press(move |_: &mut State| copy_command(command.clone()))),
        None => hint,
    }
}
