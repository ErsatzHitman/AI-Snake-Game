//! Linux: X11 and Wayland.

use super::{Error, Result, Shot, common};
use crate::{log, site};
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
    if let Ok(id) = std::env::var("FLATPAK_ID") {
        return Some(format!("flatpak run {id}"));
    }
    let path = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| super::executable().ok())?;
    Some(format!("\"{}\"", path.to_str()?))
}

/// Only for an entry that starts this copy: moving the app turns it off.
pub fn starts_at_login() -> bool {
    let (Some(file), Some(exec)) = (autostart_file(), autostart_exec()) else { return false };
    fs::read_to_string(file).is_ok_and(|text| text.lines().any(|line| line.strip_prefix("Exec=") == Some(&exec)))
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
    let text = |name| std::env::var(name).ok();
    let executable = super::executable().ok().and_then(|path| path.into_os_string().into_string().ok());
    let installation = Installation { flatpak: text("FLATPAK_ID"), appimage: text("APPIMAGE"), executable };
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
}
