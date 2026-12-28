//! What Rune and the C library do the same way on more than one system.

use super::{Error, Result};
use crate::{output::Clip, site, sound};
use enquadre_core::{media, render::Image};
use rune::{AudioOutput, AudioOutputSpec, AudioOutputState, ClipboardImage, ClipboardOffer, SampleFormat};
use std::{
    sync::{Condvar, Mutex},
    time::Duration,
};

/// Whether this process's last copy is still on the clipboard.
static HELD: Mutex<Option<u64>> = Mutex::new(None);
static LOST: Condvar = Condvar::new();

pub fn copy(clip: &Clip) -> Result<()> {
    let offer = match clip {
        Clip::Text(text) => ClipboardOffer::new().text(text.as_str()),
        Clip::Image(image) => {
            let image = ClipboardImage::from_rgba(image.width, image.height, &image.pixels);
            ClipboardOffer::new().image(&image.ok_or_else(|| "The image is too large.".to_owned())?)
        }
    };
    put(offer)
}

/// Copies an image that already is a PNG file, as it is.
pub fn copy_png(file: Vec<u8>) -> Result<()> {
    put(ClipboardOffer::new().mime("image/png", file))
}

fn put(offer: ClipboardOffer) -> Result<()> {
    static NEXT: Mutex<u64> = Mutex::new(0);
    let mut next = NEXT.lock().unwrap();
    *next += 1;
    let id = *next;
    *HELD.lock().unwrap() = Some(id);
    let offer = offer.on_lost(move || {
        HELD.lock().unwrap().take_if(|held| *held == id);
        LOST.notify_all();
    });
    rune::clipboard::clipboard_write_formats(offer).map_err(|error| Error::Failed(error.to_string()))
}

#[cfg(target_os = "linux")]
pub fn wait_until_replaced() {
    drop(LOST.wait_while(HELD.lock().unwrap(), |held| held.is_some()).unwrap());
}

pub fn paste_image() -> Result<Option<Image>> {
    for kind in ["image/png", "image/bmp", "image/jpeg", "image/webp"] {
        let Some(file) = rune::clipboard::clipboard_read_format(kind) else { continue };
        let image = enquadre_core::render::decode(&file).map_err(|trap| Error::Failed(trap.to_string()))?;
        if image.is_some() {
            return Ok(image);
        }
    }
    Ok(None)
}

/// Under the name of the original's entry.
#[cfg(not(target_os = "linux"))]
fn login() -> rune::login_item::LoginItemOptions {
    rune::login_item::LoginItemOptions::new().app_id(site::NAME).display_name(site::NAME)
}

#[cfg(target_os = "macos")]
pub fn starts_at_login() -> bool {
    rune::login_item::status_with(&login()) == rune::login_item::LoginItemStatus::Enabled
}

#[cfg(not(target_os = "linux"))]
pub fn set_start_at_login(on: bool) -> Result<()> {
    use rune::login_item::{LoginItemStatus::RequiresApproval, open_settings, set_enabled_with};
    let status = set_enabled_with(on, &login()).map_err(|error| Error::Failed(error.to_string()))?;
    if on && status == RequiresApproval {
        // The user has turned it off in the system's settings, which macOS can show.
        let _ = open_settings();
    }
    Ok(())
}

pub fn play(wav: &[u8]) -> Result<Option<Duration>> {
    // An output that is dropped falls silent, so each stays until its sound has ended.
    static PLAYING: Mutex<Vec<AudioOutput>> = Mutex::new(Vec::new());
    let failed = |error: &dyn std::fmt::Display| Error::Failed(error.to_string());
    let samples: Vec<i16> = wav.get(media::WAV_HEADER..).unwrap_or_default().as_chunks().0.iter().copied().map(i16::from_le_bytes).collect();
    let length = sound::duration(wav);
    let spec = AudioOutputSpec::new(SampleFormat::I16, media::SAMPLE_RATE, 2)
        .buffer_duration(length + Duration::from_millis(100))
        .app_name(site::NAME);
    let output = AudioOutput::open(spec).map_err(|error| failed(&error))?;
    output.push_i16(&samples).map_err(|error| failed(&error))?;
    output.play();
    output.finish();
    let mut playing = PLAYING.lock().unwrap();
    playing.retain(|output| !matches!(output.state(), AudioOutputState::Ended | AudioOutputState::DeviceLost(_)));
    playing.push(output);
    Ok(Some(length))
}

#[cfg(unix)]
pub fn wait_for_pid(pid: u32, limit: Duration) {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return };
    let start = std::time::Instant::now();
    // SAFETY: signal 0 only asks whether the process is there and may be signalled.
    while start.elapsed() < limit && unsafe { libc::kill(pid, 0) } == 0 {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
pub fn local_time() -> Option<enquadre_core::config::LocalTime> {
    // SAFETY: `localtime_r` fills `parts`, which any bytes are valid for, and answers null if it can't.
    let parts = unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut parts: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&now, &mut parts).is_null() {
            return None;
        }
        parts
    };
    let part = |value: libc::c_int| value.try_into().ok();
    Some(enquadre_core::config::LocalTime {
        year: (parts.tm_year + 1900).try_into().ok()?,
        month: part(parts.tm_mon + 1)?,
        day: part(parts.tm_mday)?,
        hour: part(parts.tm_hour)?,
        minute: part(parts.tm_min)?,
        second: part(parts.tm_sec)?,
    })
}

/// Hands `target` to a program that opens it, without waiting for that.
#[cfg(unix)]
pub fn launch(program: &str, args: &[&str], target: &std::ffi::OsStr) -> Result<()> {
    let mut child = std::process::Command::new(program).args(args).arg(target).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
