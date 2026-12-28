use super::{files::Memory, *};
use rune::{Env, Mods, Runtime};
use std::time::Duration;

type Window = Runtime<State>;

struct Test {
    window: Window,
    file: Arc<Memory>,
}

impl Test {
    fn new(text: &str, edit: impl FnOnce(&mut State)) -> Test {
        let file = Arc::new(Memory(text.to_owned().into()));
        let app = super::window().on_close_request(update_ui::on_close_request);
        let mut state = State::new(app.handle(), file.clone());
        edit(&mut state);
        let mut window = app.with_state(state).headless_runtime((WIDTH, HEIGHT), Env::new(true, 1.));
        window.frame(0.);
        Test { window, file }
    }

    /// Clicks, waits for the file to be written, and returns what it holds then.
    fn click(&mut self, key: &str) -> Settings {
        let (x, y) = self.window.find(key).unwrap_or_else(|| panic!("no {key}"));
        self.window.pointer_down(x, y);
        self.window.pointer_up(x, y);
        self.saved()
    }

    fn press(&mut self, key: Key, mods: Mods) -> Settings {
        self.window.key(KeyEvent { key, mods });
        self.saved()
    }

    fn saved(&mut self) -> Settings {
        self.written();
        let saved = self.file.load();
        assert_eq!(self.window.state.settings, saved);
        saved
    }

    /// Waits for the file to be written.
    fn written(&mut self) {
        self.window.frame(0.02);
        while self.window.state.writing > 0 {
            std::thread::sleep(Duration::from_millis(1));
            self.window.frame(0.02);
        }
    }

    fn has(&self, key: &str) -> bool {
        self.window.find(key).is_some()
    }

    /// Where the window's text can be read.
    fn says(&self, words: &str) -> bool {
        self.window.elements().iter().any(|element| element.text.as_deref().is_some_and(|text| text.contains(words)))
    }
}

/// Ctrl+Alt+K as the main shortcut: Windows keeps it as a virtual key.
const MAIN_K: &str = if cfg!(windows) { "shortcut 3 75\n" } else { "hotkey ctrl+alt+KeyK\n" };

const CTRL: Mods = Mods { ctrl: true, cmd: !cfg!(target_os = "macos"), ..Mods::NONE };

#[test]
fn every_switch_is_saved_as_it_is_flipped() {
    let mut test = Test::new("", |_| {});
    type Field = fn(&Settings) -> bool;
    let switches: [(&str, Field); 7] = [
        ("snap", |s| s.snap),
        ("magnifier", |s| s.magnifier),
        ("guides", |s| s.guides),
        ("cursor", |s| s.cursor),
        ("icon-only", |s| s.icon_only),
        ("ask-save", |s| s.ask_save),
        ("sound", |s| s.sound),
    ];
    for (key, field) in switches {
        let before = field(&test.window.state.settings);
        assert_eq!(field(&test.click(key)), !before, "{key}");
        assert_eq!(field(&test.click(key)), before, "{key}");
    }
    let (platform_only, field): (&str, Field) =
        if cfg!(target_os = "macos") { ("dock-icon", |s| s.dock_icon) } else { ("notifications", |s| s.notifications) };
    let before = field(&test.window.state.settings);
    assert_eq!(field(&test.click(platform_only)), !before);
    // Space works as a click does.
    let before = test.click("snap").snap;
    assert_eq!(test.press(Key::Text(" ".into()), Mods::NONE).snap, !before);
}

#[test]
fn steppers_stop_at_their_ends() {
    let mut test = Test::new("quality 15\ndelay 9\n", |_| {});
    assert_eq!(test.click("delay-up").delay, 10);
    assert_eq!(test.click("delay-up").delay, 10);
    assert!(test.says("10 s"));
    assert_eq!(test.click("delay-down").delay, 9);
    assert_eq!(test.click("quality-down").quality, 10);
    assert_eq!(test.click("quality-down").quality, 10);
    assert_eq!(test.click("quality-up").quality, 15);
}

#[test]
fn a_change_keeps_what_another_window_wrote() {
    let mut test = Test::new("", |_| {});
    test.file.update(Box::new(|s| s.quality = 40)).unwrap();
    let saved = test.click("guides");
    assert!(saved.guides && saved.quality == 40);
    assert!(test.says("40"));
}

#[test]
fn quick_copy_records_its_own_shortcut() {
    let mut test = Test::new("", |_| {});
    assert!(!test.has("copy-keys"));
    assert_eq!(test.click("copy-main").quick_copy, Quick::Main);
    assert!(test.says("The main shortcut copies"));

    let saved = test.click("copy-own");
    assert_eq!(saved.quick_copy, Quick::Own);
    assert!(test.has("copy-keys") && !test.has("save-keys"));

    test.click("copy-keys");
    assert_eq!(test.window.state.recording, Some(Trigger::Copy));
    assert!(test.says("Press keys…"));
    // A letter alone is for typing. The field keeps waiting.
    test.press(Key::Text("a".into()), Mods::NONE);
    assert_eq!(test.window.state.keys_problem.as_deref(), Some("Add a modifier key: that key is needed for typing."));
    assert_eq!(test.window.state.recording, Some(Trigger::Copy));
    let saved = test.press(Key::Command('k'), Mods { alt: true, ..CTRL });
    assert_eq!(saved.copy_shortcut.as_deref(), Some("ctrl+alt+KeyK"));
    assert_eq!((test.window.state.recording, &test.window.state.keys_problem), (None, &None));
    assert!(test.says("Ctrl+Alt+K") || cfg!(target_os = "macos"));

    // Escape gives up and keeps the shortcut.
    test.click("copy-keys");
    assert_eq!(test.press(Key::Escape, Mods::NONE).copy_shortcut, saved.copy_shortcut);
    assert_eq!(test.window.state.recording, None);
}

#[test]
fn a_shortcut_in_use_is_refused_with_the_reason() {
    let mut test = Test::new(&format!("{MAIN_K}quick-copy own\ncopy-shortcut ctrl+alt+KeyC\n"), |_| {});
    test.click("save-own");
    test.click("save-keys");
    for key in ['k', 'c'] {
        let before = test.file.load();
        assert_eq!(test.press(Key::Command(key), Mods { alt: true, ..CTRL }), before);
        assert!(test.window.state.keys_problem.is_some(), "{key}");
        assert_eq!(test.window.state.recording, Some(Trigger::Save));
    }
    // Clicking elsewhere stops waiting; choosing again clears the problem.
    test.click("save-off");
    assert_eq!((test.window.state.recording, &test.window.state.keys_problem), (None, &None));
    assert!(!test.has("save-keys"));
}

#[test]
fn a_shortcut_taken_in_another_window_meanwhile_is_refused() {
    let mut test = Test::new("quick-copy own\ncopy-shortcut ctrl+alt+KeyC\n", |_| {});
    test.click("copy-keys");
    *test.file.0.lock().unwrap() = format!("{MAIN_K}quick-copy own\ncopy-shortcut ctrl+alt+KeyC\n");
    let saved = test.press(Key::Command('k'), Mods { alt: true, ..CTRL });
    assert_eq!(saved.copy_shortcut.as_deref(), Some("ctrl+alt+KeyC"));
    assert!(test.window.state.keys_problem.is_some());
}

#[test]
fn the_command_is_saved_as_it_is_typed() {
    let mut test = Test::new("", |_| {});
    test.click("command");
    for letter in ["l", "s", " "] {
        test.press(Key::Text(letter.into()), Mods::NONE);
    }
    assert_eq!(test.saved().after.as_deref(), Some("ls"));
    test.window.paste("{file}");
    assert_eq!(test.saved().after.as_deref(), Some("ls {file}"));
    test.window.paste("one\ntwo");
    assert_eq!(test.saved().after.as_deref(), Some("ls {file}"));
    assert!(test.says("Paste a single-line command. The current command was not changed."));
    test.press(Key::Backspace, Mods::NONE);
    assert!(test.says("Runs after every copy or save."));
    assert_eq!(test.press(Key::Backspace, CTRL).after, None);
    assert_eq!(test.window.state.command.text, "");
    assert!(test.window.state.command.focused);
    test.press(Key::Text("x".into()), Mods::NONE);
    test.press(Key::Escape, Mods::NONE);
    assert!(!test.window.state.command.focused);
    assert_eq!(test.saved().after.as_deref(), Some("x"));
}

#[test]
fn the_save_folder_comes_from_the_dialog() {
    let mut test = Test::new("", |s| s.ask = |_, then| then(Ok(None)));
    assert_eq!(test.click("folder").folder, None);
    test.window.state.ask = |ask, then| {
        assert!(matches!(ask, Ask::Folder));
        then(Ok(Some("/tmp/shots".into())));
    };
    test.click("folder");
    assert_eq!(test.saved().folder.as_deref(), Some("/tmp/shots"));
    assert!(test.says("/tmp/shots"));
    #[cfg(unix)]
    {
        test.window.state.ask = |_, then| then(Ok(Some(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"/tmp/\xff").into())));
        test.click("folder");
        assert_eq!(test.saved().folder.as_deref(), Some("/tmp/shots"));
        test.window.state.ask = |_, then| then(Ok(Some("/tmp/a\nb".into())));
        test.click("folder");
        assert_eq!(test.saved().folder.as_deref(), Some("/tmp/shots"));
    }
}

/// The folder that is saved is the one that was chosen, or the old one stays: settings hold only lines of text.
#[cfg(unix)]
#[tear_pbt::test]
fn the_chosen_folder_is_the_saved_one() {
    use std::{os::unix::ffi::OsStringExt, path::PathBuf};
    use tear_pbt::prelude::*;
    let bits = gens::constant_from([&b"a"[..], b" ", b"/", b"\xff", b"\xe9t\xe9", "é漢👩‍👩‍👧".as_bytes(), "\u{fffd}".as_bytes(), b"~", b".", b"\n", b"\r"]);
    let path = gens::vec(bits, 1..=5).map(|bits| PathBuf::from("/tmp").join(std::ffi::OsString::from_vec([b"x", &bits.concat()[..]].concat())));
    property(path, |cx, path| {
        let text = path.to_str().filter(|text| !text.contains('\n') && !text.ends_with('\r'));
        cx.collect(if text.is_some() { "text" } else { "not text" });
        let file = Arc::new(Memory("folder /tmp/old\n".to_owned().into()));
        let mut state = State::new(theme::app(spec()).handle(), file.clone());
        state.folder_chosen(Ok(Some(path.clone())));
        output::wait();
        prop_assert_eq!(file.load().folder.as_deref(), text.or(Some("/tmp/old")));
    })
    .cover("not text", 20.)
    .runs(40)
    .check();
}

#[derive(Clone, Debug)]
enum Act {
    Click(&'static str),
    Press(char, bool, bool),
    Escape,
    Paste(&'static str),
    /// Another window or an editor wrote these lines.
    Other(&'static str),
}

/// Whatever is clicked and typed in whatever order, the file holds that and what others wrote, and no two
/// shortcuts are the same.
#[tear_pbt::test(runs = 10)]
fn every_change_lands_in_the_file_and_nothing_else_does() {
    use tear_pbt::prelude::*;
    const FLIPS: [&str; 8] = ["snap", "magnifier", "guides", "cursor", "icon-only", "ask-save", "sound", "notifications"];
    fn flag<'a>(s: &'a mut Settings, key: &str) -> Option<&'a mut bool> {
        Some(match key {
            "snap" => &mut s.snap,
            "magnifier" => &mut s.magnifier,
            "guides" => &mut s.guides,
            "cursor" => &mut s.cursor,
            "icon-only" => &mut s.icon_only,
            "ask-save" => &mut s.ask_save,
            "sound" => &mut s.sound,
            "notifications" => &mut s.notifications,
            _ => return None,
        })
    }
    let quick = gens::constant_from([
        "copy-off", "copy-main", "copy-own", "copy-own", "copy-keys", "copy-keys", "save-off", "save-main", "save-own", "save-own", "save-keys", "save-keys",
    ]);
    let step = gens::constant_from(["delay-down", "delay-up", "quality-down", "quality-up", "command"]);
    let other = gens::constant_from([
        "", "quality 11\nx-new 1\n", "delay 9\n", "quick-copy own\ncopy-shortcut ctrl+alt+KeyB\n", "quick-save own\nsave-shortcut ctrl+alt+KeyC\n",
        "quick-copy own\ncopy-shortcut nonsense\n", "after ls {file}\n", "hotkey ctrl+alt+KeyB\n", "hotkey ctrl+alt+shift+KeyC\n",
    ]);
    let press = || gens::tuple((gens::constant_from(['b', 'c', 'd']), gens::bool_with_prob(0.8), gens::bool())).map(|(key, ctrl, shift)| Act::Press(key, ctrl, shift));
    let act = gens::frequency([
        (6, quick.map(Act::Click)),
        (3, step.map(Act::Click)),
        (2, gens::constant_from(FLIPS).map(Act::Click)),
        (4, press()),
        (1, gens::constant(Act::Escape)),
        (1, gens::constant_from(["{file}", " ", "one\ntwo", "\u{3000}", "é"]).map(Act::Paste)),
        (2, other.clone().map(Act::Other)),
    ]);
    let record = gens::tuple((gens::constant_from([["copy-own", "copy-keys"], ["save-own", "save-keys"]]), press()))
        .map(|([own, keys], press)| vec![Act::Click(own), Act::Click(keys), press]);
    let acts = gens::vec(gens::frequency([(4, act.map(|act| vec![act])), (1, record)]), 1..=8).map(|acts| acts.concat());
    property(gens::tuple((other, acts)), |cx, (text, acts)| {
        let mut test = Test::new(text, |_| {});
        for act in acts {
            let (file, shown) = (test.file.load(), test.window.state.settings.clone());
            let recording = test.window.state.recording;
            let typing = test.window.state.command.focused;
            let mut want = file.clone();
            match act {
                Act::Other(text) => {
                    *test.file.0.lock().unwrap() = text.into();
                    continue;
                }
                Act::Click(key) if test.has(key) => {
                    let (x, y) = test.window.find(key).unwrap();
                    test.window.pointer_down(x, y);
                    test.window.pointer_up(x, y);
                    test.written();
                    let trigger = if key.starts_with("copy") { Trigger::Copy } else { Trigger::Save };
                    if let Some(on) = flag(&mut shown.clone(), key) {
                        // What the switch showed decides.
                        *flag(&mut want, key).unwrap() = !*on;
                        cx.collect("flip");
                    } else if let Some(quick) = [("-off", Quick::Off), ("-main", Quick::Main)].iter().find(|(end, _)| key.ends_with(end)) {
                        *quick_of(&mut want, trigger) = quick.1;
                        cx.collect("quick");
                    } else if key.ends_with("-own") {
                        let own = |s: &Settings| config::with_own_shortcut(Platform::HOST, s, trigger, None).unwrap();
                        match own(&shown).and_then(|_| own(&file)) {
                            Ok(own) => want = own,
                            Err(problem) => prop_assert_eq!(test.window.state.keys_problem.as_ref(), Some(&problem)),
                        }
                        cx.collect("own");
                    } else if let Some((field, up)) = key.split_once("-").filter(|(field, _)| ["delay", "quality"].contains(field)) {
                        let up = up == "up";
                        let shut = if field == "delay" { shown.delay == if up { 10 } else { 0 } } else { shown.quality == if up { 100 } else { 10 } };
                        if !shut {
                            let _ = if field == "delay" { want.step_delay(up).map(|_| ()) } else { want.step_quality(up).map(|_| ()) };
                        }
                        cx.collect("step");
                    }
                }
                Act::Click(_) => continue,
                Act::Press(key, ctrl, shift) => {
                    let mods = if ctrl { Mods { alt: true, shift, ..CTRL } } else { Mods { shift, ..Mods::NONE } };
                    test.window.key(KeyEvent { key: if ctrl { Key::Command(key) } else { Key::Text(key.to_string()) }, mods });
                    test.written();
                    if let Some(trigger) = recording {
                        let name = key.to_ascii_uppercase();
                        let keys = format!("{}{}Key{name}", if ctrl { "ctrl+alt+" } else { "" }, if shift { "shift+" } else { "" });
                        if test.file.load() != file {
                            *quick_of(&mut want, trigger) = Quick::Own;
                            *(if trigger == Trigger::Copy { &mut want.copy_shortcut } else { &mut want.save_shortcut }) = Some(keys);
                            cx.collect("recorded");
                        } else {
                            let same = config::quick_accelerator(Platform::HOST, &file, trigger).unwrap() == Some(keys);
                            prop_assert!(same || test.window.state.keys_problem.is_some(), "{key} was refused without a word");
                        }
                    } else if typing && !ctrl {
                        want.after = config::command_setting(&test.window.state.command.text).unwrap().unwrap();
                        cx.collect("typed");
                    }
                }
                Act::Escape => {
                    test.window.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
                    test.written();
                }
                Act::Paste(text) => {
                    test.window.paste(text);
                    test.written();
                    if typing && !text.contains('\n') {
                        want.after = config::command_setting(&test.window.state.command.text).unwrap().unwrap();
                    }
                }
            }
            let now = test.file.load();
            prop_assert_eq!(&now, &want, "{act:?}");
            // The window learns what others wrote as soon as it writes.
            prop_assert!(now == file || now == test.window.state.settings, "{act:?}");
            let shown = &test.window.state.settings;
            let quick = [(Trigger::Copy, shown.quick_copy), (Trigger::Save, shown.quick_save)];
            for (trigger, quick) in quick {
                let keys = quick_ids(trigger)[3];
                prop_assert!(quick != Quick::Own || test.has(keys), "{keys} has no field");
                prop_assert!(test.has(keys) || test.window.state.recording != Some(trigger), "{keys} waits unseen");
            }
        }
    })
    .cover("recorded", 1.)
    .slow_case_ms(None)
    // Each case opens a window, without the compiler's optimizations.
    .slow_case_ms(Some(15_000))
    .total_generation_timeout_ms(Some(180_000))
    .check();
}

#[test]
fn wayland_shows_commands_instead_of_shortcuts() {
    let mut test = Test::new("quick-save own\n", |s| s.commands = Some([Some("a".into()), Some("b".into()), None]));
    assert!(!test.has("capture-keys") && !test.has("copy-own"));
    // Without a path to this program there is nothing to copy.
    assert!(test.has("capture-command") && test.has("copy-keys") && !test.has("save-keys"));
    assert!(test.says("Bind --capture --save in your desktop settings."));
    assert_eq!(test.click("save-main").quick_save, Quick::Main);
}

#[test]
fn text_recognition_offers_the_engine_and_its_download() {
    let machine = config::Machine { platform: Platform::Linux, arch: "x86_64".into(), gnu: true, flatpak: false };
    let package = Paddle { tenths_of_mb: 321, ..config::paddle(&machine).unwrap().unwrap() };
    let package: &'static Paddle = Box::leak(Box::new(package));
    let mut test = Test::new("", |s| s.paddle = Some(PaddleChoice { package, is_installed: false, status: PaddleStatus::Idle }));
    assert!(!test.has("download-paddle"));
    assert_eq!(test.click("ocr-paddle").ocr_engine, Some(OcrEngine::Paddle));
    assert!(test.has("download-paddle") && test.says("Downloads 32.1 MB on first use."));
    test.window.state.paddle.as_mut().unwrap().status = PaddleStatus::Downloading;
    assert_eq!(test.click("ocr-system").ocr_engine, Some(OcrEngine::System));
    test.click("ocr-paddle");
    assert!(test.says("Downloading PaddleOCR...") && !test.has("download-paddle"));
    let paddle = test.window.state.paddle.as_mut().unwrap();
    (paddle.status, paddle.is_installed) = (PaddleStatus::Ready, true);
    test.click("snap");
    assert!(test.says("PaddleOCR is ready."));
}

#[test]
fn updates_show_only_when_this_build_has_them() {
    let test = Test::new("", |_| {});
    assert!(!test.says("Updates") && !test.has("check-updates"));

    let scene = |name: &'static str| Test::new("", move |s| s.updates = Updates::scene(name));
    let mut idle = scene("idle");
    assert!(idle.says("Checks for updates once a day."));
    assert!(!idle.click("check-updates").check_updates);
    assert!(idle.says("Automatic checks are off.") && idle.has("check-updates-now"));
    for (name, words, key) in [
        ("no-curl", "Install curl to check for updates.", "check-updates-now"),
        ("checking", "Checking for updates...", "check-updates-now"),
        ("current", "Up to date (", "check-updates-now"),
        ("available", "Version 9.8.7 is available.", "install-update"),
        ("page", "Version 9.8.7 is available.", "download-update"),
        ("installing", "Updating to 9.8.7...", "installing-update"),
        ("unreachable", "Could not reach the update server.", "check-updates-now"),
        ("failed", "Downloaded update failed checksum verification.", "download-update"),
    ] {
        let test = scene(name);
        assert!(test.says(words) && test.has(key), "{name}");
    }
    let managed = scene("managed");
    assert!(managed.says("Updates are managed by Homebrew.") && !managed.has("check-updates"));
}

#[test]
fn everything_fits_the_window() {
    for (name, set) in SCENES {
        let test = Test::new("", set);
        let ([_, y, _, h], _) = test.window.presented("file").unwrap();
        assert!(y + h <= HEIGHT - PAD + 0.5, "{name}: {y} + {h}");
    }
}

#[test]
fn many_lines_make_the_window_higher() {
    let mut test = Test::new("", |_| {});
    test.window.state.app.clone().update(|s, _| {
        scene(s, "own");
        s.settings = config::with_main_shortcut(Platform::HOST, &s.settings, "ctrl+alt+shift+super+Backspace").unwrap().unwrap();
        s.settings.copy_shortcut = Some("ctrl+alt+shift+super+PageDown".into());
        let problem = "Ctrl+Alt+Shift+Super+Backspace is taken by the system or another app.";
        (s.shortcut.problem, s.keys_problem) = (Some(problem.into()), Some(problem.into()));
    });
    let (_, height) = theme::fit(&mut test.window);
    let ([_, y, _, h], _) = test.window.presented("file").unwrap();
    assert!(height > HEIGHT && y + h <= height - PAD + 0.5, "{y} + {h} of {height}");
}

/// Whatever the shortcuts, what is wrong with them and what the other sections say, all of it is inside the window.
#[tear_pbt::test(runs = 12)]
fn every_state_fits_the_window() {
    use config::{Quick, with_main_shortcut};
    use tear_pbt::prelude::*;
    let long = "ctrl+alt+shift+super+Backspace";
    let keys = move || gens::constant_from([long, long, long, "ctrl+alt+shift+super+KeyK", "nonsense"]);
    let quick = || gens::constant_from([Quick::Off, Quick::Main, Quick::Own]);
    let own = || gens::option(gens::constant_from(["ctrl+alt+shift+super+PageDown", "ctrl+alt+KeyC"]).map(str::to_owned));
    let updates = gens::constant_from(["managed", "available", "installing", "unreachable", "failed", "no-curl", "idle"]);
    let states = gens::tuple((keys(), gens::option(keys()), gens::option(keys()), gens::tuple((quick(), quick())), gens::tuple((own(), own())), updates, gens::bool()));
    property(states, |cx, (main, wrong, wrong_own, (quick_copy, quick_save), (copy_shortcut, save_shortcut), updates, is_troubled)| {
        let settings = Settings { quick_copy, quick_save, copy_shortcut, save_shortcut, ..Settings::default() };
        let settings = with_main_shortcut(Platform::HOST, &settings, main).unwrap().unwrap_or(settings);
        let about = |keys: &str| match with_main_shortcut(Platform::HOST, &settings, keys).unwrap() {
            Err(problem) => problem,
            Ok(_) => config::shortcut_taken(Platform::HOST, keys).unwrap(),
        };
        let mut test = Test::new("", |_| {});
        let (problem, keys_problem) = (wrong.map(about), wrong_own.map(about));
        test.window.state.app.clone().update(move |s, _| {
            scene(s, if is_troubled { "problems" } else { "own" });
            s.recording = None;
            s.shortcut.problem = problem;
            s.keys_problem = keys_problem;
            s.settings = Settings { ocr_engine: s.settings.ocr_engine, folder: s.settings.folder.clone(), ..settings.clone() };
            s.updates = Updates::scene(updates);
        });
        let (width, height) = theme::fit(&mut test.window);
        cx.collect(if height > HEIGHT { "grown" } else { "as opened" });
        prop_assert!(width == WIDTH && (HEIGHT..HEIGHT + 100.).contains(&height), "{width} x {height}");
        let ([_, y, _, h], _) = test.window.presented("file").unwrap();
        prop_assert!(y + h <= height - PAD + 0.5, "the last line ends at {} of {height}", y + h);
        for key in ["icon-only", "check-updates", "check-updates-now", "install-update", "installing-update", "download-update"] {
            if let Some(([_, above, _, high], _)) = test.window.presented(key) {
                prop_assert!(above + high <= y, "{key} ends at {} and the last line starts at {y}", above + high);
            }
        }
        for key in ["capture-keys", "capture-reset", "copy-own", "copy-keys", "save-own", "save-keys", "download-paddle", "download-update"] {
            if let Some(([x, _, w, _], _)) = test.window.presented(key) {
                let column = if x < PAD + COLUMN { PAD } else { PAD + COLUMN + GUTTER };
                prop_assert!(x >= column && x + w <= column + COLUMN, "{key} is from {x} to {}", x + w);
            }
        }
    })
    // Each case opens a window, without the compiler's optimizations.
    .slow_case_ms(Some(15_000))
    .total_generation_timeout_ms(Some(180_000))
    .check();
}
