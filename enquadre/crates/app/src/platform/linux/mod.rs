//! Linux: X11 and Wayland.

use super::{Error, Result, Shot, common};
use crate::{log, site, updater};
use enquadre_core::{
    capture::Rect,
    config::{self, Installation, OcrProblem, Trigger},
    render::{Format, Image, encode},
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

pub use common::{copy, local_time, paste_image, play, wait_for_pid, wait_until_replaced};

mod wayland;
mod x11;

pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    if is_wayland() { wayland::shoot(cursor) } else { x11::shoot(cursor) }
}

/// Wayland tells nobody about windows, so there a click selects the output.
pub fn snap_targets(shot: &Shot) -> Result<Vec<Rect>> {
    if is_wayland() { Ok(shot.monitors.iter().map(|monitor| monitor.area).collect()) } else { x11::snap_targets(shot) }
}

pub fn cursor() -> Option<(i32, i32)> {
    if is_wayland() { None } else { x11::cursor() }
}

pub fn cover(window: &rune::WindowHandle, name: &str, area: Rect) {
    if is_wayland() { wayland::cover(window, name) } else { x11::cover(window, area) }
}

pub fn input_time() -> u32 {
    if is_wayland() { 0 } else { x11::server_time().unwrap_or(0) }
}

/// `tesseract`, installed separately: Linux has no engine of its own.
pub fn recognize(image: &Image) -> Result<Vec<String>> {
    read_with(OsStr::new("tesseract"), image)
}

fn read_with(program: &OsStr, image: &Image) -> Result<Vec<String>> {
    let problem = |problem| Error::Failed(log::answer(config::ocr_message(problem)).unwrap_or_default());
    let png = log::answer(encode(image.width, image.height, &image.pixels, Format::Png, 100)).flatten().ok_or(problem(OcrProblem::Unreadable))?;
    let mut child = Command::new(program)
        .args(config::TESSERACT_ARGS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| problem(OcrProblem::NoTesseract))?;
    // It reads all of the image before it prints. A refusal shows in its exit code.
    let sent = child.stdin.take().map(|mut stdin| stdin.write_all(&png));
    let out = child.wait_with_output()?;
    if !out.status.success() || !matches!(sent, Some(Ok(()))) {
        return Err(problem(OcrProblem::Unreadable));
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect())
}

pub fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("XDG_SESSION_TYPE").is_some_and(|kind| kind == "wayland")
}

/// Straight to the notification service: Rune's own posts return before they are sent, too late for a
/// process about to exit. `notify-send` also knows the way out of a sandbox.
pub fn notify(message: &str) -> Result<()> {
    use ashpd::zbus::{Connection, Variant};
    let hints = HashMap::from([("desktop-entry", Variant::from(site::APP_ID))]);
    let sent = pollster::block_on(async {
        let name = "org.freedesktop.Notifications";
        let body = (site::NAME, 0u32, site::APP_ID, site::NAME, message, &[] as &[&str], hints, 3000i32);
        let bus = Connection::session().await?;
        bus.call_method(Some(name), "/org/freedesktop/Notifications", Some(name), "Notify", &body).await
    });
    let Err(error) = sent else { return Ok(()) };
    let status = Command::new("notify-send").args(["--app-name=Enquadre", "--expire-time=3000", "Enquadre", message]).status();
    if status.is_ok_and(|status| status.success()) { Ok(()) } else { Err(Error::Failed(error.to_string())) }
}

fn autostart_file() -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    Some(config.or_else(|| Some(std::env::home_dir()?.join(".config")))?.join("autostart/enquadre.desktop"))
}

/// The entry's `Exec`. The path of a Flatpak only exists in its sandbox, and an AppImage's program sits
/// in a mount that is gone after it ends; Rune's login item knows neither.
fn autostart_exec() -> Option<String> {
    if let Some(id) = updater::flatpak() {
        return Some(format!("flatpak run {id}"));
    }
    let path = updater::appimage().map(PathBuf::from).or_else(|| super::executable().ok())?;
    Some(exec_line(path.to_str()?))
}

/// `path` as the one word of an `Exec` line. The Desktop Entry Specification wants quotes around it with
/// a backslash before what a shell would read, `%` doubled, and then every backslash and line break escaped
/// for the file.
fn exec_line(path: &str) -> String {
    let mut line = String::from("\"");
    for c in path.chars() {
        match c {
            '\\' => line.push_str(r"\\\\"),
            '"' | '`' | '$' => line.extend([r"\\", c.encode_utf8(&mut [0; 4])]),
            '%' => line.push_str("%%"),
            '\n' => line.push_str(r"\n"),
            '\t' => line.push_str(r"\t"),
            '\r' => line.push_str(r"\r"),
            c => line.push(c),
        }
    }
    line + "\""
}

/// Only for an entry that starts this copy: moving the app turns it off. So does the desktop's own list.
pub fn starts_at_login() -> bool {
    let (Some(file), Some(exec)) = (autostart_file(), autostart_exec()) else { return false };
    fs::read_to_string(file).is_ok_and(|entry| starts(&entry, &exec))
}

fn starts(entry: &str, exec: &str) -> bool {
    let lines = || entry.lines().map(str::trim).skip_while(|line| *line != "[Desktop Entry]").skip(1).take_while(|line| !line.starts_with('['));
    let value = |name: &str| lines().filter_map(|line| line.split_once('=')).filter(|(key, _)| key.trim_end() == name).last().map(|(_, value)| value.trim_start());
    let is_own = value("Exec").and_then(|line| line.strip_prefix(exec)).is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
    is_own && value("Hidden") != Some("true") && value("X-GNOME-Autostart-enabled") != Some("false")
}

pub fn set_start_at_login(on: bool) -> Result<()> {
    let file = autostart_file().ok_or(Error::Unsupported)?;
    if !on {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    let exec = autostart_exec().ok_or(Error::Unsupported)?;
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let entry = format!("[Desktop Entry]\nType=Application\nName=Enquadre\nExec={exec}\nX-GNOME-Autostart-enabled=true\n");
    Ok(fs::write(file, entry)?)
}

/// The FileManager1 interface that Nautilus, Dolphin, Nemo and others offer, else the folder alone.
pub fn reveal(path: &Path) -> Result<()> {
    const NOT_IN_PATHS: &percent_encoding::AsciiSet =
        &percent_encoding::NON_ALPHANUMERIC.remove(b'/').remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    let bytes = path.as_os_str().as_encoded_bytes();
    let uri = percent_encoding::percent_encode(bytes, NOT_IN_PATHS);
    let shown = Command::new("dbus-send")
        .args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "/org/freedesktop/FileManager1"])
        .args(["org.freedesktop.FileManager1.ShowItems", &format!("array:string:file://{uri}"), "string:"])
        .output()
        .is_ok_and(|out| out.status.success());
    match path.parent() {
        Some(folder) if !shown => open(folder.as_os_str()),
        _ => Ok(()),
    }
}

pub fn open(target: &OsStr) -> Result<()> {
    common::launch("xdg-open", &[], target)
}

pub fn desktop_command(trigger: Trigger) -> Option<String> {
    let executable = super::executable().ok().and_then(|path| path.into_os_string().into_string().ok());
    let installation = Installation { flatpak: updater::flatpak(), appimage: updater::appimage(), executable };
    log::answer(config::desktop_command(&installation, trigger)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// `tesseract` replaced by a script.
    fn read(script: &str) -> Result<Vec<String>> {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("tesseract");
        if !script.is_empty() {
            fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        }
        read_with(program.as_os_str(), &Image { width: 40, height: 30, pixels: [200, 10, 30, 255].repeat(40 * 30) })
    }

    #[test]
    fn tesseract_gets_a_png_and_gives_lines() {
        assert_eq!(read("head -c 4 | tail -c 3; echo; cat >/dev/null; echo two words").unwrap(), ["PNG", "two words"]);
        let why = |result: Result<Vec<String>>| result.unwrap_err().to_string();
        assert_eq!(why(read("cat >/dev/null; exit 1")), config::ocr_message(OcrProblem::Unreadable).unwrap());
        assert_eq!(why(read("")), config::ocr_message(OcrProblem::NoTesseract).unwrap());
    }

    /// What a desktop starts for an `Exec` line, as the Desktop Entry Specification reads it: escapes of
    /// the file format first, then quotes, then field codes.
    fn started_by(exec: &str) -> Option<Vec<String>> {
        let mut text = String::new();
        let mut chars = exec.chars();
        while let Some(c) = chars.next() {
            text.push(if c != '\\' { c } else {
                match chars.next()? { 's' => ' ', 'n' => '\n', 't' => '\t', 'r' => '\r', '\\' => '\\', _ => return None }
            });
        }
        let (mut words, mut word, mut is_quoted) = (Vec::new(), None::<String>, false);
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => {
                    is_quoted = !is_quoted;
                    word.get_or_insert_default();
                }
                ' ' if !is_quoted => words.extend(word.take()),
                // Neither may stand in quotes as it is.
                '$' | '`' => return None,
                '\\' if is_quoted => word.get_or_insert_default().push(chars.next().filter(|c| "\"`$\\".contains(*c))?),
                '%' => match chars.next()? { '%' => word.get_or_insert_default().push('%'), _ => return None },
                c => word.get_or_insert_default().push(c),
            }
        }
        words.extend(word);
        (!is_quoted).then_some(words)
    }

    /// "Start at login" starts this very copy, whatever its folder is called.
    #[tear_pbt::test]
    fn the_login_entry_starts_this_copy() {
        use tear_pbt::prelude::*;
        let odd = gens::constant_from(["a", " ", "\"", "'", "`", "$HOME", "\\", "\\n", "%", "%f", "%%", "100%", "(1)", "~", "=", ";", "#", "\n", "\t", "\r", "é漢👩‍👩‍👧"]);
        property(gens::vec(odd, 1..=5), |_cx, bits| {
            let path = format!("/opt/{}/Enquadre", bits.concat());
            let line = exec_line(&path);
            prop_assert_eq!(line.lines().count(), 1);
            prop_assert_eq!(started_by(&line), Some(vec![path]), "{line}");
        })
        .check();
    }

    /// The menu's check mark says whether the desktop will start this copy, also after the desktop's own
    /// settings or a hand changed the entry.
    #[tear_pbt::test]
    fn the_login_switch_tells_the_truth() {
        use tear_pbt::prelude::*;
        let exec = "\"/opt/my apps/Enquadre\"";
        let line = |lines: &'static [&'static str]| gens::constant_from(lines.to_vec());
        let entry = gens::tuple((
            line(&["Exec=OWN", "Exec=OWN", "Exec = OWN", "Exec=OWN --debug", "Exec=\"/opt/Other\"", "TryExec=OWN", "#Exec=OWN", ""]),
            line(&["", "", "Hidden=false", "Hidden=true", "Hidden = true"]),
            line(&["", "X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled=false"]),
            line(&["", "[Desktop Action Other]\nExec=OWN\nHidden=true", "[Desktop Action Other]\nExec=/bin/other"]),
        ));
        property(gens::tuple((entry, bool::arbitrary())), |cx, ((run, hidden, gnome, more), is_last)| {
            let mut lines = [run, hidden, gnome];
            if is_last {
                lines.reverse();
            }
            let text = format!("# mine\n[Desktop Entry]\nType=Application\n{}\n\n{more}\n", lines.join("\n")).replace("OWN", exec);
            let is_on = ["Exec=OWN", "Exec = OWN", "Exec=OWN --debug"].contains(&run) && !hidden.ends_with("true") && !gnome.ends_with("false");
            cx.collect(if is_on { "on" } else { "off" });
            prop_assert_eq!(starts(&text, exec), is_on, "{text}");
        })
        .cover("on", 10.)
        .cover("off", 10.)
        .check();
    }

    /// Not a test by itself: `another_apps_variables_start_nothing` runs it in an environment of its own.
    #[test]
    fn a_copy() {
        if std::env::var_os("TEST_COPY").is_some() {
            println!("\nlogin {}\nshortcut {}", autostart_exec().unwrap(), desktop_command(Trigger::Main).unwrap());
        }
    }

    /// "Start at login" and the desktop's shortcut start this copy, not the AppImage or Flatpak of a terminal or
    /// an editor that this copy was started from.
    #[tear_pbt::test]
    fn another_apps_variables_start_nothing() {
        use tear_pbt::prelude::*;
        let exe = std::env::current_exe().unwrap().canonicalize().unwrap();
        let own = exe.parent().unwrap().to_owned();
        property(gens::tuple((gens::constant_from(["none", "other", "own"]), bool::arbitrary())), |cx, (from, is_linked)| {
            cx.collect(from);
            let folder = tempfile::tempdir().unwrap();
            let link = folder.path().join("mount");
            std::os::unix::fs::symlink(&own, &link).unwrap();
            let mut command = Command::new(&exe);
            command.args(["platform::os::tests::a_copy", "--exact", "--nocapture"]).env("TEST_COPY", "");
            let image = "/home/me/My App.AppImage";
            match from {
                "own" => command.env("APPIMAGE", image).env("APPDIR", if is_linked { &link } else { &own }),
                "other" => command.env("APPIMAGE", image).env("APPDIR", folder.path()).env("SNAP", folder.path()).env("FLATPAK_ID", "com.example.Terminal"),
                _ => command.env_remove("APPIMAGE").env_remove("APPDIR"),
            };
            let out = command.output().unwrap();
            let out = String::from_utf8(out.stdout).unwrap();
            let line = |name: &str| out.lines().find_map(|line| line.strip_prefix(name)).unwrap().to_owned();
            let want = if from == "own" { image } else { exe.to_str().unwrap() };
            prop_assert_eq!(started_by(&line("login ")), Some(vec![want.to_owned()]));
            let shell = Command::new("sh").args(["-c", &format!("printf '%s\\n' {}", line("shortcut "))]).output().unwrap();
            prop_assert_eq!(String::from_utf8(shell.stdout).unwrap(), format!("{want}\n--capture\n"));
        })
        .runs(12)
        .check();
    }

    /// What TEAR found: an entry that the desktop's settings had turned off counted as on.
    #[test]
    fn a_login_entry_can_be_turned_off_elsewhere() {
        let entry = |more: &str| format!("[Desktop Entry]\nExec=\"/a\"\n{more}\n");
        assert!(starts(&entry("X-GNOME-Autostart-enabled=true"), "\"/a\""));
        assert!(!starts(&entry("X-GNOME-Autostart-enabled=false"), "\"/a\""));
        assert!(!starts(&entry("Hidden=true"), "\"/a\""));
    }

    #[test]
    fn a_login_entry_escapes_its_path() {
        assert_eq!(exec_line("/opt/my apps/Enquadre"), r#""/opt/my apps/Enquadre""#);
        assert_eq!(exec_line("/a\"b$c`d\\e%f\ng"), r#""/a\\"b\\$c\\`d\\\\e%%f\ng""#);
    }
}
