//! What opens over the stage: color picker, star reminder, text recognition question, shortcuts and the
//! discard question.

use super::{
    chrome::{control, dot, floating, icon_button, slanted, slides, solid, text_button, tip},
    session::Ui,
    stage::whole,
};
use crate::{
    assets::icons,
    log, paddle,
    theme::{
        ACCENT, EDGE, FOCUS, HOVER, MEDIUM, PRESSED, PROBLEM, QUIET, RAISED, REGULAR, SEMIBOLD, SUBTLE, TEXT, glyph, mono, platform_keys, primary_fill,
        rgb, rgba, sans,
    },
};
use enquadre_core::{
    edit::{Action, Command, DiscardChoice, GradientView, HEADER, OcrEngine, OcrView, PickerView, Slider},
    model::Background,
};
use rune::{Color, Cursor, Curve, Easing, El, Phase, TextStyle, Transition, Tx, col, el, row, text};
use std::f32::consts::PI;

fn words(words: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(words.into()).font(sans(size, weight)).color(rgb(color))
}

// ---- Color picker

pub fn picker(picker: &PickerView) -> El {
    const WIDTH: f32 = 200.;
    const HEIGHT: f32 = 120.;
    let hsv = picker.hsv;
    let to_right = |from: Color, to: Color| [(0., from), (1., to)];

    let knob = el().absolute(WIDTH * hsv.s - 6., HEIGHT * (1. - hsv.v) - 6.).size(12., 12.).radius(6.);
    let knob = knob.fill(rgb(picker.color)).border(2., rgb(TEXT));
    let shade = el()
        .key("shade")
        .label("Shade")
        .size(WIDTH, HEIGHT)
        .radius(6.)
        .cursor(Cursor::Crosshair)
        .linear_gradient(PI / 2., to_right(rgb(0xffffff), rgb(picker.hue)))
        .child(whole().radius(6.).gradient(Color::srgba(0), rgb(0)))
        .child(knob);

    // Through all hues: red, yellow, green, cyan, blue, magenta and red.
    let stops = [0xff0000, 0xffff00, 0x00ff00, 0x00ffff, 0x0000ff, 0xff00ff, 0xff0000];
    let parts = stops.windows(2).enumerate().map(|(i, pair)| {
        let corners = [(i == 0) as u8 as f32 * 6., (i == 5) as u8 as f32 * 6.];
        let part = el().grow(1.).h_full().corners([corners[0], corners[1], corners[1], corners[0]]);
        part.linear_gradient(PI / 2., to_right(rgb(pair[0]), rgb(pair[1])))
    });
    let thumb = el().absolute(WIDTH * hsv.h - 4., -2.).size(8., 16.).radius(3.).border(2., rgb(TEXT));
    let hue = el().key("hue").label("Hue").size(WIDTH, 12.).cursor(Cursor::ResizeEw);
    let hue = hue.child(row().w_full().h_full().children(parts)).child(thumb);

    let bottom = row()
        .w(WIDTH)
        .items_center()
        .gap(6.)
        .child(el().size(20., 20.).radius(5.).fill(rgb(picker.color)).border(1., rgba(0xfafafa26)))
        .child(hex_field(picker))
        .child(icon_button("picker-copy", &icons::COPY, Action::CopyColor { color: picker.color }, ("Copy hex", ""), true).size(28., 28.))
        .child(icon_button("picker-sample", &icons::EYEDROPPER, Action::SampleColor, ("Pick from image", "I"), true).size(28., 28.));
    let mut panel = floating(solid(col())).key("picker").items_start().gap(10.).padding(10.);
    if let Some(of) = &picker.gradient {
        panel = gradient(panel, of);
    }
    panel.child(slides(shade, Slider::Shade, 0.)).child(slides(hue, Slider::Hue, 0.)).child(bottom)
}

fn gradient(panel: El, of: &GradientView) -> El {
    let choose = |background| Action::Background { background };
    let panel = panel.child(
        row()
            .gap(4.)
            .child(text_button("solid", "Solid", None, choose(of.solid), !of.active))
            .child(text_button("gradient", "Gradient", None, choose(of.gradient), of.active)),
    );
    let (true, Background::Gradient { from, to, angle }) = (of.active, of.gradient) else { return panel };
    let stop = |i: u64, color: u32| {
        let name = if i == 0 { "Start color" } else { "End color" };
        let button = control(format!("stop-{i}"), name, Action::GradientStop { stop: i }).size(26., 26.).radius(13.);
        let button = if i == of.stop { button.border(1., rgb(TEXT)) } else { button };
        button.child(dot(20.).fill(rgb(color)))
    };
    let bar = slanted(el().grow(1.).h(6.).radius(3.), from, to, 90.);
    let turned = of.rotated.unwrap_or(of.gradient);
    let turn = control("turn", "Rotate gradient", choose(turned)).h(26.).w(60.).gap(4.).hover(rgba(HOVER));
    let turn = tip(turn, "Rotate gradient", "").child(glyph(&icons::ROTATE, 14., SUBTLE)).child(words(format!("{angle}°"), 14., REGULAR, TEXT));
    panel.child(row().w(200.).items_center().gap(6.).child(stop(0, from)).child(bar).child(stop(1, to)).child(turn))
}

/// The core types in it, so it only looks like a text field.
fn hex_field(picker: &PickerView) -> El {
    let edge = match picker {
        PickerView { invalid: true, .. } => rgb(PROBLEM),
        PickerView { focused: true, .. } => rgba(FOCUS),
        _ => rgba(EDGE),
    };
    let hex = text(picker.hex.clone()).font(mono(12.)).color(rgb(if picker.focused { TEXT } else { SUBTLE }));
    let all = picker.focused && picker.select_all && !picker.hex.is_empty();
    let hex = if all { row().px(2.).radius(3.).fill(rgba(0xe07a9540)).child(hex) } else { hex };
    let caret = (picker.focused && !picker.select_all).then(|| el().size(1.5, 13.).ml(1.).fill(rgb(TEXT)));
    row()
        .key("picker-hex")
        .role("textbox")
        .label("Hex color")
        .focusable(false)
        .grow(1.)
        .items_center()
        .h(28.)
        .px(8.)
        .radius(6.)
        .fill(rgb(RAISED))
        .border(1., edge)
        .cursor(Cursor::Text)
        .on_drag(|ui: &mut Ui, drag, tx: &mut Tx| {
            if drag.phase == Phase::Down {
                ui.send(Command::PressHex, tx);
            }
        })
        .child(hex)
        .children(caret)
}

// ---- Star reminder

/// Its buttons are plain click targets: it never takes the keyboard.
pub fn star_card() -> El {
    let button = |key: &'static str, name: &str, action: Action| {
        row()
            .key(key)
            .role("button")
            .label(name)
            .items_center()
            .justify_center()
            .radius(8.)
            .cursor(Cursor::Pointer)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.tell(Command::Act { action }, tx))
            .focusable(false)
    };
    let set = |size: f32, weight: f32| TextStyle::new(size, weight).lh(size * 1.45);
    let title = row()
        .items_center()
        .gap(8.)
        .child(glyph(&icons::STAR, 16., ACCENT))
        .child(text("Enjoying enquadre?").font(set(14., SEMIBOLD)));
    let body = "If it saves you time, a star on GitHub helps other people find it. This is the only time enquadre will ask.";
    let no = button("star-no", "No thanks", Action::StarDismiss).h(30.).px(12.).hover(rgba(HOVER)).press(rgba(PRESSED));
    let yes = primary_fill(button("star-yes", "Star on GitHub", Action::StarGitHub)).h(30.).px(12.).border(1., rgba(EDGE));
    let close = button("star-close", "Close", Action::StarDismiss).pin(None, Some(10.), Some(10.), None).size(24., 24.).radius(6.);
    // It fades in and rises to its place.
    let rise = Curve::tween(0.2, Easing::cubic(0.22, 1., 0.36, 1.));
    floating(solid(col()))
        .key("star")
        .w(320.)
        .gap(6.)
        .padding(16.)
        .child(title)
        .child(text(body).font(set(13., REGULAR)).color(rgb(SUBTLE)).wrap())
        .child(
            row()
                .mt(6.)
                .justify_end()
                .gap(8.)
                .child(no.child(words("No thanks", 13., REGULAR, SUBTLE)))
                .child(yes.child(words("Star on GitHub", 13., MEDIUM, TEXT))),
        )
        .child(close.hover(rgba(HOVER)).child(glyph(&icons::CLOSE, 12., SUBTLE)))
        .transition(Transition::asymmetric(Transition::offset(0., 8.).combined(Transition::opacity()), Transition::none()))
        .transition_motion(rise, Curve::tween(0., Easing::LINEAR))
        .transition_opacity_motion(rise, Curve::tween(0., Easing::LINEAR))
}

// ---- Text recognition

pub fn ocr_question(view: &OcrView) -> El {
    let system = match std::env::consts::OS {
        "windows" => "Use Windows text recognition",
        "macos" => "Use macOS text recognition",
        _ => "Use Tesseract",
    };
    let paddle = paddle::package().and_then(|package| log::answer(package.label(view.installed))).unwrap_or_default();
    let option = |key: &'static str, engine: OcrEngine, title: &str, hint: &str| {
        let option = col()
            .key(key)
            .role("button")
            .label(title)
            .w_full()
            .padding(8.)
            .radius(8.)
            .cursor(Cursor::Pointer)
            .hover(rgba(HOVER))
            .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.tell(Command::Act { action: Action::ReadText { engine } }, tx))
            .focusable(false)
            .child(words(title, 14., REGULAR, TEXT))
            .child(words(hint, 12., REGULAR, SUBTLE).wrap());
        if view.choice == engine { option.fill(rgba(HOVER)) } else { option }
    };
    let error = view.error.as_ref().map(|error| words(error, 12., REGULAR, TEXT).wrap());
    let menu = floating(solid(col()))
        .key("ocr")
        .absolute(view.left, HEADER - 6.)
        .w(330.)
        .gap(6.)
        .padding(12.)
        .child(words("Copy text from this capture", 14., SEMIBOLD, TEXT))
        .children(error)
        .child(option("ocr-system", OcrEngine::System, system, "Copy text now without a download."))
        .child(option(
            "ocr-paddle",
            OcrEngine::Paddle,
            &paddle,
            "For more accurate text recognition across languages. Works offline after download.",
        ))
        .child(words("Change this later in Settings.", 12., REGULAR, SUBTLE));
    solid(whole())
        .key("ocr-backdrop")
        .on_background_press(|ui: &mut Ui, tx: &mut Tx| ui.tell(Command::DismissOcr, tx))
        .child(menu)
}

// ---- Dialogs

/// Dims the window behind a dialog and keeps the pointer from it.
fn scrim() -> El {
    solid(row()).pin(Some(0.), Some(0.), Some(0.), Some(0.)).items_center().justify_center().fill(rgba(0x0000008c))
}

pub fn discard_question(focused: DiscardChoice) -> El {
    let button = |key: &'static str, name: &'static str, choice: DiscardChoice| {
        let button = row()
            .key(key)
            .role("button")
            .label(name)
            .items_center()
            .h(32.)
            .px(14.)
            .radius(8.)
            .cursor(Cursor::Pointer)
            .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.tell(Command::Discard { choice }, tx))
            .focusable(false)
            .child(words(name, 14., REGULAR, TEXT));
        if focused == choice {
            primary_fill(button).border(1., rgba(FOCUS))
        } else {
            button.border(1., rgba(EDGE)).hover(rgba(HOVER)).press(rgba(PRESSED))
        }
    };
    let buttons = row()
        .gap(8.)
        .child(button("discard-cancel", "Cancel", DiscardChoice::Cancel))
        .child(button("discard-yes", "Discard", DiscardChoice::Discard));
    let title = words("Discard unsaved edits?", 16., SEMIBOLD, TEXT);
    let panel = floating(solid(col())).role("dialog").label("Discard unsaved edits?").items_center().padding(20.).gap(16.);
    scrim().key("discard").child(panel.child(title).child(buttons))
}

pub fn shortcuts(ui: &Ui) -> El {
    let columns = ui.words.catalog.shortcuts.iter().map(|group| {
        let rows = group.rows.iter().map(|help| {
            let keys = text(platform_keys(&help.keys)).font(mono(11.)).color(rgb(SUBTLE));
            row().w_full().items_start().justify_between().gap(12.).child(words(&help.label, 13., REGULAR, TEXT)).child(keys)
        });
        col().w(250.).gap(6.).child(words(&group.title, 12., SEMIBOLD, QUIET).mb(4.)).children(rows)
    });
    let panel = floating(solid(col())).role("dialog").label("Keyboard shortcuts").items_start().gap(16.).padding(20.);
    let panel = panel.child(words("Keyboard shortcuts", 16., SEMIBOLD, TEXT)).child(row().items_start().gap(28.).children(columns));
    scrim()
        .key("shortcuts")
        .on_background_press(|ui: &mut Ui, tx: &mut Tx| ui.tell(Command::Act { action: Action::Shortcuts }, tx))
        .child(panel)
}
