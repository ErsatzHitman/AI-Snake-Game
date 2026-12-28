//! The screenshot of the whole desktop, the pointer, and the windows to snap to.

use super::{
    super::{Error, Result, Shot, pixels::bgra_to_rgba},
    hdr,
};
use enquadre_core::{
    capture::{Monitor, Rect, TreeWindow, desktop_targets},
    render::Image,
};
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    sync::Once,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT},
        Graphics::{Dwm::*, Gdi::*},
        System::Threading::GetCurrentProcessId,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::BOOL,
};

/// Far more than a desktop has, so a list that changes while it is walked ends.
const WINDOWS: usize = 16_384;

/// Every rectangle here is in physical pixels. The manifest says so too; a build without one relies on
/// this.
fn see_pixels() {
    static ONCE: Once = Once::new();
    // SAFETY: a process that has chosen already keeps its choice and the call fails.
    ONCE.call_once(|| unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

pub fn cursor() -> Option<(i32, i32)> {
    see_pixels();
    let mut at = POINT::default();
    // SAFETY: `at` is a valid place for the answer.
    (unsafe { GetCursorPos(&mut at) } != 0).then_some((at.x, at.y))
}

fn rect(r: RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

/// The virtual desktop: every monitor's area together.
fn desktop() -> Option<Rect> {
    // SAFETY: plain queries.
    let (x, y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    (width > 0 && height > 0).then(|| Rect::new(x, y, x + width, y + height))
}

pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    see_pixels();
    let failed = || Error::Failed("Windows did not give a picture of the screen.".into());
    let area = desktop().ok_or_else(failed)?;
    let canvas = Canvas::shoot(area, cursor).ok_or_else(failed)?;
    let image = Image { width: area.width() as u32, height: area.height() as u32, pixels: bgra_to_rgba(canvas.pixels()) };
    let inside = |r: RECT| Rect::new(r.left - area.left, r.top - area.top, r.right - area.left, r.bottom - area.top);
    let monitors = monitors().into_iter().map(|(info, scale)| Monitor { area: inside(info.rcMonitor), work: inside(info.rcWork), scale });
    Ok(vec![Shot {
        // An area is only worth repeating on the same desktop.
        name: format!("desktop {}x{}{:+}{:+}", area.width(), area.height(), area.left, area.top),
        image,
        area,
        scale: 1.,
        monitors: monitors.collect(),
    }])
}

/// Every monitor, with how much larger than 96 dpi it asks apps to draw.
fn monitors() -> Vec<(MONITORINFO, f32)> {
    unsafe extern "system" fn add(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below, which nothing else touches during the call.
        unsafe {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info) != 0 {
                let (mut dpi, mut y) = (96, 96);
                GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut y);
                (*(list as *mut Vec<(MONITORINFO, f32)>)).push((info, dpi.max(96) as f32 / 96.));
            }
        }
        1
    }
    let mut list = Vec::new();
    // SAFETY: `add` is called before this returns, with the pointer to `list`.
    unsafe { EnumDisplayMonitors(null_mut(), null(), Some(add), &raw mut list as LPARAM) };
    list
}

/// Visible top-level windows front to back with their children, then the monitors.
pub fn snap_targets(shot: &Shot) -> Result<Vec<Rect>> {
    see_pixels();
    let mut windows: Vec<TreeWindow> = Vec::new();
    // SAFETY: `add_window` is called before this returns, with the pointer to `windows`.
    unsafe { EnumWindows(Some(add_window), &raw mut windows as LPARAM) };
    let displays: Vec<_> = monitors().into_iter().map(|(info, _)| rect(info.rcMonitor)).collect();
    desktop_targets(&windows, &displays, shot.area).map_err(|trap| Error::Failed(trap.to_string()))
}

unsafe extern "system" fn add_window(hwnd: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` is the vector in `snap_targets`; a window that is gone only makes the calls fail.
    unsafe {
        let list = &mut *(list as *mut Vec<TreeWindow>);
        let mut process = 0;
        GetWindowThreadProcessId(hwnd, &mut process);
        if IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 || process == GetCurrentProcessId() {
            return 1;
        }
        // Cloaked: on another virtual desktop, or a suspended app.
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED as u32, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        let click_through = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT != 0;
        let mut class = [0u16; 16];
        let length = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
        // The desktop itself is covered by the monitors.
        if cloaked != 0 || click_through || class == "Progman" || class == "WorkerW" {
            return 1;
        }
        // The extended frame bounds leave out the invisible resize borders.
        let mut r = RECT::default();
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS as u32, (&raw mut r).cast(), size_of::<RECT>() as u32) != 0 {
            GetWindowRect(hwnd, &mut r);
        }
        if r.right > r.left && r.bottom > r.top {
            list.push(TreeWindow { area: rect(r), depth: 0 });
            add_children(hwnd, 1, list);
        }
        (list.len() < WINDOWS).into()
    }
}

/// Visible child windows: a browser's page area, an editor's panes.
///
/// # Safety
/// Calls Win32 with a window that may be gone, which it allows.
unsafe fn add_children(parent: HWND, depth: u32, list: &mut Vec<TreeWindow>) {
    // SAFETY: as above.
    unsafe {
        let mut child = GetWindow(parent, GW_CHILD);
        while !child.is_null() && list.len() < WINDOWS {
            let mut r = RECT::default();
            if IsWindowVisible(child) != 0 && GetWindowRect(child, &mut r) != 0 {
                list.push(TreeWindow { area: rect(r), depth });
                add_children(child, depth + 1, list);
            }
            child = GetWindow(child, GW_HWNDNEXT);
        }
    }
}

/// A top-down 32-bit bitmap selected into its own device context.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: both are this value's own, and the bitmap can only be deleted once deselected.
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
        }
    }
}

impl Canvas {
    fn new(screen: HDC, width: i32, height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `info` and `bits` live through the calls; `Drop` frees what the first two made.
        unsafe {
            let mut bits = null_mut();
            let dc = CreateCompatibleDC(screen);
            let bitmap = CreateDIBSection(screen, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let len = width as usize * height as usize * 4;
            let mut canvas = Self { dc, bitmap, old: null_mut(), bits: bits.cast(), len };
            if dc.is_null() || bitmap.is_null() || bits.is_null() {
                return None;
            }
            canvas.old = SelectObject(dc, bitmap);
            (!canvas.old.is_null()).then_some(canvas)
        }
    }

    /// The screen in `area`. Monitors in HDR mode are read again and tone-mapped: GDI shows them washed
    /// out.
    fn shoot(area: Rect, cursor: bool) -> Option<Self> {
        // SAFETY: `screen` is released on every path below.
        let screen = unsafe { GetDC(null_mut()) };
        if screen.is_null() {
            return None;
        }
        let canvas = Self::new(screen, area.width(), area.height());
        // SAFETY: both contexts are live, and the canvas is as large as `area`.
        unsafe {
            let copied = canvas.as_ref().is_some_and(|canvas| {
                BitBlt(canvas.dc, 0, 0, area.width(), area.height(), screen, area.left, area.top, SRCCOPY | CAPTUREBLT) != 0
            });
            ReleaseDC(null_mut(), screen);
            if !copied {
                return None;
            }
        }
        let mut canvas = canvas?;
        let displays = hdr::displays();
        if !displays.is_empty() {
            hdr::shoot(area, canvas.pixels_mut(), &displays);
        }
        if cursor {
            draw_cursor(canvas.dc, area.left, area.top);
        }
        Some(canvas)
    }

    fn pixels(&self) -> &[u8] {
        // SAFETY: the bitmap owns `len` bytes there, and GDI has finished writing them.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts(self.bits, self.len)
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        // SAFETY: as in `pixels`.
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.len)
        }
    }
}

/// Draws the pointer into `dc`, whose origin is the desktop's (`x`, `y`).
fn draw_cursor(dc: HDC, x: i32, y: i32) {
    // SAFETY: `GetIconInfo` hands over its bitmaps, which are deleted here; the cursor is shared.
    unsafe {
        let mut info = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut info) == 0 || info.flags & CURSOR_SHOWING == 0 || info.hCursor.is_null() {
            return;
        }
        let mut icon = ICONINFO::default();
        if GetIconInfo(info.hCursor, &mut icon) == 0 {
            return;
        }
        let (left, top) = (info.ptScreenPos.x - x - icon.xHotspot as i32, info.ptScreenPos.y - y - icon.yHotspot as i32);
        DrawIconEx(dc, left, top, info.hCursor, 0, 0, 0, null_mut(), DI_NORMAL);
        for bitmap in [icon.hbmMask, icon.hbmColor] {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
        }
    }
}
