//! Bindings to the `config` package: settings, shortcuts, the after-capture command, the command
//! line, file names, the debug log's text, text recognition and the welcome window. See
//! `core/pkg/config` for what each means; the comments here cover only what a reader of the Rust
//! side needs.
//!
//! Everything here is text and numbers. Files, locks, clocks, threads and processes stay with the
//! caller. Where the core itself can refuse, the answer is a `Result` inside the trap check, with
//! the sentence to show.

use crate::raw::{Sink, Trap, call, collected};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    ffi::{OsStr, OsString, c_void},
    path::{Path, PathBuf},
};

type Export = unsafe extern "C" fn(*const u8, usize, Sink, *mut c_void) -> bool;

macro_rules! exports {
    ($($name:ident)*) => {
        unsafe extern "C" {
            $(fn $name(input: *const u8, len: usize, sink: Sink, context: *mut c_void) -> bool;)*
        }
    };
}

exports! {
    enq_config_parse enq_config_format enq_config_file_text enq_config_quick_actions enq_config_configured_folder
    enq_config_save_folder enq_config_folder_label enq_config_confirms enq_config_expand_tilde enq_config_record_saved
    enq_config_step enq_config_count_export enq_config_capture_delay enq_config_app_folder enq_config_text_editor
    enq_config_default_hotkey enq_config_accelerator enq_config_hotkey_label enq_config_main_accelerator
    enq_config_main_label enq_config_virtual_key_label enq_config_same_accelerator enq_config_quick_accelerator
    enq_config_main_shortcut_problem enq_config_shortcut_conflict enq_config_with_main_shortcut
    enq_config_with_own_shortcut enq_config_shortcut_taken enq_config_main_taken enq_config_main_shortcut_hint
    enq_config_to_virtual_key enq_config_from_virtual_key enq_config_parse_hotkey enq_config_native_key
    enq_config_command enq_config_command_setting enq_config_shell_line enq_config_command_outcome
    enq_config_command_failed enq_config_capture_stem enq_config_numbered_name enq_config_file_name
    enq_config_scratch_folder enq_config_save_failed enq_config_launch enq_config_desktop_command enq_config_startup
    enq_config_welcome enq_config_log_target enq_config_should_rotate enq_config_session_detail enq_config_event_line
    enq_config_span_kind enq_config_frame_add enq_config_ocr_size enq_config_ocr_fitted enq_config_ocr_text
    enq_config_ocr_message enq_config_paddle enq_config_paddle_label enq_config_download_args
    enq_config_download_verifies enq_config_paddle_text
}

unsafe extern "C" {
    fn enq_config_star_wait(exports: u32, answered: bool, idle_ms: u64) -> i64;
    fn enq_config_journal_new(pid: u32, role: *const u8, role_len: usize, capacity: u32) -> u64;
    fn enq_config_journal_free(handle: u64) -> bool;
    fn enq_config_journal_record(handle: u64, json: *const u8, len: usize) -> bool;
    fn enq_config_journal_close(handle: u64, abandon: bool) -> bool;
    fn enq_config_journal_write(handle: u64, ts_us: u64, mono_us: u64, sink: Sink, context: *mut c_void) -> bool;
}

/// The core refused arguments or answered with something else than this file expects: the types
/// here and in `core/pkg/config` have drifted apart.
fn mismatch(what: impl std::fmt::Display) -> Trap {
    Trap { code: -1, message: format!("config binding: {what}") }
}

fn emitted(input: &[u8], f: Export) -> Result<Vec<u8>, Trap> {
    let (ok, out) = collected(|sink, context| unsafe { f(input.as_ptr(), input.len(), sink, context) })?;
    if ok { Ok(out) } else { Err(mismatch("refused arguments")) }
}

fn ask<T: DeserializeOwned>(f: Export, input: impl Serialize) -> Result<T, Trap> {
    let input = serde_json::to_vec(&input).map_err(mismatch)?;
    serde_json::from_slice(&emitted(&input, f)?).map_err(mismatch)
}

fn ask_text(f: Export, input: impl Serialize) -> Result<String, Trap> {
    let input = serde_json::to_vec(&input).map_err(mismatch)?;
    String::from_utf8(emitted(&input, f)?).map_err(mismatch)
}

/// The core's own `Ok` or `Err`, before it becomes a `Result`.
#[derive(Deserialize)]
enum Answer<T> {
    Ok { value: T },
    Err { problem: String },
}

fn ask_answer<T: DeserializeOwned>(f: Export, input: impl Serialize) -> Result<Result<T, String>, Trap> {
    Ok(match ask(f, input)? {
        Answer::Ok { value } => Ok(value),
        Answer::Err { problem } => Err(problem),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    /// The platform this process runs on.
    pub const HOST: Platform = if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::Macos
    } else {
        Platform::Linux
    };
}

// ---- Settings

/// RegisterHotKey's modifier flags and virtual key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualKey {
    pub mods: u32,
    pub key: u32,
}

/// Ctrl+Print Screen.
pub const DEFAULT_KEY: VirtualKey = VirtualKey { mods: 0x2, key: 0x2c };

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OcrEngine {
    System,
    Paddle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quick {
    #[default]
    Off,
    Main,
    Own,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    #[default]
    Main,
    Copy,
    Save,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickActions {
    pub copy: bool,
    pub save: bool,
}

/// A captured region in pixels of the output called `name`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub shortcut: Option<VirtualKey>,
    pub hotkey: Option<String>,
    pub snap: bool,
    pub magnifier: bool,
    pub guides: bool,
    pub cursor: bool,
    pub icon_only: bool,
    pub quality: u8,
    pub folder: Option<String>,
    pub ask_save: bool,
    pub confirm_discard: bool,
    pub editor: Option<String>,
    pub quick_copy: Quick,
    pub copy_shortcut: Option<String>,
    pub quick_save: Quick,
    pub save_shortcut: Option<String>,
    pub last_save: Option<String>,
    pub onboarded: bool,
    pub delay: u8,
    pub after: Option<String>,
    pub sound: bool,
    pub notifications: bool,
    pub dock_icon: bool,
    #[serde(rename = "last_region")]
    pub region: Option<Region>,
    pub exports: u32,
    pub star_answered: bool,
    pub check_updates: bool,
    pub ocr_engine: Option<OcrEngine>,
    /// Lines of the file with an unknown name, such as a newer version's.
    pub other: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            shortcut: None,
            hotkey: None,
            snap: true,
            magnifier: true,
            guides: false,
            cursor: false,
            icon_only: false,
            quality: 92,
            folder: None,
            ask_save: true,
            confirm_discard: true,
            editor: None,
            quick_copy: Quick::Off,
            copy_shortcut: None,
            quick_save: Quick::Off,
            save_shortcut: None,
            last_save: None,
            onboarded: false,
            delay: 0,
            after: None,
            sound: false,
            notifications: false,
            dock_icon: false,
            region: None,
            exports: 0,
            star_answered: false,
            check_updates: true,
            ocr_engine: None,
            other: vec![],
        }
    }
}

/// The settings in the file's text. Lines that don't parse change nothing.
pub fn parse(text: &str) -> Result<Settings, Trap> {
    serde_json::from_slice(&emitted(text.as_bytes(), enq_config_parse)?).map_err(mismatch)
}

/// The settings as the file's text.
pub fn format(settings: &Settings) -> Result<String, Trap> {
    ask_text(enq_config_format, settings)
}

/// What to write to the settings file, or why it must stay as it is.
pub fn file_text(settings: &Settings) -> Result<Result<String, String>, Trap> {
    ask_answer(enq_config_file_text, settings)
}

/// The settings file's `text` after `change`: the middle of a read-modify-write. The caller holds
/// `settings.lock` around reading the file and replacing it.
pub fn merge(text: &str, change: impl FnOnce(&mut Settings)) -> Result<Result<String, String>, Trap> {
    let mut settings = parse(text)?;
    change(&mut settings);
    file_text(&settings)
}

impl Settings {
    pub fn quick_actions(&self, trigger: Trigger) -> Result<QuickActions, Trap> {
        ask(enq_config_quick_actions, json!({ "platform": Platform::HOST, "settings": self, "trigger": trigger }))
    }

    /// The chosen save folder with a leading `~` expanded.
    pub fn configured_folder(&self, platform: Platform, home: &Path) -> Result<Option<PathBuf>, Trap> {
        ask(enq_config_configured_folder, json!({ "platform": platform, "settings": self, "home": text(home) }))
    }

    /// Where saves without a dialog go.
    pub fn save_folder(&self, platform: Platform, home: &Path) -> Result<PathBuf, Trap> {
        ask(enq_config_save_folder, json!({ "platform": platform, "settings": self, "home": text(home) }))
    }

    pub fn folder_label(&self, platform: Platform) -> Result<String, Trap> {
        ask(enq_config_folder_label, json!({ "platform": platform, "settings": self }))
    }

    /// Whether copies and saves are confirmed with a notification.
    pub fn confirms(&self, platform: Platform) -> Result<bool, Trap> {
        ask(enq_config_confirms, json!({ "platform": platform, "settings": self }))
    }

    pub fn record_saved(&mut self, platform: Platform, path: &Path) -> Result<(), Trap> {
        let Some(path) = path.to_str() else {
            // The settings are text: they would name another file and folder.
            self.last_save = None;
            return Ok(());
        };
        *self = ask(enq_config_record_saved, json!({ "platform": platform, "settings": self, "path": path }))?;
        Ok(())
    }

    pub fn step_delay(&mut self, up: bool) -> Result<(), Trap> {
        *self = ask(enq_config_step, json!({ "settings": self, "quality": false, "up": up }))?;
        Ok(())
    }

    pub fn step_quality(&mut self, up: bool) -> Result<(), Trap> {
        *self = ask(enq_config_step, json!({ "settings": self, "quality": true, "up": up }))?;
        Ok(())
    }

    pub fn count_export(&mut self) -> Result<(), Trap> {
        *self = ask(enq_config_count_export, &*self)?;
        Ok(())
    }

    /// The after-capture command, if any.
    pub fn command(&self) -> Result<Option<String>, Trap> {
        ask(enq_config_command, self)
    }
}

/// Paths cross as text. One that isn't valid Unicode loses the parts that aren't.
fn text(path: &Path) -> std::borrow::Cow<'_, str> {
    path.to_string_lossy()
}

pub fn expand_tilde(platform: Platform, path: &str, home: &Path) -> Result<PathBuf, Trap> {
    ask(enq_config_expand_tilde, json!({ "platform": platform, "path": path, "home": text(home) }))
}

/// Milliseconds until the star reminder may show, `idle_ms` after the last input; none for never.
pub fn star_wait(exports: u32, answered: bool, idle_ms: u64) -> Result<Option<u64>, Trap> {
    let wait = call(|| unsafe { enq_config_star_wait(exports, answered, idle_ms) })?;
    Ok(u64::try_from(wait).ok())
}

/// Seconds to wait before a capture: `ENQUADRE_CAPTURE_DELAY` (`asked`), else the setting.
pub fn capture_delay(asked: Option<&str>, saved: u8) -> Result<u8, Trap> {
    ask(enq_config_capture_delay, json!({ "asked": asked, "saved": saved }))
}

/// The environment variables that place the app folder, and the temporary folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Places {
    /// `ENQUADRE_SETTINGS_DIR`
    pub settings_dir: Option<String>,
    /// `LOCALAPPDATA`
    pub local_app_data: Option<String>,
    /// `XDG_CONFIG_HOME`
    pub xdg_config_home: Option<String>,
    /// `HOME`
    pub home: Option<String>,
    pub temp: String,
}

/// The folder that holds `settings.txt`, `settings.lock` and the debug log.
pub fn app_folder(platform: Platform, places: &Places) -> Result<PathBuf, Trap> {
    ask(enq_config_app_folder, json!({ "platform": platform, "places": places }))
}

/// The program that opens the settings file as text, and its first arguments.
pub fn text_editor(platform: Platform) -> Result<Vec<String>, Trap> {
    ask(enq_config_text_editor, platform)
}

// ---- Shortcuts

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The Windows, Command or Super key.
    pub meta: bool,
}

/// A key's code ("Digit1") and raw modifiers, when the windowing system tells them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhysicalKey {
    pub code: String,
    pub mods: Mods,
}

/// One key-down event, with the key's name in lower case.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct KeyPress {
    pub key: String,
    pub mods: Mods,
    pub physical: Option<PhysicalKey>,
}

/// A parsed accelerator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hotkey {
    pub mods: Mods,
    pub code: String,
}

/// A shortcut in the numbers the platform registers: RegisterHotKey's, Carbon's, or X11's
/// modifier mask and keysym.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeKey {
    pub mods: u32,
    pub key: u32,
}

pub fn default_hotkey(platform: Platform) -> Result<String, Trap> {
    ask(enq_config_default_hotkey, platform)
}

/// A key press as an accelerator ("shift+super+KeyS"), or why it can't be one.
pub fn accelerator(platform: Platform, press: &KeyPress) -> Result<Result<String, String>, Trap> {
    ask_answer(enq_config_accelerator, json!({ "platform": platform, "press": press }))
}

pub fn hotkey_label(platform: Platform, keys: &str) -> Result<String, Trap> {
    ask(enq_config_hotkey_label, json!({ "platform": platform, "keys": keys }))
}

pub fn main_accelerator(platform: Platform, settings: &Settings) -> Result<Option<String>, Trap> {
    ask(enq_config_main_accelerator, json!({ "platform": platform, "settings": settings }))
}

/// `key_name` is Windows' own name for the saved key, used when it has no other.
pub fn main_label(platform: Platform, settings: &Settings, key_name: Option<&str>) -> Result<String, Trap> {
    ask(enq_config_main_label, json!({ "platform": platform, "settings": settings, "key_name": key_name }))
}

/// A Windows shortcut as the tray menu shows it.
pub fn virtual_key_label(key: VirtualKey, key_name: Option<&str>) -> Result<String, Trap> {
    ask(enq_config_virtual_key_label, json!({ "key": key, "key_name": key_name }))
}

pub fn same_accelerator(platform: Platform, left: &str, right: &str) -> Result<bool, Trap> {
    ask(enq_config_same_accelerator, json!({ "platform": platform, "left": left, "right": right }))
}

pub fn quick_accelerator(platform: Platform, settings: &Settings, trigger: Trigger) -> Result<Option<String>, Trap> {
    ask(enq_config_quick_accelerator, json!({ "platform": platform, "settings": settings, "trigger": trigger }))
}

pub fn main_shortcut_problem(platform: Platform, candidate: &Settings) -> Result<Option<String>, Trap> {
    ask(enq_config_main_shortcut_problem, json!({ "platform": platform, "settings": candidate }))
}

pub fn shortcut_conflict(
    platform: Platform,
    settings: &Settings,
    trigger: Trigger,
    keys: &str,
) -> Result<Option<String>, Trap> {
    let input = json!({ "platform": platform, "settings": settings, "trigger": trigger, "keys": keys });
    ask(enq_config_shortcut_conflict, input)
}

/// Settings with `keys` as the main shortcut. Register `keys` for a moment first: the core can't
/// tell whether the system or another app holds them.
pub fn with_main_shortcut(
    platform: Platform,
    settings: &Settings,
    keys: &str,
) -> Result<Result<Settings, String>, Trap> {
    ask_answer(enq_config_with_main_shortcut, json!({ "platform": platform, "settings": settings, "keys": keys }))
}

/// Settings with quick `trigger` on its own shortcut: `keys`, or the one it has or derives.
pub fn with_own_shortcut(
    platform: Platform,
    settings: &Settings,
    trigger: Trigger,
    keys: Option<&str>,
) -> Result<Result<Settings, String>, Trap> {
    let input = json!({ "platform": platform, "settings": settings, "trigger": trigger, "keys": keys });
    ask_answer(enq_config_with_own_shortcut, input)
}

/// What the settings window says when registering `keys` fails.
pub fn shortcut_taken(platform: Platform, keys: &str) -> Result<String, Trap> {
    ask(enq_config_shortcut_taken, json!({ "platform": platform, "keys": keys }))
}

/// What the tray says when it can't register the shortcut labelled `main`; `standing_in` is the
/// label of the default, if that could be registered instead.
pub fn main_taken(platform: Platform, main: &str, standing_in: Option<&str>) -> Result<String, Trap> {
    ask(enq_config_main_taken, json!({ "platform": platform, "main": main, "standing_in": standing_in }))
}

pub fn main_shortcut_hint(settings: &Settings) -> Result<String, Trap> {
    ask(enq_config_main_shortcut_hint, settings)
}

pub fn to_virtual_key(accelerator: &str) -> Result<Option<VirtualKey>, Trap> {
    ask(enq_config_to_virtual_key, accelerator)
}

pub fn from_virtual_key(key: VirtualKey) -> Result<Option<String>, Trap> {
    ask(enq_config_from_virtual_key, key)
}

pub fn parse_hotkey(platform: Platform, keys: &str) -> Result<Option<Hotkey>, Trap> {
    ask(enq_config_parse_hotkey, json!({ "platform": platform, "keys": keys }))
}

/// What to register for an accelerator, or none when the platform has no such key.
pub fn native_key(platform: Platform, keys: &str) -> Result<Option<NativeKey>, Trap> {
    ask(enq_config_native_key, json!({ "platform": platform, "keys": keys }))
}

// ---- After capture

/// The setting for a typed command, or why it is refused.
pub fn command_setting(typed: &str) -> Result<Result<Option<String>, String>, Trap> {
    ask_answer(enq_config_command_setting, typed)
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ShellLine {
    pub program: String,
    pub flag: String,
    /// Pass it with `raw_arg` on Windows: it is already quoted for cmd.exe.
    pub line: String,
}

/// An error is a harmless name: `file` could be misread by a shell, so give the command a link with
/// that name.
pub fn shell_line(platform: Platform, command: &str, file: &Path) -> Result<Result<ShellLine, String>, Trap> {
    ask_answer(enq_config_shell_line, json!({ "platform": platform, "command": command, "file": text(file) }))
}

/// The link a finished command printed, or the first line of its error output.
pub fn command_outcome(ok: bool, output: &[u8], errors: &[u8]) -> Result<Result<Option<String>, String>, Trap> {
    let (output, errors) = (String::from_utf8_lossy(output), String::from_utf8_lossy(errors));
    ask_answer(enq_config_command_outcome, json!({ "ok": ok, "output": output, "errors": errors }))
}

pub fn command_failed(error: &str) -> Result<String, Trap> {
    ask(enq_config_command_failed, error)
}

// ---- File names

/// The image an after-capture command reads, in its [`scratch_folder`].
pub const SCRATCH_FILE: &str = "Enquadre capture.png";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct LocalTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// The name of a new capture without its extension.
pub fn capture_stem(time: Option<LocalTime>) -> Result<String, Trap> {
    ask(enq_config_capture_stem, time)
}

/// The `n`th name to try: "stem.png", "stem (2).png", ...
pub fn numbered_name(stem: &str, ext: &str, n: u32) -> Result<String, Trap> {
    ask(enq_config_numbered_name, json!({ "stem": stem, "ext": ext, "n": n }))
}

/// The name the editor shows for an image opened from `path`.
pub fn file_name(platform: Platform, path: &Path) -> Result<String, Trap> {
    ask(enq_config_file_name, json!({ "platform": platform, "path": text(path) }))
}

pub fn scratch_folder(pid: u32, n: u64) -> Result<String, Trap> {
    ask(enq_config_scratch_folder, json!({ "pid": pid, "n": n }))
}

pub fn save_failed(platform: Platform, folder: &Path, error: &str) -> Result<String, Trap> {
    ask(enq_config_save_failed, json!({ "platform": platform, "folder": text(folder), "error": error }))
}

// ---- The command line

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DebugFlag {
    /// `--debug`
    Default,
    /// `--debug=<path>`
    Path(PathBuf),
}

/// What this process is started as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Tray,
    File(PathBuf),
    Capture(Trigger),
    Countdown(u8),
    Save,
    Editor,
    /// An editor prepared before the capture it will show.
    CaptureEditor,
    Open,
    HoldClipboard,
    Settings,
    Welcome,
    Preview { input: PathBuf, output: PathBuf },
    /// `--preview` without an image.
    PreviewUsage,
    Version,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub debug: Option<DebugFlag>,
    /// The process to wait for first, when relaunching after an in-place update.
    pub wait_pid: Option<u32>,
    pub command: Command,
    /// The process's name in the debug log.
    pub role: String,
}

/// Text of argument `index` from byte `from` on.
#[derive(Deserialize)]
struct Argument {
    index: usize,
    from: usize,
}

impl Argument {
    fn of(&self, args: &[OsString]) -> Result<PathBuf, Trap> {
        let bytes = args.get(self.index).map(|arg| arg.as_encoded_bytes());
        let tail = bytes.and_then(|bytes| Some((bytes.get(..self.from)?, bytes.get(self.from..)?)));
        let Some((_, tail)) = tail.filter(|(head, _)| head.is_ascii()) else {
            return Err(mismatch("no such argument"));
        };
        // SAFETY: splitting after ASCII text always lands on a boundary of the encoding.
        Ok(unsafe { OsString::from_encoded_bytes_unchecked(tail.to_vec()) }.into())
    }
}

#[derive(Deserialize)]
enum RawDebugFlag {
    Off,
    Default,
    Path { path: Argument },
}

#[derive(Deserialize)]
enum RawCommand {
    Tray,
    File { path: Argument },
    Capture { trigger: Trigger },
    Countdown { seconds: u8 },
    Save,
    Editor,
    CaptureEditor,
    Open,
    HoldClipboard,
    Settings,
    Welcome,
    Preview { input: Argument, output: Option<Argument> },
    PreviewUsage,
    Version,
}

#[derive(Deserialize)]
struct RawLaunch {
    debug: RawDebugFlag,
    wait_pid: Option<u32>,
    command: RawCommand,
    role: String,
}

/// Reads the arguments after the program's name. Paths keep the bytes the system gave them.
pub fn launch(platform: Platform, args: &[OsString]) -> Result<Launch, Trap> {
    let readable: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
    let raw: RawLaunch = ask(enq_config_launch, json!({ "platform": platform, "args": readable }))?;
    let command = match raw.command {
        RawCommand::Tray => Command::Tray,
        RawCommand::File { path } => Command::File(path.of(args)?),
        RawCommand::Capture { trigger } => Command::Capture(trigger),
        RawCommand::Countdown { seconds } => Command::Countdown(seconds),
        RawCommand::Save => Command::Save,
        RawCommand::Editor => Command::Editor,
        RawCommand::CaptureEditor => Command::CaptureEditor,
        RawCommand::Open => Command::Open,
        RawCommand::HoldClipboard => Command::HoldClipboard,
        RawCommand::Settings => Command::Settings,
        RawCommand::Welcome => Command::Welcome,
        RawCommand::Preview { input, output } => Command::Preview {
            input: input.of(args)?,
            output: output.map_or_else(|| Ok("enquadre-out.png".into()), |output| output.of(args))?,
        },
        RawCommand::PreviewUsage => Command::PreviewUsage,
        RawCommand::Version => Command::Version,
    };
    let debug = match raw.debug {
        RawDebugFlag::Off => None,
        RawDebugFlag::Default => Some(DebugFlag::Default),
        RawDebugFlag::Path { path } => Some(DebugFlag::Path(path.of(args)?)),
    };
    Ok(Launch { debug, wait_pid: raw.wait_pid, command, role: raw.role })
}

/// Where this installation runs from, on Linux.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Installation {
    /// `FLATPAK_ID`
    pub flatpak: Option<String>,
    /// `APPIMAGE`
    pub appimage: Option<String>,
    pub executable: Option<String>,
}

/// The command to bind in the desktop's shortcut settings.
pub fn desktop_command(installation: &Installation, trigger: Trigger) -> Result<Option<String>, Trap> {
    ask(enq_config_desktop_command, json!({ "installation": installation, "trigger": trigger }))
}

// ---- First launch

/// The window the tray opens as it starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Startup {
    Nothing,
    Welcome,
    Settings,
}

pub fn startup(onboarded: bool, shortcut_taken: bool) -> Result<Startup, Trap> {
    ask(enq_config_startup, json!({ "onboarded": onboarded, "shortcut_taken": shortcut_taken }))
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Welcome {
    /// Show a command to bind instead of the shortcut field.
    pub offers_command: bool,
    /// Show the Screen Recording row.
    pub asks_permission: bool,
    pub login_label: String,
    pub place: String,
    pub width: u32,
    pub height: u32,
}

pub fn welcome(platform: Platform, wayland: bool) -> Result<Welcome, Trap> {
    ask(enq_config_welcome, json!({ "platform": platform, "wayland": wayland }))
}

// ---- Debug log

pub const DEBUG_VARIABLE: &str = "ENQUADRE_DEBUG_LOG";
/// Settings and disk I/O slower than this is worth a line.
pub const SLOW_IO_US: u64 = 2_000;
pub const SLOW_FRAME_US: u64 = 8_000;
pub const QUEUE_CAPACITY: u32 = 2048;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum LogRequest {
    Default,
    Flag { path: String },
    Inherited { path: String },
}

impl LogRequest {
    /// The flag wins over [`DEBUG_VARIABLE`].
    pub fn new(flag: Option<&DebugFlag>, variable: Option<&OsStr>) -> Option<LogRequest> {
        match flag {
            Some(DebugFlag::Default) => Some(LogRequest::Default),
            Some(DebugFlag::Path(path)) => Some(LogRequest::Flag { path: text(path).into_owned() }),
            None => variable.map(|path| LogRequest::Inherited { path: path.to_string_lossy().into_owned() }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogTarget {
    pub path: PathBuf,
    /// Where a rotated log goes.
    pub previous: PathBuf,
    /// Hold it shared while the log is open.
    pub lock: Option<PathBuf>,
    pub rotates: bool,
    /// Export the path as [`DEBUG_VARIABLE`] and print it.
    pub announce: bool,
}

/// Which file to log to, or none for no log.
pub fn log_target(
    platform: Platform,
    request: &LogRequest,
    app_folder: &Path,
    cwd: Option<&Path>,
) -> Result<Option<LogTarget>, Trap> {
    let input = json!({ "platform": platform, "request": request, "folder": text(app_folder), "cwd": cwd.map(text) });
    ask(enq_config_log_target, input)
}

/// Whether to move the log aside first. `alone` tells that the lock could be taken exclusively.
pub fn should_rotate(target: &LogTarget, alone: bool, bytes: u64) -> Result<bool, Trap> {
    // As text: a path may not be.
    let same = |path: &PathBuf| PathBuf::from(text(path).into_owned());
    let target = LogTarget { path: same(&target.path), previous: same(&target.previous), lock: target.lock.as_ref().map(same), ..*target };
    ask(enq_config_should_rotate, json!({ "target": target, "alone": alone, "bytes": bytes }))
}

/// The detail of the `session` `start` event.
pub fn session_detail(version: &str, os: &str, arch: &str, path: &Path) -> Result<String, Trap> {
    ask(enq_config_session_detail, json!({ "version": version, "os": os, "arch": arch, "path": text(path) }))
}

/// `span`, `slow`, or none when a span stayed below its threshold.
pub fn span_kind(duration_us: u64, threshold_us: u64) -> Result<Option<String>, Trap> {
    ask(enq_config_span_kind, json!({ "duration_us": duration_us, "threshold_us": threshold_us }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Summary {
    pub count: u64,
    pub slow_count: u64,
    pub total_us: u64,
    pub max_us: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameStats {
    pub threshold_us: u64,
    pub count: u64,
    pub slow_count: u64,
    pub total_us: u64,
    pub max_us: u64,
}

impl FrameStats {
    pub const fn new() -> Self {
        Self::with_threshold(SLOW_FRAME_US)
    }

    pub const fn with_threshold(threshold_us: u64) -> Self {
        FrameStats { threshold_us, count: 0, slow_count: 0, total_us: 0, max_us: 0 }
    }

    /// Counts one frame: whether it was slow, and a summary when it is time for one.
    pub fn add(&mut self, duration_us: u64) -> Result<(bool, Option<Summary>), Trap> {
        #[derive(Deserialize)]
        struct Added {
            stats: FrameStats,
            slow: bool,
            summary: Option<Summary>,
        }
        let added: Added = ask(enq_config_frame_add, json!({ "stats": self, "duration_us": duration_us }))?;
        *self = added.stats;
        Ok((added.slow, added.summary))
    }

    /// The totals not summarized yet, for the end.
    pub fn take(&mut self) -> Option<Summary> {
        let FrameStats { threshold_us, count, slow_count, total_us, max_us } = *self;
        *self = Self::with_threshold(threshold_us);
        (count > 0).then_some(Summary { count, slow_count, total_us, max_us })
    }
}

impl Default for FrameStats {
    fn default() -> Self {
        Self::new()
    }
}

/// Microseconds since 1970, and since the log was opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Moment {
    pub ts_us: u64,
    pub mono_us: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Event<'a> {
    pub at: Moment,
    pub kind: &'a str,
    pub name: &'a str,
    pub dur_us: Option<u64>,
    pub summary: Option<Summary>,
    pub count: Option<u64>,
    pub detail: Option<&'a str>,
}

/// `event` as a line of the log.
pub fn event_line(pid: u32, role: &str, event: &Event) -> Result<String, Trap> {
    ask_text(enq_config_event_line, json!({ "pid": pid, "role": role, "event": event }))
}

/// What the writer thread does next.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Writes {
    /// One `write_all` each, in this order.
    pub chunks: Vec<String>,
    /// How long to wait for more events; none to wait until one comes.
    pub wait_us: Option<u64>,
    /// Nothing comes after these chunks.
    pub done: bool,
}

/// The log's bounded queue and its batching. Share it with the writer thread in a `Mutex`.
#[derive(Debug)]
pub struct Journal {
    handle: u64,
}

impl Journal {
    pub fn new(pid: u32, role: &str, capacity: u32) -> Result<Journal, Trap> {
        let handle = call(|| unsafe { enq_config_journal_new(pid, role.as_ptr(), role.len(), capacity) })?;
        if handle == 0 { Err(mismatch("no journal")) } else { Ok(Journal { handle }) }
    }

    /// Queues an event, or counts it as dropped. True when the writer must be woken.
    pub fn record(&mut self, event: &Event) -> Result<bool, Trap> {
        let input = serde_json::to_vec(event).map_err(mismatch)?;
        call(|| unsafe { enq_config_journal_record(self.handle, input.as_ptr(), input.len()) })
    }

    /// Accepts no more events. The next [`Journal::write`] ends the log.
    pub fn close(&mut self) -> Result<(), Trap> {
        call(|| unsafe { enq_config_journal_close(self.handle, false) }).map(|_| ())
    }

    /// After a write error: accepts no more events and forgets the queued ones.
    pub fn abandon(&mut self) -> Result<(), Trap> {
        call(|| unsafe { enq_config_journal_close(self.handle, true) }).map(|_| ())
    }

    pub fn write(&mut self, at: Moment) -> Result<Writes, Trap> {
        let (ok, out) = collected(|sink, context| unsafe {
            enq_config_journal_write(self.handle, at.ts_us, at.mono_us, sink, context)
        })?;
        if !ok {
            return Err(mismatch("no journal"));
        }
        serde_json::from_slice(&out).map_err(mismatch)
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = call(|| unsafe { enq_config_journal_free(self.handle) });
    }
}

// ---- Text recognition

/// `tesseract`'s arguments: a PNG on its input, text on its output.
pub const TESSERACT_ARGS: [&str; 4] = ["-", "-", "--psm", "6"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ImageSize {
    width: u32,
    height: u32,
}

/// The size to recognize a capture at.
pub fn ocr_size(width: u32, height: u32) -> Result<(u32, u32), Trap> {
    let size: ImageSize = ask(enq_config_ocr_size, ImageSize { width, height })?;
    Ok((size.width, size.height))
}

/// The size for an engine that takes no side longer than `limit`.
pub fn ocr_fitted(width: u32, height: u32, limit: u32) -> Result<(u32, u32), Trap> {
    let size: ImageSize = ask(enq_config_ocr_fitted, json!({ "size": ImageSize { width, height }, "limit": limit }))?;
    Ok((size.width, size.height))
}

/// The recognized lines as the text to copy.
pub fn ocr_text(lines: &[String]) -> Result<String, Trap> {
    ask(enq_config_ocr_text, lines)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum OcrProblem {
    NoLanguage,
    NoTesseract,
    Unreadable,
    PaddleUnreadable,
    PaddleMissing,
    PaddleRuntime,
    PaddleUnpack,
    Download,
    Verification,
}

pub fn ocr_message(problem: OcrProblem) -> Result<String, Trap> {
    ask(enq_config_ocr_message, problem)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub platform: Platform,
    /// `std::env::consts::ARCH`
    pub arch: String,
    /// Linux with glibc.
    pub gnu: bool,
    pub flatpak: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Download {
    pub url: String,
    /// Relative to the folder the install is prepared in.
    pub file: String,
    pub bytes: u64,
    pub sha256: String,
}

/// The verified PaddleOCR engine and models for one machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paddle {
    /// The installed folder's name in the app folder.
    pub folder: String,
    /// The engine inside that folder.
    pub executable: String,
    pub archive: Download,
    pub models: Vec<Download>,
    pub tenths_of_mb: u64,
}

pub fn paddle(machine: &Machine) -> Result<Option<Paddle>, Trap> {
    ask(enq_config_paddle, machine)
}

impl Paddle {
    pub fn label(&self, installed: bool) -> Result<String, Trap> {
        ask(enq_config_paddle_label, json!({ "paddle": self, "installed": installed }))
    }
}

impl Download {
    /// `curl`'s arguments, before the path to write and the address.
    pub fn curl_args(&self) -> Result<Vec<String>, Trap> {
        ask(enq_config_download_args, self)
    }

    /// Whether a file with this size and lower-case digest is the one asked for.
    pub fn verifies(&self, bytes: u64, sha256: &str) -> Result<bool, Trap> {
        ask(enq_config_download_verifies, json!({ "download": self, "bytes": bytes, "sha256": sha256 }))
    }
}

/// The text in what the PaddleOCR engine printed with `--json`.
pub fn paddle_text(output: &str) -> Result<Result<String, String>, Trap> {
    ask_answer(enq_config_paddle_text, output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    const ALL: [Platform; 3] = [Platform::Windows, Platform::Macos, Platform::Linux];

    fn os(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    fn full() -> Settings {
        Settings {
            shortcut: Some(VirtualKey { mods: 2, key: 46 }),
            hotkey: Some("shift+super+KeyS".into()),
            snap: false,
            magnifier: false,
            guides: true,
            cursor: true,
            icon_only: true,
            quality: 80,
            folder: Some(r"C:\Users\me\Pictures\Shots and more \u{fffd}é".into()),
            ask_save: false,
            confirm_discard: false,
            editor: Some("tool=4 color=ff3b30 \"\\\0".into()),
            quick_copy: Quick::Own,
            copy_shortcut: Some("shift+KeyC".into()),
            quick_save: Quick::Main,
            save_shortcut: Some("alt+KeyS".into()),
            last_save: Some("/tmp/Enquadre 1.png".into()),
            onboarded: true,
            delay: 3,
            after: Some("curl -F file=@{file} https://example.com".into()),
            sound: true,
            notifications: true,
            dock_icon: true,
            region: Some(Region { name: "HDMI 1".into(), left: -56, top: 48, right: i32::MAX, bottom: i32::MIN }),
            exports: u32::MAX,
            star_answered: true,
            check_updates: false,
            ocr_engine: Some(OcrEngine::Paddle),
            other: vec!["future 1".into()],
        }
    }

    #[test]
    fn config_settings_round_trip() {
        assert_eq!(parse("").unwrap(), Settings::default());
        assert_eq!(parse(&format(&Settings::default()).unwrap()).unwrap(), Settings::default());
        assert_eq!(parse(&format(&full()).unwrap()).unwrap(), full());
    }

    #[test]
    fn config_merge_changes_only_its_own_line() {
        // Another process turned the sound on since this one last read the file.
        let text = "sound on\nunknown thing\nregion a 1 2 broken 4\nquality 80\n";
        let merged = merge(text, |s| s.cursor = true).unwrap().unwrap();
        let s = parse(&merged).unwrap();
        assert!(s.sound && s.cursor && s.quality == 80 && s.region.is_none());
        assert!(merged.ends_with("\nunknown thing\n"));

        let named = |s: &mut Settings| s.region = Some(Region { name: "a\nafter x".into(), left: 0, top: 0, right: 1, bottom: 1 });
        assert_eq!(merge(text, named).unwrap(), Err("monitor name contains a line break".into()));
    }

    #[test]
    fn config_settings_functions() {
        let mut s = Settings { folder: Some("~/Shots".into()), quick_copy: Quick::Main, ..Settings::default() };
        let home = Path::new("/home/me");
        assert_eq!(s.save_folder(Platform::Linux, home).unwrap(), Path::new("/home/me/Shots"));
        assert_eq!(s.configured_folder(Platform::Linux, home).unwrap(), Some("/home/me/Shots".into()));
        assert_eq!(Settings::default().configured_folder(Platform::Linux, home).unwrap(), None);
        assert_eq!(s.quick_actions(Trigger::Main).unwrap(), QuickActions { copy: true, save: false });
        s.record_saved(Platform::Linux, Path::new("/tmp/picked/shot.png")).unwrap();
        assert_eq!((s.folder.as_deref(), s.last_save.as_deref()), (Some("/tmp/picked"), Some("/tmp/picked/shot.png")));
        s.step_delay(true).unwrap();
        s.step_quality(false).unwrap();
        s.count_export().unwrap();
        assert_eq!((s.delay, s.quality, s.exports), (1, 87, 1));
        assert_eq!(s.command().unwrap(), None);
        assert!(s.confirms(Platform::Macos).unwrap() && !s.confirms(Platform::Linux).unwrap());
        assert_eq!(Settings::default().folder_label(Platform::Windows).unwrap(), "Windows default");
        assert_eq!(expand_tilde(Platform::Linux, "~vlad/a", home).unwrap(), Path::new("~vlad/a"));
        assert_eq!(star_wait(5, false, 3_000).unwrap(), Some(7_000));
        assert_eq!(star_wait(4, false, u64::MAX).unwrap(), None);
        assert_eq!(star_wait(u32::MAX, false, u64::MAX).unwrap(), Some(0));
        assert_eq!(capture_delay(Some("x"), 4).unwrap(), 4);
        let places = Places { home: Some("/h".into()), temp: "/t".into(), ..Places::default() };
        assert_eq!(app_folder(Platform::Linux, &places).unwrap(), Path::new("/h/.config/Enquadre"));
        assert_eq!(text_editor(Platform::Macos).unwrap(), ["open", "-t"]);
    }

    #[test]
    fn config_shortcuts() {
        let mods = Mods { shift: true, meta: true, ..Mods::default() };
        let press = KeyPress { key: "s".into(), mods, physical: None };
        for platform in ALL {
            let keys = accelerator(platform, &press).unwrap().unwrap();
            assert_eq!(keys, "shift+super+KeyS");
            assert!(native_key(platform, &keys).unwrap().is_some());
            assert!(same_accelerator(platform, &keys, "Meta + SHIFT + keys").unwrap());
            assert!(accelerator(platform, &KeyPress::default()).unwrap().is_err());

            let main = with_main_shortcut(platform, &Settings::default(), "ctrl+F8").unwrap().unwrap();
            assert_eq!(main_accelerator(platform, &main).unwrap().as_deref(), Some("ctrl+F8"));
            assert_eq!(main_label(platform, &main, None).unwrap(), "Ctrl+F8");
            assert_eq!(main_shortcut_problem(platform, &main).unwrap(), None);
            let own = with_own_shortcut(platform, &main, Trigger::Copy, None).unwrap().unwrap();
            assert_eq!(own.quick_copy, Quick::Own);
            assert_eq!(quick_accelerator(platform, &own, Trigger::Copy).unwrap().as_deref(), Some("shift+ctrl+F8"));
            assert!(shortcut_conflict(platform, &own, Trigger::Save, "ctrl+shift+F8").unwrap().is_some());
            assert!(with_own_shortcut(platform, &main, Trigger::Save, Some("ctrl+F8")).unwrap().is_err());
            assert!(shortcut_taken(platform, &keys).unwrap().contains("is taken by"));
        }
        assert_eq!(hotkey_label(Platform::Macos, "shift+super+KeyS").unwrap(), "Shift+Cmd+S");
        assert_eq!(to_virtual_key("ctrl+PrintScreen").unwrap(), Some(DEFAULT_KEY));
        assert_eq!(from_virtual_key(DEFAULT_KEY).unwrap().as_deref(), Some("ctrl+PrintScreen"));
        assert_eq!(virtual_key_label(DEFAULT_KEY, None).unwrap(), "Ctrl+Print Screen");
        assert_eq!(default_hotkey(Platform::Linux).unwrap(), "control+shift+F9");
        let parsed = parse_hotkey(Platform::Linux, "control+shift+F9").unwrap().unwrap();
        assert_eq!(parsed, Hotkey { mods: Mods { ctrl: true, shift: true, ..Mods::default() }, code: "F9".into() });
        assert!(main_taken(Platform::Linux, "A", Some("B")).unwrap().contains("so B captures for now"));
        assert!(main_shortcut_hint(&full()).unwrap().ends_with("save folder as soon as you let go."));
    }

    #[test]
    fn config_after_capture() {
        let line = shell_line(Platform::Linux, "curl -F file=@{file}", Path::new("/tmp/a b.png")).unwrap().unwrap();
        assert_eq!((line.program.as_str(), line.flag.as_str()), ("sh", "-c"));
        assert_eq!(line.line, r#"curl -F file=@"/tmp/a b.png""#);
        assert_eq!(shell_line(Platform::Linux, "curl", Path::new("/tmp/it's.png")).unwrap(), Err("it_s.png".into()));
        assert_eq!(command_outcome(true, b"\xff https://a.b/c\n", b"").unwrap(), Ok(Some("https://a.b/c".into())));
        assert_eq!(command_outcome(true, b"", b"").unwrap(), Ok(None));
        assert_eq!(command_outcome(false, b"", b" no\nmore").unwrap(), Err("no".into()));
        assert_eq!(command_setting(" x ").unwrap(), Ok(Some("x".into())));
        assert_eq!(command_setting("").unwrap(), Ok(None));
        assert!(command_setting("a\nb").unwrap().is_err());
        assert!(command_failed("x.").unwrap().contains("failed: x. Check"));
    }

    /// The quoting must survive a real shell.
    #[cfg(unix)]
    #[test]
    fn config_upload_template_passes_the_form_argument_as_one_word() {
        let command = r#"set -- file=@{file}; test "$#" -eq 1 && printf %s "$1""#;
        for name in ["/tmp/a b.png", "/tmp/Écran 日本 1.2.png"] {
            let line = shell_line(Platform::HOST, command, Path::new(name)).unwrap().unwrap();
            let out = std::process::Command::new(&line.program).arg(&line.flag).arg(&line.line).output().unwrap();
            assert!(out.status.success());
            assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("file=@{name}"));
        }
    }

    #[test]
    fn config_file_names() {
        let time = LocalTime { year: 2026, month: 3, day: 9, hour: 7, minute: 5, second: 1 };
        assert_eq!(capture_stem(Some(time)).unwrap(), "Enquadre 2026-03-09 07.05.01");
        assert_eq!(capture_stem(None).unwrap(), "Enquadre capture");
        assert_eq!(numbered_name("a", "png", 2).unwrap(), "a (2).png");
        assert_eq!(file_name(Platform::Linux, Path::new("/x/y.png")).unwrap(), "y.png");
        assert_eq!(scratch_folder(u32::MAX, u64::MAX).unwrap(), "Enquadre-4294967295-18446744073709551615");
        assert!(save_failed(Platform::Linux, Path::new("/x"), "no").unwrap().starts_with("Could not save the capture. /x: no."));
    }

    #[test]
    fn config_command_line() {
        let linux = |items: &[&str]| launch(Platform::Linux, &os(items)).unwrap();
        let l = linux(&["--debug=/tmp/ü.jsonl", "--wait-pid", "12", "--preview", "in.png"]);
        assert_eq!(l.debug, Some(DebugFlag::Path("/tmp/ü.jsonl".into())));
        assert_eq!((l.wait_pid, l.role.as_str()), (Some(12), "preview"));
        assert_eq!(l.command, Command::Preview { input: "in.png".into(), output: "enquadre-out.png".into() });
        assert_eq!(linux(&["--capture", "--copy"]).command, Command::Capture(Trigger::Copy));
        assert_eq!(linux(&["--countdown", "9"]).command, Command::Countdown(9));
        assert_eq!(linux(&["--debug", "--", "--save"]).command, Command::File("--save".into()));
        assert_eq!(linux(&[]).command, Command::Tray);
        assert_eq!(launch(Platform::Windows, &os(&["--save"])).unwrap().command, Command::Save);
        let at = Installation { executable: Some("/opt/My App".into()), ..Installation::default() };
        assert_eq!(desktop_command(&at, Trigger::Save).unwrap().unwrap(), "'/opt/My App' --capture --save");
    }

    #[cfg(unix)]
    #[test]
    fn config_paths_keep_bytes_that_are_not_unicode() {
        use std::os::unix::ffi::OsStringExt;
        let odd = |bytes: &[u8]| OsString::from_vec(bytes.to_vec());
        let l = launch(Platform::Linux, &[odd(b"--debug=/a\xff"), odd(b"/b\xfe.png")]).unwrap();
        assert_eq!(l.debug, Some(DebugFlag::Path(odd(b"/a\xff").into())));
        assert_eq!(l.command, Command::File(odd(b"/b\xfe.png").into()));
    }

    #[test]
    fn config_first_launch() {
        assert_eq!(startup(false, true).unwrap(), Startup::Welcome);
        assert_eq!(startup(true, true).unwrap(), Startup::Settings);
        assert_eq!(startup(true, false).unwrap(), Startup::Nothing);
        assert!(welcome(Platform::Linux, true).unwrap().offers_command);
        assert_eq!(welcome(Platform::Macos, false).unwrap().height, 302);
    }

    #[test]
    fn config_debug_log_target() {
        assert_eq!(LogRequest::new(None, None), None);
        let request = LogRequest::new(Some(&DebugFlag::Default), Some(OsStr::new("/x"))).unwrap();
        let folder = Path::new("/h/Enquadre");
        let target = log_target(Platform::Linux, &request, folder, None).unwrap().unwrap();
        assert_eq!(target.path, folder.join("debug.jsonl"));
        assert_eq!(target.lock, Some(folder.join("debug.lock")));
        assert!(should_rotate(&target, true, 16 << 20).unwrap() && !should_rotate(&target, false, u64::MAX).unwrap());
        let unset = LogRequest::new(None, Some(OsStr::new(""))).unwrap();
        assert_eq!(log_target(Platform::Linux, &unset, folder, None).unwrap(), None);
        assert_eq!(session_detail("1", "linux", "x86_64", &target.path).unwrap(), "v=1 os=linux arch=x86_64 log=/h/Enquadre/debug.jsonl");
    }

    #[test]
    fn config_event_lines_are_valid_json() {
        let detail: String = (0..0x80u8).map(char::from).chain("é\u{2028}😀".chars()).collect();
        let at = Moment { ts_us: u64::MAX, mono_us: 1 };
        let event = Event { at, kind: "span", name: "render.compose", dur_us: Some(12_345), detail: Some(&detail), ..Event::default() };
        let line = event_line(7, "editor", &event).unwrap();
        assert!(line.ends_with("}\n") && !line.trim_end().contains('\n'));
        let row: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(row["ts_us"], u64::MAX);
        assert_eq!(row["dur_us"], 12_345);
        assert_eq!(row["detail"], detail.as_str());
        assert_eq!(span_kind(5, 5).unwrap().as_deref(), Some("slow"));
        assert_eq!(span_kind(4, 5).unwrap(), None);
    }

    #[test]
    fn config_frame_stats_summarize() {
        let mut stats = FrameStats::new();
        assert_eq!(stats.add(7_999).unwrap(), (false, None));
        assert_eq!(stats.add(8_000).unwrap(), (true, None));
        stats.count = 499;
        let (slow, summary) = stats.add(u64::MAX).unwrap();
        assert!(slow);
        assert_eq!(summary, Some(Summary { count: 500, slow_count: 2, total_us: u64::MAX, max_us: u64::MAX }));
        assert_eq!(stats.take(), None);
        stats.add(1).unwrap();
        assert_eq!(stats.take(), Some(Summary { count: 1, slow_count: 0, total_us: 1, max_us: 1 }));
        assert_eq!(stats, FrameStats::new());
    }

    /// Events recorded on several threads all reach the writer, or are counted as dropped.
    #[test]
    fn config_journal_serves_a_writer_thread() {
        let shared = Arc::new((Mutex::new(Journal::new(3, "tray", 64).unwrap()), Condvar::new()));
        let writer = std::thread::spawn({
            let shared = Arc::clone(&shared);
            move || {
                let (journal, wake) = &*shared;
                let (mut out, mut now) = (String::new(), 0);
                let mut journal = journal.lock().unwrap();
                loop {
                    now += 1_000;
                    let writes = journal.write(Moment { ts_us: now, mono_us: now }).unwrap();
                    out.extend(writes.chunks);
                    if writes.done {
                        return out;
                    }
                    let wait = writes.wait_us.map_or(Duration::from_secs(5), Duration::from_micros);
                    journal = wake.wait_timeout(journal, wait).unwrap().0;
                }
            }
        });
        let burst = |_| {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                for i in 0..1_000 {
                    let event = Event { kind: "mark", name: "burst", dur_us: Some(i), ..Event::default() };
                    if shared.0.lock().unwrap().record(&event).unwrap() {
                        shared.1.notify_one();
                    }
                }
            })
        };
        for thread in [0, 1, 2].map(burst) {
            thread.join().unwrap();
        }
        shared.0.lock().unwrap().close().unwrap();
        shared.1.notify_one();
        let rows: Vec<serde_json::Value> =
            writer.join().unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let written = rows.iter().filter(|row| row["name"] == "burst").count() as u64;
        let dropped: u64 = rows.iter().filter(|row| row["kind"] == "dropped").map(|row| row["count"].as_u64().unwrap()).sum();
        assert_eq!(written + dropped, 3_000);
        assert_eq!(rows.last().unwrap()["name"], "end");
    }

    #[test]
    fn config_abandoned_journal_ends() {
        let mut journal = Journal::new(3, "tray", QUEUE_CAPACITY).unwrap();
        let event = Event { kind: "mark", name: "x", ..Event::default() };
        assert!(journal.record(&event).unwrap());
        journal.abandon().unwrap();
        assert!(!journal.record(&event).unwrap());
        assert!(journal.write(Moment::default()).unwrap().done);
    }

    #[test]
    fn config_text_recognition() {
        assert_eq!(ocr_size(1199, 7).unwrap(), (2398, 14));
        assert_eq!(ocr_fitted(4000, 1000, 2000).unwrap(), (2000, 500));
        assert_eq!(ocr_fitted(u32::MAX, u32::MAX - 1, u32::MAX - 1).unwrap().0, u32::MAX - 1);
        assert_eq!(ocr_text(&[" a".into(), "b ".into()]).unwrap(), "a\nb");
        assert!(ocr_message(OcrProblem::NoTesseract).unwrap().contains("install the tesseract-ocr package"));
        let machine = Machine { platform: Platform::Linux, arch: "x86_64".into(), gnu: true, flatpak: false };
        let paddle = paddle(&machine).unwrap().unwrap();
        assert_eq!(paddle.label(false).unwrap(), "Download PaddleOCR (32.1 MB)");
        assert_eq!(paddle.archive.curl_args().unwrap().last().unwrap(), "--output");
        assert!(paddle.models[0].verifies(paddle.models[0].bytes, &paddle.models[0].sha256).unwrap());
        assert_eq!(paddle_text(r#"[{"lines":[{"text":"a"},{"text":"b"}]}]"#).unwrap(), Ok("a\nb".into()));
        assert_eq!(paddle_text("[]").unwrap(), Err("Missing OCR lines".into()));
        assert!(paddle_text(&"[".repeat(100_000)).unwrap().is_err());
    }

    /// Bytes that are not what an export expects are refused, never trapped on.
    #[test]
    fn config_bad_input_is_refused() {
        let exports: [Export; 8] = [
            enq_config_file_name,
            enq_config_accelerator,
            enq_config_launch,
            enq_config_frame_add,
            enq_config_with_own_shortcut,
            enq_config_event_line,
            enq_config_paddle_label,
            enq_config_ocr_text,
        ];
        for input in [&b""[..], b"{", b"null", b"\xff\xfe", b"[1,2]", b"{\"platform\":\"Beos\"}", b"\"\\ud800\"", b"{\"settings\":{}}"] {
            for export in exports {
                let (ok, out) = collected(|sink, context| unsafe { export(input.as_ptr(), input.len(), sink, context) }).unwrap();
                assert!(!ok && out.is_empty(), "{:?}", String::from_utf8_lossy(input));
            }
        }
        // Every setting has a default, but a present one must fit.
        assert_eq!(ask_text(enq_config_format, json!({})).unwrap(), format(&Settings::default()).unwrap());
        assert!(ask_text(enq_config_format, json!({ "quality": 256 })).is_err());
        for handle in [0, 1, u64::MAX] {
            let mut journal = std::mem::ManuallyDrop::new(Journal { handle });
            assert!(!journal.record(&Event::default()).unwrap());
            assert!(journal.write(Moment::default()).is_err());
            assert!(!call(|| unsafe { enq_config_journal_free(handle) }).unwrap());
        }
    }

    /// Any text at all is a settings file, a shortcut, a command's output and an argument.
    #[test]
    fn config_any_text_is_safe() {
        let pieces = [
            "shortcut", "region", "quality", "after", "folder", "hotkey", "quick-copy", " ", " ", "\n", "\r", "+", "ctrl", "shift", "KeyS",
            "F9", "-1", "4294967296", "255", "\0", "é", "\u{3000}", "ß", "İ", "~", "/", "\\", ".", "https://", "\"", "'", "--debug=", "--", "=",
        ];
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..400 {
            let text: String = (0..next(24)).map(|_| pieces[next(pieces.len())]).collect();
            let settings = parse(&text).unwrap();
            assert_eq!(parse(&format(&settings).unwrap()).unwrap(), settings, "{text:?}");
            let odd = Settings { folder: Some(text.clone()), last_save: Some(text.clone()), copy_shortcut: Some(text.clone()), ..settings };
            let again = parse(&format(&odd).unwrap()).unwrap();
            assert!(again.after == odd.after && again.exports == odd.exports, "{text:?}");
            for platform in ALL {
                hotkey_label(platform, &text).unwrap();
                let native = native_key(platform, &text).unwrap();
                assert_eq!(same_accelerator(platform, &text, &text).unwrap(), native.is_some());
                quick_accelerator(platform, &odd, Trigger::Copy).unwrap();
                file_name(platform, Path::new(&text)).unwrap();
                odd.save_folder(platform, Path::new("/h")).unwrap();
                odd.clone().record_saved(platform, Path::new(&text)).unwrap();
                launch(platform, &os(&text.split(' ').collect::<Vec<_>>())).unwrap();
                let _ = shell_line(platform, &text, Path::new(&text)).unwrap();
            }
            let _ = command_outcome(true, text.as_bytes(), b"").unwrap();
            let _ = command_outcome(false, b"", text.as_bytes()).unwrap();
            let _ = paddle_text(&text).unwrap();
        }
    }
}
