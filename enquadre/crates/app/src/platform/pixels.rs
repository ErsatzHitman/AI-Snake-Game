//! What Windows and macOS hand over, without their types, so it is tested everywhere.

/// A GDI picture as straight RGBA. GDI leaves nothing useful in the fourth byte.
#[cfg(any(windows, test))]
pub fn bgra_to_rgba(bgra: &[u8]) -> Vec<u8> {
    let mut pixels = bgra.to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    pixels
}

/// One of the windows macOS lists front to back, in points.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Debug)]
pub struct Window {
    pub process: u32,
    /// Whether other apps may see it.
    pub shared: bool,
    pub alpha: f64,
    pub name: Option<String>,
    pub level: Option<i32>,
    pub area: enquadre_core::capture::Rect,
}

#[cfg(any(target_os = "macos", test))]
impl Window {
    /// The windows the pointer can be over on `display`: not this process's, hidden ones, the recording
    /// light in the menu bar, or the Dock, which covers its whole display with a clear window. Smaller
    /// panels at the Dock's level count.
    pub fn to_snap_to(windows: &[Self], own: u32, dock: i32, display: enquadre_core::capture::Rect) -> Vec<enquadre_core::capture::Rect> {
        let seen = windows.iter().filter(|window| {
            window.process != own
                && window.shared
                && window.alpha != 0.
                && window.name.as_deref() != Some("StatusIndicator")
                && !(window.area == display && window.level == Some(dock))
        });
        seen.map(|window| window.area).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use enquadre_core::capture::Rect;

    #[test]
    fn gdi_pictures_turn_opaque_rgba() {
        assert_eq!(bgra_to_rgba(&[1, 2, 3, 0, 4, 5, 6, 7]), [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn visible_dock_does_not_cover_snap_targets() {
        let (normal, floating, dock) = (0, 3, 20);
        let window = |level, area| Window { process: 2, shared: true, alpha: 1., name: None, level: Some(level), area };
        let screen = Rect::new(0, 0, 1512, 982);
        let (overlay, panel, editor) = (Rect::new(450, 350, 770, 582), Rect::new(100, 100, 500, 400), Rect::new(0, 30, 1512, 905));
        let mut list = vec![window(dock, overlay), window(dock, screen), window(floating, panel), window(normal, editor), window(normal, screen)];
        assert_eq!(Window::to_snap_to(&list, 1, dock, screen), [overlay, panel, editor, screen]);
        // This process, a window hidden from captures, a clear one, and the recording light.
        list[0].process = 1;
        list[2].shared = false;
        list[3].alpha = 0.;
        list[4].name = Some("StatusIndicator".into());
        assert_eq!(Window::to_snap_to(&list, 1, dock, screen), []);
    }
}
