//! Wayland: every output, through wlr-screencopy (sway, Hyprland, river, COSMIC), else through the
//! desktop portal (GNOME, KDE). Neither the pointer's place nor other apps' windows are known here.

use super::{
    super::{Error, Result, Shot},
    x11::{Mapping, swap_channels},
};
use enquadre_core::{
    capture::{Monitor, OutputLayout, Rect, orient_frame, portal_crops},
    render::{Image, decode},
};
use std::{
    fs::File,
    os::{fd::AsFd, unix::ffi::OsStringExt},
    path::PathBuf,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalList, GlobalListContents, registry_queue_init},
    protocol::{wl_buffer::WlBuffer, wl_output, wl_registry, wl_shm, wl_shm_pool::WlShmPool},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{zwlr_screencopy_frame_v1 as frame, zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1};

#[derive(Default)]
struct State {
    outputs: Vec<Output>,
}

struct Output {
    output: wl_output::WlOutput,
    name: String,
    /// From xdg-output, or worked out from the mode and scale.
    position: (i32, i32),
    size: Option<(i32, i32)>,
    mode: (i32, i32),
    scale: i32,
    transform: wl_output::Transform,
    frame: Frame,
}

#[derive(Default)]
struct Frame {
    buffer: Option<Buffer>,
    /// Upside down.
    inverted: bool,
    ready: Option<bool>,
}

struct Buffer {
    file: File,
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

impl Output {
    fn turned(&self) -> bool {
        use wl_output::Transform;
        matches!(self.transform, Transform::_90 | Transform::_270 | Transform::Flipped90 | Transform::Flipped270)
    }

    /// The mode's pixels as the user sees them.
    fn native(&self) -> (i32, i32) {
        if self.turned() { (self.mode.1, self.mode.0) } else { self.mode }
    }

    fn logical(&self) -> Rect {
        let ((x, y), native) = (self.position, self.native());
        let (width, height) = self.size.unwrap_or((native.0 / self.scale.max(1), native.1 / self.scale.max(1)));
        Rect::new(x, y, x + width, y + height)
    }

    fn shot(&self, image: Image) -> Shot {
        let area = self.logical();
        let full = Rect::new(0, 0, image.width as i32, image.height as i32);
        let scale = image.width as f32 / area.width().max(1) as f32;
        Shot { name: self.name.clone(), image, area, scale, monitors: vec![Monitor { area: full, work: full, scale }] }
    }
}

fn told(error: impl std::fmt::Display) -> Error {
    Error::Failed(error.to_string())
}

/// Fills the output called `name`; the compositor alone says where windows go.
pub fn cover(window: &rune::WindowHandle, name: &str) {
    let display = rune::displays().into_iter().find(|display| display.name.as_deref() == Some(name));
    match display.and_then(|display| display.id) {
        Some(id) => window.set_full_screen_on(rune::DisplayTarget::Id(id)),
        None => window.set_full_screen(true),
    }
}

/// The compositor draws the pointer in when asked; the portal has no such option.
pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    let connection = Connection::connect_to_env().map_err(told)?;
    let (globals, mut queue) = registry_queue_init::<State>(&connection).map_err(told)?;
    let mut state = State::default();
    list_outputs(&globals, &mut queue, &mut state)?;
    let shots = screencopy(&globals, &mut queue, &mut state, cursor).unwrap_or_default();
    if !shots.is_empty() {
        return Ok(shots);
    }
    if state.outputs.is_empty() {
        return Err(Error::Failed("no output layout available for the portal screenshot".into()));
    }
    let shots = from_desktop(&portal()?, &state.outputs)?;
    if shots.is_empty() { Err(Error::Failed("no output could be captured".into())) } else { Ok(shots) }
}

fn list_outputs(globals: &GlobalList, queue: &mut EventQueue<State>, state: &mut State) -> Result<()> {
    let hands = queue.handle();
    let places = globals.bind::<ZxdgOutputManagerV1, _, _>(&hands, 1..=3, ()).ok();
    let found = globals.contents().clone_list();
    for global in found.iter().filter(|global| global.interface == "wl_output") {
        let index = state.outputs.len();
        let output: wl_output::WlOutput = globals.registry().bind(global.name, global.version.min(4), &hands, index);
        if let Some(places) = &places {
            places.get_xdg_output(&output, &hands, index);
        }
        state.outputs.push(Output {
            output,
            name: format!("output-{}", global.name),
            position: (0, 0),
            size: None,
            mode: (0, 0),
            scale: 1,
            transform: wl_output::Transform::Normal,
            frame: Frame::default(),
        });
    }
    queue.roundtrip(state).map_err(told)?;
    Ok(())
}

// ---- wlr-screencopy

/// The outputs it could capture. An error, or none, when the compositor doesn't offer it.
fn screencopy(globals: &GlobalList, queue: &mut EventQueue<State>, state: &mut State, cursor: bool) -> Result<Vec<Shot>> {
    let hands = queue.handle();
    let manager: ZwlrScreencopyManagerV1 = globals.bind(&hands, 1..=3, ()).map_err(told)?;
    let shm: wl_shm::WlShm = globals.bind(&hands, 1..=1, ()).map_err(told)?;
    let frames: Vec<_> = (0..)
        .zip(&state.outputs)
        .map(|(i, output): (usize, _)| manager.capture_output(cursor.into(), &output.output, &hands, i))
        .collect();
    // Buffer sizes first; then every output at once, so all show the same moment.
    queue.roundtrip(state).map_err(told)?;
    for (output, frame) in state.outputs.iter_mut().zip(&frames) {
        let Some(Buffer { file, format, width, height, stride }) = &output.frame.buffer else {
            output.frame.ready = Some(false);
            continue;
        };
        let (width, height, stride) = (*width as i32, *height as i32, *stride as i32);
        let bytes = i64::from(stride) * i64::from(height);
        let Ok(size) = i32::try_from(bytes) else { continue };
        file.set_len(bytes as u64)?;
        let pool = shm.create_pool(file.as_fd(), size, &hands, ());
        frame.copy(&pool.create_buffer(0, width, height, stride, *format, &hands, ()));
        pool.destroy();
    }
    while state.outputs.iter().any(|output| output.frame.ready.is_none()) {
        queue.blocking_dispatch(state).map_err(told)?;
    }
    frames.iter().for_each(frame::ZwlrScreencopyFrameV1::destroy);
    let _ = queue.flush();
    Ok(state.outputs.iter_mut().filter_map(|output| {
        let frame = std::mem::take(&mut output.frame);
        if frame.ready != Some(true) {
            return None;
        }
        let image = upright(frame.buffer?.pixels(frame.inverted)?, output)?;
        Some(output.shot(image))
    }).collect())
}

fn upright(image: Image, output: &Output) -> Option<Image> {
    if output.transform == wl_output::Transform::Normal {
        return Some(image);
    }
    let size = (image.width as i32, image.height as i32);
    let logical = output.logical();
    let turned = orient_frame(&image.pixels, size, output.transform as u32, (logical.width(), logical.height()));
    let (width, height, pixels) = crate::log::answer(turned)??;
    Some(Image { width: width as u32, height: height as u32, pixels })
}

fn readable(format: wl_shm::Format) -> bool {
    use wl_shm::Format::*;
    matches!(format, Argb8888 | Xrgb8888 | Abgr8888 | Xbgr8888 | Rgb888 | Bgr888 | Argb2101010 | Xrgb2101010 | Abgr2101010 | Xbgr2101010)
}

impl Buffer {
    fn pixels(&self, inverted: bool) -> Option<Image> {
        let (width, height, stride) = (self.width as usize, self.height as usize, self.stride as usize);
        let map = Mapping::new(self.file.as_fd(), stride * height)?;
        rgba(map.bytes(), self.format, (width, height, stride), inverted)
    }
}

/// Packs the rows as opaque RGBA. Formats are named from the highest bits down, so `Xrgb8888` is BGRX
/// in memory.
fn rgba(bytes: &[u8], format: wl_shm::Format, (width, height, stride): (usize, usize, usize), inverted: bool) -> Option<Image> {
    use wl_shm::Format::*;
    let size = if matches!(format, Rgb888 | Bgr888) { 3 } else { 4 };
    if width == 0 || height == 0 || stride < width * size || bytes.len() < stride * height {
        return None;
    }
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = if inverted { height - 1 - y } else { y };
        let row = &bytes[row * stride..][..width * size];
        match format {
            Argb8888 | Xrgb8888 | Abgr8888 | Xbgr8888 => pixels.extend_from_slice(row),
            Rgb888 | Bgr888 => pixels.extend(row.as_chunks::<3>().0.iter().flat_map(|&[a, b, c]| [a, b, c, 255])),
            // 10 bits a channel: the upper 8 of each.
            _ => pixels.extend(row.as_chunks::<4>().0.iter().flat_map(|&pixel| {
                let bits = u32::from_le_bytes(pixel);
                [(bits >> 2) as u8, (bits >> 12) as u8, (bits >> 22) as u8, 255]
            })),
        }
    }
    if matches!(format, Argb8888 | Xrgb8888 | Rgb888 | Argb2101010 | Xrgb2101010) {
        swap_channels(&mut pixels);
    } else {
        pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|pixel| pixel[3] = 255);
    }
    Some(Image { width: width as u32, height: height as u32, pixels })
}

fn memory() -> Option<File> {
    use std::os::fd::{FromRawFd, OwnedFd};
    // SAFETY: a new descriptor, owned here once it is checked.
    unsafe {
        let fd = libc::memfd_create(c"enquadre-frame".as_ptr(), libc::MFD_CLOEXEC);
        (fd >= 0).then(|| File::from(OwnedFd::from_raw_fd(fd)))
    }
}

impl Dispatch<frame::ZwlrScreencopyFrameV1, usize> for State {
    fn event(state: &mut Self, _: &frame::ZwlrScreencopyFrameV1, event: frame::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let frame = &mut state.outputs[*i].frame;
        match event {
            // It may offer several; the first it lists is its own.
            frame::Event::Buffer { format: WEnum::Value(format), width, height, stride } if frame.buffer.is_none() && readable(format) => {
                frame.buffer = memory().map(|file| Buffer { file, format, width, height, stride });
            }
            frame::Event::Flags { flags: WEnum::Value(flags) } => frame.inverted = flags.contains(frame::Flags::YInvert),
            frame::Event::Ready { .. } => frame.ready = Some(true),
            frame::Event::Failed => frame.ready = Some(false),
            _ => {}
        }
    }
}

// ---- What the outputs are

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(state: &mut Self, _: &wl_output::WlOutput, event: wl_output::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        // An event during the binding itself finds nothing yet.
        let Some(output) = state.outputs.get_mut(*i) else { return };
        match event {
            wl_output::Event::Geometry { x, y, transform, .. } => {
                if output.size.is_none() {
                    output.position = (x, y);
                }
                output.transform = transform.into_result().unwrap_or(wl_output::Transform::Normal);
            }
            wl_output::Event::Mode { flags: WEnum::Value(flags), width, height, .. } if flags.contains(wl_output::Mode::Current) => {
                output.mode = (width, height);
            }
            wl_output::Event::Scale { factor } => output.scale = factor,
            wl_output::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(state: &mut Self, _: &zxdg_output_v1::ZxdgOutputV1, event: zxdg_output_v1::Event, i: &usize, _: &Connection, _: &QueueHandle<Self>) {
        let Some(output) = state.outputs.get_mut(*i) else { return };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => output.position = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => output.size = Some((width, height)),
            zxdg_output_v1::Event::Name { name } => output.name = name,
            _ => {}
        }
    }
}

delegate_noop!(State: ZxdgOutputManagerV1);
delegate_noop!(State: ZwlrScreencopyManagerV1);
delegate_noop!(State: WlShmPool);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore WlBuffer);

// ---- The portal

fn portal() -> Result<Image> {
    let path = pollster::block_on(async {
        let request = ashpd::desktop::screenshot::Screenshot::request().interactive(false);
        let response = request.send().await.map_err(told)?.response().map_err(told)?;
        let uri = response.uri().to_string();
        let path = uri.strip_prefix("file://").ok_or(Error::Failed("the portal returned a non-file screenshot".into()))?;
        Ok::<_, Error>(PathBuf::from(std::ffi::OsString::from_vec(percent_encoding::percent_decode_str(path).collect())))
    })?;
    let image = std::fs::read(&path).map_err(told).and_then(|file| {
        crate::log::answer(decode(&file)).flatten().ok_or(Error::Failed("the portal's screenshot could not be read".into()))
    });
    // The portal leaves it in the user's pictures.
    let _ = std::fs::remove_file(path);
    image
}

fn from_desktop(desktop: &Image, outputs: &[Output]) -> Result<Vec<Shot>> {
    let layout = |output: &Output| {
        let (native_width, native_height) = output.native();
        OutputLayout { logical: output.logical(), native_width, native_height }
    };
    let layout: Vec<_> = outputs.iter().map(layout).collect();
    let crops = portal_crops(&layout, desktop.width as i32, desktop.height as i32).map_err(told)?;
    let crops = crops.ok_or_else(|| {
        Error::Failed(format!(
            "the portal returned a {} × {} image that does not match the desktop layout; share the entire desktop",
            desktop.width, desktop.height
        ))
    })?;
    Ok(outputs.iter().zip(crops).map(|(output, crop)| output.shot(fitted(desktop, crop, output.native()))).collect())
}

/// `area` of `image`, resized to `size` where the desktop's scale isn't the output's.
fn fitted(image: &Image, area: Rect, (width, height): (i32, i32)) -> Image {
    if (area.width(), area.height()) == (width, height) || width <= 0 || height <= 0 {
        let row = |y: i32| {
            let start = (y as usize * image.width as usize + area.left as usize) * 4;
            &image.pixels[start..start + area.width() as usize * 4]
        };
        let pixels = (area.top..area.bottom).flat_map(row).copied().collect();
        return Image { width: area.width() as u32, height: area.height() as u32, pixels };
    }
    let across = weights(area.left, area.width(), width);
    let down = weights(area.top, area.height(), height);
    // Each row narrowed once, then mixed downwards.
    let narrow = |y: usize| -> Vec<f32> {
        let row = &image.pixels[y * image.width as usize * 4..][..image.width as usize * 4];
        across.iter().flat_map(|(first, weights)| mixed(weights, |i, c| f32::from(row[(first + i) * 4 + c]))).collect()
    };
    let rows: Vec<Vec<f32>> = (area.top..area.bottom).map(|y| narrow(y as usize)).collect();
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
    for (first, weights) in &down {
        let first = first - area.top as usize;
        for x in 0..width as usize {
            let [r, g, b] = mixed(weights, |i, c| rows[first + i][x * 3 + c]).map(|value| value.round() as u8);
            pixels.extend([r, g, b, 255]);
        }
    }
    Image { width: width as u32, height: height as u32, pixels }
}

fn mixed(weights: &[f32], value: impl Fn(usize, usize) -> f32) -> [f32; 3] {
    [0, 1, 2].map(|c| weights.iter().enumerate().map(|(i, weight)| weight * value(i, c)).sum())
}

/// For each of `to` pixels, the first of `from` (starting at `start`) it covers and their weights: a
/// triangle as wide as the change of size, so shrinking averages and growing blends.
fn weights(start: i32, from: i32, to: i32) -> Vec<(usize, Vec<f32>)> {
    let ratio = from as f32 / to as f32;
    let reach = ratio.max(1.);
    let of = |i: i32| {
        let center = (i as f32 + 0.5) * ratio - 0.5;
        let first = ((center - reach).ceil() as i32).clamp(0, from - 1);
        let last = ((center + reach).floor() as i32).clamp(first, from - 1);
        let mut weights: Vec<f32> = (first..=last).map(|at| (1. - (at as f32 - center).abs() / reach).max(0.)).collect();
        let sum: f32 = weights.iter().sum();
        weights.iter_mut().for_each(|weight| *weight /= sum);
        ((start + first) as usize, weights)
    };
    (0..to).map(of).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_rows_of_any_format_are_packed() {
        use wl_shm::Format::*;
        let wide = [3, 2, 1, 0, 9, 9, 9, 9, 6, 5, 4, 0, 9, 9, 9, 9];
        for (format, first) in [(Xrgb8888, [1, 2, 3, 255]), (Argb8888, [1, 2, 3, 255]), (Xbgr8888, [3, 2, 1, 255])] {
            let image = rgba(&wide, format, (1, 2, 8), false).unwrap();
            assert_eq!((image.width, image.height, &image.pixels[..4]), (1, 2, &first[..]));
        }
        assert_eq!(rgba(&wide, Xrgb8888, (1, 2, 8), true).unwrap().pixels, [4, 5, 6, 255, 1, 2, 3, 255]);
        assert_eq!(rgba(&[1, 2, 3, 0], Bgr888, (1, 1, 4), false).unwrap().pixels, [1, 2, 3, 255]);
        let deep = (1023u32 | 512 << 10 | 4 << 20).to_le_bytes();
        assert_eq!(rgba(&deep, Xbgr2101010, (1, 1, 4), false).unwrap().pixels, [255, 128, 1, 255]);
        assert_eq!(rgba(&deep, Xrgb2101010, (1, 1, 4), false).unwrap().pixels, [1, 128, 255, 255]);
        assert_eq!(rgba(&wide, Xrgb8888, (3, 2, 8), false), None);
    }

    #[test]
    fn a_portal_crop_takes_the_size_of_its_output() {
        let pixels = (0..4u8).flat_map(|y| (0..6u8).flat_map(move |x| [x * 20, y * 20, 7, 0])).collect();
        let desktop = Image { width: 6, height: 4, pixels };
        let same = fitted(&desktop, Rect::new(1, 1, 3, 2), (2, 1));
        assert_eq!(same.pixels, [20, 20, 7, 0, 40, 20, 7, 0]);
        let half = fitted(&desktop, Rect::new(2, 0, 6, 4), (2, 2));
        assert_eq!((half.width, half.height), (2, 2));
        let red: Vec<_> = half.pixels.chunks(4).map(|p| p[0]).collect();
        assert!(red[0] > 40 && red[0] < 70 && red[1] > 70 && red[1] < 100 && red[0] == red[2], "{red:?}");
        assert!(half.pixels.chunks(4).all(|p| p[2] == 7 && p[3] == 255));
        let double = fitted(&desktop, Rect::new(0, 0, 6, 4), (12, 8));
        assert_eq!(double.pixels.len(), 12 * 8 * 4);
    }
}
