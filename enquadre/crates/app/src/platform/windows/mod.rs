//! Windows.

mod hdr;
mod ocr;
mod screen;

use super::{Error, Result, common};
use crate::{site, store};
use enquadre_core::{
    config::{LocalTime, Trigger},
    render::{self, Image},
};
use std::{ffi::OsStr, fs, os::windows::ffi::OsStrExt, path::Path, ptr, sync::Once, time::Duration};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, SYSTEMTIME},
        System::{
            DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Memory::{GlobalLock, GlobalSize, GlobalUnlock},
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::GetLocalTime,
            Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
        UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
    },
    w,
};

pub use common::{copy, play};
pub use ocr::recognize;
pub use screen::{cursor, shoot, snap_targets};

/// Rune reads image files off the clipboard; most apps, and Print Screen, leave a bare bitmap.
pub fn paste_image() -> Result<Option<Image>> {
    if let Some(image) = common::paste_image()? {
        return Ok(Some(image));
    }
    let Some(dib) = clipboard_bitmap() else { return Ok(None) };
    render::decode_dib(&dib).map_err(|trap| Error::Failed(trap.to_string()))
}

/// CF_DIB, which Windows makes from any other bitmap format too.
fn clipboard_bitmap() -> Option<Vec<u8>> {
    const CF_DIB: u32 = 8;
    // Another app may hold the clipboard for a moment.
    // SAFETY: opened for this thread, and closed below.
    let opened = (0..10).any(|_| {
        let opened = unsafe { OpenClipboard(ptr::null_mut()) } != 0;
        if !opened {
            std::thread::sleep(Duration::from_millis(10));
        }
        opened
    });
    if !opened {
        return None;
    }
    // SAFETY: the clipboard keeps the block, which has `GlobalSize` bytes, until it is closed.
    unsafe {
        let handle = GetClipboardData(CF_DIB);
        let mut bytes = None;
        if !handle.is_null() {
            let data = GlobalLock(handle).cast::<u8>();
            if !data.is_null() {
                bytes = Some(std::slice::from_raw_parts(data, GlobalSize(handle)).to_vec());
                GlobalUnlock(handle);
            }
        }
        CloseClipboard();
        bytes
    }
}

/// A toast, gone from the notification center soon after.
pub fn notify(message: &str) -> Result<()> {
    static REGISTERED: Once = Once::new();
    REGISTERED.call_once(|| {
        let mut identity = rune_notify::Identity::new(site::APP_ID, site::NAME);
        // Windows wants the icon as a file.
        let icon = store::file("icon.png");
        let there = icon.exists() || {
            let _ = fs::create_dir_all(store::folder());
            fs::write(&icon, include_bytes!("../../../../../assets/logo/enquadre-256.png")).is_ok()
        };
        if there {
            identity = identity.icon(icon);
        }
        if let Err(error) = rune_notify::register(&identity) {
            eprintln!("Could not register for notifications: {error}");
        }
    });
    let note = rune_notify::Notification::new("done", site::NAME).body(message).expires_after(Duration::from_secs(10));
    if rune_notify::post(&note) { Ok(()) } else { Err("Windows did not take it.".to_owned().into()) }
}

/// Only when the entry starts this copy: moving the app turns it off.
pub fn starts_at_login() -> bool {
    let Ok(exe) = super::executable() else { return false };
    let expected = ["\"".as_ref(), exe.as_os_str(), "\"".as_ref()].map(|part: &OsStr| part.encode_wide().collect::<Vec<_>>()).concat();
    let mut value = vec![0u16; 2048];
    let mut size = (value.len() * 2) as u32;
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    // SAFETY: `size` is the buffer's size in bytes, and comes back as the value's.
    let result = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, key, w!("Enquadre"), RRF_RT_REG_SZ, ptr::null_mut(), value.as_mut_ptr().cast(), &mut size)
    };
    // The value comes with its closing zero.
    result == 0 && value[..size as usize / 2].strip_suffix(&[0]) == Some(&expected[..])
}

/// Off leaves an entry of another copy alone.
pub fn set_start_at_login(on: bool) -> Result<()> {
    if starts_at_login() == on { Ok(()) } else { common::set_start_at_login(on) }
}

pub fn is_wayland() -> bool {
    false
}

/// The system keeps copies itself.
pub fn wait_until_replaced() {}

pub fn reveal(path: &Path) -> Result<()> {
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(path);
    select.push("\"");
    execute(OsStr::new("explorer.exe"), Some(&select))
}

pub fn open(target: &OsStr) -> Result<()> {
    execute(target, None)
}

fn execute(file: &OsStr, arguments: Option<&OsStr>) -> Result<()> {
    let wide = |text: &OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let (file, arguments) = (wide(file), arguments.map(wide));
    let arguments = arguments.as_ref().map_or(ptr::null(), |text| text.as_ptr());
    // SAFETY: the strings end in zero and live until the call returns.
    let result = unsafe { ShellExecuteW(ptr::null_mut(), ptr::null(), file.as_ptr(), arguments, ptr::null(), SW_SHOWNORMAL) };
    if result as isize > 32 { Ok(()) } else { Err(std::io::Error::last_os_error().into()) }
}

/// uxtheme has no names for these two functions, but they are how Windows 10 1903 and later draw dark
/// menus. Older systems lack them, and their menus stay light. Rune only calls them for open windows.
pub fn dark_menus() {
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const FORCE_DARK: i32 = 2;
    // SAFETY: the two have had these numbers and signatures since they came, and uxtheme stays loaded.
    unsafe {
        let uxtheme = LoadLibraryW(w!("uxtheme.dll"));
        if uxtheme.is_null() {
            return;
        }
        if let Some(set_mode) = GetProcAddress(uxtheme, SET_PREFERRED_APP_MODE as _) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            set_mode(FORCE_DARK);
        }
        if let Some(flush) = GetProcAddress(uxtheme, FLUSH_MENU_THEMES as _) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}

/// The tray's shortcuts always work here.
pub fn desktop_command(_trigger: Trigger) -> Option<String> {
    None
}

pub fn wait_for_pid(pid: u32, limit: Duration) {
    // SAFETY: a process that is gone gives a null handle.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, limit.as_millis() as u32);
            CloseHandle(process);
        }
    }
}

pub fn local_time() -> Option<LocalTime> {
    // SAFETY: the call fills the whole struct.
    let now: SYSTEMTIME = unsafe {
        let mut now = std::mem::zeroed();
        GetLocalTime(&mut now);
        now
    };
    Some(LocalTime {
        year: now.wYear.into(),
        month: now.wMonth.into(),
        day: now.wDay.into(),
        hour: now.wHour.into(),
        minute: now.wMinute.into(),
        second: now.wSecond.into(),
    })
}
