//! The windows of the capture screen: one over each screenshot, painted by the processor, because a
//! graphics device takes longer to wake than the whole selection may.

use super::screen::{Ending, Screen};
use crate::{log, platform, site, theme::rgb};
use enquadre_core::{
    capture::{KeyPress, Pointer, Rect},
    render::Image,
};
use rune::{
    AppSpec, CpuFirst, Cursor, Cx, El, ImageFilter, LogicalKey, Mods, PhysicalKey, PointerButton, RawKeyEvent, RunOptions, Tx,
    WindowEvent, WindowHandle, WindowOptions, WindowSpec, el,
};
use std::{cell::RefCell, rc::Rc, time::Duration};

/// How long another app may keep the keyboard before the screen asks for a click.
const FOCUS_WAIT: f64 = 0.4;
/// Seconds after which the first frame counts as shown, whether or not the system has said so.
const SHOWN_WAIT: f64 = 0.1;

/// What the capture does while the screen is open.
pub struct Hooks {
    /// The first frame is on the screen.
    pub shown: Box<dyn FnOnce()>,
    pub settled: Settled,
}

/// An area was selected, whose centre on the desktop is the point; the user may still change it.
type Settled = Box<dyn FnMut(Image, Rect, (i32, i32))>;

/// What the windows share.
struct Shared {
    screen: Screen,
    windows: Vec<WindowHandle>,
    ending: Option<Ending>,
    shown: Option<Box<dyn FnOnce()>>,
    settled: Settled,
    /// Some window has had the keyboard.
    was_focused: bool,
    asks_for_click: bool,
}

/// One window's state.
struct Overlay {
    shared: Rc<RefCell<Shared>>,
    face: usize,
    /// Physical pixels of the window for each of the image; 1 but for a system that scales.
    zoom: (f64, f64),
    cursor: Option<Cursor>,
    first_frame: Option<f64>,
}

impl Overlay {
    fn new(shared: &Rc<RefCell<Shared>>, face: usize) -> Overlay {
        Overlay { shared: shared.clone(), face, zoom: (1., 1.), cursor: None, first_frame: None }
    }

    /// The first frame is on the screen. What isn't part of it waited until now.
    fn shown(&mut self) {
        let shared = &mut *self.shared.borrow_mut();
        if let Some(shown) = shared.shown.take() {
            log::trace("window-shown");
            shown();
            shared.screen.warm();
        }
    }
}

/// Shows the screen until the selection ends. `open` answers what to show, once the window system is
/// up; `None` shows nothing.
pub fn run(open: impl FnOnce() -> Option<(Screen, Hooks)> + 'static) -> Result<Option<(Ending, Screen)>, String> {
    let kept: Rc<RefCell<Option<Rc<RefCell<Shared>>>>> = Rc::default();
    let keep = kept.clone();
    let result = rune::try_run_windows_with_cpu_first(RunOptions { accessory: true }, CpuFirst::Only, move |_| {
        log::trace("window-system-up");
        let Some((screen, hooks)) = open() else { return Vec::new() };
        let shared = Rc::new(RefCell::new(Shared {
            screen,
            windows: Vec::new(),
            ending: None,
            shown: Some(hooks.shown),
            settled: hooks.settled,
            was_focused: false,
            asks_for_click: false,
        }));
        *keep.borrow_mut() = Some(shared.clone());
        let faces = 0..shared.borrow().screen.faces.len();
        faces.map(|face| window(&shared, face)).collect()
    });
    let shared = kept.borrow_mut().take();
    let Some(shared) = shared else { return Ok(None) };
    result?;
    // Every window is gone, and its state with it.
    let shared = Rc::try_unwrap(shared).map_err(|_| "A capture window is still open.")?.into_inner();
    Ok(Some((shared.ending.unwrap_or(Ending::Cancel), shared.screen)))
}

fn window(shared: &Rc<RefCell<Shared>>, index: usize) -> WindowSpec<Overlay> {
    let held = shared.borrow();
    let face = &held.screen.faces[index];
    let area = face.area;
    let size = (area.width() as f32, area.height() as f32);
    let spec = AppSpec { poll: Some(poll), min_size: Some((1., 1.)), ..AppSpec::without_init(site::NAME, size, view) };
    let state = Overlay::new(shared, index);
    let mut options = WindowOptions::default()
        .borderless(true)
        .always_on_top(true)
        .resizable(false)
        // `platform::cover` shows it.
        .visible(!platform::covers())
        // Over the menu bar and other apps' full-screen windows, without activating this app. The
        // screenshot has the display's own values, which must reach it unconverted.
        .macos(|mac| mac.color_space(rune::MacColorSpace::Unmanaged).nonactivating_panel(true).level(1000).collection_behavior(1 | 1 << 4 | 1 << 8).shadow(false).accepts_first_mouse(true))
        .windows(|win| win.tool_window(true).skip_taskbar(true).undecorated_shadow(false))
        .linux(|linux| linux.skip_taskbar(true));
    let spec = WindowSpec::new(format!("capture-{index}"), spec).state(state);
    let spec = if cfg!(target_os = "macos") {
        // Points: `area` has them.
        spec.options(options).logical_position((area.left.into(), area.top.into()))
    } else {
        if !platform::is_wayland() {
            options = options.position((area.left, area.top)).physical_size((face.width as u32, face.height as u32));
        }
        spec.options(options)
    };
    let (name, windows) = (face.name.clone(), shared.clone());
    spec.app_id(site::APP_ID)
        .cpu_first(CpuFirst::Only)
        // Escape and the arrows must reach the selection, whatever the desktop binds them to.
        .inhibit_shortcuts(true)
        .on_window(move |window: &WindowHandle| {
            windows.borrow_mut().windows.push(window.clone());
            platform::cover(window, &name, area);
        })
        .on_window_event(event)
        .on_focus(focus)
}

fn view(overlay: &Overlay, cx: &mut Cx<Overlay>) -> El {
    let (width, height) = cx.window_size();
    let shared = overlay.shared.borrow();
    let face = &shared.screen.faces[overlay.face];
    let (kx, ky) = (width / face.width as f32, height / face.height as f32);
    // Where the window's pixels are the image's, each is shown as it is.
    let tiles = face.tiles.iter().map(|tile| {
        let area = tile.area;
        el().pixels(&tile.pixels)
            .absolute(area.left as f32 * kx, area.top as f32 * ky)
            .size(area.width() as f32 * kx, area.height() as f32 * ky)
            .image_filter(ImageFilter::Nearest)
    });
    el().size(width, height).fill(rgb(0)).children(tiles)
}

/// Runs at the start of each frame: draws what the input since the last one changed.
fn poll(overlay: &mut Overlay, now: f64, tx: &mut Tx) -> bool {
    match overlay.first_frame {
        None => {
            tx.after_presented(|overlay: &mut Overlay, _, _| overlay.shown());
            tx.wake_after(Duration::from_secs_f64(SHOWN_WAIT));
        }
        // On macOS the answer may come only when the window closes. By now the first frame is out.
        Some(first) if now - first >= SHOWN_WAIT => overlay.shown(),
        Some(_) => {}
    }
    let shared = &mut *overlay.shared.borrow_mut();
    let since = now - *overlay.first_frame.get_or_insert(now);
    if !shared.was_focused && !shared.asks_for_click {
        if since >= FOCUS_WAIT {
            shared.asks_for_click = true;
            shared.screen.ask_for_click(true);
        } else {
            tx.wake_after(Duration::from_secs_f64(FOCUS_WAIT - since));
        }
    }
    shared.screen.update();
    if let Some((area, image)) = shared.screen.take_settled() {
        let anchor = shared.screen.center(area);
        (shared.settled)(image, area.rect, anchor);
    }
    let cursor = if shared.screen.is_on_bar { Cursor::Default } else { Cursor::Crosshair };
    if overlay.cursor != Some(cursor) {
        overlay.cursor = Some(cursor);
        tx.set_cursor(Some(cursor));
    }
    // The pictures change by themselves; the elements stay.
    false
}

fn focus(overlay: &mut Overlay, focused: bool, tx: &mut Tx) {
    let shared = &mut *overlay.shared.borrow_mut();
    if focused {
        shared.was_focused = true;
        if std::mem::take(&mut shared.asks_for_click) {
            shared.screen.ask_for_click(false);
        }
    } else if cfg!(windows) && shared.screen.is_held {
        shared.screen.lost_pointer();
    }
    tx.live_only();
}

fn event(overlay: &mut Overlay, event: &WindowEvent, tx: &mut Tx) -> bool {
    let shared = &mut *overlay.shared.borrow_mut();
    let (screen, face) = (&mut shared.screen, overlay.face);
    let ending = match event {
        WindowEvent::PointerMoved { physical_x, physical_y, .. } => {
            let pixel = |at: f64, zoom: f64| (at / zoom).floor() as i32;
            screen.pointer(face, Pointer::Move, Some((pixel(*physical_x, overlay.zoom.0), pixel(*physical_y, overlay.zoom.1))))
        }
        WindowEvent::PointerButton { button, pressed, .. } => {
            let event = match (button, pressed) {
                (PointerButton::Primary, true) => Pointer::Down,
                (PointerButton::Primary, false) => Pointer::Up,
                (PointerButton::Secondary, true) => Pointer::RightDown,
                (PointerButton::Secondary, false) => Pointer::RightUp,
                _ => return true,
            };
            screen.pointer(face, event, None)
        }
        WindowEvent::PointerLeft { .. } => {
            // Rune takes its cursor back here.
            overlay.cursor = None;
            return true;
        }
        // A key that is held goes on moving things and does nothing else again. The keys that opened the
        // screen may still be down.
        WindowEvent::Key(key) if key.pressed => press(key)
            .filter(|press| !key.repeat || matches!(&*press.key, "Left" | "Right" | "Up" | "Down" | "Tab") || press.key == "Space" && screen.is_held)
            .and_then(|press| screen.key(&press)),
        WindowEvent::Key(key) => {
            if base(key) == Some("Space") {
                screen.space_up();
            }
            None
        }
        WindowEvent::Resized { width, height } => {
            let face = &screen.faces[face];
            overlay.zoom = (f64::from(*width) / f64::from(face.width), f64::from(*height) / f64::from(face.height));
            return false;
        }
        WindowEvent::CloseRequested => Some(Ending::Cancel),
        _ => return event.is_consumable(),
    };
    tx.live_only();
    if let Some(ending) = ending
        && shared.ending.is_none()
    {
        log::trace("selection-ended");
        shared.ending = Some(ending);
        // Not `tx.quit()`, which ends the process before the capture is delivered.
        shared.windows.iter().for_each(WindowHandle::close);
    }
    true
}

/// The key's own letter in the current layout, whatever Shift or Control make of it.
fn base(key: &RawKeyEvent) -> Option<&str> {
    match key.key_without_modifiers.as_ref().unwrap_or(&key.logical_key) {
        LogicalKey::Named(name) => Some(name),
        LogicalKey::Character(text) if text == " " => Some("Space"),
        LogicalKey::Character(text) => Some(text),
        _ => None,
    }
}

fn press(key: &RawKeyEvent) -> Option<KeyPress> {
    let name = base(key)?;
    let name = match &key.physical_key {
        // Letters of other alphabets stand where Latin ones do.
        PhysicalKey::Code(code) if !name.is_ascii() && format!("{code:?}").starts_with("Key") => format!("{code:?}").split_off(3),
        _ => name.strip_prefix("Arrow").unwrap_or(name).to_owned(),
    };
    let Mods { shift, ctrl, alt, logo, .. } = key.mods;
    Some(KeyPress { key: name, shift, ctrl, alt, logo })
}

#[cfg(test)]
mod tests {
    use super::*;
    use enquadre_core::config::QuickActions;
    use rune::{App, Env, Runtime};

    /// The window over the first test screenshot, 600 by 300, without a system window.
    fn open(size: (f32, f32)) -> (Rc<RefCell<Shared>>, Runtime<Overlay>) {
        let shared = Rc::new(RefCell::new(Shared {
            screen: super::super::screen::tests::screen(QuickActions::default()),
            windows: Vec::new(),
            ending: None,
            shown: None,
            settled: Box::new(|_, _, _| {}),
            was_focused: true,
            asks_for_click: false,
        }));
        let spec = AppSpec { poll: Some(poll), ..AppSpec::without_init(site::NAME, size, view) };
        let mut window = App::new(spec).with_state(Overlay::new(&shared, 0)).headless_runtime(size, Env::new(true, 1.));
        window.frame(0.);
        (shared, window)
    }

    fn send(window: &mut Runtime<Overlay>, input: WindowEvent) {
        window.update(|overlay, tx| {
            event(overlay, &input, tx);
        });
    }

    fn moved(x: f64, y: f64) -> WindowEvent {
        WindowEvent::PointerMoved { x: x as f32, y: y as f32, physical_x: x, physical_y: y, mods: Mods::NONE }
    }

    fn button(button: PointerButton, pressed: bool) -> WindowEvent {
        WindowEvent::PointerButton { button, pressed, position: None, mods: Mods::NONE }
    }

    #[test]
    fn the_tiles_cover_the_window() {
        for size in [(600., 300.), (300., 150.)] {
            let (shared, window) = open(size);
            let tiles = shared.borrow().screen.faces[0].tiles.len();
            let boxes: Vec<_> = window.elements().into_iter().map(|element| element.rect).filter(|r| (r[2], r[3]) != size).collect();
            assert_eq!(boxes.len(), tiles);
            let area: f32 = boxes.iter().map(|r| r[2] * r[3]).sum();
            assert!((area - size.0 * size.1).abs() < 1., "{area} of {size:?}");
        }
    }

    #[test]
    fn a_drag_selects_in_the_images_pixels() {
        let (shared, mut window) = open((600., 300.));
        // A window that shows each pixel twice as large.
        send(&mut window, WindowEvent::Resized { width: 1200, height: 600 });
        send(&mut window, moved(100., 80.));
        send(&mut window, button(PointerButton::Primary, true));
        send(&mut window, moved(300., 200.));
        window.frame(0.02);
        send(&mut window, button(PointerButton::Primary, false));
        let settled = Rc::new(RefCell::new(None));
        let kept = settled.clone();
        shared.borrow_mut().settled = Box::new(move |image, area, _| *kept.borrow_mut() = Some((image.width, area)));
        window.frame(0.02);
        assert_eq!(*settled.borrow(), Some((100, Rect::new(50, 40, 150, 100))));
        assert!(shared.borrow().ending.is_none());
        send(&mut window, WindowEvent::CloseRequested);
        assert_eq!(shared.borrow().ending, Some(Ending::Cancel));
    }

    /// Shortcuts work in any alphabet: by the letter, or by the key's place when it is no Latin one.
    #[tear_pbt::test]
    fn letters_of_every_alphabet_are_keys() {
        use rune::{KeyLocation, PhysicalKeyCode as Code};
        use tear_pbt::prelude::*;
        let place = gens::constant_from([(Code::KeyC, "C"), (Code::KeyS, "S"), (Code::KeyM, "M"), (Code::KeyW, "W"), (Code::Semicolon, "")]);
        let typed = gens::constant_from(["c", "w", "s", "\u{441}", "\u{44b}", "\u{3c8}", "\u{5d1}", "\u{3148}", "\u{e9}", "Escape"]);
        property((place, typed, gens::bool()), |cx, ((code, place), typed, ctrl)| {
            let logical = if typed == "Escape" { LogicalKey::Named(typed.into()) } else { LogicalKey::Character(typed.into()) };
            let mods = Mods { ctrl, ..Mods::NONE };
            let event = RawKeyEvent::from_parts(
                PhysicalKey::Code(code), logical.clone(), Some(logical), KeyLocation::Standard, true, false, None, mods, Mods::NONE,
            );
            let press = press(&event).unwrap();
            prop_assert_eq!(press.ctrl, ctrl);
            let foreign = !typed.is_ascii() && !place.is_empty();
            cx.collect(if foreign { "by place" } else { "by letter" });
            prop_assert_eq!(press.key.to_lowercase(), if foreign { place.to_lowercase() } else { typed.to_lowercase() });
        })
        .cover("by place", 10.)
        .example(((Code::KeyC, "C"), "\u{441}", true))
        .check();
    }

    /// A press of a key, `repeat` while it stays down.
    fn typed(name: &str, repeat: bool, mods: Mods) -> WindowEvent {
        let key = if name.len() > 1 { LogicalKey::Named(name.into()) } else { LogicalKey::Character(name.into()) };
        let physical = PhysicalKey::Code(rune::PhysicalKeyCode::F1);
        WindowEvent::Key(RawKeyEvent::from_parts(physical, key.clone(), Some(key), rune::KeyLocation::Standard, true, repeat, None, mods, Mods::NONE))
    }

    /// Found by the property below: Ctrl+Shift+R, still down when the screen opened, chose the last region,
    /// and Enter would have copied it.
    #[test]
    fn the_keys_that_opened_the_screen_do_nothing_there() {
        let _alone = super::super::screen::tests::alone();
        let (shared, mut window) = open((600., 300.));
        send(&mut window, moved(100., 80.));
        for name in ["r", "w", "c", "Enter", "Escape"] {
            send(&mut window, typed(name, true, Mods::NONE));
            let state = shared.borrow().screen.state();
            assert!(!state.selected && state.toggles.snap && shared.borrow().ending.is_none(), "{name}");
        }
        send(&mut window, typed("r", false, Mods::NONE));
        assert!(shared.borrow().screen.state().selected);
        crate::output::wait();
    }

    /// A key that is held, perhaps since before the screen opened, only goes on moving the selection or the
    /// focus: it flips no switch again and ends nothing.
    #[tear_pbt::test]
    fn a_held_key_only_moves() {
        let _alone = super::super::screen::tests::alone();
        use tear_pbt::prelude::*;
        let names = gens::constant_from(["w", "m", "g", "r", "c", "s", "Enter", "Escape", "Space", "Tab", "ArrowLeft", "ArrowDown"]);
        let presses = gens::vec(gens::tuple((names, gens::usize_range(0..=3), gens::bool())), 1..=6);
        property(gens::tuple((presses, gens::bool())), |cx, (presses, selects)| {
            let (all, mut one) = open((600., 300.));
            let (once, mut other) = open((600., 300.));
            for window in [&mut one, &mut other] {
                send(window, moved(100., 80.));
                if selects {
                    send(window, button(PointerButton::Primary, true));
                    send(window, moved(300., 200.));
                    send(window, button(PointerButton::Primary, false));
                }
            }
            for (name, repeats, ctrl) in presses {
                let mods = Mods { ctrl, ..Mods::NONE };
                let moves = name == "Tab" || name.starts_with("Arrow");
                // The key that started the capture may still be down.
                let was_down = repeats == 3;
                for n in 0..=repeats {
                    let is_repeat = n > 0 || was_down;
                    send(&mut one, typed(name, is_repeat, mods));
                    if moves || !is_repeat {
                        send(&mut other, typed(name, false, mods));
                    }
                }
                cx.collect(if moves { "moves" } else if repeats > 0 { "held" } else { "pressed" });
                prop_assert_eq!(&all.borrow().ending, &once.borrow().ending, "{name}");
                if all.borrow().ending.is_some() {
                    return;
                }
                prop_assert_eq!(all.borrow().screen.state(), once.borrow().screen.state(), "{name}");
            }
        })
        .cover("held", 10.)
        .cover("moves", 5.)
        .runs(30)
        .check();
        crate::output::wait();
    }

    #[test]
    fn asks_for_a_click_only_while_another_app_has_the_keyboard() {
        let (shared, mut window) = open((600., 300.));
        window.frame(1.);
        assert!(!shared.borrow().asks_for_click);
        shared.borrow_mut().was_focused = false;
        window.frame(1.);
        assert!(shared.borrow().asks_for_click);
        window.update(|overlay, tx| focus(overlay, true, tx));
        assert!(!shared.borrow().asks_for_click);
    }
}
