//! The controls around the stage: header, dock, tray, format menu and zoom pill.

use super::{
    session::{SLIDER, Ui},
    stage,
};
use crate::{
    assets::icons,
    site,
    theme::{
        self, ACCENT, ACCENT_TEXT, EDGE, FOCUS, HOVER, MEDIUM, MUTED, PRESSED, QUIET, RAISED, REGULAR, SEMIBOLD, SUBTLE, TEXT, TRACK, divider,
        divider_h, glyph, keycaps, mono, panel, platform_keys, primary_fill, raised, rgb, rgba, sans,
    },
};
use enquadre_core::{
    edit::{Action, Command, HEADER, Slider, Tool, TrayItem},
    model::{Background, Rect, pt},
};
use rune::{Align, Cursor, Cx, DecorationMode, Drag, El, Icon, Phase, Tx, col, el, row, text};
use std::f32::consts::PI;

/// The icon of a file name in the core's catalog.
pub fn icon(name: &str) -> &'static Icon {
    match name {
        "select.svg" => &icons::SELECT,
        "pen.svg" => &icons::PEN,
        "highlight.svg" => &icons::HIGHLIGHT,
        "arrow.svg" => &icons::ARROW,
        "rectangle.svg" => &icons::RECTANGLE,
        "circle.svg" => &icons::CIRCLE,
        "line.svg" => &icons::LINE,
        "text.svg" => &icons::TEXT,
        "redact.svg" => &icons::REDACT,
        "pixels.svg" => &icons::PIXELS,
        "blur.svg" => &icons::BLUR,
        "black.svg" => &icons::BLACK,
        "crop.svg" => &icons::CROP,
        "frame.svg" => &icons::FRAME,
        "spotlight.svg" => &icons::SPOTLIGHT,
        "step.svg" => &icons::STEP,
        "eyedropper.svg" => &icons::EYEDROPPER,
        _ => &icons::IMAGE,
    }
}

// ---- Controls

/// Makes `of` a surface: presses and the wheel over it don't reach the stage.
pub fn solid(of: El) -> El {
    of.cursor(Cursor::Default).on_background_press(|_: &mut Ui, _: &mut Tx| {}).on_wheel(|_: &mut Ui, _, _| true)
}

/// A control that runs `action` on a click, Enter or Space, and shows a ring while it has the keyboard.
/// Callers add size and look.
pub fn control(key: impl Into<String>, name: &str, action: Action) -> El {
    let key = key.into();
    let own = key.clone();
    row()
        .key(key)
        .role("button")
        .label(name)
        .focusable(true)
        .items_center()
        .justify_center()
        .radius(8.)
        .cursor(Cursor::Pointer)
        .press(rgba(PRESSED))
        .focus_ring(1., -1., rgba(FOCUS))
        .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.act(action, &own, tx))
}

pub fn tip(of: El, words: &str, keys: &str) -> El {
    let of = of.help(words);
    if keys.is_empty() { of } else { of.help_keys(keycaps(keys)) }
}

pub fn icon_button(key: &str, which: &'static Icon, action: Action, (words, keys): (&str, &str), enabled: bool) -> El {
    let button = control(key, words, action).size(32., 32.).hover(rgba(HOVER));
    tip(button, words, keys).child(glyph(which, 16., if enabled { TEXT } else { MUTED }))
}

/// Text for a segment or an action of the tray.
pub fn text_button(key: impl Into<String>, words: &str, which: Option<&'static Icon>, action: Action, active: bool) -> El {
    let color = if active { TEXT } else { SUBTLE };
    let button = control(key, words, action).h(26.).px(8.).gap(6.).radius(6.);
    let button = if active { button.fill(rgb(RAISED)) } else { button.hover(rgba(HOVER)) };
    let button = button.children(which.map(|which| glyph(which, 14., color)));
    button.child(text(words).font(sans(12., REGULAR)).color(rgb(color)))
}

fn small(words: impl Into<String>, color: u32) -> El {
    text(words.into()).font(sans(12., REGULAR)).color(rgb(color))
}

fn code(words: impl Into<String>, color: u32) -> El {
    text(words.into()).font(mono(12.)).color(rgb(color))
}

/// A round gradient or plain color.
pub fn dot(size: f32) -> El {
    row().size(size, size).items_center().justify_center().radius(size / 2.)
}

pub fn slanted(of: El, from: u32, to: u32, degrees: f32) -> El {
    of.linear_gradient(degrees * PI / 180., [(0., rgb(from)), (1., rgb(to))])
}

// ---- Header

pub fn header(ui: &Ui, cx: &mut Cx<Ui>) -> El {
    let view = &ui.view;
    let mac = cfg!(target_os = "macos");
    // Linux follows the decorations the desktop grants.
    let own_buttons = !mac && (cfg!(windows) || cx.decoration_mode() != DecorationMode::Server);
    let brand = row()
        .items_center()
        .gap(8.)
        // Clear of macOS's window buttons.
        .pl(if mac { 84. } else { 20. })
        .child(glyph(&icons::LOGO, 22., ACCENT))
        .child(text("Enquadre").font(sans(16., SEMIBOLD)));
    let mut file = row()
        .items_center()
        .shrink()
        .gap(8.)
        .ml(20.)
        .child(glyph(&icons::IMAGE, 16., 0xcdcdd3))
        .child(text(ui.name.clone()).font(sans(14., MEDIUM)).truncate().shrink())
        .child(code(view.size_label.clone(), QUIET));
    if let Some(notice) = &view.notice {
        let tick = notice.tick.then(|| glyph(&icons::TICK, 14., ACCENT));
        file = file.child(row().ml(8.).items_center().gap(4.).children(tick).child(small(notice.label.clone(), SUBTLE)));
    }
    let (label, mark) = if view.copied { ("Copied", &icons::TICK) } else { ("Copy", &icons::COPY) };
    let strong = |words: &str| text(words).font(sans(14., MEDIUM));
    let copy = raised(control("copy", "Copy image", Action::Copy)).h(32.).w(96.).gap(8.).hover(rgb(0x232326));
    let copy = tip(copy, "Copy image", "Ctrl+C").child(glyph(mark, 16., TEXT)).child(strong(label));
    let save_label = format!("Save {}", view.format_label);
    let save = primary_fill(control("save", &save_label, Action::Save)).h(32.).px(16.).gap(8.).corners([8., 0., 0., 8.]).border(1., rgba(EDGE));
    let save = tip(save, &save_label, "Ctrl+S").child(glyph(&icons::DOWNLOAD, 16., TEXT)).child(strong(&save_label));
    let format = primary_fill(control("format", "Export format", Action::FormatMenu)).h(32.).w(28.).corners([0., 8., 8., 0.]).border(1., rgba(0x20202333));
    let format = tip(format, "Export format", "").child(glyph(&icons::CHEVRON, 14., TEXT));
    // The question about the engine opens below this button.
    let scan = icon_button("copy-text", &icons::SCAN_TEXT, Action::CopyText, ("Copy text (OCR)", "Ctrl+Shift+C"), true);
    let width = cx.window_size().0;
    let scan = scan.on_layout_tx(move |ui: &mut Ui, [x, ..]: [f32; 4], tx| {
        ui.send(Command::OcrButton { inset: width - x }, tx);
        tx.live_only();
    });
    let github = || icon_button("repository", &icons::GITHUB, Action::Repository, ("enquadre on GitHub", ""), true);
    let gap = |w: f32| el().w(w).h(1.);
    let mut header = row()
        .key("header")
        .absolute(0., 0.)
        .w_full()
        .h(HEADER)
        .items_center()
        .fill(rgb(theme::BG))
        .window_drag()
        .child(brand)
        .child(file)
        .child(el().grow(1.))
        .children((!site::REPOSITORY_URL.is_empty()).then(github))
        .child(icon_button("keys", &icons::KEYBOARD, Action::Shortcuts, ("Keyboard shortcuts", "?"), true))
        .child(scan)
        .child(icon_button("undo", &icons::UNDO, Action::Undo, ("Undo", "Ctrl+Z"), view.can_undo))
        .child(icon_button("redo", &icons::REDO, Action::Redo, ("Redo", "Ctrl+Y"), view.can_redo))
        .child(gap(8.))
        .child(copy)
        .child(gap(8.))
        .child(row().child(save).child(format))
        .child(gap(12.));
    if !own_buttons {
        return header.child(gap(16.));
    }
    let allowed = cx.window_actions();
    if allowed.minimize != Some(false) {
        header = header.child(window_button("minimize", "Minimize", &icons::MINUS, HOVER, |tx| tx.minimize()));
    }
    if allowed.maximize != Some(false) {
        let name = if cx.is_maximized() { "Restore" } else { "Maximize" };
        header = header.child(window_button("maximize", name, &icons::MAXIMIZE, HOVER, |tx| tx.toggle_maximized()));
    }
    let close = |ui: &mut Ui, tx: &mut Tx| ui.tell(Command::Close, tx);
    header.child(window_button("close", "Close", &icons::CLOSE, 0xc42b1cff, |_| {}).on_press(close))
}

fn window_button(key: &str, name: &str, which: &'static Icon, hover: u32, press: fn(&mut Tx)) -> El {
    // Not a Tab stop, as in every other window.
    row()
        .key(key)
        .role("button")
        .label(name)
        .w(46.)
        .h_full()
        .items_center()
        .justify_center()
        .cursor(Cursor::Default)
        .hover(rgba(hover))
        .on_press(move |_: &mut Ui, tx: &mut Tx| press(tx))
        .focusable(false)
        .child(glyph(which, 14., SUBTLE))
}

// ---- Dock

pub fn dock(ui: &Ui) -> El {
    let mut dock = solid(panel()).key("dock").gap(2.).padding(4.);
    for (i, info) in ui.words.catalog.tools.iter().enumerate() {
        if i == 6 {
            dock = dock.child(divider());
        }
        let keys = if info.number.is_empty() { info.letter.clone() } else { format!("{} or {}", info.number, info.letter) };
        let button = control(tool_key(info.tool), &info.label, Action::Tool { tool: info.tool }).size(32., 32.);
        let button = if ui.view.tool == info.tool { raised(button) } else { button.hover(rgba(HOVER)) };
        let mut button = tip(button, &info.label, &keys).child(glyph(icon(&info.icon), 16., TEXT));
        if !info.number.is_empty() {
            let badge = text(info.number.clone()).font(mono(10.).lh(10.)).color(rgb(SUBTLE));
            button = button.child(badge.pin(None, None, Some(2.), Some(1.)));
        }
        dock = dock.child(button);
    }
    dock.child(divider())
        .child(icon_button("rotate", &icons::ROTATE, Action::Rotate, ("Rotate 90°", "]"), true))
        .child(icon_button("flip", &icons::FLIP, Action::Flip, ("Flip horizontally", "F"), true))
        .child(icon_button("reset", &icons::RESET, Action::Reset, ("Reset crop, rotation and flip", "0"), true))
}

pub fn tool_key(tool: Tool) -> String {
    format!("tool-{tool:?}")
}

// ---- Tray

pub fn tray(ui: &Ui) -> El {
    let tray = solid(panel()).key("tray").h(36.).pl(6.).pr(10.).gap(10.);
    tray.children(ui.view.tray.iter().enumerate().map(|(i, item)| row().key(format!("{i}")).items_center().child(tray_item(ui, item))))
}

fn tray_item(ui: &Ui, item: &TrayItem) -> El {
    match item {
        TrayItem::Shapes => {
            let shapes = ui.words.catalog.shapes.iter().map(|info| {
                let active = ui.view.shape_tool == info.shape;
                let button = control(format!("shape-{:?}", info.shape), &info.label, Action::Shape { shape: info.shape }).size(28., 28.);
                let button = if active { raised(button) } else { button.hover(rgba(HOVER)) };
                tip(button, &info.label, "").child(glyph(icon(&info.icon), 16., if active { TEXT } else { SUBTLE }))
            });
            row().items_center().children(shapes)
        }
        TrayItem::Label { text: words } => {
            let words = text(words.clone()).font(sans(12., SEMIBOLD));
            row().px(8.).py(3.).radius(6.).fill(rgb(RAISED)).child(words)
        }
        TrayItem::Hint { text } => small(text.clone(), QUIET),
        TrayItem::Divider => divider(),
        TrayItem::Ink { ink, fill, editing_fill } => row()
            .child(text_button("ink", ink, None, Action::EditFill { on: false }, !editing_fill))
            .child(text_button("fill", fill, None, Action::EditFill { on: true }, *editing_fill)),
        TrayItem::Swatches { current, dark_tick, custom, clear } => swatches(ui, *current, *dark_tick, *custom, clear.as_deref()),
        TrayItem::Slider { slider, label, position, value } => slider_row(*slider, label, *position, value),
        TrayItem::Redact { style, outside } => {
            let styles = ui.words.catalog.redact_styles.iter().map(|info| {
                let key = format!("redact-{:?}", info.style);
                text_button(key, &info.label, Some(icon(&info.icon)), Action::Style { style: info.style }, info.style == *style)
            });
            row()
                .items_center()
                .gap(10.)
                .child(row().items_center().gap(2.).children(styles))
                .child(text_button("outside", "Outside", None, Action::Outside { on: !outside }, *outside))
        }
        TrayItem::Arrange => {
            let button = |key, which, action, words, keys| icon_button(key, which, action, (words, keys), true).size(28., 28.);
            row()
                .items_center()
                .gap(10.)
                .child(button("forward", &icons::FORWARD, Action::Forward, "Bring forward", "Ctrl+]"))
                .child(button("backward", &icons::BACKWARD, Action::Backward, "Send backward", "Ctrl+["))
                .child(button("duplicate", &icons::COPY, Action::Duplicate, "Duplicate", "Ctrl+D"))
                .child(button("delete", &icons::DELETE, Action::Delete, "Delete", "Del"))
        }
        TrayItem::Aspects { index } => {
            let aspects = ui.words.catalog.aspects.iter().enumerate().map(|(i, name)| {
                let i = i as u64;
                text_button(format!("aspect-{i}"), name, None, Action::Aspect { index: i }, i == *index)
            });
            row().items_center().gap(2.).children(aspects)
        }
        TrayItem::CropSize { text } => code(text.clone(), SUBTLE),
        TrayItem::CropDone => text_button("crop-done", "Done", Some(&icons::TICK), Action::CropDone, true),
        TrayItem::FrameOn { on } => text_button("frame-on", if *on { "On" } else { "Off" }, None, Action::FrameOn, *on),
        TrayItem::Backgrounds { background } => backgrounds(ui, *background),
        TrayItem::Shadow { on } => text_button("shadow", "Shadow", None, Action::Shadow, *on),
        TrayItem::Color { color, hex, rgb: parts } => row()
            .items_center()
            .gap(10.)
            .child(dot(18.).fill(rgb(*color)).border(1., rgba(0xfafafa26)))
            .child(code(hex.clone(), TEXT))
            .child(code(parts.clone(), QUIET)),
        TrayItem::CopyHex { color } => text_button("copy-hex", "Copy hex", Some(&icons::COPY), Action::CopyColor { color: *color }, false),
    }
}

/// 28 px targets that touch, around 18 px dots.
fn swatches(ui: &Ui, current: Option<u32>, dark_tick: bool, custom: bool, clear: Option<&str>) -> El {
    let round = |key: &str, name: &str, action| control(key, name, action).size(28., 28.).radius(14.);
    let tick = |on: bool| on.then(|| glyph(&icons::TICK, 12., if dark_tick { ACCENT_TEXT } else { TEXT }));
    let mut all = row().items_center();
    if let Some(words) = clear {
        let button = icon_button("clear", &icons::TRANSPARENCY, Action::ClearFill, (words, ""), true).size(28., 28.).radius(14.);
        // Without a current color, nothing is what it is filled with.
        all = all.child(if current.is_none() { button.fill(rgb(RAISED)).border(1., rgb(TEXT)) } else { button });
    }
    for color in &ui.words.catalog.colors {
        let active = !custom && current == Some(*color);
        let mark = dot(18.).fill(rgb(*color)).border(1., rgba(0xfafafa26)).children(tick(active));
        let name = format!("Color #{color:06X}");
        all = all.child(round(&format!("color-{color:06x}"), &name, Action::Color { color: *color }).hover(rgba(HOVER)).child(mark));
    }
    let mark = match current.filter(|_| custom) {
        Some(color) => dot(18.).fill(rgb(color)),
        None => slanted(dot(18.), 0xff3b30, 0x0a84ff, 135.),
    };
    let mark = mark.border(1., rgba(0xfafafa26)).children(tick(custom));
    let button = round("custom", "Custom color", Action::Picker).hover(rgba(HOVER));
    all.child(tip(button, "Custom color", "").child(mark))
}

fn backgrounds(ui: &Ui, background: Background) -> El {
    let round = |key: String, name: &str, action, active: bool| {
        let button = control(key, name, action).size(24., 24.).radius(12.).hover(rgba(HOVER));
        let button = if active { button.border(1., rgb(TEXT)) } else { button };
        tip(button, name, "")
    };
    let choose = |background| Action::Background { background };
    let none = round("background-none".into(), "No background", choose(Background::None), background == Background::None);
    let mut all = row().items_center().gap(4.).child(none.child(glyph(&icons::TRANSPARENCY, 16., SUBTLE)));
    for (i, preset) in ui.words.presets.iter().enumerate() {
        let of = Background::Preset { index: i as u64 };
        let from = preset.blobs.first().map_or(preset.base, |blob| blob.color);
        let to = preset.blobs.get(1).map_or(preset.base, |blob| blob.color);
        let button = round(format!("background-{i}"), &preset.label, choose(of), background == of);
        all = all.child(button.child(slanted(dot(18.), from, to, 135.)));
    }
    let (custom, mark) = match background {
        Background::Solid { color } => (true, dot(18.).fill(rgb(u32::from_be_bytes([0, color.r, color.g, color.b])))),
        Background::Gradient { from, to, angle } => (true, slanted(dot(18.), from, to, angle.into())),
        _ => (false, slanted(dot(18.), 0xff3b30, 0x0a84ff, 135.)),
    };
    all.child(round("custom".into(), "Custom color", Action::Picker, custom).child(mark))
}

/// The key of a slider's track.
pub fn slider_key(slider: Slider) -> String {
    format!("{SLIDER}{slider:?}")
}

/// Hands a press on a slider and the drag that follows to the core. The value spans the element, `inset` in
/// from its left and right.
pub fn slides(of: El, slider: Slider, inset: f32) -> El {
    let bounds = move |[x, y, w, h]: [f32; 4]| [x + inset, y, w - 2. * inset, h];
    of.on_drag(move |ui: &mut Ui, drag: &mut Drag, tx: &mut Tx| {
        if drag.phase != Phase::Down {
            return stage::follow(ui, drag, tx);
        }
        let [x, y] = drag.window;
        let [left, top, w, h] = bounds([x - drag.x, y - drag.y, drag.w, drag.h]);
        ui.leave_hex(tx);
        ui.send(Command::Slide { slider, at: pt(x, y), bounds: Rect { x: left, y: top, w, h } }, tx);
        if !matches!(slider, Slider::Hue | Slider::Shade) {
            tx.focus(slider_key(slider), true);
        }
    })
    .on_layout_tx(move |ui: &mut Ui, rect, tx| ui.slider_at(slider, bounds(rect), tx))
}

fn slider_row(slider: Slider, label: &str, position: f32, value: &str) -> El {
    const WIDTH: f32 = 88.;
    let t = position.clamp(0., 1.);
    let bar = |w: f32, color: u32| el().absolute(7., 12.).size(w, 4.).radius(2.).fill(rgb(color));
    let thumb = el().absolute((WIDTH - 14.) * t, 7.).size(14., 14.).radius(7.).fill(rgb(0x202023)).border(2., rgb(ACCENT));
    let track = el()
        .key(slider_key(slider))
        .role("slider")
        .label(label)
        .focusable(true)
        .size(WIDTH, 28.)
        .radius(14.)
        .cursor(Cursor::ResizeEw)
        .focus_ring(1., -1., rgba(FOCUS))
        .on_step(move |ui: &mut Ui, steps: i32, tx: &mut Tx| {
            ui.send(Command::Act { action: Action::Adjust { slider, delta: steps.into() } }, tx);
        })
        .child(bar(WIDTH - 14., TRACK))
        .child(bar((WIDTH - 14.) * t, ACCENT))
        .child(thumb);
    row()
        .items_center()
        .gap(10.)
        .child(small(label, QUIET))
        .child(slides(track, slider, 7.))
        .child(code(value, SUBTLE).min_w(40.).align(Align::End))
}

// ---- Format menu

pub fn format_menu(ui: &Ui) -> El {
    let view = &ui.view;
    let item = |key: String, words: &str, action| {
        control(key, words, action).w_full().h(30.).px(8.).justify_between().hover(rgba(HOVER)).child(theme::label(words))
    };
    let mut menu = solid(col()).key("formats").padding(4.).w(180.);
    menu = floating(menu);
    for info in &ui.words.catalog.formats {
        let tick = (info.format == view.format).then(|| glyph(&icons::TICK, 14., TEXT));
        let words = format!("{} image", info.label);
        menu = menu.child(item(format!("format-{:?}", info.format), &words, Action::SetFormat { format: info.format }).children(tick));
    }
    let step = |key, which, step, words, enabled| {
        icon_button(key, which, Action::Quality { step }, (words, ""), enabled).size(28., 28.)
    };
    let quality = row()
        .w_full()
        .h(30.)
        .pl(8.)
        .items_center()
        .justify_between()
        .child(small("JPEG quality", SUBTLE))
        .child(
            row()
                .items_center()
                .child(step("quality-down", &icons::MINUS, -5, "Lower quality", view.quality > 10))
                .child(code(view.quality.to_string(), TEXT).w(28.).align(Align::Center))
                .child(step("quality-up", &icons::PLUS, 5, "Higher quality", view.quality < 100)),
        );
    let keys = text(platform_keys("Ctrl+Shift+S")).font(mono(11.)).color(rgb(QUIET));
    menu.child(divider_h()).child(quality).child(divider_h()).child(item("save-as".into(), "Save as…", Action::SaveAs).child(keys))
}

/// The panel look for a column.
pub fn floating(of: El) -> El {
    let shadow = |y, blur, alpha| rune::Shadow { x: 0., y, blur, spread: 0., color: rune::Color::srgb(0).alpha(alpha), inset: false };
    of.radius(12.)
        .border(1., rgba(EDGE))
        .border_layout()
        .gradient(rgb(0x2e2e31), rgb(0x1f1f22))
        .box_shadow(shadow(3., 9., 0.18))
        .box_shadow(shadow(12., 36., 0.28))
}

// ---- Zoom pill

pub fn zoom_pill(ui: &Ui) -> El {
    let view = &ui.view;
    let percent = control("actual", "Zoom to 100%", Action::Actual).h(32.).w(48.).hover(rgba(HOVER));
    let percent = tip(percent, "Zoom to 100%", "Ctrl+1").child(code(view.zoom_label.clone(), TEXT));
    let fit = control("fit", "Fit to window", Action::Fit).h(32.).px(12.).hover(rgba(HOVER));
    let words = text("Fit").font(sans(14., MEDIUM)).color(rgb(if view.fitted { MUTED } else { TEXT }));
    solid(panel())
        .key("zoom")
        .padding(4.)
        .gap(2.)
        .child(icon_button("zoom-out", &icons::MINUS, Action::Zoom { direction: -1 }, ("Zoom out", "-"), true))
        .child(percent)
        .child(icon_button("zoom-in", &icons::PLUS, Action::Zoom { direction: 1 }, ("Zoom in", "="), true))
        .child(tip(fit, "Fit to window", "Z").child(words))
}

