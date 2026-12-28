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
        let app = theme::app(spec()).on_close_request(update_ui::on_close_request);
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
        self.window.frame(0.02);
        while self.window.state.writing > 0 {
            std::thread::sleep(Duration::from_millis(1));
            self.window.frame(0.02);
        }
        let saved = self.file.load();
        assert_eq!(self.window.state.settings, saved);
        saved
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
