//! The settings file: any text loads, what was saved loads again, nothing gets in between lines, and
//! lines of a newer version survive.

use enquadre_core::config::*;
use std::path::Path;
use tear_pbt::prelude::*;

const NAMES: [&str; 28] = [
    "shortcut", "hotkey", "snap", "guides", "magnifier", "cursor", "icon-only", "sound", "notifications", "dock-icon", "quality",
    "folder", "ask-save", "confirm-discard", "editor", "quick-copy", "quick-save", "copy-shortcut", "save-shortcut", "last-save",
    "onboarded", "delay", "after", "exports", "star-answered", "ocr-engine", "check-updates", "region",
];

fn words() -> Gen<String> {
    let odd = gens::constant_from([
        "", " ", "on", "off", "on ", "\r", "a\r", "a\rb", "a\nsound on", "a\r\nafter rm", "\nquality 1", "é", "日本 語", "👩‍👩‍👧", "e\u{301}", "\u{feff}",
        "\u{85}x\u{a0}", "~/Shots", "/tmp/it's.png", "C:\\Shots\\", "ctrl+KeyS", "\0", "\u{fffd}", "{file}",
    ]);
    gens::frequency([(3, odd.map(str::to_owned)), (2, gens::string().max_len(20))])
}

fn number() -> Gen<String> {
    let odd = gens::constant_from([
        "0", "1", "10", "11", "100", "101", "255", "256", "-1", "+7", "007", "1.5", "4294967295", "4294967296", "2147483647", "-2147483648",
        "-2147483649", "99999999999999999999999", "٣", "0x10", "", "-",
    ]);
    gens::frequency([(3, odd.map(str::to_owned)), (1, gens::i32_range(-300..=300).map(|n| n.to_string()))])
}

// ---- Loading

/// The file as the app's first version read it, but with the lines it didn't know and no `\r` at an end.
fn read(text: &str) -> Settings {
    let mut s = Settings::default();
    for line in text.strip_prefix('\u{feff}').unwrap_or(text).lines() {
        let line = line.trim_end_matches('\r');
        let (name, value) = line.split_once(' ').unwrap_or((line, ""));
        let on = value == "on";
        let text = |old: &mut Option<String>, value: &str| {
            if !value.is_empty() {
                *old = Some(value.to_owned());
            }
        };
        let quick = match value {
            "main" => Quick::Main,
            "own" => Quick::Own,
            _ => Quick::Off,
        };
        match name {
            "shortcut" => {
                if let Some((mods, key)) = value.split_once(' ')
                    && let (Ok(mods), Ok(key)) = (mods.parse(), key.parse())
                {
                    s.shortcut = Some(VirtualKey { mods, key });
                }
            }
            "hotkey" => text(&mut s.hotkey, value),
            "snap" => s.snap = on,
            "guides" => s.guides = on,
            "magnifier" => s.magnifier = on,
            "cursor" => s.cursor = on,
            "icon-only" => s.icon_only = on,
            "sound" => s.sound = on,
            "notifications" => s.notifications = on,
            "dock-icon" => s.dock_icon = on,
            "quality" => s.quality = value.parse::<u8>().map_or(s.quality, |q| q.clamp(1, 100)),
            "folder" => text(&mut s.folder, value),
            "ask-save" => s.ask_save = on,
            "confirm-discard" => s.confirm_discard = value != "off",
            "editor" => text(&mut s.editor, value),
            "quick-copy" => s.quick_copy = quick,
            "quick-save" => s.quick_save = quick,
            "copy-shortcut" => text(&mut s.copy_shortcut, value),
            "save-shortcut" => text(&mut s.save_shortcut, value),
            "last-save" => text(&mut s.last_save, value),
            "onboarded" => s.onboarded = on,
            "delay" => s.delay = value.parse::<u8>().map_or(s.delay, |d| d.min(10)),
            "after" => text(&mut s.after, value.trim()),
            "exports" => s.exports = value.parse().unwrap_or(0),
            "star-answered" => s.star_answered = on,
            "ocr-engine" => {
                s.ocr_engine = match value {
                    "system" => Some(OcrEngine::System),
                    "paddle" => Some(OcrEngine::Paddle),
                    _ => None,
                }
            }
            "check-updates" => s.check_updates = on,
            "region" => {
                let mut fields = value.rsplitn(5, ' ');
                let mut side = || fields.next().and_then(|field| field.parse().ok());
                if let (Some(bottom), Some(right), Some(top), Some(left)) = (side(), side(), side(), side())
                    && let Some(name) = fields.next()
                    && !name.contains('\r')
                {
                    s.region = Some(Region { name: name.to_owned(), left, top, right, bottom });
                }
            }
            _ if !line.is_empty() => s.other.push(line.to_owned()),
            _ => {}
        }
    }
    s
}

fn line() -> Gen<String> {
    let value = gens::one_of([
        words(),
        number(),
        gens::constant_from(["on", "off", "main", "own", "system", "paddle", "On", "on\t"]).map(str::to_owned),
        gens::vec(gens::one_of([number(), words()]), 2..=6).map(|parts| parts.join(" ")),
    ]);
    let known = gens::tuple((gens::constant_from(NAMES), value)).map(|(name, value)| format!("{name} {value}"));
    let odd = gens::constant_from(["", " ", "snap", "Snap on", " snap on", "future-setting 1 2", "# a comment", "sound  on"]).map(str::to_owned);
    let side = || gens::i32_range(-300..=9000);
    let monitor = gens::constant_from(["DP-1", "HDMI 1", "", "é"]);
    let region = gens::tuple((monitor, side(), side(), side(), side())).map(|(name, a, b, c, d)| format!("region {name} {a} {b} {c} {d}"));
    let shortcut = gens::tuple((gens::u32_range(0..=15), gens::u32_range(0..=u32::MAX))).map(|(mods, key)| format!("shortcut {mods} {key}"));
    gens::frequency([(12, known), (4, odd), (2, words()), (1, region), (1, shortcut)])
}

fn file() -> Gen<String> {
    let end = gens::frequency([(5, gens::constant("\n")), (2, gens::constant("\r\n")), (1, gens::constant("\r"))]);
    gens::tuple((gens::vec(gens::tuple((line(), end)), 0..=12), gens::bool_with_prob(0.1), gens::bool())).map(|(lines, mark, whole)| {
        let mut text = if mark { "\u{feff}".to_owned() } else { String::new() };
        for (line, end) in lines {
            text += &line;
            text += end;
        }
        if !whole {
            text.truncate(text.trim_end_matches(['\r', '\n']).len());
        }
        text
    })
}

/// The lines with a name of another version.
fn unknown(text: &str) -> Vec<&str> {
    let lines = text.strip_prefix('\u{feff}').unwrap_or(text).lines().map(|line| line.trim_end_matches('\r'));
    lines.filter(|line| !line.is_empty() && !NAMES.contains(&line.split(' ').next().unwrap())).collect()
}

#[tear_pbt::test]
fn any_file_loads() {
    property(file(), |cx, text| {
        let settings = parse(&text).unwrap();
        cx.collect(if settings.region.is_some() { "region" } else { "no region" });
        cx.collect(if settings.shortcut.is_some() { "shortcut" } else { "no shortcut" });
        if text.starts_with('\u{feff}') {
            cx.collect("mark");
        }
        prop_assert_eq!(settings, read(&text));
    })
    .cover("region", 2.)
    .cover("shortcut", 2.)
    .cover("mark", 2.)
    .check();
}

#[tear_pbt::test]
fn any_bytes_load() {
    property(gens::vec(gens::u8_range(0..=255), 0..=200), |_, bytes| {
        let text = String::from_utf8_lossy(&bytes);
        prop_assert_eq!(parse(&text).unwrap(), read(&text));
    })
    .check();
}

#[tear_pbt::test]
fn a_change_keeps_every_other_line() {
    property(file(), |cx, text| {
        let before = parse(&text).unwrap();
        let written = merge(&text, |s| s.sound = !s.sound).unwrap().unwrap();
        let after = parse(&written).unwrap();
        prop_assert_eq!(&after, &Settings { sound: !before.sound, ..before });
        let kept = unknown(&text);
        cx.collect(if kept.is_empty() { "all known" } else { "unknown lines" });
        prop_assert_eq!(unknown(&written), kept);
        // Nothing piles up when it is written again.
        prop_assert_eq!(format(&after).unwrap(), written);
    })
    .cover("unknown lines", 20.)
    .check();
}

/// A line this version can't read never does harm: a switch goes off (discarding still asks),
/// and anything else stays as it was. The original's tests ask for the same.
#[tear_pbt::test]
fn a_line_that_does_not_parse_is_harmless() {
    let strange = gens::constant_from(["", "On", "yes", "1", "on ", " on", "true", "x y", "1000", "-1", "é", "Main", "newer"]);
    let strange = gens::one_of([strange.map(str::to_owned), gens::string().max_len(6)]);
    let texts = ["hotkey", "folder", "editor", "copy-shortcut", "save-shortcut", "last-save", "after"];
    let name = gens::constant_from(NAMES).filter(move |name| !texts.contains(name));
    property((settings(), name, strange), |cx, (settings, name, strange)| {
        let line = format!("{name} {strange}");
        let line = line.trim_end_matches('\r');
        // What a value means is known from the other files; here it means nothing.
        let known = ["on", "off", "main", "own", "system", "paddle"];
        let means = known.contains(&line.split_once(' ').map_or("", |(_, value)| value)) || strange.trim().parse::<u32>().is_ok() || strange.contains(['\n', '\r']);
        assume!(!means);
        let text = format(&settings).unwrap();
        cx.collect(name);
        let same = match name {
            "quality" | "delay" | "shortcut" | "region" => String::new(),
            "confirm-discard" => format!("{name} on\n"),
            "exports" => format!("{name} 0\n"),
            _ => format!("{name} off\n"),
        };
        prop_assert_eq!(parse(&format!("{text}{line}\n")).unwrap(), parse(&format!("{text}{same}")).unwrap(), "{line:?}");
    })
    .check();
}

/// Every process finds the same settings, whatever folder it is started in.
#[cfg(unix)]
#[tear_pbt::test]
fn the_settings_folder_is_a_fixed_place() {
    let place = |set: &'static str| gens::option(gens::constant_from(["", set, set, "relative", "é 日"]).map(str::to_owned));
    let platform = gens::constant_from([Platform::Linux, Platform::Macos]);
    property((place("/sets"), place("/xdg"), place("/home/me"), platform), |cx, (settings_dir, xdg_config_home, home, platform)| {
        let places = Places { settings_dir: settings_dir.clone(), local_app_data: None, xdg_config_home, home, temp: "/tmp".into() };
        let folder = app_folder(platform, &places).unwrap();
        let given = settings_dir.as_deref().is_some_and(|dir| dir != "/sets" && !dir.is_empty());
        cx.collect(if given { "asked for" } else { "fixed" });
        // A test may ask for any folder.
        prop_assert!(given || folder.is_absolute(), "{folder:?} for {places:?}");
        prop_assert!(settings_dir.as_deref() == Some("/sets") || given || folder.ends_with("Enquadre"), "{folder:?}");
    })
    .cover("fixed", 30.)
    .check();
}

// ---- Saving

fn settings() -> Gen<Settings> {
    let quick = || gens::constant_from([Quick::Off, Quick::Main, Quick::Own]);
    let text = || gens::option(words());
    let sides = gens::tuple((gens::i32_range(i32::MIN..=i32::MAX), gens::i32_range(-9..=9999)));
    let region = gens::option(gens::tuple((words(), sides)));
    let texts = gens::tuple((text(), text(), text(), text(), text(), text(), text()));
    let shortcut = gens::option(gens::tuple((gens::u32_range(0..=u32::MAX), gens::u32_range(0..=255))));
    let engine = gens::constant_from([None, Some(OcrEngine::System), Some(OcrEngine::Paddle)]);
    let other = gens::vec(gens::one_of([words(), gens::constant("future 1".to_owned())]), 0..=2);
    let numbers = gens::tuple((gens::u8_range(0..=255), gens::u8_range(0..=255), gens::u32_range(0..=u32::MAX)));
    let switches = gens::vec(gens::bool(), 13);
    gens::tuple((gens::tuple((switches, other)), texts, region, shortcut, engine, numbers, quick(), quick())).map(
        |((on, other), (hotkey, folder, editor, copy, save, last, after), region, shortcut, ocr_engine, (quality, delay, exports), quick_copy, quick_save)| Settings {
            shortcut: shortcut.map(|(mods, key)| VirtualKey { mods, key }),
            hotkey,
            snap: on[0],
            guides: on[1],
            magnifier: on[2],
            cursor: on[3],
            icon_only: on[4],
            sound: on[5],
            notifications: on[6],
            dock_icon: on[7],
            ask_save: on[8],
            onboarded: on[9],
            star_answered: on[10],
            check_updates: on[11],
            confirm_discard: on[12],
            quality,
            folder,
            editor,
            quick_copy,
            copy_shortcut: copy,
            quick_save,
            save_shortcut: save,
            last_save: last,
            delay,
            after,
            region: region.map(|(name, (a, b))| Region { name, left: a, top: b, right: b, bottom: a }),
            exports,
            ocr_engine,
            other: other.into_iter().filter(|line| line.is_empty() || !unknown(line).is_empty()).collect(),
        },
    )
}

/// What the file can hold of a setting's text: one line that isn't empty.
fn held(text: &Option<String>) -> Option<String> {
    text.clone().filter(|text| !text.is_empty() && !text.contains('\n') && !text.ends_with('\r'))
}

#[tear_pbt::test]
fn what_was_saved_loads_again() {
    property(settings(), |cx, settings| {
        let breaks = settings.region.as_ref().is_some_and(|r| r.name.contains(['\n', '\r']));
        let written = file_text(&settings).unwrap();
        prop_assert_eq!(written.is_err(), breaks);
        cx.collect(if breaks { "refused" } else { "written" });
        let expected = Settings {
            hotkey: held(&settings.hotkey),
            folder: held(&settings.folder),
            editor: held(&settings.editor),
            copy_shortcut: held(&settings.copy_shortcut),
            save_shortcut: held(&settings.save_shortcut),
            last_save: held(&settings.last_save),
            after: held(&held(&settings.after).map(|after| after.trim().to_owned())),
            quality: settings.quality.clamp(1, 100),
            delay: settings.delay.min(10),
            region: settings.region.clone().filter(|_| !breaks),
            other: settings.other.iter().filter_map(|line| held(&Some(line.clone()))).collect(),
            ..settings.clone()
        };
        let text = format(&settings).unwrap();
        prop_assert!(written.is_err() || written.as_ref() == Ok(&text));
        prop_assert_eq!(parse(&text).unwrap(), expected.clone());
        prop_assert_eq!(format(&expected).unwrap(), format(&parse(&text).unwrap()).unwrap());
    })
    .cover("written", 50.)
    .cover("refused", 1.)
    .check();
}

#[tear_pbt::test]
fn the_steppers_stay_in_range() {
    let ups = gens::vec(gens::tuple((gens::bool(), gens::bool())), 0..=30);
    property((settings(), ups), |_, (mut s, ups)| {
        for (up, quality) in ups {
            let old = s.clone();
            if quality { s.step_quality(up) } else { s.step_delay(up) }.unwrap();
            if quality {
                prop_assert!((1..=100).contains(&s.quality), "{}", s.quality);
                prop_assert!(if up { s.quality >= old.quality.min(100) } else { s.quality <= old.quality.max(10) });
                prop_assert_eq!(&Settings { quality: old.quality, ..s.clone() }, &old);
            } else {
                prop_assert!(s.delay <= 10, "{}", s.delay);
                prop_assert_eq!(&Settings { delay: old.delay, ..s.clone() }, &old);
            }
        }
        let old = s.clone();
        s.count_export().unwrap();
        prop_assert_eq!(s, Settings { exports: old.exports.saturating_add(1), ..old });
    })
    .check();
}

// ---- Paths

fn path() -> Gen<String> {
    let part = gens::constant_from(["/", "/", "//", "a", "b.png", ".", "..", "~", "~", "é 日", " ", ".hidden", "...", "a\nb", "\\", "C:"]);
    let parts = gens::vec(part, 0..=7).map(|parts| parts.concat()).label("parts");
    let below_home = parts.clone().map(|path| format!("~/{path}"));
    let short = gens::constant_from(["/.", "/..", "./", "a/.", "/./.", "~/.", "//."]).map(str::to_owned);
    gens::frequency([(5, parts), (1, below_home), (1, short), (1, gens::string().max_len(12))])
}

/// The standard library splits by the rules of the system it runs on, so Linux paths need Linux or macOS.
#[cfg(unix)]
#[tear_pbt::test]
fn paths_split_as_the_system_splits_them() {
    let home = gens::constant_from(["/home/me", "/", "", "/home/me/"]);
    property((path(), home, gens::bool()), |cx, (text, home, asks)| {
        let (path, home) = (Path::new(&text), Path::new(home));
        let name = path.file_name().map_or("Capture".into(), |name| name.to_string_lossy());
        prop_assert_eq!(file_name(Platform::Linux, path).unwrap(), name);

        let expanded = path.strip_prefix("~").map_or_else(|_| path.to_owned(), |rest| home.join(rest));
        cx.collect(if expanded == path { "as it is" } else { "expanded" });
        // An empty path is the current folder, as `.` is.
        let here = |path: &Path| Path::new(".").join(path);
        prop_assert_eq!(here(&expand_tilde(Platform::Linux, &text, home).unwrap()), here(&expanded));
        let mut s = Settings { folder: Some(text.clone()), ask_save: asks, ..Settings::default() };
        // A relative folder is below the home folder, for every process the same one.
        let folder = if text.is_empty() { home.join("Pictures") } else { home.join(&expanded) };
        prop_assert_eq!(here(&s.save_folder(Platform::Linux, home).unwrap()), here(&folder));

        s.record_saved(Platform::Linux, path).unwrap();
        prop_assert_eq!(s.last_save.as_deref(), Some(text.as_str()));
        let fits = |folder: &Path| !folder.to_str().unwrap().contains('\n') && !folder.to_str().unwrap().ends_with('\r');
        let folder = if asks && path.parent().is_none_or(fits) { path.parent() } else { Some(path) };
        prop_assert_eq!(s.folder.as_deref().map(Path::new), folder);
    })
    .cover("expanded", 5.)
    .check();
}

#[tear_pbt::test]
fn no_path_breaks_the_other_platforms() {
    let platform = gens::constant_from([Platform::Windows, Platform::Macos]);
    property((path(), path(), platform), |_, (text, home, platform)| {
        let windows = text.replace('/', "\\");
        for text in [&text, &windows] {
            let mut s = Settings { folder: Some(text.clone()), ..Settings::default() };
            s.save_folder(platform, Path::new(&home)).unwrap();
            s.folder_label(platform).unwrap();
            s.record_saved(platform, Path::new(text)).unwrap();
            prop_assert!(!file_name(platform, Path::new(text)).unwrap().is_empty());
        }
    })
    .check();
}

#[tear_pbt::test]
fn a_bad_delay_variable_leaves_the_setting() {
    property((gens::option(number()), gens::u8_range(0..=255)), |_, (asked, saved)| {
        let expected = asked.as_deref().and_then(|text| text.parse().ok()).unwrap_or(saved);
        prop_assert_eq!(capture_delay(asked.as_deref(), saved).unwrap(), expected);
    })
    .check();
}

/// Every process saves to the same folder, whatever folder it is started in.
#[tear_pbt::test]
fn the_save_folder_is_a_fixed_place() {
    let folder = gens::one_of([
        path(),
        gens::constant_from(["pics", "./pics", "../pics", "~", "~/", "~/pics", "~me/pics", "~pics", "/", "/tmp/a b", ".", "é/日", "", " "]).map(str::to_owned),
    ]);
    property((gens::option(folder), gens::constant_from(["/home/me", "/", "/home/é 日"])), |cx, (folder, home)| {
        let settings = Settings { folder: folder.clone(), ..Settings::default() };
        for platform in [Platform::Linux, Platform::Macos] {
            let saved = settings.save_folder(platform, Path::new(home)).unwrap();
            // As text: to Windows, `//a` is another computer.
            prop_assert!(saved.to_str().unwrap().starts_with('/'), "{folder:?} is {saved:?}");
            let configured = settings.configured_folder(platform, Path::new(home)).unwrap();
            prop_assert!(configured.is_none_or(|folder| folder == saved));
        }
        cx.collect(if folder.is_some_and(|folder| !folder.starts_with('/')) { "relative" } else { "other" });
    })
    .cover("relative", 10.)
    .check();
}

/// Where the settings window says saves go is where they go.
#[tear_pbt::test]
fn the_window_names_the_folder_saves_go_to() {
    let folder = gens::constant_from(["pics", "~/pics", "/tmp/a b", "C:\\pics", "é/日", "~"]).map(str::to_owned);
    let platform = gens::constant_from([Platform::Linux, Platform::Macos, Platform::Windows]);
    property((gens::option(folder), gens::bool(), platform), |cx, (folder, ask_save, platform)| {
        let settings = Settings { folder, ask_save, ..Settings::default() };
        let label = settings.folder_label(platform).unwrap();
        let home = Path::new(if platform == Platform::Windows { r"C:\Users\me" } else { "/home/me" });
        // The dialog of Windows has a folder of its own.
        let own = platform == Platform::Windows && ask_save && settings.folder.is_none();
        prop_assert_eq!(label == "Windows default", own);
        if !own {
            cx.collect("named");
            let named = Settings { folder: Some(label), ..settings.clone() };
            prop_assert_eq!(named.save_folder(platform, home).unwrap(), settings.save_folder(platform, home).unwrap());
        }
    })
    .check();
}

/// A save made with a dialog is the last one, and the next one starts in its folder; a fixed folder
/// stays. Both are still there after the file was written and read.
#[cfg(unix)]
#[tear_pbt::test]
fn a_save_is_remembered() {
    let place = gens::one_of([path().map(|path| format!("/{path}")), gens::constant_from(["/a.png", "/a/~/b.png", "/a /b.png", "/a/b\\c.png", "/é日/x.png", "/a\nb/c.png", "/a\r/b.png", "/a\rb/c.png"]).map(str::to_owned)]);
    property((place, gens::bool(), gens::option(gens::constant_from(["~/pics", "/srv"]).map(str::to_owned))), |cx, (path, ask_save, folder)| {
        let mut settings = Settings { ask_save, folder, ..Settings::default() };
        let home = Path::new("/home/me");
        let before = settings.save_folder(Platform::Linux, home).unwrap();
        settings.record_saved(Platform::Linux, Path::new(&path)).unwrap();
        prop_assert_eq!(settings.last_save.as_deref(), Some(path.as_str()));
        let text = file_text(&settings).unwrap().unwrap();
        let read = parse(&text).unwrap();
        let folder = read.save_folder(Platform::Linux, home).unwrap();
        if !ask_save {
            return prop_assert_eq!(folder, before);
        }
        let Some(parent) = Path::new(&path).parent() else { return cx.collect("no folder") };
        // The settings are a file of lines. A folder that doesn't fit one leaves the one before.
        let name = parent.to_str().unwrap();
        if name.contains('\n') || name.ends_with('\r') {
            cx.collect("line break");
            return prop_assert_eq!(folder, before);
        }
        cx.collect("kept");
        prop_assert_eq!(folder, parent, "{text}");
    })
    .cover("kept", 10.)
    .cover("line break", 2.)
    .check();
}

/// Each trigger does what its name says, whatever the settings.
#[tear_pbt::test]
fn a_quick_shortcut_always_does_its_own_action() {
    property((settings(), gens::bool(), gens::bool()), |_, (settings, onboarded, taken)| {
        let actions = |trigger| settings.quick_actions(trigger).unwrap();
        prop_assert_eq!(actions(Trigger::Copy), QuickActions { copy: true, save: false });
        prop_assert_eq!(actions(Trigger::Save), QuickActions { copy: false, save: true });
        prop_assert_eq!(actions(Trigger::Main), QuickActions { copy: settings.quick_copy == Quick::Main, save: settings.quick_save == Quick::Main });
        prop_assert!(settings.confirms(Platform::Macos).unwrap());
        for platform in [Platform::Windows, Platform::Linux] {
            prop_assert_eq!(settings.confirms(platform).unwrap(), settings.notifications);
        }
        // The first start shows the window that sets the shortcut; a lost shortcut the one that changes it.
        let want = if !onboarded { Startup::Welcome } else if taken { Startup::Settings } else { Startup::Nothing };
        prop_assert_eq!(startup(onboarded, taken).unwrap(), want);
    })
    .check();
}

/// A failed save names the folder and the reason, and every try at a folder for a command is a new one.
#[tear_pbt::test]
fn small_texts_hold_what_they_were_given() {
    property((path(), gens::string().max_len(20), gens::u64_range(0..=u64::MAX), gens::u64_range(0..=u64::MAX), gens::u32_range(0..=u32::MAX)), |_, (folder, error, a, b, pid)| {
        for platform in [Platform::Windows, Platform::Macos, Platform::Linux] {
            let text = save_failed(platform, Path::new(&folder), &error).unwrap();
            prop_assert!(text.contains(&folder) && text.contains(&error), "{text:?}");
            prop_assert!(!text_editor(platform).unwrap().iter().any(String::is_empty));
            let keys = default_hotkey(platform).unwrap();
            prop_assert!(native_key(platform, &keys).unwrap().is_some());
        }
        let (one, other) = (scratch_folder(pid, a).unwrap(), scratch_folder(pid, b).unwrap());
        prop_assert_eq!(one == other, a == b);
        prop_assert!(!one.contains(['/', '\\', ' ']));
    })
    .check();
}
