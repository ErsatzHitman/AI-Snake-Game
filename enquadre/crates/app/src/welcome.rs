//! `--welcome`: the first-launch window. It has the capture shortcut, Start at login, where Enquadre
//! lives, and on macOS the Screen Recording permission. The tray opens it once, when the settings file says
//! it hasn't been shown, and lets go of its shortcuts while it is open, so the current key can be pressed
//! here too. Every change is saved at once; closing the window in any way keeps the defaults.

use crate::{
    assets::icons,
    child, log,
    output::{self, in_order},
    platform,
    settings_ui::follow_dock_icon,
    shortcuts, store,
    theme::{self, ACCENT, EDGE, MEDIUM, PROBLEM, QUIET, RAISED, REGULAR, ShortcutField, ShortcutHost, TEXT, glyph, label, rgb, rgba},
};
use enquadre_core::config::{self, Platform, Settings, Trigger, Welcome};
use rune::{App, AppHandle, AppSpec, Cursor, Cx, El, Tx, WindowOptions, col, el, row};

struct State {
    app: AppHandle<State>,
    /// What this system offers, from the core.
    layout: Welcome,
    settings: Settings,
    shortcut: ShortcutField,
    /// On Wayland: the command to bind.
    command: Option<String>,
    copied: bool,
    login: bool,
    set_login: fn(bool),
    /// macOS: whether screenshots show more than the wallpaper.
    can_record: bool,
}

const SHORTCUT: ShortcutHost<State> = ShortcutHost { field: |s| &mut s.shortcut, save: State::save_shortcut };

impl State {
    fn save_shortcut(&mut self, keys: String, _: &mut Tx) {
        shortcuts::save_main(&self.app, keys, |s, saved, _| {
            s.shortcut.problem = saved.err();
            let app = s.app.clone();
            in_order(move || {
                let settings = store::load();
                app.update(|s, _| s.settings = settings);
            });
        });
    }

    fn copy(&mut self) {
        let (Some(command), app) = (self.command.clone(), self.app.clone()) else { return };
        output::start(move || {
            let copied = child::copy_text_detached(&command);
            if !copied {
                output::notify("Could not copy to the clipboard.");
            }
            app.update(move |s, _| s.copied = copied);
        });
    }
}

/// Without the Screen Recording permission, macOS captures show only the wallpaper.
#[cfg(target_os = "macos")]
mod permission {
    use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};

    pub fn is_granted() -> bool {
        CGPreflightScreenCaptureAccess()
    }

    /// Shows the system prompt the first time; after a refusal macOS only allows changing it in System
    /// Settings, so that pane opens instead.
    pub fn request() {
        if !CGRequestScreenCaptureAccess() {
            let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture";
            _ = std::process::Command::new("open").arg(pane).spawn();
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod permission {
    pub fn is_granted() -> bool {
        true
    }

    pub fn request() {}
}

fn button(key: &'static str, words: &'static str, color: u32) -> El {
    row()
        .key(key)
        .role("button")
        .label(words)
        .focusable(true)
        .center()
        .h(32.)
        .px(16.)
        .radius(8.)
        .border(1., rgba(EDGE))
        .cursor(Cursor::Pointer)
        .child(label(words).font(theme::sans(13., MEDIUM)).color(rgb(color)))
}

fn small(words: impl Into<String>, color: u32) -> El {
    label(words).font(theme::sans(12., REGULAR)).color(rgb(color))
}

/// Wayland gives apps no global shortcuts: the desktop runs this copy with `--capture`.
fn command(s: &State) -> El {
    let shown = match &s.command {
        Some(command) => row()
            .items_center()
            .gap(8.)
            .padding(4.)
            .pl(10.)
            .radius(8.)
            .fill(rgb(RAISED))
            .border(1., rgba(EDGE))
            .child(label(command.clone()).key("command").font(theme::mono(12.)).truncate().grow(1.).shrink())
            .child(
                theme::quiet_fill(button("copy", if s.copied { "Copied" } else { "Copy" }, TEXT)).h(26.).px(10.).on_press(State::copy),
            ),
        None => small("Could not get the path to Enquadre.", PROBLEM),
    };
    col()
        .gap(6.)
        .pb(6.)
        .child(label("Capture shortcut"))
        .child(small("Add a shortcut in your desktop's keyboard settings with this command:", QUIET).wrap())
        .child(shown)
}

fn permission_rows(s: &State) -> El {
    let words = col().shrink().child(label("Screen recording")).child(small("macOS asks once for screen access.", QUIET));
    let allow = if s.can_record {
        button("allow", "Allowed", QUIET).disabled(true).cursor(Cursor::Default)
    } else {
        theme::quiet_fill(button("allow", "Allow…", TEXT)).on_press(|s: &mut State| {
            let app = s.app.clone();
            output::start(move || {
                permission::request();
                let can_record = permission::is_granted();
                app.update(move |s, _| s.can_record = can_record);
            });
        })
    };
    let line = row().items_center().justify_between().min_h(40.).gap(12.).child(words).child(allow);
    col().child(el().h(1.).my(10.).fill(rgba(0x8080_8a26))).child(line)
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    theme::apply(cx);
    let shortcut = if s.layout.offers_command { command(s) } else { theme::shortcut_field(&s.shortcut, &s.settings, SHORTCUT) };
    let login = row()
        .key("login")
        .role("switch")
        .label(s.layout.login_label.clone())
        .checked(s.login)
        .focusable(true)
        .items_center()
        .justify_between()
        .min_h(40.)
        .cursor(Cursor::Pointer)
        .child(label(s.layout.login_label.clone()))
        .child(theme::switch("switch", "Start at login", s.login).focusable(false).a11y_hidden())
        .on_press(|s: &mut State| {
            s.login = !s.login;
            let (on, set) = (s.login, s.set_login);
            in_order(move || set(on));
        });
    let mut window = theme::fitted_window(s.layout.height as f32)
        .px(24.)
        .pt(24.)
        .pb(20.)
        .child(row().mb(16.).child(glyph(&icons::LOGO, 24., ACCENT)))
        .child(shortcut)
        .child(login);
    if s.layout.asks_permission {
        window = window.child(permission_rows(s));
    }
    window.child(el().grow(1.)).child(
        row()
            .items_center()
            .justify_between()
            .child(small(s.layout.place.clone(), QUIET))
            .child(theme::primary_fill(button("done", "Done", TEXT)).on_press(|_: &mut State, tx: &mut Tx| tx.close_window())),
    )
}

fn set_login(on: bool) {
    if let Err(error) = platform::set_start_at_login(on) {
        output::notify(&format!("Could not change Start at login: {error}"));
    }
}

fn spec(layout: &Welcome) -> AppSpec<State> {
    AppSpec { scenes: SCENES, ..theme::spec("Enquadre", (layout.width as f32, layout.height as f32), view) }
}

fn window(layout: &Welcome) -> App<State> {
    theme::app(spec(layout)).window_options(WindowOptions::default().resizable(false)).fit_content_height()
}

/// Runs the window until it is closed. It is marked shown at once, so a crash or a closed window never
/// brings it back on every launch.
pub fn run() {
    let dock_icon = store::load().dock_icon;
    if let Err(error) = store::update(|settings| settings.onboarded = true) {
        eprintln!("Could not save the settings: {error}");
    }
    // The switch starts on: a tray app that is gone after a restart looks broken.
    set_login(true);
    let Some(layout) = log::answer(config::welcome(Platform::HOST, platform::is_wayland())) else { return };
    let app = window(&layout).centered();
    let app = if cfg!(target_os = "macos") && !dock_icon { app.accessory() } else { app };
    let (handle, dock) = (app.handle(), app.handle());
    app.on_ready(move |_| follow_dock_icon(dock.clone())).init(move || State {
        login: platform::starts_at_login(),
        settings: store::load(),
        command: if layout.offers_command { platform::desktop_command(Trigger::Main) } else { None },
        can_record: permission::is_granted(),
        ..State::new(handle, layout)
    })
    .run();
}

impl State {
    fn new(app: AppHandle<State>, layout: Welcome) -> State {
        State {
            app,
            layout,
            settings: Settings::default(),
            shortcut: ShortcutField::default(),
            command: None,
            copied: false,
            login: true,
            set_login,
            can_record: false,
        }
    }
}

type Scene = (&'static str, fn(&mut State));

/// States to look at with `--welcome --scene <name> --snap <file>` in a debug build.
const SCENES: &[Scene] = &[
    ("default", |_| {}),
    ("recording", |s| s.shortcut.recording = true),
    ("problem", |s| s.shortcut.problem = Some("Another app uses Ctrl+Shift+1. Choose another shortcut.".into())),
    ("wayland", |s| {
        s.command = Some("/home/me/Applications/a-folder-with-a-long-name/Enquadre.AppImage --capture".into());
        s.layout.offers_command = true;
    }),
    ("macos", |s| s.layout.asks_permission = true),
];

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    use std::sync::Mutex;

    fn open(wayland: bool, edit: fn(&mut State)) -> Runtime<State> {
        let layout = config::welcome(Platform::Linux, wayland).unwrap();
        let size = (layout.width as f32, layout.height as f32);
        let app = super::window(&layout);
        let handle = app.handle();
        let mut state = State::new(handle, layout);
        edit(&mut state);
        let mut window = app.with_state(state).headless_runtime(size, Env::new(true, 1.));
        window.frame(0.);
        window
    }

    fn click(window: &mut Runtime<State>, key: &str) {
        let (x, y) = window.find(key).unwrap_or_else(|| panic!("no {key}"));
        window.pointer_down(x, y);
        window.pointer_up(x, y);
        window.frame(0.02);
    }

    #[test]
    fn start_at_login_is_written_on_each_change() {
        static WRITTEN: Mutex<Vec<bool>> = Mutex::new(Vec::new());
        let mut window = open(false, |s| s.set_login = |on| WRITTEN.lock().unwrap().push(on));
        click(&mut window, "login");
        assert!(!window.state.login);
        click(&mut window, "login");
        output::finish();
        assert_eq!(*WRITTEN.lock().unwrap(), [false, true]);
    }

    #[test]
    fn wayland_offers_a_command_to_bind_instead_of_the_field() {
        let window = open(true, |s| s.command = Some("/usr/bin/Enquadre --capture".into()));
        assert!(window.find("copy").is_some() && window.find("capture-keys").is_none());
        // Everything fits: the last button stays inside the window.
        let ([_, y, _, h], _) = window.presented("done").unwrap();
        assert!(y + h <= 302., "{y} + {h}");
        assert!(open(true, |_| {}).find("copy").is_none());
        assert!(open(false, |_| {}).find("capture-keys").is_some());
    }

    #[test]
    fn a_long_shortcut_and_problem_make_the_window_higher() {
        let mut window = open(false, |_| {});
        window.state.app.clone().update(|s, _| {
            s.settings = config::with_main_shortcut(Platform::HOST, &Settings::default(), "ctrl+alt+shift+super+KeyK").unwrap().unwrap();
            s.shortcut.problem = Some("Quick save would have no shortcut left. Give it its own keys first, or pick a main shortcut with fewer modifiers.".into());
        });
        let (width, height) = theme::fit(&mut window);
        let ([x, _, w, _], _) = window.presented("capture-keys").unwrap();
        let ([_, y, _, h], _) = window.presented("done").unwrap();
        assert!(height > 232. && y + h <= height - 19.5 && x + w <= width - 23.5, "{width} x {height}: {} and {}", x + w, y + h);
    }

    /// Whatever the shortcut and what is wrong with it, the window has room for them and all that is below.
    #[tear_pbt::test(runs = 24)]
    fn every_problem_fits() {
        use enquadre_core::config::{Quick, with_main_shortcut};
        use tear_pbt::prelude::*;
        let keys = gens::constant_from(["ctrl+alt+shift+super+KeyK", "ctrl+alt+shift+super+Backspace", "ctrl+alt+KeyK", "ctrl+shift+KeyK", "nonsense", "F9"]);
        let quick = || gens::constant_from([Quick::Off, Quick::Own]);
        let own = || gens::option(gens::constant_from(["shift+ctrl+alt+KeyK", "ctrl+alt+KeyK"]).map(str::to_owned));
        property(gens::tuple((keys.clone(), keys, quick(), quick(), own(), own(), gens::bool(), gens::bool())), |cx, (main, keys, quick_copy, quick_save, copy_shortcut, save_shortcut, wrong, mac)| {
            let settings = Settings { quick_copy, quick_save, copy_shortcut, save_shortcut, ..Settings::default() };
            let saved = with_main_shortcut(Platform::HOST, &Settings::default(), main).unwrap().unwrap_or_default();
            let problem = match with_main_shortcut(Platform::HOST, &settings, keys).unwrap() {
                Err(problem) => problem,
                Ok(_) => config::shortcut_taken(Platform::HOST, keys).unwrap(),
            };
            cx.collect_in("problem", problem.clone());
            let layout = config::welcome(if mac { Platform::Macos } else { Platform::Linux }, false).unwrap();
            let least = (layout.width as f32, layout.height as f32);
            let app = super::window(&layout);
            let state = State::new(app.handle(), layout);
            let mut window = app.with_state(state).headless_runtime(least, Env::new(true, 1.));
            window.frame(0.);
            prop_assert_eq!(window.viewport(), least);
            window.state.app.clone().update(move |s, _| {
                s.settings = saved;
                s.shortcut.problem = wrong.then_some(problem);
            });
            let (width, height) = theme::fit(&mut window);
            if height > least.1 {
                cx.collect("grown");
            }
            prop_assert!(width == least.0 && height >= least.1 && height < 2. * least.1, "{width} x {height}");
            for (key, below) in [("capture-keys", 100.), ("login", 50.), ("done", 19.5)] {
                let ([x, y, w, h], _) = window.presented(key).unwrap();
                prop_assert!(x >= 23.5 && x + w <= width - 23.5, "{key} is from {x} to {}", x + w);
                prop_assert!(y + h <= height - below, "{key} ends {} px above the end", height - y - h);
            }
        })
        .cover("grown", 5.)
        .check();
    }
}
