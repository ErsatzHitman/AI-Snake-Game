//! Monitors in HDR mode. GDI reads them washed out, so their part of the screenshot is taken again as
//! 16-bit float through DXGI, and the core maps it to what SDR apps look like there. dxgi.dll and
//! d3d11.dll are loaded on first use: a desktop without such a monitor never needs them.

use enquadre_core::{
    capture::Rect,
    media::{Channels, Rotation, TargetRegion, Texture, tonemap_scrgb},
};
use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1},
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface,
};
use windows_sys::Win32::{
    Devices::Display::*,
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LUID},
    Graphics::Gdi::DISPLAYCONFIG_COLOR_ENCODING,
};

type Name = [u16; 32];

/// An active monitor in HDR mode.
pub struct Display {
    /// GDI's name for it, such as `\\.\DISPLAY1`.
    name: Name,
    /// SDR white over 80 nits.
    sdr_scale: f32,
}

// Windows 11 24H2 tells HDR from color-managed SDR. Older versions fail the call.
const GET_ADVANCED_COLOR_INFO_2: i32 = 15;
const ADVANCED_COLOR_MODE_HDR: u32 = 2;
const PATH_ACTIVE: u32 = 1;

#[repr(C)]
struct AdvancedColorInfo2 {
    header: DISPLAYCONFIG_DEVICE_INFO_HEADER,
    value: u32,
    color_encoding: DISPLAYCONFIG_COLOR_ENCODING,
    bits_per_color_channel: u32,
    active_color_mode: u32,
}

fn text(name: &Name) -> &[u16] {
    &name[..name.iter().position(|&c| c == 0).unwrap_or(name.len())]
}

fn header<T>(kind: i32, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size_of::<T>() as u32, adapterId: adapter, id }
}

pub fn displays() -> Vec<Display> {
    let mut displays: Vec<Display> = Vec::new();
    for path in paths().unwrap_or_default().iter().filter(|path| path.flags & PATH_ACTIVE != 0) {
        let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
        // SAFETY: each struct starts with a header that names its own kind and size.
        unsafe {
            let ask = |header: *mut DISPLAYCONFIG_DEVICE_INFO_HEADER| DisplayConfigGetDeviceInfo(header) == ERROR_SUCCESS as i32;
            let mut info = AdvancedColorInfo2 {
                header: header::<AdvancedColorInfo2>(GET_ADVANCED_COLOR_INFO_2, adapter, id),
                value: 0,
                color_encoding: 0,
                bits_per_color_channel: 0,
                active_color_mode: 0,
            };
            let hdr = if ask((&raw mut info).cast()) {
                info.active_color_mode == ADVANCED_COLOR_MODE_HDR
            } else {
                let mut info = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO {
                    header: header::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, adapter, id),
                    ..Default::default()
                };
                // Bit 1: advanced color is on. Bit 2: it is only color management of SDR.
                ask((&raw mut info).cast()) && info.Anonymous.value & 0b110 == 0b010
            };
            if !hdr {
                continue;
            }

            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, adapter, id),
                ..Default::default()
            };
            let known = ask((&raw mut white).cast()) && white.SDRWhiteLevel > 0;
            let sdr_scale = if known { (white.SDRWhiteLevel as f32 / 1000.).clamp(0.5, 125.) } else { 1. };

            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    path.sourceInfo.adapterId,
                    path.sourceInfo.id,
                ),
                ..Default::default()
            };
            if !ask((&raw mut source).cast()) {
                continue;
            }
            // Mirrored monitors share a source.
            let name = source.viewGdiDeviceName;
            if !displays.iter().any(|display| text(&display.name) == text(&name)) {
                displays.push(Display { name, sdr_scale });
            }
        }
    }
    displays
}

/// The connections in use, asked again while monitors come and go.
fn paths() -> Option<Vec<DISPLAYCONFIG_PATH_INFO>> {
    for _ in 0..4 {
        let (mut paths, mut modes) = (0, 0);
        // SAFETY: the second call gets the sizes of the buffers it fills.
        unsafe {
            if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
                return None;
            }
            let mut path_list = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
            let mut mode_list = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
            let none = std::ptr::null_mut();
            match QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, path_list.as_mut_ptr(), &mut modes, mode_list.as_mut_ptr(), none) {
                ERROR_SUCCESS => {
                    path_list.truncate(paths as usize);
                    return Some(path_list);
                }
                ERROR_INSUFFICIENT_BUFFER => {}
                _ => return None,
            }
        }
    }
    None
}

/// Writes every monitor in `displays` over its place in `bgra`, the picture of `desktop`. One that can't
/// be read keeps what GDI gave.
pub fn shoot(desktop: Rect, bgra: &mut [u8], displays: &[Display]) {
    // SAFETY: only DXGI calls without raw pointers.
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return };
    for index in 0.. {
        // SAFETY: as above. An index past the last adapter is an error.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else { break };
        let outputs = outputs(&adapter, displays);
        if outputs.is_empty() {
            continue;
        }
        let Ok((device, context)) = device(&adapter) else { continue };
        for (output, area, sdr_scale) in outputs {
            let _ = shoot_output(&device, &context, &output, &mut |texture| {
                let region = TargetRegion {
                    desktop_left: desktop.left,
                    desktop_top: desktop.top,
                    desktop_width: desktop.width() as u32,
                    desktop_height: desktop.height() as u32,
                    monitor_left: area.left,
                    monitor_top: area.top,
                    monitor_width: area.width() as u32,
                    monitor_height: area.height() as u32,
                };
                if let Err(trap) = tonemap_scrgb(texture, sdr_scale, region, Channels::Bgra, bgra) {
                    eprintln!("Could not convert an HDR monitor: {trap}");
                }
            });
        }
    }
}

/// The adapter's outputs among `displays`, where each is on the desktop, and its SDR white.
fn outputs(adapter: &IDXGIAdapter1, displays: &[Display]) -> Vec<(IDXGIOutput, Rect, f32)> {
    let mut found = Vec::new();
    for index in 0.. {
        // SAFETY: no raw pointers. An index past the last output is an error.
        let Ok(output) = (unsafe { adapter.EnumOutputs(index) }) else { break };
        let Ok(output6) = output.cast::<IDXGIOutput6>() else { continue };
        // SAFETY: as above.
        let Ok(desc) = (unsafe { output6.GetDesc1() }) else { continue };
        let hdr = [DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709].contains(&desc.ColorSpace);
        let at = desc.DesktopCoordinates;
        if !desc.AttachedToDesktop.as_bool() || !hdr || at.right <= at.left || at.bottom <= at.top {
            continue;
        }
        if let Some(display) = displays.iter().find(|display| text(&display.name) == text(&desc.DeviceName)) {
            found.push((output, Rect::new(at.left, at.top, at.right, at.bottom), display.sdr_scale));
        }
    }
    found
}

fn device(adapter: &IDXGIAdapter1) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let adapter = adapter.cast::<IDXGIAdapter>()?;
    let (mut device, mut context) = (None, None);
    // SAFETY: the places for the answers live through the call.
    unsafe {
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    device.zip(context).ok_or_else(|| DXGI_ERROR_UNSUPPORTED.into())
}

/// Hands `use_texture` the output's next picture as scRGB.
fn shoot_output(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    output: &IDXGIOutput,
    use_texture: &mut dyn FnMut(Texture),
) -> windows::core::Result<()> {
    let output = output.cast::<IDXGIOutput5>()?;
    // SAFETY: every reference lives through its call, and each acquired frame is released.
    unsafe {
        let duplication = output.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])?;
        let rotation = match duplication.GetDesc().Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => Rotation::Rotate90,
            DXGI_MODE_ROTATION_ROTATE180 => Rotation::Rotate180,
            DXGI_MODE_ROTATION_ROTATE270 => Rotation::Rotate270,
            _ => Rotation::Identity,
        };
        // The first frames may only carry the pointer, before the desktop was drawn.
        for _ in 0..10 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match duplication.AcquireNextFrame(50, &mut info, &mut resource) {
                Ok(()) => {}
                Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                Err(error) => return Err(error),
            }
            let drawn = info.LastPresentTime != 0 || info.AccumulatedFrames > 0;
            let read = resource.filter(|_| drawn).map(|frame| read(device, context, &frame, rotation, use_texture));
            let _ = duplication.ReleaseFrame();
            if let Some(read) = read {
                return read;
            }
        }
    }
    Ok(())
}

fn read(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    frame: &IDXGIResource,
    rotation: Rotation,
    use_texture: &mut dyn FnMut(Texture),
) -> windows::core::Result<()> {
    let texture = frame.cast::<ID3D11Texture2D>()?;
    // SAFETY: the mapping holds `RowPitch` bytes per row and is only read until it is unmapped.
    unsafe {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        texture.GetDesc(&mut desc);
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT || desc.Height == 0 {
            return Ok(());
        }
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: desc.SampleDesc,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging))?;
        let staging: ID3D11Texture2D = staging.ok_or(DXGI_ERROR_UNSUPPORTED)?;
        context.CopyResource(&staging, &texture);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        if !mapped.pData.is_null() {
            let pitch = mapped.RowPitch as usize;
            // The last row may end before the pitch does.
            let len = (desc.Height as usize - 1) * pitch + desc.Width as usize * 8;
            let bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), len);
            use_texture(Texture { bytes, row_pitch: pitch, width: desc.Width, height: desc.Height, rotation });
        }
        context.Unmap(&staging, 0);
    }
    Ok(())
}
