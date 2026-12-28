//! X11: the screenshot, the pointer, and the windows to snap to. Everything is in root window pixels.

use super::super::{Error, Result, Shot};
use enquadre_core::{
    capture::{Monitor, Rect, TreeWindow, desktop_targets},
    render::Image,
};
use std::{
    os::fd::AsFd,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    cookie::Cookie,
    errors::{ConnectionError, ReplyError, ReplyOrIdError},
    image::{Image as Pixels, PixelLayout},
    protocol::{Event, randr, shm, xfixes, xproto::*},
    rust_connection::RustConnection,
};

/// How deep and how many: enough for a browser's or an editor's panes, never a stall on a wild tree.
const DEPTH: u32 = 4;
const WINDOWS: usize = 1024;

macro_rules! failed {
    ($($error:ty),*) => {$(
        impl From<$error> for Error {
            fn from(error: $error) -> Self {
                Error::Failed(error.to_string())
            }
        }
    )*};
}

failed!(ConnectionError, ReplyError, ReplyOrIdError, x11rb::errors::ConnectError);

fn connect() -> Result<(RustConnection, usize)> {
    Ok(x11rb::connect(None)?)
}

pub fn cursor() -> Option<(i32, i32)> {
    let (c, screen) = connect().ok()?;
    let at = c.query_pointer(c.setup().roots[screen].root).ok()?.reply().ok()?;
    Some((at.root_x.into(), at.root_y.into()))
}

/// The monitor under the pointer, frozen on the server first, so what moves meanwhile doesn't tear.
pub fn shoot(cursor: bool) -> Result<Vec<Shot>> {
    use randr::ConnectionExt as _;
    let (c, index) = connect()?;
    let screen = &c.setup().roots[index];
    let root = screen.root;
    let pointer = c.query_pointer(root)?;
    let monitors = c.randr_get_monitors(root, true)?;
    let resources = c.get_property(false, root, AtomEnum::RESOURCE_MANAGER, AtomEnum::STRING, 0, u32::MAX)?;
    let drawn = if cursor { Some(sprite(&c)?) } else { None };
    let pointer = pointer.reply()?;
    let at = (i32::from(pointer.root_x), i32::from(pointer.root_y));
    let monitors = monitors.reply()?.monitors;
    let bounds = |m: &randr::MonitorInfo| area(m.x.into(), m.y.into(), m.width, m.height);
    let monitor = monitors.iter().find(|m| contains(bounds(m), at)).ok_or(Error::Failed("no X11 monitor under the pointer".into()))?;
    let desktop = bounds(monitor);

    let frozen = c.generate_id()?;
    let gc = c.generate_id()?;
    c.create_pixmap(screen.root_depth, frozen, root, monitor.width, monitor.height)?;
    c.create_gc(gc, frozen, &CreateGCAux::new().graphics_exposures(0).subwindow_mode(SubwindowMode::INCLUDE_INFERIORS))?;
    c.copy_area(root, frozen, gc, monitor.x, monitor.y, 0, 0, monitor.width, monitor.height)?.check()?;
    let name = c.get_atom_name(monitor.name)?;
    let mut image = read(&c, screen, frozen, monitor.width, monitor.height)?;
    if let Some(cursor) = drawn {
        // Without the extension the screenshot is still worth having.
        if let Ok(cursor) = cursor.reply() {
            draw(&mut image, &cursor, desktop);
        }
    }

    let resources = resources.reply()?.value;
    let full = Rect::new(0, 0, desktop.width(), desktop.height());
    Ok(vec![Shot {
        name: String::from_utf8_lossy(&name.reply()?.name).into_owned(),
        image,
        area: desktop,
        scale: 1.,
        monitors: vec![Monitor { area: full, work: full, scale: text_scale(&String::from_utf8_lossy(&resources)) }],
    }])
}

// ---- The capture screen's window

/// Takes `window`, still hidden, away from the window manager, so it lies over panels and docks where it
/// was put, and at once. Then shows it with the keyboard.
pub fn cover(window: &rune::WindowHandle, area: Rect) {
    use rune::raw_window_handle::RawWindowHandle;
    let id = window.with_raw_handle(|handle| match handle.as_raw() {
        RawWindowHandle::Xlib(handle) => Some(handle.window as Window),
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        _ => None,
    });
    let alone = id.ok().flatten().ok_or(Error::Unsupported).and_then(|id| {
        let (c, _) = connect()?;
        // Without a background the screen keeps its pixels until the first frame, in place of a black flash.
        let look = ChangeWindowAttributesAux::new().override_redirect(1).background_pixmap(x11rb::NONE);
        c.change_window_attributes(id, &look)?;
        let place = ConfigureWindowAux::new().x(area.left).y(area.top).width(area.width() as u32).height(area.height() as u32);
        c.configure_window(id, &place)?.check()?;
        Ok((c, id))
    });
    window.show();
    match alone {
        // Nobody else gives an unmanaged window the keyboard, and only a window on the screen can have it.
        // Mapping it here before `show` is no shortcut: the toolkit unmaps it again, and the keyboard is lost.
        Ok((c, id)) => drop(std::thread::spawn(move || focus(&c, id))),
        Err(error) => {
            eprintln!("Could not place the capture screen: {error}");
            window.focus();
        }
    }
}

fn focus(c: &RustConnection, window: Window) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        if c.get_window_attributes(window)?.reply()?.map_state == MapState::VIEWABLE {
            c.set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)?.check()?;
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

/// The server's clock now, read off the notice about a change to a window of our own.
pub fn server_time() -> Option<u32> {
    let (c, screen) = connect().ok()?;
    let window = c.generate_id().ok()?;
    let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
    c.create_window(0, window, c.setup().roots[screen].root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &events).ok()?;
    c.change_property(PropMode::REPLACE, window, AtomEnum::WM_NAME, AtomEnum::STRING, 8, 0, &[]).ok()?;
    // An answer means the notice came before it, so this never waits for one that doesn't come.
    c.get_input_focus().ok()?.reply().ok()?;
    std::iter::from_fn(|| c.poll_for_event().ok().flatten()).find_map(|event| match event {
        Event::PropertyNotify(notice) => Some(notice.time),
        _ => None,
    })
}

fn area(x: i32, y: i32, width: u16, height: u16) -> Rect {
    Rect::new(x, y, x + i32::from(width), y + i32::from(height))
}

fn contains(area: Rect, (x, y): (i32, i32)) -> bool {
    (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
}

/// How much larger than 96 dpi the desktop asks apps to draw.
fn text_scale(resources: &str) -> f32 {
    let dpi = resources.lines().find_map(|line| line.strip_prefix("Xft.dpi:")?.trim().parse::<f32>().ok());
    dpi.map(|dpi| dpi / 96.).filter(|scale| scale.is_finite() && *scale > 0.).unwrap_or(1.)
}

// ---- Pixels

fn read(c: &RustConnection, screen: &Screen, drawable: Drawable, width: u16, height: u16) -> Result<Image> {
    let visual = screen.allowed_depths.iter().flat_map(|depth| &depth.visuals).find(|visual| visual.visual_id == screen.root_visual);
    let visual = visual.ok_or(Error::Failed("missing root visual".into()))?;
    let plain = (visual.red_mask, visual.green_mask, visual.blue_mask) == (0xff0000, 0xff00, 0xff)
        && c.setup().image_byte_order == ImageOrder::LSB_FIRST
        && c.setup().pixmap_formats.iter().any(|format| format.depth == screen.root_depth && format.bits_per_pixel == 32);
    let done = |pixels| Image { width: width.into(), height: height.into(), pixels };
    if plain {
        let mut pixels = match shared(c, drawable, width, height) {
            Some(pixels) => pixels,
            None => c.get_image(ImageFormat::Z_PIXMAP, drawable, 0, 0, width, height, u32::MAX)?.reply()?.data,
        };
        swap_channels(&mut pixels);
        return Ok(done(pixels));
    }
    // 16-bit and 30-bit screens.
    let odd = |_| Error::Failed("unsupported X11 pixel format".into());
    let (image, _) = Pixels::get(c, drawable, 0, 0, width, height)?;
    let layout = PixelLayout::from_visual_type(*visual).map_err(odd)?;
    let at = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
    let pixels = at.flat_map(|(x, y)| {
        let (r, g, b) = layout.decode(image.get_pixel(x, y));
        [(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8, 255]
    }).collect();
    Ok(done(pixels))
}

/// Through memory shared with the server, in place of a socket. `None` on a remote or older server.
fn shared(c: &RustConnection, drawable: Drawable, width: u16, height: u16) -> Option<Vec<u8>> {
    use shm::ConnectionExt as _;
    let version = c.shm_query_version().ok()?.reply().ok()?;
    if (version.major_version, version.minor_version) < (1, 2) {
        return None;
    }
    let bytes = usize::from(width) * usize::from(height) * 4;
    let segment = c.generate_id().ok()?;
    let fd = c.shm_create_segment(segment, bytes.try_into().ok()?, false).ok()?.reply().ok()?.shm_fd;
    let pixels = {
        let map = Mapping::new(fd.as_fd(), bytes)?;
        let format = ImageFormat::Z_PIXMAP.into();
        let read = c.shm_get_image(drawable, 0, 0, width, height, u32::MAX, format, segment, 0).ok()?.reply().ok()?;
        (read.size as usize == bytes).then(|| map.bytes().to_vec())
    };
    let _ = c.shm_detach(segment);
    pixels
}

/// A file mapped to be read, unmapped when dropped.
pub struct Mapping {
    start: *mut libc::c_void,
    len: usize,
}

impl Mapping {
    pub fn new(fd: std::os::fd::BorrowedFd, len: usize) -> Option<Mapping> {
        use std::os::fd::AsRawFd;
        if len == 0 {
            return None;
        }
        // SAFETY: a new mapping, checked before use.
        let start = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0) };
        (start != libc::MAP_FAILED).then_some(Mapping { start, len })
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `len` readable bytes live as long as `self`. The other side has finished writing them.
        unsafe { std::slice::from_raw_parts(self.start.cast(), self.len) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: `new` mapped exactly this.
        unsafe { libc::munmap(self.start, self.len) };
    }
}

/// BGRX to opaque RGBA.
pub fn swap_channels(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let [b, g, r, _] = *pixel;
        *pixel = [r, g, b, 255];
    }
}

// ---- The pointer's picture

type Sprite<'a> = Cookie<'a, RustConnection, xfixes::GetCursorImageReply>;

fn sprite(c: &RustConnection) -> Result<Sprite<'_>> {
    use xfixes::ConnectionExt as _;
    c.xfixes_query_version(5, 0)?;
    Ok(c.xfixes_get_cursor_image()?)
}

/// Blends the cursor, premultiplied as X11 has it, over `image`, whose corner is at `desktop`'s.
fn draw(image: &mut Image, cursor: &xfixes::GetCursorImageReply, desktop: Rect) {
    let left = i32::from(cursor.x) - i32::from(cursor.xhot) - desktop.left;
    let top = i32::from(cursor.y) - i32::from(cursor.yhot) - desktop.top;
    let width = i32::from(cursor.width.max(1));
    for (i, argb) in (0..).zip(&cursor.cursor_image) {
        let (x, y) = (left + i % width, top + i / width);
        if x < 0 || y < 0 || x >= image.width as i32 || y >= image.height as i32 {
            continue;
        }
        let at = (y as usize * image.width as usize + x as usize) * 4;
        let [a, r, g, b] = argb.to_be_bytes();
        for (below, over) in image.pixels[at..at + 3].iter_mut().zip([r, g, b]) {
            *below = over.saturating_add((u16::from(*below) * (255 - u16::from(a)) / 255) as u8);
        }
    }
}

// ---- Windows

/// The clients in the window manager's order, front to back, each followed by its panes: their bare
/// areas, because the window manager may keep them inside a frame of its own. Without such a list, the
/// root's own children.
pub fn snap_targets(shot: &Shot) -> Result<Vec<Rect>> {
    let (c, index) = connect()?;
    let root = c.setup().roots[index].root;
    let atom = c.intern_atom(false, b"_NET_CLIENT_LIST_STACKING")?.reply()?.atom;
    let list = c.get_property(false, root, atom, AtomEnum::WINDOW, 0, u32::MAX)?.reply()?;
    let mut top: Vec<Window> = list.value32().into_iter().flatten().collect();
    if top.is_empty() {
        top = c.query_tree(root)?.reply()?.children;
    }
    let mut windows = Vec::new();
    for node in tree(&c, root, top)? {
        node.list(0, &mut windows);
    }
    let targets = desktop_targets(&windows, &[shot.area], shot.area).map_err(|trap| Error::Failed(trap.to_string()))?;
    let small = |target: &Rect| target.width() <= 8 || target.height() <= 8;
    Ok(targets.into_iter().filter(|target| !small(target)).collect())
}

struct Node {
    area: Rect,
    children: Vec<Node>,
}

impl Node {
    fn list(&self, depth: u32, out: &mut Vec<TreeWindow>) {
        out.push(TreeWindow { area: self.area, depth });
        self.children.iter().for_each(|child| child.list(depth + 1, out));
    }
}

/// Visible windows under `top`, given back to front, with the requests of each level sent together.
fn tree(c: &RustConnection, root: Window, top: Vec<Window>) -> Result<Vec<Node>> {
    /// A window, the one it is in, and where it is.
    struct Found {
        parent: Option<usize>,
        area: Rect,
    }
    let mut found: Vec<Found> = Vec::new();
    let mut level: Vec<(Option<usize>, Window)> = top.into_iter().rev().map(|window| (None, window)).collect();
    for depth in 0..DEPTH {
        level.truncate(WINDOWS.saturating_sub(found.len()));
        let mut asked = Vec::with_capacity(level.len());
        for (parent, window) in level {
            let children = if depth + 1 < DEPTH { Some(c.query_tree(window)?) } else { None };
            let place = c.translate_coordinates(window, root, 0, 0)?;
            asked.push((parent, c.get_window_attributes(window)?, c.get_geometry(window)?, place, children));
        }
        level = Vec::new();
        for (parent, attributes, geometry, place, children) in asked {
            // It can be gone by now.
            let children = children.map(|children| children.reply());
            let (Ok(attributes), Ok(geometry), Ok(place)) = (attributes.reply(), geometry.reply(), place.reply()) else { continue };
            if attributes.map_state != MapState::VIEWABLE || attributes.class != WindowClass::INPUT_OUTPUT {
                continue;
            }
            let me = found.len();
            found.push(Found { parent, area: area(place.dst_x.into(), place.dst_y.into(), geometry.width, geometry.height) });
            let children = children.and_then(|children| children.ok()).map_or_else(Vec::new, |tree| tree.children);
            level.extend(children.into_iter().rev().map(|child| (Some(me), child)));
        }
    }
    // Parents come before their children, so from the back every node is complete when it moves up.
    let mut nodes: Vec<Node> = Vec::new();
    let mut waiting: Vec<Vec<Node>> = found.iter().map(|_| Vec::new()).collect();
    for (i, Found { parent, area }) in found.into_iter().enumerate().rev() {
        let mut children = std::mem::take(&mut waiting[i]);
        children.reverse();
        let node = Node { area, children };
        match parent {
            Some(parent) => waiting[parent].push(node),
            None => nodes.push(node),
        }
    }
    nodes.reverse();
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_scale_comes_from_its_resources() {
        assert_eq!(text_scale("Xcursor.size:\t24\nXft.dpi:\t144\n"), 1.5);
        for odd in ["", "Xft.dpi: 0", "Xft.dpi: -96", "Xft.dpi: big", "Xft.dpi: inf"] {
            assert_eq!(text_scale(odd), 1.);
        }
    }

    #[test]
    fn the_cursor_is_blended_and_clipped() {
        let mut image = Image { width: 2, height: 2, pixels: [100, 100, 100, 255].repeat(4) };
        let cursor = xfixes::GetCursorImageReply {
            x: 10, y: 20, width: 2, height: 2, xhot: 1, yhot: 1,
            // Only the last of the four lies on the image: half-transparent red.
            cursor_image: vec![!0, !0, !0, 0x80800000],
            ..Default::default()
        };
        draw(&mut image, &cursor, Rect::new(10, 20, 12, 22));
        assert_eq!(image.pixels[..4], [0x80 + 49, 49, 49, 255]);
        assert_eq!(image.pixels[4..], [100, 100, 100, 255].repeat(3));
    }

    #[test]
    fn server_pixels_become_opaque_rgba() {
        let mut pixels = vec![3, 2, 1, 0, 6, 5, 4, 9];
        swap_channels(&mut pixels);
        assert_eq!(pixels, [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    /// Run with `DISPLAY` set, for example under `xvfb-run`.
    #[test]
    #[ignore = "needs an X server"]
    fn a_screenshot_shows_the_windows_it_snaps_to() {
        let (c, index) = connect().unwrap();
        let screen = &c.setup().roots[index];
        let open = |parent, x, y, w, h, color| {
            let id = c.generate_id().unwrap();
            let look = CreateWindowAux::new().background_pixel(color).override_redirect(1);
            c.create_window(screen.root_depth, id, parent, x, y, w, h, 0, WindowClass::INPUT_OUTPUT, 0, &look).unwrap();
            c.map_window(id).unwrap();
            id
        };
        let back = open(screen.root, 20, 30, 300, 200, 0x112233);
        open(back, 100, 0, 200, 200, 0x445566);
        open(screen.root, 40, 60, 100, 90, 0xa0b0c0);
        c.get_input_focus().unwrap().reply().unwrap();
        let shot = shoot(false).unwrap().remove(0);
        let pixel = |x: usize, y: usize| &shot.image.pixels[(y * shot.image.width as usize + x) * 4..][..4];
        assert_eq!(pixel(25, 35), [0x11, 0x22, 0x33, 255]);
        assert_eq!(pixel(200, 200), [0x44, 0x55, 0x66, 255]);
        assert_eq!(pixel(41, 61), [0xa0, 0xb0, 0xc0, 255]);
        let targets = snap_targets(&shot).unwrap();
        let expected = [Rect::new(40, 60, 140, 150), Rect::new(120, 30, 320, 230), Rect::new(20, 30, 320, 230)];
        let at: Vec<_> = expected.iter().map(|rect| targets.iter().position(|target| target == rect).expect("a target")).collect();
        assert!(at.is_sorted(), "{targets:?}");
        assert_eq!(targets.last(), Some(&Rect::new(0, 0, shot.area.width(), shot.area.height())));
        // Both ways to read the pixels agree.
        let direct = c.get_image(ImageFormat::Z_PIXMAP, screen.root, 0, 0, 400, 300, u32::MAX).unwrap().reply().unwrap().data;
        let mut direct = direct;
        swap_channels(&mut direct);
        for y in 0..300 {
            assert_eq!(direct[y * 1600..][..1600], shot.image.pixels[y * shot.image.width as usize * 4..][..1600]);
        }
    }
}
