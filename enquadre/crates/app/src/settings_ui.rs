//! `--settings`: the Settings window. Every change is written to the settings file at once, so there is no
//! Save button and nothing to lose; the tray and the next capture read the file when they need a value.
//!
//! The tray lets go of every shortcut while this window is open, so any of them can be pressed here, and
//! registers the saved ones when it closes. Start at login stays in the tray's menu: it is the system's to
//! keep, not the settings file's.

mod files;
#[cfg(test)]
mod tests;
pub mod widgets;

use crate::{
    child,
    dialog::{self, Answer, Ask},
    log,
    output::{self, in_order},
    paddle, platform, shortcuts, site, sound, store,
    theme::{self, ShortcutField, ShortcutHost, TEXT, label, rgb, rgba},
    update_ui::{self, Updates},
};
use enquadre_core::{
    config::{self, OcrEngine, Paddle, Platform, Quick, Settings, Trigger},
    media::Cue,
};
use files::{Files, Trouble};
use rune::{App, AppHandle, AppSpec, Cursor, Cx, El, Key, KeyEvent, TextEdit, Tx, WindowOptions, col, el, row, text_input};
use std::sync::Arc;
use theme::{ACCENT, EDGE, FOCUS, MEDIUM, PROBLEM, QUIET, RAISED, SUBTLE};
use widgets::{command_hint, section, segments, setting, small_button, small_text, stepper, text_button, toggle};

/// Two columns side by side: the shortcut and capture screen on the left, saving, after-capture and
/// updates on the right. The command field inside a column is 400 wide.
const COLUMN: f32 = 420.;
const GUTTER: f32 = 24.;
const PAD: f32 = 14.;
const WIDTH: f32 = 2. * COLUMN + GUTTER + 2. * PAD;
// Fits both columns, including two shortcut fields on the left and, on the right, sounds, notifications
// (or the Dock icon) and the PaddleOCR status row. With more lines than that the window grows.
const HEIGHT: f32 = 660.;

pub struct State {
    pub app: AppHandle<State>,
    files: Arc<dyn Files>,
    /// Changes not yet in the file. While there are some, `settings` is ahead of it.
    writing: usize,
    pub settings: Settings,
    shortcut: ShortcutField,
    command: TextEdit,
    command_problem: Option<String>,
    /// The quick shortcut whose field waits for keys.
    recording: Option<Trigger>,
    /// The quick shortcut that can't be turned on before it has keys, so its field shows though it is off.
    wanted: Option<Trigger>,
    /// Why the last keys pressed can't be a shortcut.
    keys_problem: Option<String>,
    /// On Wayland, where apps get no global shortcuts: the commands to bind for the main shortcut, copy and
    /// save, in this order.
    commands: Option<[Option<String>; 3]>,
    paddle: Option<PaddleChoice>,
    pub updates: Updates,
    ask: fn(Ask, Box<dyn FnOnce(Answer) + Send>),
}

struct PaddleChoice {
    package: &'static Paddle,
    is_installed: bool,
    status: PaddleStatus,
}

enum PaddleStatus {
    Idle,
    Downloading,
    /// Installed just now.
    Ready,
    Problem(String),
}

const SHORTCUT: ShortcutHost<State> = ShortcutHost { field: |s| &mut s.shortcut, save: State::save_shortcut };

impl State {
    fn load(app: AppHandle<State>) -> State {
        let commands = platform::is_wayland().then(|| [Trigger::Main, Trigger::Copy, Trigger::Save].map(platform::desktop_command));
        let mut state = State::new(app, Arc::new(files::Disk));
        state.commands = commands;
        state.paddle = paddle::package().map(|package| PaddleChoice { package, is_installed: paddle::is_installed(package), status: PaddleStatus::Idle });
        state.updates = Updates::load();
        state
    }

    fn new(app: AppHandle<State>, files: Arc<dyn Files>) -> State {
        let settings = files.load();
        State {
            app,
            writing: 0,
            shortcut: ShortcutField::default(),
            command: TextEdit::new(settings.after.clone().unwrap_or_default()),
            command_problem: None,
            recording: None,
            wanted: None,
            keys_problem: None,
            commands: None,
            paddle: None,
            updates: Updates::default(),
            ask: |ask, then| dialog::ask(ask, then),
            files,
            settings,
        }
    }

    /// Changes the settings here at once, and in the file right after.
    pub fn change(&mut self, edit: impl Fn(&mut Settings) + Send + 'static) {
        edit(&mut self.settings);
        self.write(move |files| files.update(Box::new(edit)).map_err(Trouble::Failed), |_, _| {});
    }

    /// Runs `write` after the ones before it, then `done`, and shows what the file says.
    fn write(&mut self, write: impl FnOnce(&dyn Files) -> Result<(), Trouble> + Send + 'static, done: fn(&mut State, Trouble)) {
        self.writing += 1;
        let (app, files) = (self.app.clone(), self.files.clone());
        in_order(move || {
            let result = write(&*files);
            if let Err(Trouble::Failed(error)) = &result {
                eprintln!("Could not save the settings: {error}");
            }
            let settings = files.load();
            app.update(move |s, _| {
                s.writing -= 1;
                if s.writing == 0 {
                    s.settings = settings;
                }
                if let Err(trouble) = result {
                    done(s, trouble);
                }
            });
        });
    }

    // ---- Shortcuts

    fn save_shortcut(&mut self, keys: String, _: &mut Tx) {
        shortcuts::save_main(&self.app, keys, |s, saved, _| {
            s.shortcut.problem = saved.err();
            // The quick shortcuts are checked against, and derived from, the new one.
            s.write(|_| Ok(()), |_, _| {});
        });
    }

    /// Puts `trigger` on its own shortcut, `keys` if given, else the one it has or derives. The file gets
    /// checked too: another Settings window may have changed the other shortcuts.
    fn set_own(&mut self, trigger: Trigger, keys: Option<String>) -> Result<(), String> {
        let own = move |settings: &Settings| {
            config::with_own_shortcut(Platform::HOST, settings, trigger, keys.as_deref()).unwrap_or_else(|trap| Err(trap.to_string()))
        };
        self.settings = own(&self.settings)?;
        self.write(
            move |files| files.try_update(Box::new(own)),
            |s, trouble| {
                s.keys_problem = Some(match trouble {
                    Trouble::Refused(problem) => problem,
                    Trouble::Failed(error) => format!("Could not save the shortcut: {error}"),
                });
            },
        );
        Ok(())
    }

    fn choose_quick(&mut self, trigger: Trigger, quick: Quick, tx: &mut Tx) {
        self.wanted = None;
        self.keys_problem = None;
        tx.blur();
        if quick != Quick::Own {
            return self.change(move |s| *quick_of(s, trigger) = quick);
        }
        // Without usable keys, record some: the field shows why and waits.
        if let Err(problem) = self.set_own(trigger, None) {
            self.keys_problem = Some(problem);
            self.wanted = Some(trigger);
            tx.focus(quick_ids(trigger)[3], false);
        }
    }

    /// Keys pressed while the field of a quick shortcut waits: the first full combination becomes the
    /// shortcut; Escape gives up.
    fn record(&mut self, trigger: Trigger, event: &KeyEvent, tx: &mut Tx) {
        let mods = event.mods;
        if event.key == Key::Escape && !(mods.ctrl || mods.alt || mods.shift || mods.logo) {
            self.keys_problem = None;
            self.wanted = None;
            return tx.blur();
        }
        let Some(keys) = shortcuts::recorded(event, tx) else { return };
        match keys.and_then(|keys| self.set_own(trigger, Some(keys))) {
            Ok(()) => {
                self.keys_problem = None;
                self.wanted = None;
                tx.blur();
            }
            Err(problem) => self.keys_problem = Some(problem),
        }
    }

    fn folder_chosen(&mut self, answer: Answer) {
        match answer {
            // The settings are lines of text. A folder with nearly the same name would be another one.
            Ok(Some(folder)) => match folder.into_os_string().into_string() {
                Ok(folder) if !folder.contains('\n') && !folder.ends_with('\r') => self.change(move |settings| settings.folder = Some(folder.clone())),
                Ok(folder) => output::notify(&format!("The name of {folder:?} has a line break. Choose another folder.")),
                Err(folder) => output::notify(&format!("The name of {} can't be read. Choose another folder.", folder.display())),
            },
            Ok(None) => {}
            Err(error) => output::notify(&format!("Could not open the folder dialog. {error}")),
        }
    }

    // ---- After capture

    fn save_command(&mut self) {
        match config::command_setting(&self.command.text) {
            Ok(Ok(command)) => {
                self.command_problem = None;
                self.change(move |s| s.after.clone_from(&command));
            }
            Ok(Err(problem)) => self.command_problem = Some(problem),
            Err(trap) => self.command_problem = Some(trap.to_string()),
        }
    }

    /// Whether a paste was refused, and why is shown.
    fn refuse_paste(&mut self, pasted: &str) -> bool {
        let problem = log::answer(config::command_setting(pasted)).and_then(Result::err);
        let is_refused = problem.is_some();
        if is_refused {
            self.command_problem = problem;
        }
        is_refused
    }

    // ---- Text recognition

    fn choose_engine(&mut self, engine: OcrEngine) {
        if let Some(paddle) = &mut self.paddle
            && !matches!(paddle.status, PaddleStatus::Downloading)
        {
            paddle.status = PaddleStatus::Idle;
        }
        self.change(move |s| s.ocr_engine = Some(engine));
    }

    fn download_paddle(&mut self) {
        let Some(paddle) = &mut self.paddle else { return };
        if matches!(paddle.status, PaddleStatus::Downloading) {
            return;
        }
        paddle.status = PaddleStatus::Downloading;
        let (app, package) = (self.app.clone(), paddle.package);
        std::thread::spawn(move || {
            let result = paddle::install(package);
            let is_installed = paddle::is_installed(package);
            app.update(move |s, _| {
                let Some(paddle) = &mut s.paddle else { return };
                paddle.is_installed = is_installed;
                paddle.status = result.map_or_else(PaddleStatus::Problem, |()| PaddleStatus::Ready);
            });
        });
    }
}

fn quick_of(settings: &mut Settings, trigger: Trigger) -> &mut Quick {
    if trigger == Trigger::Save { &mut settings.quick_save } else { &mut settings.quick_copy }
}

/// The keys of the choices and of the shortcut field.
fn quick_ids(trigger: Trigger) -> [&'static str; 4] {
    match trigger {
        Trigger::Save => ["save-off", "save-main", "save-own", "save-keys"],
        _ => ["copy-off", "copy-main", "copy-own", "copy-keys"],
    }
}

fn flip(key: &'static str, label: &'static str, s: &State, field: fn(&mut Settings) -> &mut bool) -> El {
    let on = *field(&mut s.settings.clone());
    // Sets what the switch showed, whatever another window made of the file meanwhile.
    toggle(key, label, on).on_press(move |s: &mut State| s.change(move |settings| *field(settings) = !on))
}

// ---- Sections

/// The capture shortcut: the field the welcome window has too, or the command to bind.
fn capture_row(s: &State) -> El {
    match &s.commands {
        Some([main, ..]) => col().child(setting("Capture shortcut")).child(command_hint("--capture", "capture-command", main)),
        None => col().px(10.).child(theme::shortcut_field(&s.shortcut, &s.settings, SHORTCUT)),
    }
}

/// A quick action's rows: where it lives, and its own shortcut when it has one.
fn quick_rows(s: &State, trigger: Trigger) -> El {
    let (name, keys_name) = if trigger == Trigger::Save { ("Quick save", "Quick-save shortcut") } else { ("Quick copy", "Quick-copy shortcut") };
    let quick = *quick_of(&mut s.settings.clone(), trigger);
    let [off, main, own, field] = quick_ids(trigger);
    let set = move |s: &mut State, quick: Quick, tx: &mut Tx| s.choose_quick(trigger, quick, tx);
    let choices = [(off, "Off", Quick::Off), (main, "Main shortcut", Quick::Main), (own, "Own shortcut", Quick::Own)];
    if let Some([_, copy, save]) = &s.commands {
        let shown = if quick == Quick::Own { Quick::Off } else { quick };
        let (flags, command) = if trigger == Trigger::Save { ("--capture --save", save) } else { ("--capture --copy", copy) };
        return col().child(setting(name).child(segments(name, shown, &choices[..2], set))).child(command_hint(flags, field, command));
    }
    let rows = col().child(setting(name).child(segments(name, quick, &choices, set)));
    if quick != Quick::Own && s.wanted != Some(trigger) {
        return rows;
    }
    let waiting = s.recording == Some(trigger);
    let keys = if waiting {
        "Press keys…".to_owned()
    } else {
        let keys = log::answer(config::quick_accelerator(Platform::HOST, &s.settings, trigger)).flatten();
        keys.and_then(|keys| log::answer(config::hotkey_label(Platform::HOST, &keys))).unwrap_or_else(|| "Not set".into())
    };
    let field = row()
        .key(field)
        .role("button")
        .label(format!("{keys_name}, {keys}"))
        .focusable(true)
        .items_center()
        .h(28.)
        .px(10.)
        .radius(7.)
        .fill(rgb(if waiting { 0x3a1a26 } else { RAISED }))
        .border(1., if waiting { rgb(ACCENT) } else { rgba(EDGE) })
        .cursor(Cursor::Pointer)
        .child(label(keys).font(theme::sans(13., MEDIUM)))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.keys_problem = None;
            s.wanted = s.wanted.filter(|wanted| *wanted == trigger);
            tx.focus(quick_ids(trigger)[3], false);
        })
        .on_focus_change(move |s: &mut State, focused, _: &mut Tx| {
            if focused {
                s.recording = Some(trigger);
            } else {
                s.recording = s.recording.filter(|recording| *recording != trigger);
            }
        })
        .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            s.record(trigger, event, tx);
            true
        });
    rows.child(setting(keys_name).child(field))
}

fn shortcuts_section(s: &State) -> El {
    let delay = s.settings.delay;
    let hint = s.keys_problem.clone().map_or_else(
        || small_text(log::answer(config::main_shortcut_hint(&s.settings)).unwrap_or_default(), QUIET),
        |problem| small_text(problem, PROBLEM),
    );
    section("Shortcut")
        .child(capture_row(s))
        .child(stepper("Delay before capture", ["delay-down", "delay-up"], format!("{delay} s"), [delay > 0, delay < 10], |s, up| {
            s.change(move |settings| _ = log::answer(settings.step_delay(up)));
        }))
        .child(quick_rows(s, Trigger::Copy))
        .child(quick_rows(s, Trigger::Save))
        .child(hint.wrap().px(10.))
}

fn capture_section(s: &State) -> El {
    section("Capture screen")
        .child(flip("snap", "Snap to windows", s, |s| &mut s.snap))
        .child(flip("magnifier", "Magnifier", s, |s| &mut s.magnifier))
        .child(flip("guides", "Crosshair guides", s, |s| &mut s.guides))
        .child(flip("cursor", "Include cursor", s, |s| &mut s.cursor))
        .child(flip("icon-only", "Icon-only buttons", s, |s| &mut s.icon_only))
}

fn saving_section(s: &State) -> El {
    let quality = s.settings.quality;
    let folder = log::answer(s.settings.folder_label(Platform::HOST)).unwrap_or_default();
    let change = small_button("folder", "Change").on_press(|s: &mut State| {
        let app = s.app.clone();
        (s.ask)(Ask::Folder, Box::new(move |answer| app.update(|s, _| s.folder_chosen(answer))));
    });
    section("Saving")
        .child(flip("ask-save", "Ask where to save", s, |s| &mut s.ask_save))
        .child(
            setting("Save folder").gap(12.).child(
                row()
                    .shrink()
                    .items_center()
                    .gap(4.)
                    .child(label(folder).key("folder-label").font(theme::sans(13., theme::REGULAR)).color(rgb(SUBTLE)).truncate().shrink())
                    .child(change),
            ),
        )
        .child(stepper("JPEG quality", ["quality-down", "quality-up"], quality.to_string(), [quality > 10, quality < 100], |s, up| {
            s.change(move |settings| _ = log::answer(settings.step_quality(up)));
        }))
}

/// The after-capture command. It is saved as it is typed.
fn command_field(s: &State) -> El {
    let typing = s.command.focused;
    let field = text_input(&s.command, theme::mono(12.))
        .key("command")
        .label("Command to run after a capture")
        .w_full()
        .on_edit(|s: &mut State| &mut s.command)
        .single_line()
        .placeholder(if typing { "" } else { "curl -s -F file=@{file} https://…" }, rgb(QUIET))
        .caret(rgb(TEXT), rgba(FOCUS).alpha(0.3))
        .on_input_change(|s: &mut State, _: &mut Tx| s.save_command())
        .on_input_paste(|s: &mut State, pasted, _: &mut Tx| s.refuse_paste(pasted.text()))
        .on_submit(|_: &mut State, tx: &mut Tx| tx.blur())
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| match event.key {
            Key::Escape => {
                tx.blur();
                true
            }
            // With a modifier, Backspace empties the field.
            Key::Backspace if event.mods.ctrl || event.mods.cmd || event.mods.alt => {
                s.command = TextEdit::new(String::new());
                s.command.focused = true;
                s.save_command();
                true
            }
            _ => false,
        });
    let help = match &s.command_problem {
        Some(problem) => small_text(problem.clone(), PROBLEM),
        None => small_text("Runs after every copy or save. {file} is the image; a link it prints is copied.", QUIET),
    };
    col()
        .gap(6.)
        .px(10.)
        .pb(4.)
        .child(
            row()
                .items_center()
                .h(36.)
                .px(10.)
                .radius(8.)
                .fill(rgb(RAISED))
                .border(1., rgba(if typing { FOCUS } else { EDGE }))
                .cursor(Cursor::Text)
                .on_press(|_: &mut State, tx: &mut Tx| tx.focus("command", false))
                .child(field),
        )
        .child(help.wrap())
}

fn after_section(s: &State) -> El {
    let sound = s.settings.sound;
    let mut section = section("After capture").child(command_field(s)).child(toggle("sound", "Capture sounds", sound).on_press(
        move |s: &mut State| {
            s.change(move |settings| settings.sound = !sound);
            if !sound {
                output::start(|| sound::play_now(Cue::Done));
            }
        },
    ));
    if !cfg!(target_os = "macos") {
        let name = if cfg!(windows) { "Tray notifications" } else { "Notifications" };
        section = section.child(flip("notifications", name, s, |s| &mut s.notifications));
    }
    section
}

fn recognition_rows(s: &State, paddle: &PaddleChoice) -> El {
    let system = match Platform::HOST {
        Platform::Windows => "Windows native",
        Platform::Macos => "macOS native",
        Platform::Linux => "Tesseract",
    };
    let choices = [("ocr-system", system, Some(OcrEngine::System)), ("ocr-paddle", "PaddleOCR", Some(OcrEngine::Paddle))];
    let set = |s: &mut State, engine: Option<OcrEngine>, _: &mut Tx| {
        if let Some(engine) = engine {
            s.choose_engine(engine);
        }
    };
    let name = "Text recognition";
    let rows = col().gap(4.).child(setting(name).child(segments(name, s.settings.ocr_engine, &choices, set)));
    if s.settings.ocr_engine != Some(OcrEngine::Paddle) {
        return rows;
    }
    let tenths = paddle.package.tenths_of_mb;
    let (words, color, action) = match &paddle.status {
        PaddleStatus::Downloading => ("Downloading PaddleOCR...".to_owned(), SUBTLE, None),
        PaddleStatus::Ready => ("PaddleOCR is ready.".to_owned(), SUBTLE, None),
        PaddleStatus::Problem(problem) if !paddle.is_installed => (problem.clone(), PROBLEM, Some("Retry")),
        _ if !paddle.is_installed => (format!("Downloads {}.{} MB on first use.", tenths / 10, tenths % 10), QUIET, Some("Download")),
        _ => return rows,
    };
    let mut status = row().items_center().justify_between().gap(12.).px(10.).child(small_text(words, color).wrap().shrink());
    if let Some(action) = action {
        status = status.child(small_button("download-paddle", action).on_press(|s: &mut State| s.download_paddle()));
    }
    rows.child(status)
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    theme::apply(cx);
    let column = || col().w(COLUMN).gap(16.);
    let mut right = column().child(saving_section(s)).child(after_section(s));
    if cfg!(target_os = "macos") {
        let on = s.settings.dock_icon;
        right = right.child(toggle("dock-icon", "Show Dock icon", on).on_press(move |s: &mut State| {
            s.change(move |settings| settings.dock_icon = !on);
            in_order(platform::dock_icon_changed);
        }));
    }
    if let Some(paddle) = &s.paddle {
        right = right.child(recognition_rows(s, paddle));
    }
    if let Some(updates) = update_ui::section(s) {
        right = right.child(updates);
    }
    let file = text_button("file", "Open settings file", SUBTLE).on_press(|_: &mut State| output::start(open_file));
    theme::fitted_window(HEIGHT)
        .gap(16.)
        .px(PAD)
        .pt(18.)
        .pb(PAD)
        .child(row().gap(GUTTER).child(column().child(shortcuts_section(s)).child(capture_section(s))).child(right))
        .child(el().grow(1.))
        .child(
            // The version, so bug reports can say which build they came from.
            row()
                .items_center()
                .justify_between()
                .child(small_text(format!("{} {}", site::NAME, site::VERSION), SUBTLE))
                .child(file),
        )
}

/// Opens `settings.txt` in a text editor. Blocks.
fn open_file() {
    let path = store::file("settings.txt");
    if !path.exists() {
        let _ = store::update(|_| {});
    }
    let editor = log::answer(config::text_editor(Platform::HOST)).unwrap_or_default();
    let Some((program, args)) = editor.split_first() else { return };
    if let Err(error) = std::process::Command::new(program).args(args).arg(&path).spawn() {
        output::notify(&format!("Could not open the settings file. {error}"));
    }
}

/// Copies a desktop command. The window may close right after, so it can't be the one that serves it.
fn copy_command(command: String) {
    output::start(move || {
        if !child::copy_text_detached(&command) {
            output::notify("Could not copy to the clipboard.");
        }
    });
}

fn spec() -> AppSpec<State> {
    AppSpec { scenes: SCENES, ..theme::spec("Enquadre settings", (WIDTH, HEIGHT), view) }
}

fn window() -> App<State> {
    theme::app(spec()).window_options(WindowOptions::default().resizable(false)).fit_content_height()
}

/// On macOS, gives this process a Dock icon while the settings ask for one. Call it once a window is open.
pub fn follow_dock_icon<S: 'static>(app: AppHandle<S>) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let sync = move || {
        let app = app.clone();
        in_order(move || {
            let show = store::load().dock_icon;
            app.update(move |_, _| platform::show_dock_icon(show));
        });
    };
    sync();
    platform::on_dock_icon_change(sync);
}

/// Runs the window until it is closed.
pub fn run() {
    let app = window().centered();
    let app = app.on_close_request(update_ui::on_close_request);
    // Without a Dock icon, as the tray.
    let app = if cfg!(target_os = "macos") && !store::load().dock_icon { app.accessory() } else { app };
    let (handle, dock) = (app.handle(), app.handle());
    app.on_ready(move |_| follow_dock_icon(dock.clone())).init(move || State::load(handle)).run();
}

type Scene = (&'static str, fn(&mut State));

/// States to look at with `--settings --scene <name> --snap <file>` in a debug build.
const SCENES: &[Scene] = &[
    ("default", |s| *s = State { paddle: paddle_scene(false), ..State::new(s.app.clone(), Arc::new(files::Memory::default())) }),
    ("own", |s| {
        scene(s, "default");
        s.settings.quick_copy = Quick::Own;
        s.settings.quick_save = Quick::Own;
        s.settings.copy_shortcut = Some("ctrl+alt+KeyC".into());
        s.settings.save_shortcut = Some("ctrl+alt+KeyS".into());
        s.settings.ocr_engine = Some(OcrEngine::Paddle);
        s.settings.after = Some("curl -s -F file=@{file} https://example.com/upload".into());
        s.command = TextEdit::new("curl -s -F file=@{file} https://example.com/upload");
        s.settings.folder = Some("/home/me/Pictures/Screenshots of a project with a rather long name/2026".into());
        s.updates = Updates::scene("available");
    }),
    ("problems", |s| {
        scene(s, "own");
        s.recording = Some(Trigger::Copy);
        s.keys_problem = Some("Add a modifier key: that key is needed for typing.".into());
        s.shortcut.problem = Some("Another app uses Ctrl+Shift+1. Choose another shortcut.".into());
        s.refuse_paste("one\ntwo");
        if let Some(paddle) = &mut s.paddle {
            paddle.status = PaddleStatus::Problem("Download failed. Check your connection and retry.".into());
        }
        s.updates = Updates::scene("failed");
    }),
    ("wayland", |s| {
        scene(s, "default");
        let command = |flags: &str| Some(format!("/usr/bin/Enquadre {flags}"));
        s.commands = Some([command("--capture"), command("--capture --copy"), command("--capture --save")]);
        s.settings.quick_copy = Quick::Main;
        s.settings.ocr_engine = Some(OcrEngine::Paddle);
        if let Some(paddle) = &mut s.paddle {
            paddle.status = PaddleStatus::Downloading;
        }
        s.updates = Updates::scene("checking");
    }),
    ("managed", |s| {
        scene(s, "default");
        s.updates = Updates::scene("managed");
    }),
];

fn scene(s: &mut State, name: &str) {
    if let Some((_, set)) = SCENES.iter().find(|(scene, _)| *scene == name) {
        set(s);
    }
}

fn paddle_scene(is_installed: bool) -> Option<PaddleChoice> {
    paddle::package().map(|package| PaddleChoice { package, is_installed, status: PaddleStatus::Idle })
}
