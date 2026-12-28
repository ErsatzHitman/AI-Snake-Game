//! The look every window shares: colors, text, icons and the small widgets more than one of them has.
//! Lengths are in points. The values are the original's.

use crate::{
    assets::{FAMILIES, FONTS},
    shortcuts, site,
};
use enquadre_core::config::{self, Platform, Settings};
use rune::{App, AppSpec, Color, Cursor, Curve, Cx, Easing, El, HelpLook, Icon, Key, KeyEvent, Shadow, Spring, TextStyle, Tx, col, el, icon, row, text};

pub const BG: u32 = 0x171719; // header and stage
pub const RAISED: u32 = 0x2a2a2e; // label pills, logo plate
pub const TRACK: u32 = 0x3b3b40; // slider track
pub const MUTED: u32 = 0x80808a; // disabled icons only: too faint for text
pub const QUIET: u32 = 0x9696a0; // quiet labels, 4.6:1 on the panel
pub const SUBTLE: u32 = 0xababb4; // number badges, values
pub const TEXT: u32 = 0xfafafa;
// The light wine is for lines, rings and slider fills on the dark stage; the Save button has the
// deeper BUTTON_* shades with light text.
pub const ACCENT: u32 = 0xe07a95;
pub const ACCENT_TEXT: u32 = 0x202023;
pub const BUTTON_TOP: u32 = 0xa43459;
pub const BUTTON_BOTTOM: u32 = 0x8d264a;
pub const BUTTON_HOVER: u32 = 0xb43e64;
pub const BUTTON_PRESSED: u32 = 0x7d2142;
pub const BURGUNDY: u32 = 0x721e3b;
pub const PROBLEM: u32 = 0xff8a8a;
// With alpha, so for `rgba`.
pub const EDGE: u32 = 0x80808a33; // 1 px edge on raised controls
pub const HOVER: u32 = 0x80808a26;
pub const PRESSED: u32 = 0x80808a40;
pub const FOCUS: u32 = 0xfafafa99; // neutral, to read on the panel and on the burgundy button
pub const DOT: u32 = 0x55555d8c; // stage dot grid

/// `0xRRGGBB`
pub fn rgb(color: u32) -> Color {
    Color::srgb(color)
}

/// `0xRRGGBBAA`
pub fn rgba(color: u32) -> Color {
    Color::srgba(color)
}

fn black(alpha: f32) -> Color {
    Color::srgb(0).alpha(alpha)
}

pub const REGULAR: f32 = 400.;
pub const MEDIUM: f32 = 500.;
pub const SEMIBOLD: f32 = 600.;

/// Text in Inter. Its lines are as far apart as the original's, 1.618 of the size.
pub const fn sans(size: f32, weight: f32) -> TextStyle {
    TextStyle::new(size, weight).lh((size * 1.618 + 0.5) as i32 as f32)
}

/// Text in Ioskeley Mono, which has one weight.
pub const fn mono(size: f32) -> TextStyle {
    sans(size, MEDIUM).mono()
}

/// An `AppSpec` with the app's fonts and no initial state: give that to [`app`]'s result with `.init(..)` or
/// `.with_state(..)`. For more, `AppSpec { on_key: Some(..), ..theme::spec(..) }`.
pub fn spec<S: 'static>(title: &'static str, size: (f32, f32), view: fn(&S, &mut Cx<S>) -> El) -> AppSpec<S> {
    AppSpec { fonts: FONTS, families: FAMILIES, min_size: Some(size), ..AppSpec::without_init(title, size, view) }
}

/// The app of a process, known to the desktop as Enquadre.
pub fn app<S: 'static>(spec: AppSpec<S>) -> App<S> {
    // The core decides which keys work without a modifier (Insert).
    App::new(spec).app_id(site::APP_ID).allow_unmodified_shortcuts()
}

/// The window-wide defaults: text color, focus ring and tooltips. Call it at the start of every view.
pub fn apply<S>(cx: &mut Cx<S>) {
    cx.foreground(rgb(TEXT));
    cx.focus_ring(1.5, 1., rgba(FOCUS));
    cx.press_cursor(Cursor::Default);
    // `El::help` with `El::help_keys(keycaps("Ctrl+Z"))`.
    cx.help_look(
        HelpLook::system(true)
            .fill(rgb(TEXT))
            .ink(rgb(BG))
            .ring(0., Color::srgba(0))
            .radius(8.)
            .padding(8., 4.)
            .font(sans(12., MEDIUM))
            .shadows([control_shadow()])
            .keycaps(rgb(BG), rgb(TEXT), mono(11.), false)
            .keycap_shape(18., 4., 4., 2., 6.)
            .delay(0.5),
    );
}

/// Shortcut labels as this platform writes them: the editor takes Cmd for Ctrl on macOS.
pub fn platform_keys(keys: &str) -> String {
    if cfg!(target_os = "macos") { keys.replace("Ctrl+Shift+", "⇧⌘").replace("Ctrl+", "⌘") } else { keys.to_owned() }
}

/// The one keycap of a tooltip, for `El::help_keys`.
pub fn keycaps(keys: &str) -> [String; 1] {
    [platform_keys(keys)]
}

// ---- Surfaces

/// The column that fills a window. Nothing in it moves or fades by itself, as in the original: Rune's
/// default springs are off, and what should move says so (`offset_motion`, `opacity_motion`).
pub fn window() -> El {
    col().w_full().h_full().fill(rgb(BG)).motion(Spring::NONE)
}

/// The column of a window that is `height` high, and higher when its content is. The window needs
/// `App::fit_content_height`.
pub fn fitted_window(height: f32) -> El {
    col().w_full().min_h(height).fill(rgb(BG)).motion(Spring::NONE)
}

/// Shows the last change in a window that has its content's height by now, as the system would make it.
#[cfg(test)]
pub fn fit<S: 'static>(window: &mut rune::Runtime<S>) -> (f32, f32) {
    window.core_mut().host.set_fit_height(true);
    window.frame(0.1);
    let size = (window.viewport().0, window.content_height());
    window.set_viewport(size, 1.);
    window.frame(0.1);
    size
}

pub fn control_shadow() -> Shadow {
    Shadow { x: 0., y: 1., blur: 3., spread: 0., color: black(0.25), inset: false }
}

/// A raised control: a soft top-lit gradient over the stage color, with a 1 px edge.
pub fn raised(element: El) -> El {
    element.gradient(rgb(0x2c2c2f), rgb(0x19191b)).border(1., rgba(EDGE)).box_shadow(control_shadow())
}

/// The burgundy primary button's fill, hover and pressed states.
pub fn primary_fill(element: El) -> El {
    element.gradient(rgb(BUTTON_TOP), rgb(BUTTON_BOTTOM)).hover(rgb(BUTTON_HOVER)).press(rgb(BUTTON_PRESSED))
}

/// A quiet button's hover and pressed states.
pub fn quiet_fill(element: El) -> El {
    element.hover(rgba(HOVER)).press(rgba(PRESSED))
}

/// The floating panel of the dock, trays, menus and the zoom pill: a row with centered children.
pub fn panel() -> El {
    let shadow = |y, blur, alpha| Shadow { x: 0., y, blur, spread: 0., color: black(alpha), inset: false };
    row()
        .items_center()
        .radius(12.)
        .border(1., rgba(EDGE))
        .border_layout()
        .gradient(rgb(0x2e2e31), rgb(0x1f1f22))
        .box_shadow(shadow(3., 9., 0.18))
        .box_shadow(shadow(12., 36., 0.28))
}

/// A vertical hairline between groups of controls.
pub fn divider() -> El {
    el().size(1., 20.).mx(2.).fill(rgba(EDGE))
}

/// A horizontal hairline for menus.
pub fn divider_h() -> El {
    el().w_full().h(1.).my(4.).fill(rgba(EDGE))
}

/// An icon from `assets::icons`.
pub fn glyph(which: &'static Icon, size: f32, color: u32) -> El {
    icon(which, size).color(rgb(color))
}

/// Text as most of the app sets it: 14, regular. Text doesn't take its size from the elements around it, so
/// give any other size right here: `label("16 px").font(mono(12.))`.
pub fn label(words: impl Into<String>) -> El {
    text(words.into()).font(sans(14., REGULAR))
}

// ---- Switch

/// The app's motion curve: a quick ease-out that overshoots a little and settles.
pub const EASE: Easing = Easing::cubic(0.175, 0.885, 0.32, 1.1);

/// A switch showing `on`; add `.on_press`. The knob slides when `on` changes. Pass a `key` that no other
/// element in the window has, and a `label` for screen readers.
pub fn switch(key: &'static str, label: &'static str, on: bool) -> El {
    let slide = Curve::tween(0.15, EASE);
    // Fading the "on" color in over the "off" one follows the knob exactly.
    let fade = |color| el().pin(Some(0.), Some(0.), Some(0.), Some(0.)).fill(rgb(color)).opacity(if on { 1. } else { 0. }).opacity_motion(slide);
    let knob = el()
        .key("knob")
        .size(14., 14.)
        .radius(7.)
        .fill(rgb(SUBTLE))
        .absolute(2., 2.)
        .offset(if on { 14. } else { 0. }, 0.)
        .offset_motion(slide)
        .child(fade(ACCENT_TEXT).key("knob-on").radius(7.));
    el().key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .size(32., 18.)
        .radius(9.)
        .fill(rgb(TRACK))
        .child(fade(ACCENT).key("track-on").radius(9.))
        .child(knob)
}

// ---- Capture shortcut

/// The capture shortcut of the Settings and Welcome windows: the saved keys as key caps. A click records,
/// and the first full combination is checked and saved at once; Escape, Enter or a click elsewhere stops.
/// Both windows run while the tray has let go of its keys, so the current ones can be pressed too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShortcutField {
    pub recording: bool,
    pub problem: Option<String>,
}

/// How a window holds and saves its field.
pub struct ShortcutHost<S> {
    pub field: fn(&mut S) -> &mut ShortcutField,
    /// Starts `shortcuts::save_main`. When it is done, put what went wrong in `problem`, or show the new
    /// settings.
    pub save: fn(&mut S, String, &mut Tx),
}

impl<S> Copy for ShortcutHost<S> {}
impl<S> Clone for ShortcutHost<S> {
    fn clone(&self) -> Self {
        *self
    }
}

pub fn shortcut_field<S: 'static>(field: &ShortcutField, settings: &Settings, host: ShortcutHost<S>) -> El {
    let waiting = field.recording;
    let main = config::main_label(Platform::HOST, settings, None).unwrap_or_default();
    let labels: Vec<&str> = if waiting { vec!["Press keys…"] } else { main.split('+').collect() };
    let mut caps = row()
        .key("capture-keys")
        .role("button")
        .label(format!("Capture shortcut, {main}"))
        .focusable(true)
        .items_center()
        .flex_wrap()
        .shrink()
        .gap(6.)
        .radius(8.)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            *(host.field)(s) = ShortcutField { recording: true, problem: None };
            tx.focus("capture-keys", false);
        })
        .on_focus_lost(move |s: &mut S, _: &mut Tx| (host.field)(s).recording = false)
        .on_key(move |s: &mut S, event: &KeyEvent, tx: &mut Tx| (host.field)(s).recording && record(s, host, event, tx));
    for (i, label) in labels.iter().enumerate() {
        if i > 0 {
            caps = caps.child(text("+").font(sans(12., REGULAR)).color(rgb(QUIET)));
        }
        caps = caps.child(
            row()
                .center()
                .h(30.)
                .min_w(32.)
                .px(10.)
                .radius(7.)
                .border(1., if waiting { rgb(ACCENT) } else { rgba(EDGE) })
                .fill(rgb(if waiting { 0x3a1a26 } else { RAISED }))
                .child(text(*label).font(sans(13., MEDIUM))),
        );
    }
    // Many keys go below the label.
    let line = row().items_center().justify_between().flex_wrap().min_h(40.).child(label("Capture shortcut")).child(caps);

    // The way back to the default sits on the line below with any problem, because the welcome window has
    // no room beside the caps.
    let default = config::main_accelerator(Platform::HOST, &Settings::default()).ok().flatten();
    let is_default = |default: &str| {
        let main = config::main_accelerator(Platform::HOST, settings).ok().flatten();
        main.is_some_and(|main| config::same_accelerator(Platform::HOST, &main, default).unwrap_or(false))
    };
    let reset = default.filter(|default| !waiting && !is_default(default));
    if field.problem.is_none() && reset.is_none() {
        return col().child(line);
    }
    let small = sans(12., REGULAR);
    let mut below = row()
        .items_center()
        .justify_between()
        .gap(8.)
        .pb(4.)
        .child(text(field.problem.clone().unwrap_or_default()).font(small).color(rgb(PROBLEM)).wrap().shrink());
    if let Some(default) = reset {
        let label = format!("Reset to {}", config::hotkey_label(Platform::HOST, &default).unwrap_or_default());
        let button = row().key("capture-reset").focusable(true).px(6.).py(2.).radius(6.).cursor(Cursor::Pointer);
        below = below.child(
            quiet_fill(button)
                .child(text(label).font(small).color(rgb(SUBTLE)))
                .on_press(move |s: &mut S, tx: &mut Tx| (host.save)(s, default.clone(), tx)),
        );
    }
    col().child(line).child(below)
}

fn record<S>(s: &mut S, host: ShortcutHost<S>, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let modified = mods.ctrl || mods.cmd || mods.alt || mods.shift || mods.logo;
    if matches!(event.key, Key::Escape | Key::Enter) && !modified {
        *(host.field)(s) = ShortcutField::default();
        tx.blur();
        return true;
    }
    match shortcuts::recorded(event, tx) {
        Some(Ok(keys)) => {
            *(host.field)(s) = ShortcutField::default();
            tx.blur();
            (host.save)(s, keys, tx);
        }
        Some(Err(problem)) => (host.field)(s).problem = Some(problem),
        None => {}
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Mods, Runtime};

    #[derive(Default)]
    struct State {
        on: bool,
        field: ShortcutField,
        saved: Vec<String>,
    }

    fn view(s: &State, cx: &mut Cx<State>) -> El {
        apply(cx);
        let host = ShortcutHost { field: |s: &mut State| &mut s.field, save: |s, keys, _| s.saved.push(keys) };
        let settings = Settings { hotkey: Some("ctrl+alt+KeyP".into()), ..Settings::default() };
        window()
            .child(shortcut_field(&s.field, &settings, host))
            .child(switch("sound", "Sound", s.on).on_press(|s: &mut State| s.on = !s.on))
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    }

    fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
        rt.key(KeyEvent { key, mods });
        rt.frame(1. / 60.);
    }

    #[test]
    fn widgets_answer_the_pointer_and_the_keyboard() {
        let mut rt = Runtime::new(State::default(), view, (420., 200.), Env::new(true, 1.));
        rt.frame(0.);
        let knob = |rt: &Runtime<State>| rt.presented("knob").unwrap().0[0];
        let off = knob(&rt);
        click(&mut rt, "sound");
        rt.frame(0.05);
        let sliding = knob(&rt);
        rt.frame(0.2);
        assert!(rt.state.on && off < sliding && (knob(&rt) - off - 14.).abs() < 0.01);

        click(&mut rt, "capture-keys");
        assert!(rt.state.field.recording);
        press(&mut rt, Key::Text("a".into()), Mods::NONE);
        assert_eq!(rt.state.field.problem.as_deref(), Some("Add a modifier key: that key is needed for typing."));
        press(&mut rt, Key::Command('k'), Mods { ctrl: true, cmd: true, shift: true, ..Mods::NONE });
        assert_eq!(rt.state.saved, ["ctrl+shift+KeyK"]);
        assert_eq!(rt.state.field, ShortcutField::default());

        click(&mut rt, "capture-keys");
        press(&mut rt, Key::Escape, Mods::NONE);
        assert!(!rt.state.field.recording);
        if cfg!(not(windows)) {
            click(&mut rt, "capture-reset");
            assert_eq!(rt.state.saved.len(), 2);
        }
    }
}
