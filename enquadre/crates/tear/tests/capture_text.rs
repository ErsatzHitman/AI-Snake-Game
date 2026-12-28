//! Shortcuts, the command line, the after-capture command in a real shell, and the debug log.

use enquadre_core::config::*;
use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
};
use tear_pbt::prelude::*;

fn platform() -> Gen<Platform> {
    gens::constant_from([Platform::Linux, Platform::Windows, Platform::Macos])
}

// ---- Shortcuts

fn mods() -> Gen<Mods> {
    let on = || gens::bool_with_prob(0.4);
    gens::tuple((on(), on(), on(), on())).map(|(ctrl, alt, shift, meta)| Mods { ctrl, alt, shift, meta })
}

fn key() -> Gen<String> {
    let named = gens::constant_from([
        "space", "backspace", "delete", "insert", "home", "end", "pageup", "pagedown", "up", "down", "left", "right", "printscreen", "print",
    ]);
    let letter = gens::constant_from(["a", "s", "z", "0", "1", "9", "A"]);
    let odd = gens::constant_from(["", "é", "!", "f0", "f25", "f1x", "escape", "enter", "tab", "+", "F5", "日"]);
    gens::frequency([
        (3, named.map(str::to_owned)),
        (3, letter.map(str::to_owned)),
        (2, gens::u32_range(1..=24).map(|n| format!("f{n}"))),
        (1, odd.map(str::to_owned)),
    ])
}

/// An accelerator as a file or a person may write it.
fn typed() -> Gen<String> {
    let part = gens::constant_from([
        "ctrl", "Control", "alt", "Option", "shift", "SHIFT", " super", "cmd", "meta ", "CmdOrCtrl", "KeyS", "keys", "S", "Digit1", "1", "F9", "f24", "F25",
        "PrintScreen", "Delete", "ArrowUp", "Up", "Space", "", " ", "é", "ß", "MediaPlayPause", "Comma", "keykey", "key", "digit",
    ]);
    gens::frequency([(6, gens::vec(part, 1..=4).map(|parts| parts.join("+"))), (1, gens::string().max_len(10))])
}

#[tear_pbt::test]
fn an_accepted_shortcut_can_be_registered() {
    property((platform(), key(), mods()), |cx, (platform, key, mods)| {
        let answer = accelerator(platform, &KeyPress { key: key.clone(), mods, physical: None }).unwrap();
        cx.collect(if answer.is_ok() { "accepted" } else { "refused" });
        let Ok(keys) = answer else { return };
        // X11 and RegisterHotKey have a number for each of these. macOS lacks some keys.
        prop_assert!(platform == Platform::Macos || native_key(platform, &keys).unwrap().is_some(), "{keys}");
        let read = parse_hotkey(Platform::Linux, &keys).unwrap();
        prop_assert!(read.as_ref().is_some_and(|hotkey| hotkey.mods == mods), "{keys}: {read:?}");
        prop_assert!(same_accelerator(platform, &keys, &keys.to_uppercase()).unwrap());
        let key = to_virtual_key(&keys).unwrap().unwrap();
        prop_assert_eq!(from_virtual_key(key).unwrap(), Some(keys.clone()));
        prop_assert!(!hotkey_label(platform, &keys).unwrap().split('+').any(str::is_empty));
        let set = with_main_shortcut(platform, &Settings::default(), &keys).unwrap().unwrap();
        let main = main_accelerator(platform, &set).unwrap().unwrap();
        prop_assert!(same_accelerator(platform, &main, &keys).unwrap());
    })
    .cover("accepted", 30.)
    .cover("refused", 5.)
    .check();
}

#[tear_pbt::test]
fn virtual_keys_come_back() {
    let key = gens::frequency([(5, gens::u32_range(0..=255)), (1, gens::u32_range(0..=u32::MAX))]);
    property((gens::u32_range(0..=15), key, gens::option(gens::string().max_len(5))), |cx, (mods, key, name)| {
        let given = VirtualKey { mods, key };
        prop_assert!(!virtual_key_label(given, name.as_deref()).unwrap().is_empty());
        if let Some(keys) = from_virtual_key(given).unwrap() {
            cx.collect("named");
            prop_assert_eq!(to_virtual_key(&keys).unwrap(), Some(given));
        }
    })
    .cover("named", 10.)
    .check();
}

/// The shortcuts the tray registers.
fn registered(platform: Platform, s: &Settings) -> Vec<Option<String>> {
    let mut out = vec![main_accelerator(platform, s).unwrap()];
    for (quick, trigger) in [(s.quick_copy, Trigger::Copy), (s.quick_save, Trigger::Save)] {
        if quick == Quick::Own {
            out.push(quick_accelerator(platform, s, trigger).unwrap());
        }
    }
    out
}

fn with_quick() -> Gen<Settings> {
    let quick = || gens::constant_from([Quick::Off, Quick::Main, Quick::Own, Quick::Own]);
    let few = || gens::option(gens::constant_from(["ctrl+KeyS", "shift+F9", "alt+ctrl+KeyS", "F9", "Delete", "shift+ctrl+F9", "alt+F9"]));
    let shortcut = gens::option(gens::tuple((gens::u32_range(0..=15), gens::constant_from([0x53, 0x78, 0x2c, 0x07]))));
    gens::tuple((quick(), quick(), few(), few(), few(), shortcut)).map(|(quick_copy, quick_save, main, copy, save, shortcut)| Settings {
        hotkey: main.map(Into::into),
        shortcut: shortcut.map(|(mods, key)| VirtualKey { mods, key }),
        quick_copy,
        quick_save,
        copy_shortcut: copy.map(Into::into),
        save_shortcut: save.map(Into::into),
        ..Settings::default()
    })
}

#[tear_pbt::test]
fn no_two_shortcuts_are_the_same() {
    let keys = gens::one_of([typed(), gens::constant_from(["shift+F9", "ctrl+KeyS", "ctrl+alt+shift+KeyS", "alt+F9"]).map(str::to_owned)]);
    property((platform(), with_quick(), keys.clone(), gens::vec(keys, 0..=3)), |cx, (platform, s, main, own)| {
        let apart = |s: &Settings| {
            let all: Vec<String> = registered(platform, s).into_iter().flatten().collect();
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    prop_assert!(!same_accelerator(platform, a, b).unwrap(), "{a} and {b}");
                }
            }
        };
        let Ok(mut s) = with_main_shortcut(platform, &s, &main).unwrap() else { return cx.collect("refused") };
        cx.collect("main");
        prop_assert!(registered(platform, &s).iter().all(Option::is_some));
        apart(&s);
        for (i, keys) in own.iter().enumerate() {
            let trigger = if i % 2 == 0 { Trigger::Copy } else { Trigger::Save };
            if let Ok(new) = with_own_shortcut(platform, &s, trigger, Some(keys)).unwrap() {
                cx.collect("own");
                prop_assert_eq!(quick_accelerator(platform, &new, trigger).unwrap().as_ref(), Some(keys));
                apart(&new);
                s = new;
            }
        }
    })
    .cover("main", 10.)
    .cover("own", 5.)
    .check();
}

#[tear_pbt::test]
fn no_shortcut_text_breaks_anything() {
    property((platform(), typed(), typed(), with_quick()), |_, (platform, a, b, s)| {
        prop_assert_eq!(same_accelerator(platform, &a, &b).unwrap(), same_accelerator(platform, &b, &a).unwrap());
        // What can be registered is the same shortcut as itself.
        prop_assert!(native_key(platform, &a).unwrap().is_none() || same_accelerator(platform, &a, &a).unwrap(), "{a}");
        hotkey_label(platform, &a).unwrap();
        shortcut_taken(platform, &a).unwrap();
        main_taken(platform, &a, Some(&b)).unwrap();
        let s = Settings { hotkey: Some(a), copy_shortcut: Some(b), ..s };
        main_label(platform, &s, None).unwrap();
        main_shortcut_problem(platform, &s).unwrap();
        main_shortcut_hint(&s).unwrap();
        shortcut_conflict(platform, &s, Trigger::Save, "ctrl+F1").unwrap();
    })
    .check();
}

// ---- The command line

const FLAGS: [&str; 26] = [
    "--", "--debug", "--debug=", "--debug=/tmp/x y", "--debugger", "--wait-pid", "--wait-pid=7", "--wait-pid=x", "7", "4294967296", "--editor",
    "--capture-editor", "--settings", "--welcome", "--version", "--capture", "--copy", "--save", "--countdown", "300", "--open", "--hold-clipboard",
    "--preview", "a.png", "-x", "",
];

/// These bytes as the system has them in an argument.
#[cfg(unix)]
fn not_text(bytes: &[u8]) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(bytes.to_vec())
}

/// Windows has UTF-16 there. What isn't text is half of a pair.
#[cfg(windows)]
fn not_text(bytes: &[u8]) -> OsString {
    let units: Vec<u16> = String::from_utf8_lossy(bytes).encode_utf16().map(|unit| if unit == 0xfffd { 0xd800 } else { unit }).collect();
    std::os::windows::ffi::OsStringExt::from_wide(&units)
}

fn args() -> Gen<Vec<OsString>> {
    let known = gens::constant_from(FLAGS).map(OsString::from);
    let bytes = gens::constant_from([&b"/tmp/\xff.png"[..], b"--debug=\xffb", b"--wait-pid=\xff", b"\xff", "é 日".as_bytes(), b"--debug\xff"]);
    let bytes = bytes.map(not_text);
    gens::vec(gens::frequency([(6, known), (1, bytes)]), 0..=6)
}

/// The three passes of the app's first version.
fn read(platform: Platform, args: &[OsString]) -> (Option<DebugFlag>, Option<u32>, Command) {
    let (mut debug, mut pid, mut literal, mut kept) = (None, None, false, vec![]);
    for arg in args {
        let bytes = arg.as_encoded_bytes();
        if !literal && (arg == "--debug" || arg == "--debug=") {
            debug = Some(DebugFlag::Default);
        } else if !literal && let Some(path) = bytes.strip_prefix(b"--debug=") {
            // SAFETY: the rest of an argument after ASCII characters.
            let path = unsafe { OsString::from_encoded_bytes_unchecked(path.to_vec()) };
            debug = Some(DebugFlag::Path(path.into()));
        } else {
            literal |= arg == "--";
            kept.push(arg.clone());
        }
    }
    let (mut rest, mut literal, mut kept) = (vec![], false, kept.into_iter());
    while let Some(arg) = kept.next() {
        if !literal && arg == "--wait-pid" {
            pid = kept.next().and_then(|value| value.to_str()?.parse().ok()).or(pid);
        } else if !literal && let Some(value) = arg.to_str().and_then(|arg| arg.strip_prefix("--wait-pid=")?.parse().ok()) {
            pid = Some(value);
        } else {
            literal |= arg == "--";
            rest.push(arg);
        }
    }
    let path = |i: usize| rest.get(i).map(PathBuf::from);
    let next = rest.get(1).and_then(|arg| arg.to_str()).unwrap_or("");
    let command = match rest.first().map(|arg| arg.to_str().unwrap_or("file")) {
        None => Command::Tray,
        Some("--") => path(1).map_or(Command::Tray, Command::File),
        Some("--editor") => Command::Editor,
        Some("--capture-editor") => Command::CaptureEditor,
        Some("--settings") => Command::Settings,
        Some("--welcome") => Command::Welcome,
        Some("--version") => Command::Version,
        Some("--capture") => Command::Capture(match next {
            "--copy" => Trigger::Copy,
            "--save" => Trigger::Save,
            _ => Trigger::Main,
        }),
        Some("--countdown") => Command::Countdown(next.parse().unwrap_or(3)),
        Some("--save") => Command::Save,
        Some("--open") => Command::Open,
        Some("--hold-clipboard") if platform == Platform::Linux => Command::HoldClipboard,
        Some("--preview") => path(1).map_or(Command::PreviewUsage, |input| Command::Preview {
            input,
            output: path(2).unwrap_or("enquadre-out.png".into()),
        }),
        Some(_) => Command::File(path(0).unwrap()),
    };
    (debug, pid, command)
}

#[tear_pbt::test]
fn arguments_keep_their_meaning_and_their_bytes() {
    property((platform(), args()), |cx, (platform, args)| {
        let launch = launch(platform, &args).unwrap();
        cx.collect_in("role", launch.role.clone());
        prop_assert!(!launch.role.is_empty());
        prop_assert_eq!((launch.debug, launch.wait_pid, launch.command), read(platform, &args));
    })
    .check();
}

// ---- The after-capture command

/// Names a downloaded or pasted title can give a file.
fn hostile_name() -> Gen<String> {
    let part = gens::constant_from([
        "a", "b c", "  ", "'", "\"", "\\", "`touch pwned`", "$(touch pwned)", "$HOME", "${IFS}", ";touch pwned;", "&touch pwned&", "|touch pwned", "\n",
        "\ntouch pwned\n", "*", "?", "[a-z]", "~", "#", "!", "{file}", "{a,b}", "é日👩‍👧", "-n", "%s", ">pwned", "<", "(", ")", "\t", "\r", "$",
    ]);
    let code = gens::constant_from(["`touch pwned`", "$(touch pwned)", ";touch pwned;", "\ntouch pwned\n", "\";touch pwned;\"", "';touch pwned;'"]);
    let part = gens::frequency([(3, part), (1, code)]);
    gens::frequency([(5, gens::vec(part, 1..=5).map(|parts| parts.concat())), (1, gens::string().max_len(8).map(|text| text.replace('\0', "")))])
}

/// A command and what it prints for a file name.
const COMMANDS: [(&str, &str); 18] = [
    ("printf %s", "@"),
    ("printf %s {file}", "@"),
    ("printf %s file=@{file}", "file=@@"),
    ("printf %s {file}{file}", "@@"),
    ("printf %s \"{file}\"", "@"),
    ("printf %s '{file}'", "@"),
    ("printf %s \"file=@{file};type=image/png\"", "file=@@;type=image/png"),
    ("printf %s 'file=@{file};type=image/png'", "file=@@;type=image/png"),
    ("printf %s \"it's {file}\"", "it's @"),
    ("printf %s '\"'{file}'\"'", "\"@\""),
    ("printf %s \\\"{file}\\\"", "\"@\""),
    ("printf %s \"\\\"{file}\\\"\"", "\"@\""),
    ("printf %s \"$(printf %s. \"{file}\")\"", "@."),
    ("printf %s \"$(printf %s. {file})_\"", "@._"),
    ("printf %s 'x' # {file}", "x"),
    ("printf %s é日{file}é", "é日@é"),
    ("printf %s \"é日 {file}é\"", "é日 @é"),
    ("printf %s \"x\"; : ", "x"),
];

fn scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("enquadre-tear-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn run(line: &ShellLine, folder: &Path) -> String {
    let out = std::process::Command::new(&line.program).arg(&line.flag).arg(&line.line).current_dir(folder).output().unwrap();
    String::from_utf8(out.stdout).unwrap()
}

/// `@@` in `shape` after `=` is a literal `@` and the name.
fn filled(shape: &str, name: &str) -> String {
    if let Some((head, tail)) = shape.split_once("=@@") {
        return format!("{head}=@{name}{tail}");
    }
    shape.replace('@', name)
}

#[tear_pbt::test(runs = 200)]
fn a_file_name_reaches_the_command_as_it_is() {
    let folder = scratch("after");
    let command = gens::usize_range(0..=COMMANDS.len() - 1);
    property((command, hostile_name()), |_, (i, name)| {
        let (command, shape) = COMMANDS[i];
        let line = shell_line(Platform::Linux, command, Path::new(&name)).unwrap();
        let out = run(&line, &folder);
        let pwned = std::fs::remove_file(folder.join("pwned")).is_ok();
        prop_assert!(!pwned, "{command} ran the name {name:?}: {}", line.line);
        prop_assert_eq!(out, filled(shape, &name), "{command}: {}", line.line);
    })
    .check();
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Even a command with quotes that don't match runs nothing the name says.
#[tear_pbt::test(runs = 200)]
fn no_command_runs_a_file_name() {
    let folder = scratch("odd");
    let part = gens::constant_from([
        "{file}", "{file}", "\"", "'", "\\", "`", "$(", ")", "(", " ", ":", "echo ", "#", "$", "=", "x", "<<", "$((", "))", "${x:-", "}", "é", "日", "👩‍👩‍👧",
    ]);
    property((gens::vec(part, 1..=8).map(|parts| parts.concat()), hostile_name()), |_, (command, name)| {
        let command = format!("echo {command}");
        let line = shell_line(Platform::Linux, &command, Path::new(&name)).unwrap();
        run(&line, &folder);
        let pwned = std::fs::remove_file(folder.join("pwned")).is_ok();
        prop_assert!(!pwned, "{command:?} ran the name {name:?}: {}", line.line);
        std::fs::read_dir(&folder).unwrap().for_each(|entry| std::fs::remove_file(entry.unwrap().path()).unwrap());
    })
    .check();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tear_pbt::test]
fn windows_keeps_the_name_in_one_pair_of_quotes() {
    let name = gens::vec(gens::constant_from(["a", " ", "&", "|", "^", "(", ")", "'", ";", ",", "é", "%", "!"]), 1..=6).map(|parts| format!("Z{}", parts.concat()));
    let command = gens::constant_from(["echo", "echo {file}", "echo \"{file}\"", "curl -F \"file=@{file};type=image/png\" x", "a \"b c\" {file} \"{file}\""]);
    property((name, command), |_, (name, command)| {
        let line = shell_line(Platform::Windows, command, Path::new(&name)).unwrap().line;
        // Every other piece between quotes is quoted for cmd.
        let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        let bare: Vec<&str> = line.split('"').step_by(2).collect();
        prop_assert_eq!(quoted.iter().filter(|piece| piece.contains(&name)).count(), command.matches("{file}").count().max(1), "{line}");
        prop_assert_eq!(bare.concat().matches(['&', '|', '^']).count(), 0, "{line}");
        prop_assert!(!line.contains("\"\""), "{line}");
    })
    .check();
}

#[tear_pbt::test(runs = 60)]
fn the_command_to_bind_starts_this_installation() {
    let folder = scratch("bind");
    let at = || gens::option(gens::one_of([hostile_name(), gens::constant_from(["", "/opt/Enquadre", "vlad.enquadre", "~/x"]).map(str::to_owned)]));
    let trigger = gens::constant_from([(Trigger::Main, ""), (Trigger::Copy, "--copy "), (Trigger::Save, "--save ")]);
    property((at(), at(), at(), trigger), |_, (flatpak, appimage, executable, (trigger, flag))| {
        let command = desktop_command(&Installation { flatpak: flatpak.clone(), appimage: appimage.clone(), executable: executable.clone() }, trigger).unwrap();
        let first = flatpak.map(|id| format!("flatpak run {id} ")).or(appimage.or(executable).map(|path| format!("{path} ")));
        prop_assert_eq!(command.is_some(), first.is_some());
        if let Some(command) = command {
            let line = ShellLine { program: "sh".into(), flag: "-c".into(), line: format!("printf '%s ' {command}") };
            prop_assert_eq!(run(&line, &folder), format!("{}--capture {flag}", first.unwrap()), "{command}");
        }
        prop_assert!(std::fs::remove_file(folder.join("pwned")).is_err());
    })
    .check();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tear_pbt::test]
fn a_printed_link_is_found() {
    let around = || gens::constant_from(["", "ok ", "{\"url\":\"", "<a href='", "\n", "http", "日 "]);
    let link = gens::constant_from(["https://a.b/c", "http://x.y/日?q=1&z=%20", "https:\\/\\/a.b\\/c"]);
    let after = gens::constant_from(["", " done", "\"}", "'>x</a>", "\n", "\u{3000}x"]);
    property((around(), link, after, gens::bytes_len(0..=20)), |_, (before, link, after, junk)| {
        let output = format!("{before}{link}{after}");
        let found = command_outcome(true, output.as_bytes(), &junk).unwrap();
        prop_assert_eq!(found, Ok(Some(link.replace("\\/", "/"))));
        let failed = command_outcome(false, output.as_bytes(), &junk).unwrap().unwrap_err();
        prop_assert!(!failed.contains('\n'));
        prop_assert!(command_failed(&failed).unwrap().ends_with("in Settings."));
        command_outcome(true, &junk, b"").unwrap().unwrap();
    })
    .check();
}

#[tear_pbt::test]
fn a_typed_command_is_kept_on_one_line() {
    property(gens::one_of([hostile_name(), gens::string().max_len(20)]), |_, typed| {
        let setting = command_setting(&typed).unwrap();
        prop_assert_eq!(setting.is_err(), typed.contains(['\n', '\r']));
        if let Ok(after) = setting {
            prop_assert_eq!(after.as_deref().unwrap_or(""), typed.trim());
            let s = Settings { after, ..Settings::default() };
            prop_assert_eq!(s.command().unwrap(), s.after);
            prop_assert_eq!(parse(&format(&s).unwrap()).unwrap().after, s.after);
        }
    })
    .check();
}

// ---- File names

#[tear_pbt::test]
fn captures_sort_by_their_time() {
    let part = |low, high| gens::u32_range(low..=high);
    let time = || {
        gens::tuple((part(1970, 9999), part(1, 12), part(1, 31), part(0, 23), part(0, 59), part(0, 60)))
            .map(|(year, month, day, hour, minute, second)| LocalTime { year, month, day, hour, minute, second })
    };
    property((time(), time(), gens::u32_range(0..=u32::MAX)), |_, (a, b, n)| {
        let order = |t: LocalTime| (t.year, t.month, t.day, t.hour, t.minute, t.second);
        let (x, y) = (capture_stem(Some(a)).unwrap(), capture_stem(Some(b)).unwrap());
        prop_assert_eq!(x.cmp(&y), order(a).cmp(&order(b)));
        prop_assert!(!x.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']));
        capture_stem(Some(LocalTime { year: n, month: n, day: n, hour: n, minute: n, second: n })).unwrap();
        let expected = if n <= 1 { format!("{x}.png") } else { format!("{x} ({n}).png") };
        prop_assert_eq!(numbered_name(&x, "png", n).unwrap(), expected);
    })
    .check();
}

// ---- The debug log

fn big() -> Gen<u64> {
    gens::one_of([gens::u64_range(0..=1_000_000), gens::u64_range(0..=u64::MAX), gens::constant_from([u64::MAX, 1 << 53, (1 << 53) + 1, i64::MAX as u64 + 1])])
}

fn summary() -> Gen<Summary> {
    gens::tuple((big(), big(), big(), big())).map(|(count, slow_count, total_us, max_us)| Summary { count, slow_count, total_us, max_us })
}

type Entry = (u64, u64, String, Option<u64>, Option<u64>, Option<String>);

fn entry() -> Gen<Entry> {
    let text = || gens::one_of([gens::string().max_len(12), gens::string_of(gens::char_range('\0'..='\u{a0}'), 0..=6)]);
    gens::tuple((big(), big(), text(), gens::option(big()), gens::option(big()), gens::option(text())))
}

#[tear_pbt::test]
fn a_log_line_is_json_with_every_digit() {
    property((entry(), gens::option(summary()), gens::u32_range(0..=u32::MAX)), |_, ((ts_us, mono_us, name, dur_us, count, detail), summary, pid)| {
        let event = Event { at: Moment { ts_us, mono_us }, kind: "mark", name: &name, dur_us, summary, count: count.filter(|_| summary.is_none()), detail: detail.as_deref() };
        let line = event_line(pid, "tray", &event).unwrap();
        prop_assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        let read: serde_json::Value = serde_json::from_str(&line).unwrap();
        let number = |key: &str| read.get(key).and_then(serde_json::Value::as_u64);
        prop_assert_eq!((number("ts_us"), number("mono_us"), number("pid")), (Some(ts_us), Some(mono_us), Some(pid.into())));
        prop_assert_eq!((read["name"].as_str(), read.get("detail").and_then(|d| d.as_str())), (Some(name.as_str()), detail.as_deref()));
        prop_assert_eq!(number("dur_us"), dur_us);
        prop_assert_eq!(number("count"), summary.map(|s| s.count).or(event.count));
        prop_assert_eq!(number("total_us"), summary.map(|s| s.total_us));
        prop_assert_eq!(number("max_us"), summary.map(|s| s.max_us));
    })
    .check();
}

#[derive(Clone, Debug)]
enum Step {
    Record(usize),
    Write(u64),
}

#[tear_pbt::test]
fn the_journal_writes_every_line_once_in_order() {
    let size = gens::frequency([(6, gens::usize_range(0..=300)), (1, gens::usize_range(0..=9000))]);
    let step = gens::frequency([(5, size.map(Step::Record)), (2, gens::u64_range(0..=300_000).map(Step::Write))]);
    property((gens::vec(step, 0..=30), gens::u32_range(0..=8), gens::bool()), |cx, (steps, capacity, abandon)| {
        let mut journal = Journal::new(1, "tray", capacity).unwrap();
        let (mut now, mut queued, mut lost, mut n) = (0, 0, 0, 0);
        let (mut expected, mut out) = (vec![], String::new());
        let mut oldest = None;
        let take = |out: &mut String, writes: &Writes| {
            for chunk in &writes.chunks {
                prop_assert!(chunk.ends_with('\n') && !chunk.is_empty());
                prop_assert!(chunk.len() <= 4096 || chunk.matches('\n').count() == 1, "{} bytes", chunk.len());
                out.push_str(chunk);
            }
        };
        for step in steps {
            match step {
                Step::Record(size) => {
                    let detail = "x".repeat(size);
                    let event = Event { kind: "mark", name: "n", count: Some(n), detail: Some(&detail), ..Event::default() };
                    let wake = journal.record(&event).unwrap();
                    if queued < capacity {
                        prop_assert_eq!(wake, queued == 0);
                        expected.push(n);
                        queued += 1;
                    } else {
                        prop_assert!(!wake);
                        lost += 1;
                    }
                    n += 1;
                }
                Step::Write(after) => {
                    now += after;
                    let writes = journal.write(Moment { ts_us: now, mono_us: now }).unwrap();
                    if queued > 0 || lost > 0 {
                        oldest = oldest.or(Some(now));
                    }
                    queued = 0;
                    if lost > 0 {
                        cx.collect("dropped");
                        lost = 0;
                    }
                    take(&mut out, &writes);
                    prop_assert!(!writes.done && writes.wait_us.is_none_or(|wait| wait <= 250_000));
                    if writes.wait_us.is_none() {
                        oldest = None;
                    }
                    prop_assert!(oldest.is_none_or(|_| writes.wait_us.is_some()));
                }
            }
        }
        if abandon {
            journal.abandon().unwrap();
            expected.truncate(expected.len() - queued as usize);
        } else {
            journal.close().unwrap();
        }
        prop_assert!(!journal.record(&Event { kind: "mark", name: "late", ..Event::default() }).unwrap());
        let writes = journal.write(Moment { ts_us: now, mono_us: now }).unwrap();
        prop_assert!(writes.done);
        take(&mut out, &writes);
        let lines: Vec<serde_json::Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        prop_assert_eq!(lines.last().unwrap()["name"].as_str(), Some("end"));
        let count = |line: &serde_json::Value| line["count"].as_u64().unwrap();
        let written: Vec<u64> = lines.iter().filter(|line| line["kind"] == "mark").map(count).collect();
        let dropped: u64 = lines.iter().filter(|line| line["kind"] == "dropped").map(count).sum();
        prop_assert_eq!(&written, &expected);
        let unsaid = if abandon { lost + u64::from(queued) } else { 0 };
        prop_assert_eq!(written.len() as u64 + dropped + unsaid, n);
    })
    .cover("dropped", 5.)
    .check();
}

#[tear_pbt::test]
fn frame_totals_add_up() {
    let threshold = gens::one_of([gens::constant(SLOW_FRAME_US), big()]);
    property((threshold, gens::vec(gens::one_of([gens::u64_range(0..=20_000), big()]), 1..=8), gens::usize_range(1..=130)), |cx, (threshold, times, rounds)| {
        let mut stats = FrameStats::with_threshold(threshold);
        let (mut slow, mut total, mut max, mut count) = (0, 0_u64, 0, 0);
        for &time in times.iter().cycle().take(times.len() * rounds) {
            let (was_slow, summary) = stats.add(time).unwrap();
            prop_assert_eq!(was_slow, time >= threshold);
            (slow, total, max, count) = (slow + u64::from(was_slow), total.saturating_add(time), time.max(max), count + 1);
            let now = Summary { count, slow_count: slow, total_us: total, max_us: max };
            prop_assert_eq!(summary, (count == 500).then_some(now));
            if summary.is_some() {
                cx.collect("summary");
                (slow, total, max, count) = (0, 0, 0, 0);
            }
        }
        let rest = Summary { count, slow_count: slow, total_us: total, max_us: max };
        prop_assert_eq!(stats.take(), (count > 0).then_some(rest));
        prop_assert_eq!(span_kind(times[0], threshold).unwrap().as_deref(), match threshold {
            0 => Some("span"),
            _ => (times[0] >= threshold).then_some("slow"),
        });
    })
    .runs(60)
    .cover("summary", 5.)
    .check();
}

#[tear_pbt::test]
fn the_star_waits_for_a_quiet_moment() {
    property((gens::u32_range(0..=9), gens::bool(), gens::one_of([gens::u64_range(0..=20_000), big()])), |_, (exports, answered, idle)| {
        let expected = (exports >= 5 && !answered).then(|| 10_000_u64.saturating_sub(idle));
        prop_assert_eq!(star_wait(exports, answered, idle).unwrap(), expected);
    })
    .check();
}

// ---- Text recognition

#[tear_pbt::test]
fn a_fitted_image_keeps_its_shape() {
    let side = || gens::frequency([(4, gens::u32_range(1..=9000)), (1, gens::u32_range(1..=u32::MAX)), (1, gens::u32_range(0..=2))]);
    let limit = gens::one_of([gens::constant_from([2600, 10_000, 960]), gens::u32_range(1..=5000)]);
    property((side(), side(), limit), |cx, (width, height, limit)| {
        let (w, h) = ocr_fitted(width, height, limit).unwrap();
        let longest = width.max(height);
        if longest <= limit {
            prop_assert_eq!((w, h), (width, height));
        } else {
            cx.collect("shrunk");
            prop_assert!(w.max(h) == limit, "{w} x {h}");
            // A capture always has pixels, and no side moves by more than one.
            for (new, old) in [(w, width), (h, height)] {
                let exact = f64::from(old) * f64::from(limit) / f64::from(longest);
                prop_assert!((f64::from(new) - exact).abs() <= 1. && (new > 0 || old == 0), "{w} x {h}");
            }
        }
        let (w, h) = ocr_size(width, height).unwrap();
        let double = if longest < 1200 { 2 } else { 1 };
        prop_assert_eq!((w, h), (width * double, height * double));
    })
    .cover("shrunk", 20.)
    .check();
}

#[tear_pbt::test]
fn recognized_lines_become_text() {
    let lines = gens::vec(gens::one_of([gens::string().max_len(10), gens::constant_from(["", " ", "\"", "\\", "日本", "a\nb"]).map(str::to_owned)]), 0..=5);
    property((lines, gens::string().max_len(20), gens::usize_range(0..=60)), |_, (lines, junk, cut)| {
        prop_assert_eq!(ocr_text(&lines).unwrap(), lines.join("\n").trim());
        let items: Vec<_> = lines.iter().map(|text| serde_json::json!({ "text": text, "score": 0.5 })).collect();
        let output = serde_json::json!([{ "lines": items, "path": junk }]).to_string();
        prop_assert_eq!(paddle_text(&output).unwrap(), Ok(lines.join("\n")));
        let cut = output.char_indices().map(|(i, _)| i).nth(cut).unwrap_or(0);
        prop_assert!(paddle_text(&output[..cut]).unwrap().is_err());
        paddle_text(&junk).unwrap().ok();
    })
    .check();
}

#[tear_pbt::test]
fn a_download_comes_only_for_machines_it_runs_on() {
    let arch = gens::constant_from(["x86_64", "aarch64", "arm", "", "é"]);
    property((platform(), arch, gens::bool(), gens::bool()), |_, (platform, arch, gnu, flatpak)| {
        let machine = Machine { platform, arch: arch.to_owned(), gnu, flatpak };
        let runs = match platform {
            Platform::Windows => arch == "x86_64",
            Platform::Macos => arch == "x86_64" || arch == "aarch64",
            Platform::Linux => gnu && !flatpak && (arch == "x86_64" || arch == "aarch64"),
        };
        let paddle = paddle(&machine).unwrap();
        prop_assert_eq!(paddle.is_some(), runs);
        for download in paddle.iter().flat_map(|p| p.models.iter().chain([&p.archive])) {
            prop_assert!(download.url.starts_with("https://") && download.sha256.len() == 64);
            prop_assert!(!download.file.starts_with('/') && !download.file.contains(".."));
        }
        let files: HashSet<_> = paddle.iter().flat_map(|p| p.models.iter().map(|m| m.file.clone())).collect();
        prop_assert_eq!(files.len(), if runs { 3 } else { 0 });
    })
    .check();
}
