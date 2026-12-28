//! The stage: the dot grid, the image, and what the tools draw over it.

use super::session::Ui;
use crate::{
    assets::icons,
    log,
    theme::{self, ACCENT, BG, BURGUNDY, DOT, TEXT, glyph, mono, rgb, rgba},
};
use enquadre_core::{
    edit::{self, Command, Cursor as Pointer, HANDLE, HEADER, Held, LOUPE_SPAN, LoupeView},
    model::{Rect, pt},
};
use rune::{Color, Cursor, Drag, El, Phase, Pixels, PixelsWrap, PointerEvent, Shadow, Tx, WheelEvent, col, el, text};
use std::cell::RefCell;

/// Takes the pointer wherever no control is above it, and dropped files anywhere.
pub fn stage(ui: &Ui) -> El {
    whole()
        .key("stage")
        .cursor(cursor(ui.view.cursor))
        .on_drag(|ui: &mut Ui, drag: &mut Drag, tx: &mut Tx| {
            let at = pt(drag.x, drag.y);
            match drag.phase {
                Phase::Down if drag.y > HEADER => ui.tell(Command::Press { at, clicks: drag.clicks }, tx),
                Phase::Down => {}
                _ => follow(ui, drag, tx),
            }
        })
        .on_pointer_move_local(|ui: &mut Ui, event: PointerEvent, tx| {
            if !event.pressing {
                ui.hover(pt(event.x, event.y), tx);
            }
        })
        .on_wheel(|ui: &mut Ui, event: WheelEvent, tx: &mut Tx| {
            ui.wheel(&event, tx);
            true
        })
}

/// The rest of a drag that a press on the stage or on a slider started.
pub fn follow(ui: &mut Ui, drag: &Drag, tx: &mut Tx) {
    let at = pt(drag.window[0], drag.window[1]);
    match drag.phase {
        Phase::Down => {}
        Phase::Move => ui.tell(Command::Move { at, held: Held::Left, shift: tx.mods().shift }, tx),
        // The key itself doesn't come during a drag.
        Phase::Up if drag.escaped() => {
            let key = Command::Key { key: "escape".into(), ctrl: false, shift: false, alt: false, text: None };
            ui.send(key, tx);
        }
        Phase::Up => ui.tell(Command::Release { at }, tx),
    }
}

fn cursor(of: Pointer) -> Cursor {
    match of {
        Pointer::Arrow => Cursor::Default,
        Pointer::None => Cursor::Hidden,
        Pointer::Crosshair => Cursor::Crosshair,
        Pointer::IBeam => Cursor::Text,
        Pointer::OpenHand => Cursor::Grab,
        Pointer::ClosedHand => Cursor::Grabbing,
        Pointer::ResizeLeftRight => Cursor::ResizeEw,
        Pointer::ResizeUpDown => Cursor::ResizeNs,
        Pointer::ResizeUpLeftDownRight => Cursor::ResizeNwse,
        Pointer::ResizeUpRightDownLeft => Cursor::ResizeNesw,
    }
}

/// Covers its parent.
pub fn whole() -> El {
    el().pin(Some(0.), Some(0.), Some(0.), Some(0.))
}

/// An element at a rectangle of the window.
fn at(rect: Rect) -> El {
    el().absolute(rect.x, rect.y).size(rect.w, rect.h)
}

/// A 24 px dot grid, centered on the stage.
pub fn dots((width, height): (f32, f32), scale: f32) -> El {
    const STEP: f32 = 24.;
    thread_local! {
        static TILE: RefCell<Option<(f32, Pixels)>> = const { RefCell::new(None) };
    }
    let tile = TILE.with_borrow_mut(|tile| match tile {
        Some((of, pixels)) if *of == scale => pixels.clone(),
        _ => {
            let pixels = dot((STEP * scale).round().max(1.) as u32, scale);
            *tile = Some((scale, pixels.clone()));
            pixels
        }
    });
    let height = height - HEADER;
    // The dot is in the middle of its tile. On whole pixels, so that all of them look the same.
    let start = |side: f32| (((side / 2. - STEP / 2.).rem_euclid(STEP) - STEP) * scale).round() / scale;
    at(Rect { x: 0., y: HEADER, w: width, h: height.max(0.) }).key("dots").pixels_wrap(
        &tile,
        [start(width), start(height), STEP, STEP],
        PixelsWrap::Repeat,
    )
}

/// A `side` px square with a smooth 2 pt dot in its middle.
fn dot(side: u32, scale: f32) -> Pixels {
    const FINE: u32 = 8;
    let [r, g, b, alpha] = DOT.to_be_bytes();
    let middle = side as f32 / 2.;
    let inside = |at: u32, k: u32| at as f32 + (k as f32 + 0.5) / FINE as f32 - middle;
    let mut pixels = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let hits = (0..FINE * FINE).filter(|k| inside(x, k % FINE).hypot(inside(y, k / FINE)) <= scale).count();
            let alpha = f32::from(alpha) * hits as f32 / (FINE * FINE) as f32;
            pixels.extend([r, g, b, alpha.round() as u8]);
        }
    }
    Pixels::from_rgba(side, side, pixels)
}

pub fn picture(ui: &Ui) -> El {
    let (rect, _) = ui.stage();
    let mut picture = at(rect).key("picture");
    if ui.view.shadow {
        picture = picture.box_shadow(Shadow { x: 0., y: 8., blur: 28., spread: 0., color: Color::srgb(0).alpha(0.35), inset: false });
    }
    // An image without transparent parts hides its shadow. The original paints it under the others too.
    picture = picture.child(whole().pixels(&ui.shown.picture.pixels));
    if let Some(content) = &ui.content {
        let (frame, zoom) = (ui.view.frame, ui.view.scale);
        let half = rect.w.min(rect.h) / 2.;
        let inset = (frame.padding.round() * zoom).min(half);
        let (w, h) = (rect.w - 2. * inset, rect.h - 2. * inset);
        let radius = (frame.radius * zoom).min(w.min(h) / 2.);
        picture = picture.child(el().absolute(inset, inset).size(w, h).radius(radius).pixels(&content.pixels));
    }
    // A faint edge keeps dark screenshots from melting into the dark stage.
    picture.child(whole().border(1., rgba(0xffffff1a)))
}

/// What the active tool or the selection shows over the image.
pub fn overlays(ui: &Ui) -> El {
    let layer = whole().key("overlays");
    // They belong to the image that is still being composed.
    if !ui.stage().1 {
        return layer;
    }
    let view = &ui.view;
    let mut all = Vec::new();
    if let Some(crop) = &view.overlay.crop {
        all.extend(crop.dims.iter().map(|dim| at(*dim).fill(rgba(0x171719b8))));
        all.push(at(crop.rect).border(1., rgb(TEXT)));
        all.extend(crop.guides.iter().map(|guide| at(*guide).fill(rgba(0xfafafa40))));
    }
    if let Some(outline) = view.overlay.outline {
        all.push(at(outline).border(1., rgba(0xe07a95cc)).radius(3.));
    }
    let handle = |center: &enquadre_core::model::Pt| {
        el().absolute(center.x - HANDLE / 2., center.y - HANDLE / 2.).size(HANDLE, HANDLE).radius(2.).fill(rgb(TEXT)).border(1., rgb(BURGUNDY))
    };
    all.extend(view.overlay.handles.iter().map(handle));
    if let (Some(text), Some(marks)) = (&view.text, ui.text_marks()) {
        all.extend(marks.marked.iter().map(|line| at(*line).fill(rgb(text.color).alpha(0.65))));
        all.extend(marks.clause.iter().map(|line| at(*line).fill(rgb(text.color))));
        let caret = at(marks.caret).key("caret").fill(rgb(ACCENT));
        // The input method composes here.
        all.push(if text.input && !ui.is_resetting_ime() { caret.ime_cursor() } else { caret });
    }
    layer.children(all)
}

/// The pointer of the color picker, and the magnifier next to it.
pub fn loupe(ui: &Ui) -> El {
    let layer = whole().key("loupe");
    let (Some(loupe), Pointer::None) = (&ui.view.loupe, ui.view.cursor) else { return layer };
    let pointer = loupe.sample.at;
    let dropper = glyph(&icons::EYEDROPPER, 24., loupe.marker).absolute(pointer.x - 3., pointer.y - 21.);
    layer.child(dropper).child(magnifier(ui, loupe))
}

fn magnifier(ui: &Ui, loupe: &LoupeView) -> El {
    const CELL: f32 = 10.;
    const SIDE: f32 = LOUPE_SPAN as f32 * CELL;
    let image = &ui.shown.picture.image;
    let colors = log::answer(edit::loupe(&image.pixels, image.width, image.height, loupe.sample.x, loupe.sample.y)).flatten();
    let colors = colors.unwrap_or([BG; LOUPE_SPAN * LOUPE_SPAN]);
    let mut grid = el().absolute(2., 2.).size(SIDE, SIDE);
    for (row, colors) in colors.chunks(LOUPE_SPAN).enumerate() {
        for (column, color) in colors.iter().enumerate() {
            grid = grid.child(el().absolute(column as f32 * CELL, row as f32 * CELL).size(CELL, CELL).fill(rgb(*color)));
        }
    }
    let middle = (LOUPE_SPAN / 2) as f32 * CELL;
    let grid = grid.child(el().absolute(middle, middle).size(CELL, CELL).border(1.5, rgb(loupe.marker)));
    let shadow = Shadow { x: 0., y: 4., blur: 12., spread: 0., color: Color::srgb(0).alpha(0.4), inset: false };
    let glass = el().size(SIDE + 4., SIDE + 4.).fill(rgb(0x202023)).border(1., rgb(ACCENT)).radius(4.).box_shadow(shadow).child(grid);
    let swatch = el().size(12., 12.).radius(3.).fill(rgb(loupe.sample.color)).border(1., rgba(0xfafafa33));
    let pill = theme::panel().w(SIDE + 4.).h(26.).px(8.).gap(6.).radius(7.);
    let pill = pill.child(swatch).child(text(loupe.hex.clone()).font(mono(12.)));
    col().absolute(loupe.at.x, loupe.at.y).gap(4.).child(glass).child(pill)
}
